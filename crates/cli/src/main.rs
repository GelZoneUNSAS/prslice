use clap::Parser;
use prslice_core::config::PrsliceConfig;
use prslice_core::git::{collect_git_diff_with_config, GitDiffTarget};
use prslice_core::model::{DiffReport, DiffSource, RiskLevel};
use prslice_core::{
    analyze_patch_file_with_config, analyze_patch_str_with_config,
    analyze_patch_with_dirs_and_config,
};
use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "prslice",
    version,
    about = "Offline, deterministic PR noise-stripper & blast-radius reviewer (zero LLM)"
)]
struct Cli {
    /// Git revision range to diff (e.g. `main..HEAD`, `HEAD~3..HEAD`).
    /// If omitted and neither `--staged` nor `--patch` is set, diffs the working tree.
    #[arg(value_name = "RANGE")]
    range: Option<String>,

    /// Diff staged changes (`git diff --staged`).
    #[arg(long, conflicts_with_all = ["range", "patch"])]
    staged: bool,

    /// Read a unified diff from a file path, or `-` to read from stdin.
    #[arg(long, value_name = "PATH", conflicts_with_all = ["range", "staged"])]
    patch: Option<String>,

    /// Optional `before` directory snapshot (used with `--patch` for full AST analysis).
    #[arg(long, value_name = "DIR", requires = "patch")]
    before_dir: Option<PathBuf>,

    /// Optional `after` directory snapshot (used with `--patch` for full AST + blast-radius analysis).
    #[arg(long, value_name = "DIR", requires = "patch")]
    after_dir: Option<PathBuf>,

    /// Path to the Git repository (defaults to current working directory).
    #[arg(long, default_value = ".")]
    repo: PathBuf,

    /// Optional path to a `.prslice.toml` config file (defaults to `<repo_root>/.prslice.toml` if present).
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,

    /// Output structured JSON report.
    #[arg(long, conflicts_with_all = ["web", "md", "html"])]
    json: bool,

    /// Emit compact single-line JSON (implies `--json`).
    #[arg(long, conflicts_with_all = ["web", "md", "html"])]
    compact: bool,

    /// Output a GitHub-Flavored Markdown PR Review Brief (with Mermaid 1-hop blast-radius graph).
    #[arg(long, conflicts_with_all = ["web", "json", "compact", "html"])]
    md: bool,

    /// Export a single self-contained offline HTML report (writes to PATH, or stdout if omitted / `-`).
    #[arg(
        long,
        value_name = "PATH",
        num_args = 0..=1,
        default_missing_value = "-",
        conflicts_with_all = ["web", "json", "compact", "md"]
    )]
    html: Option<String>,

    /// Show only hunks at or above this risk level in terminal or Markdown output.
    #[arg(
        long,
        value_name = "low|medium|high",
        value_parser = parse_min_risk,
        conflicts_with_all = ["web", "json", "compact", "html"]
    )]
    min_risk: Option<RiskLevel>,

    /// CI gate: exit with code 1 if high-risk hunks exceed N (e.g. `--max-high-risk 0`).
    #[arg(long, value_name = "N")]
    max_high_risk: Option<usize>,

    /// Launch the embedded offline web review UI on a local HTTP server.
    #[arg(long)]
    web: bool,

    /// Port for `--web` server (`0` selects a random available port).
    #[arg(long, default_value_t = 0)]
    port: u16,

    /// Do not automatically open the system browser when `--web` starts.
    #[arg(long)]
    no_open: bool,
}

fn parse_min_risk(value: &str) -> Result<RiskLevel, String> {
    match value {
        "low" => Ok(RiskLevel::Low),
        "medium" => Ok(RiskLevel::Medium),
        "high" => Ok(RiskLevel::High),
        _ => Err("expected low, medium, or high".into()),
    }
}

// This is a presentation filter. Leave the full report intact for the CI gate.
fn risk_view(report: &DiffReport, minimum: RiskLevel) -> DiffReport {
    let mut files = report.files.clone();
    files.retain_mut(|file| {
        file.hunks.retain(|hunk| hunk.risk_level >= minimum);
        file.additions = file.hunks.iter().map(|hunk| hunk.additions).sum();
        file.deletions = file.hunks.iter().map(|hunk| hunk.deletions).sum();
        !file.hunks.is_empty()
    });
    DiffReport::from_files(report.source.clone(), files)
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    let report = match run(&cli) {
        Ok(r) => r,
        Err(err) => {
            eprintln!("prslice error: {err}");
            return ExitCode::FAILURE;
        }
    };

    let filtered = cli.min_risk.map(|level| {
        let view = risk_view(&report, level);
        println!(
            "Showing {} of {} hunks (minimum risk: {level:?}).\n",
            view.stats.hunks_total, report.stats.hunks_total
        );
        view
    });
    let display = filtered.as_ref().unwrap_or(&report);

    if cli.web {
        let server = match prslice_ui::server::start_server(&report, cli.port) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("prslice web server error: {err}");
                return ExitCode::FAILURE;
            }
        };
        let url = server.url();
        println!("prslice offline review UI running at {url}");
        println!("Press Ctrl+C to stop.");
        if !cli.no_open {
            prslice_ui::server::open_in_browser(&url);
        }
        server.wait();
        return ExitCode::SUCCESS;
    }

    if let Some(html_target) = &cli.html {
        let html = match prslice_ui::html::format_standalone_html(&report) {
            Ok(h) => h,
            Err(err) => {
                eprintln!("prslice html export error: {err}");
                return ExitCode::FAILURE;
            }
        };
        if html_target == "-" {
            print!("{html}");
        } else if let Err(err) = std::fs::write(html_target, &html) {
            eprintln!("prslice failed to write {html_target}: {err}");
            return ExitCode::FAILURE;
        } else {
            eprintln!(
                "prslice offline HTML report written to {html_target} ({} bytes)",
                html.len()
            );
        }
    } else if cli.md {
        print!("{}", prslice_ui::markdown::format_markdown_brief(display));
    } else if cli.json || cli.compact {
        let serialized = if cli.compact {
            serde_json::to_string(&report)
        } else {
            serde_json::to_string_pretty(&report)
        };
        match serialized {
            Ok(out) => println!("{out}"),
            Err(err) => {
                eprintln!("prslice serialization error: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print!("{}", prslice_ui::format_cli_summary(display));
    }

    if let Some(limit) = cli.max_high_risk {
        if report.stats.high_risk_hunks > limit {
            eprintln!(
                "prslice gate failed: found {} high-risk hunk(s), exceeding --max-high-risk {}",
                report.stats.high_risk_hunks, limit
            );
            return ExitCode::FAILURE;
        }
    }

    ExitCode::SUCCESS
}

fn run(cli: &Cli) -> Result<DiffReport, Box<dyn std::error::Error>> {
    if let Some(patch_arg) = &cli.patch {
        let config = match &cli.config {
            Some(path) => PrsliceConfig::load_from_file(path)?,
            None => PrsliceConfig::default(),
        };
        if patch_arg == "-" {
            let mut buf = String::new();
            io::stdin().read_to_string(&mut buf)?;
            return Ok(analyze_patch_str_with_config(
                &buf,
                DiffSource::Stdin,
                &config,
            )?);
        }
        if let (Some(before), Some(after)) = (&cli.before_dir, &cli.after_dir) {
            return Ok(analyze_patch_with_dirs_and_config(
                &PathBuf::from(patch_arg),
                before,
                after,
                &config,
            )?);
        }
        return Ok(analyze_patch_file_with_config(
            &PathBuf::from(patch_arg),
            &config,
        )?);
    }

    let target = if cli.staged {
        GitDiffTarget::Staged
    } else if let Some(range) = &cli.range {
        GitDiffTarget::Range(range.clone())
    } else {
        GitDiffTarget::WorkingTree
    };

    Ok(collect_git_diff_with_config(
        &cli.repo,
        target,
        cli.config.as_deref(),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_levels_and_non_text_modes() {
        assert!(Cli::try_parse_from(["prslice", "--min-risk", "none"]).is_err());
        for mode in ["--web", "--html", "--json", "--compact"] {
            let err = Cli::try_parse_from(["prslice", "--min-risk", "high", mode]).unwrap_err();
            assert_eq!(err.kind(), clap::error::ErrorKind::ArgumentConflict);
        }
    }
}
