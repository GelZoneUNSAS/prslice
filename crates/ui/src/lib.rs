pub mod html;
pub mod markdown;
pub mod server;

use prslice_core::model::{DiffReport, RiskLevel};

/// Renders a compact terminal summary showing noise reduction, risk levels, and blast radius.
pub fn format_cli_summary(report: &DiffReport) -> String {
    let total_lines = report.stats.behavioral_lines + report.stats.noise_lines;
    let noise_pct = if total_lines > 0 {
        (report.stats.noise_lines as f64 / total_lines as f64) * 100.0
    } else {
        0.0
    };

    let mut out = String::new();
    out.push_str(&format!(
        "prslice v{} | files: {} | hunks: {} (behavioral: {}, noise: {}) | lines: {} -> {} (-{:.1}% noise) | risk: {} high, {} med\n",
        report.schema_version,
        report.stats.files_changed,
        report.stats.hunks_total,
        report.stats.behavioral_hunks,
        report.stats.noise_hunks,
        total_lines,
        report.stats.behavioral_lines,
        noise_pct,
        report.stats.high_risk_hunks,
        report.stats.medium_risk_hunks,
    ));

    for file in &report.files {
        let behavioral = file.hunks.iter().filter(|h| !h.classification.is_noise()).count();
        let noise = file.hunks.len() - behavioral;
        let max_risk = file
            .hunks
            .iter()
            .map(|h| h.risk_level)
            .max()
            .unwrap_or(RiskLevel::None);
        let callers: usize = file
            .hunks
            .iter()
            .flat_map(|h| h.blast_radius.iter())
            .map(|b| b.callers.len())
            .sum();

        out.push_str(&format!(
            "  [{:?}] {} (+{} -{}, behavioral: {}, noise: {}, risk: {:?}, callers: {})\n",
            file.status,
            file.display_path,
            file.additions,
            file.deletions,
            behavioral,
            noise,
            max_risk,
            callers,
        ));
    }

    out
}
