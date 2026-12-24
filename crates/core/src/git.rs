use crate::classify::{classify_files_with_config, FileContents};
use crate::config::{ConfigError, PrsliceConfig};
use crate::model::{DiffReport, DiffSource, FileDiff};
use crate::parser::{parse_unified_diff, ParseError};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GitError {
    #[error("failed to execute git: {0}")]
    Io(#[from] std::io::Error),
    #[error("git command failed ({args}): {stderr}")]
    CommandFailed { args: String, stderr: String },
    #[error("diff parse error: {0}")]
    Parse(#[from] ParseError),
    #[error("{0}")]
    Config(#[from] ConfigError),
}

#[derive(Debug, Clone)]
pub enum GitDiffTarget {
    Range(String),
    Staged,
    WorkingTree,
}

/// Resolves the root directory of the Git repository containing `cwd`.
pub fn repo_root(cwd: &Path) -> Result<String, GitError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .output()?;

    if !output.status.success() {
        return Err(GitError::CommandFailed {
            args: "rev-parse --show-toplevel".to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Runs `git diff` safely, auto-loading `<repo_root>/.prslice.toml` if present.
pub fn collect_git_diff(cwd: &Path, target: GitDiffTarget) -> Result<DiffReport, GitError> {
    collect_git_diff_with_config(cwd, target, None)
}

/// Runs `git diff` safely with an optional explicit config path (falls back to `<repo_root>/.prslice.toml`
/// if present, or default config if absent). Any invalid config returns `Err(GitError::Config)`.
pub fn collect_git_diff_with_config(
    cwd: &Path,
    target: GitDiffTarget,
    explicit_config: Option<&Path>,
) -> Result<DiffReport, GitError> {
    let root = repo_root(cwd)?;
    let config = match explicit_config {
        Some(cfg_path) => PrsliceConfig::load_from_file(cfg_path)?,
        None => PrsliceConfig::load_from_repo(Path::new(&root))?,
    };

    let mut args: Vec<String> = vec![
        "diff".to_string(),
        "--no-color".to_string(),
        "--no-ext-diff".to_string(),
        "--unified=3".to_string(),
        "-M".to_string(),
    ];

    let source = match &target {
        GitDiffTarget::Range(range) => {
            args.push(range.clone());
            DiffSource::GitRange {
                repo_root: root.clone(),
                range: range.clone(),
            }
        }
        GitDiffTarget::Staged => {
            args.push("--staged".to_string());
            DiffSource::GitStaged {
                repo_root: root.clone(),
            }
        }
        GitDiffTarget::WorkingTree => DiffSource::GitWorkingTree {
            repo_root: root.clone(),
        },
    };

    let output = Command::new("git").arg("-C").arg(&root).args(&args).output()?;

    if !output.status.success() {
        return Err(GitError::CommandFailed {
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }

    let raw_diff = String::from_utf8_lossy(&output.stdout);
    let mut files = parse_unified_diff(&raw_diff)?;

    let contents = load_git_file_contents(Path::new(&root), &target, &files, &config);
    classify_files_with_config(&mut files, &contents, &config);
    crate::risk::score_risks_with_config(&mut files, &config);
    crate::blast_radius::compute_blast_radius(&mut files, &contents, Some(Path::new(&root)));

    Ok(DiffReport::from_files(source, files))
}

#[derive(Debug, Clone)]
enum ContentSpec {
    GitRef(String),
    Index,
    Worktree,
}

fn resolve_content_specs(root: &Path, target: &GitDiffTarget) -> (ContentSpec, ContentSpec) {
    match target {
        GitDiffTarget::Staged => (ContentSpec::GitRef("HEAD".to_string()), ContentSpec::Index),
        GitDiffTarget::WorkingTree => (ContentSpec::Index, ContentSpec::Worktree),
        GitDiffTarget::Range(range) => {
            if let Some((base, head)) = range.split_once("...") {
                let base_ref = if base.is_empty() { "HEAD" } else { base };
                let head_ref = if head.is_empty() { "HEAD" } else { head };
                let resolved_base = git_merge_base(root, base_ref, head_ref)
                    .unwrap_or_else(|| base_ref.to_string());
                (
                    ContentSpec::GitRef(resolved_base),
                    ContentSpec::GitRef(head_ref.to_string()),
                )
            } else if let Some((base, head)) = range.split_once("..") {
                let base_ref = if base.is_empty() { "HEAD" } else { base };
                let head_ref = if head.is_empty() { "HEAD" } else { head };
                (
                    ContentSpec::GitRef(base_ref.to_string()),
                    ContentSpec::GitRef(head_ref.to_string()),
                )
            } else {
                // Single ref (e.g. `HEAD~1`): diffs ref against working tree.
                (ContentSpec::GitRef(range.clone()), ContentSpec::Worktree)
            }
        }
    }
}

fn object_spec_for(spec: &ContentSpec, rel_path: &str) -> Option<String> {
    match spec {
        ContentSpec::Worktree => None,
        ContentSpec::Index => Some(format!(":{rel_path}")),
        ContentSpec::GitRef(rev) => Some(format!("{rev}:{rel_path}")),
    }
}

/// Loads old and new file contents for all non-binary changed files:
/// - Git objects (`<rev>:<path>` and `:<path>`) are fetched in ONE `git cat-file --batch` call.
/// - Worktree files are read directly from disk in parallel via `rayon`.
fn load_git_file_contents(
    root: &Path,
    target: &GitDiffTarget,
    files: &[FileDiff],
    config: &PrsliceConfig,
) -> HashMap<String, FileContents> {
    let (old_spec, new_spec) = resolve_content_specs(root, target);
    let needs_content = |f: &&FileDiff| {
        !f.is_binary
            && crate::classify::is_generated_by_path(&f.display_path).is_none()
            && config.match_custom_noise_path(&f.display_path).is_none()
    };

    // 1. Collect unique git object specs safe for line-delimited `--batch` input.
    //    Skip binary files and files already proven generated/ignored by path or `.prslice.toml`.
    let mut batch_specs: Vec<String> = Vec::new();
    let mut seen_specs: HashSet<String> = HashSet::new();
    let mut fallback_specs: Vec<String> = Vec::new();

    for f in files.iter().filter(needs_content) {
        for (spec, path_opt) in [
            (&old_spec, f.old_path.as_deref()),
            (&new_spec, f.new_path.as_deref()),
        ] {
            if let Some(obj_spec) = path_opt.and_then(|p| object_spec_for(spec, p)) {
                if obj_spec.contains('\n') || obj_spec.contains('\r') {
                    fallback_specs.push(obj_spec);
                } else if seen_specs.insert(obj_spec.clone()) {
                    batch_specs.push(obj_spec);
                }
            }
        }
    }

    // 2. Fetch all git objects in a single `git cat-file --batch` stream.
    let mut git_objects = git_cat_file_batch(root, &batch_specs);
    for spec in fallback_specs {
        if let Some(val) = git_show_object(root, &spec) {
            git_objects.insert(spec, val);
        }
    }

    // 3. Assemble per-file FileContents (moving git strings zero-copy; reading Worktree files in parallel).
    let worktree_files: HashMap<String, String> = if matches!(old_spec, ContentSpec::Worktree)
        || matches!(new_spec, ContentSpec::Worktree)
    {
        files
            .par_iter()
            .filter(needs_content)
            .filter_map(|f| {
                let p = f.new_path.as_deref().or(f.old_path.as_deref())?;
                std::fs::read_to_string(root.join(p))
                    .ok()
                    .map(|s| (p.to_string(), s))
            })
            .collect()
    } else {
        HashMap::new()
    };

    let mut out = HashMap::with_capacity(files.len());
    for f in files.iter().filter(needs_content) {
        let old = take_single_content(&old_spec, f.old_path.as_deref(), &mut git_objects, &worktree_files);
        let new = take_single_content(&new_spec, f.new_path.as_deref(), &mut git_objects, &worktree_files);
        out.insert(f.display_path.clone(), FileContents { old, new });
    }
    out
}

fn take_single_content(
    spec: &ContentSpec,
    rel_path: Option<&str>,
    git_objects: &mut HashMap<String, String>,
    worktree_files: &HashMap<String, String>,
) -> Option<String> {
    let rel_path = rel_path?;
    match spec {
        ContentSpec::Worktree => worktree_files.get(rel_path).cloned(),
        ContentSpec::Index | ContentSpec::GitRef(_) => {
            let obj_spec = object_spec_for(spec, rel_path)?;
            git_objects.remove(&obj_spec)
        }
    }
}

/// Fetches multiple git objects in one `git cat-file --batch` invocation.
/// Uses a dedicated writer thread for stdin to prevent OS pipe buffer deadlocks on large PRs.
fn git_cat_file_batch(root: &Path, specs: &[String]) -> HashMap<String, String> {
    let mut result = HashMap::with_capacity(specs.len());
    if specs.is_empty() {
        return result;
    }

    let Ok(mut child) = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return result;
    };

    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.wait();
        return result;
    };
    let Some(stdout) = child.stdout.take() else {
        drop(stdin);
        let _ = child.wait();
        return result;
    };

    // Write all object specs on a background thread so stdout reading never deadlocks.
    let owned_specs = specs.to_vec();
    let writer = std::thread::spawn(move || {
        let mut payload = String::new();
        for s in &owned_specs {
            payload.push_str(s);
            payload.push('\n');
        }
        let _ = stdin.write_all(payload.as_bytes());
        let _ = stdin.flush();
        // stdin drops here -> EOF
    });

    let mut reader = BufReader::new(stdout);
    let mut header = String::new();

    for spec in specs {
        header.clear();
        let Ok(n) = reader.read_line(&mut header) else {
            break;
        };
        if n == 0 {
            break;
        }

        let trimmed = header.trim_end_matches(['\r', '\n']);
        if trimmed.ends_with(" missing") || trimmed.ends_with(" ambiguous") {
            continue;
        }

        // Format: `<sha> <type> <size>`
        let mut parts = trimmed.split_whitespace();
        let _sha = parts.next();
        let obj_type = parts.next().unwrap_or("");
        let Some(size) = parts.next().and_then(|s| s.parse::<usize>().ok()) else {
            break;
        };

        let mut buf = vec![0u8; size];
        if reader.read_exact(&mut buf).is_err() {
            break;
        }
        // Consume the mandatory trailing LF delimiter emitted by `git cat-file --batch`.
        let mut trailing_lf = [0u8; 1];
        if reader.read_exact(&mut trailing_lf).is_err() {
            break;
        }

        if obj_type == "blob" {
            if let Ok(text) = String::from_utf8(buf) {
                result.insert(spec.clone(), text);
            }
        }
    }

    let _ = writer.join();
    let _ = child.wait();
    result
}

fn git_show_object(root: &Path, object_spec: &str) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["show", object_spec])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn git_merge_base(root: &Path, base: &str, head: &str) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["merge-base", base, head])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
