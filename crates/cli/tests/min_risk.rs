use std::io::Write;
use std::process::{Command, Output, Stdio};

const PATCH: &str = "\
diff --git a/options.txt b/options.txt
--- a/options.txt
+++ b/options.txt
@@ -1 +1 @@
-title=one
+title=two
@@ -20 +20 @@
-limit=10
+limit=50
diff --git a/colors.txt b/colors.txt
--- a/colors.txt
+++ b/colors.txt
@@ -1 +1 @@
-red
+blue
diff --git a/editor.js b/editor.js
--- a/editor.js
+++ b/editor.js
@@ -1 +1 @@
-try { draw(); } catch (e) { log(e); }
+try { draw(); } catch (e) {}
";

fn run(args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_prslice"))
        .args(["--patch", "-"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(PATCH.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn summary(args: &[&str]) -> String {
    let output = run(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn filters_hunks_and_recounts_lines_in_mixed_files() {
    let full = summary(&[]);
    assert!(full.contains("files: 3 | hunks: 4"));
    assert!(!full.contains("Showing "));
    assert!(summary(&["--min-risk", "low"]).contains("colors.txt"));

    let medium = summary(&["--min-risk", "medium"]);
    assert!(medium.contains("Showing 2 of 4 hunks"));
    assert!(medium.contains("files: 2 | hunks: 2"));
    assert!(medium.contains("options.txt (+1 -1, behavioral: 1"));
    assert!(medium.contains("editor.js"));
    assert!(!medium.contains("colors.txt"));
}

#[test]
fn markdown_keeps_the_threshold_and_the_full_report_gate() {
    let out = run(&["--md", "--min-risk", "high", "--max-high-risk", "0"]);
    assert_eq!(out.status.code(), Some(1));
    let md = String::from_utf8(out.stdout).unwrap();
    assert!(md.contains("Showing 1 of 4 hunks"));
    assert!(md.contains("editor.js"));
    assert!(!md.contains("options.txt"));
    assert!(!md.contains("colors.txt"));
    assert!(String::from_utf8(out.stderr)
        .unwrap()
        .contains("gate failed"));
}
