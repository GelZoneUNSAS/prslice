use crate::server::INDEX_HTML;
use prslice_core::model::DiffReport;

const SCRIPT_ANCHOR: &str = "<script>\n(function () {";

/// Renders a single self-contained offline `.html` review report.
///
/// The resulting file has zero external network dependencies (no CDN, fonts, or API server)
/// and can be double-clicked directly in any browser or attached to a PR/ticket.
///
/// Security: escapes `</` as `<\/` and Unicode line separators (`U+2028`/`U+2029`) inside the
/// embedded JSON payload so diff content containing `</script>` can never break out of the script tag.
pub fn format_standalone_html(report: &DiffReport) -> Result<String, serde_json::Error> {
    let raw_json = serde_json::to_string(report)?;
    let safe_json = escape_for_inline_script(&raw_json);
    let bootstrap = format!(
        "<script>window.__PRSLICE_REPORT__ = {safe_json};</script>\n{SCRIPT_ANCHOR}"
    );

    if let Some(pos) = INDEX_HTML.find(SCRIPT_ANCHOR) {
        let mut out = String::with_capacity(INDEX_HTML.len() + bootstrap.len());
        out.push_str(&INDEX_HTML[..pos]);
        out.push_str(&bootstrap);
        out.push_str(&INDEX_HTML[pos + SCRIPT_ANCHOR.len()..]);
        Ok(out)
    } else {
        // Fallback: inject right before closing </body> if anchor ever changes.
        Ok(INDEX_HTML.replace(
            "</body>",
            &format!("<script>window.__PRSLICE_REPORT__ = {safe_json};</script>\n</body>"),
        ))
    }
}

fn escape_for_inline_script(json: &str) -> String {
    json.replace("</", "<\\/")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

#[cfg(test)]
mod tests {
    use super::*;
    use prslice_core::analyze_patch_str;
    use prslice_core::model::DiffSource;

    #[test]
    fn standalone_html_is_offline_and_escapes_closing_script_tags() {
        // Adversarial diff line containing `</script><script>alert(1)</script>`
        let patch = "\
diff --git a/src/xss.ts b/src/xss.ts
--- a/src/xss.ts
+++ a/src/xss.ts
@@ -1,2 +1,2 @@
-export const tpl = \"<div>ok</div>\";
+export const tpl = \"</script><script>alert(1)</script>\";
";
        let report = analyze_patch_str(patch, DiffSource::Stdin).unwrap();
        let html = format_standalone_html(&report).expect("standalone html should build");

        assert!(html.contains("window.__PRSLICE_REPORT__ = "));
        assert!(html.contains("<\\/script>"), "must escape </script> inside inline JSON");
        assert!(
            !html.contains("alert(1)</script>"),
            "raw unescaped </script> breakout must not exist"
        );

        let lower = html.to_ascii_lowercase();
        assert!(!lower.contains("http://"), "standalone HTML must not reference http://");
        assert!(!lower.contains("https://"), "standalone HTML must not reference https://");
        assert!(!lower.contains("cdn."), "standalone HTML must not reference external CDNs");
    }
}
