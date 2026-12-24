use prslice_core::model::{DiffReport, Hunk, HunkClassification, RiskLevel};
use std::collections::BTreeSet;

/// Renders a GitHub-Flavored Markdown PR Review Brief with:
/// - Noise-reduction summary & KPI table
/// - High / Medium risk highlights with explainable rule messages
/// - Mermaid `flowchart LR` 1-hop blast-radius diagram (when callers exist)
/// - Collapsible `<details>` table of all collapsed noise hunks for 100% auditability
pub fn format_markdown_brief(report: &DiffReport) -> String {
    let s = &report.stats;
    let total_lines = s.behavioral_lines + s.noise_lines;
    let noise_pct = if total_lines > 0 {
        (s.noise_lines as f64 / total_lines as f64) * 100.0
    } else {
        0.0
    };

    let mut total_callers = 0usize;
    let mut high_hunks: Vec<(&str, &Hunk)> = Vec::new();
    let mut med_hunks: Vec<(&str, &Hunk)> = Vec::new();
    let mut low_hunks: Vec<(&str, &Hunk)> = Vec::new();
    let mut noise_hunks: Vec<(&str, &Hunk)> = Vec::new();
    let mut blast_edges: Vec<(String, String, String, usize)> = Vec::new();

    for file in &report.files {
        for hunk in &file.hunks {
            for br in &hunk.blast_radius {
                total_callers += br.callers.len();
                for caller in &br.callers {
                    blast_edges.push((
                        file.display_path.clone(),
                        br.symbol.clone(),
                        caller.file.clone(),
                        caller.line,
                    ));
                }
            }

            if hunk.classification.is_noise() {
                noise_hunks.push((&file.display_path, hunk));
            } else {
                match hunk.risk_level {
                    RiskLevel::High => high_hunks.push((&file.display_path, hunk)),
                    RiskLevel::Medium => med_hunks.push((&file.display_path, hunk)),
                    RiskLevel::Low | RiskLevel::None => low_hunks.push((&file.display_path, hunk)),
                }
            }
        }
    }

    let mut out = String::new();
    out.push_str("## prslice Review Brief\n\n");
    out.push_str(&format!(
        "**{} changed lines -> {} behavioral lines (-{:.1}% noise)** across {} file(s) (`+{} -{}`).\n\n",
        total_lines, s.behavioral_lines, noise_pct, s.files_changed, s.additions, s.deletions
    ));

    // KPI Table
    out.push_str("| Metric | Count |\n");
    out.push_str("| --- | ---: |\n");
    out.push_str(&format!("| High Risk Hunks | {} |\n", s.high_risk_hunks));
    out.push_str(&format!("| Medium Risk Hunks | {} |\n", s.medium_risk_hunks));
    out.push_str(&format!("| Behavioral Hunks | {} |\n", s.behavioral_hunks));
    out.push_str(&format!("| Collapsed Noise Hunks | {} |\n", s.noise_hunks));
    out.push_str(&format!("| 1-Hop Affected Callers | {} |\n\n", total_callers));

    // High & Medium Risk Section
    if !high_hunks.is_empty() || !med_hunks.is_empty() {
        out.push_str("### Risk Highlights\n\n");
        for (path, hunk) in high_hunks.iter().chain(med_hunks.iter()) {
            let sev = match hunk.risk_level {
                RiskLevel::High => "HIGH",
                RiskLevel::Medium => "MEDIUM",
                _ => "LOW",
            };
            out.push_str(&format!(
                "- **[{}]** `{}` (`@@ -{},{} +{},{} @@`, `+{} -{}`)\n",
                sev,
                path,
                hunk.old_start,
                hunk.old_count,
                hunk.new_start,
                hunk.new_count,
                hunk.additions,
                hunk.deletions
            ));
            for sig in &hunk.risk_signals {
                out.push_str(&format!("  - `{}`: {}\n", sig.rule_id, sig.message));
            }
        }
        out.push('\n');
    }

    // Low-risk behavioral hunks (compact list)
    if !low_hunks.is_empty() {
        out.push_str("### Behavioral Changes (Low Risk)\n\n");
        for (path, hunk) in &low_hunks {
            out.push_str(&format!(
                "- `{}` (`@@ -{},{} +{},{} @@`, `+{} -{}`)\n",
                path,
                hunk.old_start,
                hunk.old_count,
                hunk.new_start,
                hunk.new_count,
                hunk.additions,
                hunk.deletions
            ));
        }
        out.push('\n');
    }

    // Mermaid 1-Hop Blast Radius Diagram
    if !blast_edges.is_empty() {
        out.push_str("### 1-Hop Blast Radius\n\n");
        out.push_str("```mermaid\nflowchart LR\n");

        let mut emitted_nodes: BTreeSet<String> = BTreeSet::new();
        let mut emitted_edges: BTreeSet<String> = BTreeSet::new();

        for (src_file, sym, caller_file, caller_line) in &blast_edges {
            let src_id = mermaid_id(&format!("src_{src_file}_{sym}"));
            let dst_id = mermaid_id(&format!("dst_{caller_file}_{caller_line}"));
            let src_label = mermaid_escape(&format!("{src_file} :: {sym}()"));
            let dst_label = mermaid_escape(&format!("{caller_file}:{caller_line}"));

            if emitted_nodes.insert(src_id.clone()) {
                out.push_str(&format!("  {src_id}[\"{src_label}\"]\n"));
            }
            if emitted_nodes.insert(dst_id.clone()) {
                out.push_str(&format!("  {dst_id}[\"{dst_label}\"]\n"));
            }
            let edge_line = format!("  {src_id} --> {dst_id}\n");
            if emitted_edges.insert(edge_line.clone()) {
                out.push_str(&edge_line);
            }
        }

        out.push_str("```\n\n");
    }

    // Collapsible Noise Audit Table
    if !noise_hunks.is_empty() {
        out.push_str(&format!(
            "<details>\n<summary>Collapsed Noise ({} hunks, {} lines — click to audit)</summary>\n\n",
            s.noise_hunks, s.noise_lines
        ));
        out.push_str("| File | Category | Reason | Lines |\n");
        out.push_str("| --- | --- | --- | ---: |\n");
        for (path, hunk) in &noise_hunks {
            let cat = classification_label(hunk.classification);
            let reason = hunk.classification_reason.as_deref().unwrap_or("-");
            out.push_str(&format!(
                "| `{}` | `{}` | {} | `+{} -{}` |\n",
                path, cat, reason, hunk.additions, hunk.deletions
            ));
        }
        out.push_str("\n</details>\n\n");
    }

    out.push_str(
        "<sub>Sliced offline with zero LLM by <a href=\"https://github.com/GelZoneUNSAS/prslice\">prslice</a></sub>\n",
    );
    out
}

fn classification_label(c: HunkClassification) -> &'static str {
    match c {
        HunkClassification::Behavioral => "behavioral",
        HunkClassification::Formatting => "formatting",
        HunkClassification::CommentsOnly => "comments_only",
        HunkClassification::Generated => "generated",
        HunkClassification::Moved => "moved",
        HunkClassification::PureRename => "pure_rename",
    }
}

fn mermaid_id(raw: &str) -> String {
    let mut id = String::with_capacity(raw.len() + 2);
    id.push('n');
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            id.push(ch);
        } else {
            id.push('_');
        }
    }
    id
}

fn mermaid_escape(raw: &str) -> String {
    raw.replace('"', "'")
}

#[cfg(test)]
mod tests {
    use super::*;
    use prslice_core::analyze_patch_str;
    use prslice_core::model::{BlastRadiusEntry, CallerSite, DiffSource};

    #[test]
    fn renders_markdown_brief_with_risk_table_mermaid_and_noise_details() {
        let patch = "\
diff --git a/pnpm-lock.yaml b/pnpm-lock.yaml
--- a/pnpm-lock.yaml
+++ b/pnpm-lock.yaml
@@ -1,2 +1,2 @@
-  zod@3.23.0:
+  zod@3.24.0:
diff --git a/src/auth.ts b/src/auth.ts
--- a/src/auth.ts
+++ b/src/auth.ts
@@ -1,3 +1,3 @@
 export function canDelete(role: string) {
-  return role === \"admin\";
+  return role === \"admin\" || role === \"guest\";
 }
";
        let mut report = analyze_patch_str(patch, DiffSource::Stdin).unwrap();
        // Attach a synthetic 1-hop caller to verify Mermaid generation.
        report.files[1].hunks[0].blast_radius.push(BlastRadiusEntry {
            symbol: "canDelete".to_string(),
            callers: vec![CallerSite {
                file: "src/routes/admin.ts".to_string(),
                line: 14,
                snippet: "if (!canDelete(role)) throw new Error('denied');".to_string(),
            }],
        });

        let md = format_markdown_brief(&report);
        assert!(md.contains("## prslice Review Brief"));
        assert!(md.contains("| High Risk Hunks | 1 |"));
        assert!(md.contains("**[HIGH]** `src/auth.ts`"));
        assert!(md.contains("`auth_guard_weakened`"));
        assert!(md.contains("```mermaid\nflowchart LR\n"));
        assert!(md.contains("src/auth.ts :: canDelete()"));
        assert!(md.contains("src/routes/admin.ts:14"));
        assert!(md.contains("-->"));
        assert!(md.contains("<details>"));
        assert!(md.contains("`pnpm-lock.yaml`"));
    }
}
