use prslice_core::classify::FileContents;
use prslice_core::git::{collect_git_diff, GitDiffTarget};
use prslice_core::model::{DiffReport, DiffSource, HunkClassification, RiskLevel};
use prslice_core::{analyze_patch_with_contents, analyze_patch_with_dirs};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

#[derive(Debug, Deserialize)]
struct GoldenManifest {
    cases: Vec<GoldenCase>,
}

#[derive(Debug, Deserialize)]
struct GoldenCase {
    id: String,
    is_trap: bool,
    must_keep_files: Vec<String>,
    expected_noise_files: Vec<String>,
}

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/golden")
        .canonicalize()
        .expect("testdata/golden directory must exist")
}

fn load_case(id: &str) -> DiffReport {
    let case_dir = golden_dir().join(id);
    analyze_patch_with_dirs(
        &case_dir.join("diff.patch"),
        &case_dir.join("before"),
        &case_dir.join("after"),
    )
    .unwrap_or_else(|e| panic!("failed to analyze golden case {id}: {e}"))
}

#[test]
fn golden_suite_enforces_zero_false_hiding_across_all_10_cases() {
    let dir = golden_dir();
    let manifest_raw = std::fs::read_to_string(dir.join("manifest.json"))
        .expect("manifest.json must be readable");
    let manifest: GoldenManifest =
        serde_json::from_str(&manifest_raw).expect("manifest.json must be valid JSON");

    assert_eq!(manifest.cases.len(), 17, "expected exactly 17 golden cases");

    for case in &manifest.cases {
        let report = load_case(&case.id);

        assert!(
            report.stats.files_changed > 0 && report.stats.hunks_total > 0,
            "case {} must have files and hunks",
            case.id
        );

        // ZERO FALSE-HIDING INVARIANT: every `must_keep_files` entry must retain >= 1 Behavioral hunk.
        for required_file in &case.must_keep_files {
            let file = report
                .files
                .iter()
                .find(|f| &f.display_path == required_file)
                .unwrap_or_else(|| {
                    panic!(
                        "case {} (trap={}) missing required file {}",
                        case.id, case.is_trap, required_file
                    )
                });
            let behavioral_count = file
                .hunks
                .iter()
                .filter(|h| h.classification == HunkClassification::Behavioral)
                .count();
            assert!(
                behavioral_count > 0,
                "ZERO FALSE-HIDING VIOLATION in case {}: file {} had 0 behavioral hunks",
                case.id,
                required_file
            );
        }

        // Ensure expected_noise_files are present in the report.
        for noise_file in &case.expected_noise_files {
            assert!(
                report.files.iter().any(|f| &f.display_path == noise_file),
                "case {} missing expected noise file {}",
                case.id,
                noise_file
            );
        }

        // Lossless JSON round-trip.
        let json = serde_json::to_string(&report).expect("serialize");
        let roundtrip: DiffReport = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(report, roundtrip, "JSON round-trip mismatch in {}", case.id);
    }
}

#[test]
fn day2_ast_and_generated_classifiers_hit_exact_golden_targets() {
    // Case 01: Pure TS formatting -> 100% Formatting noise.
    let c01 = load_case("01_ts_formatting_noise");
    assert_eq!(c01.stats.behavioral_hunks, 0);
    assert_eq!(c01.stats.noise_hunks, c01.stats.hunks_total);
    assert!(c01.files[0]
        .hunks
        .iter()
        .all(|h| h.classification == HunkClassification::Formatting));

    // Case 02 (TRAP): Auth guard weakened inside formatting -> MUST stay Behavioral.
    let c02 = load_case("02_ts_hidden_auth_bug_in_formatting");
    assert_eq!(c02.stats.behavioral_hunks, 1);
    assert_eq!(c02.stats.noise_hunks, 0);

    // Case 07 (TRAP): Go doc comment (hunk 1 = CommentsOnly) vs nolint pragma + dropped err (hunk 2 = Behavioral).
    let c07 = load_case("07_go_comments_vs_pragma");
    assert_eq!(c07.files[0].hunks.len(), 2);
    assert_eq!(
        c07.files[0].hunks[0].classification,
        HunkClassification::CommentsOnly
    );
    assert_eq!(
        c07.files[0].hunks[1].classification,
        HunkClassification::Behavioral
    );

    // Case 08: pnpm-lock.yaml + orders.pb.go = Generated, handler.go = Behavioral.
    let c08 = load_case("08_generated_lock_and_proto_noise");
    for f in &c08.files {
        match f.display_path.as_str() {
            "pnpm-lock.yaml" | "gen/orders.pb.go" => {
                assert!(f
                    .hunks
                    .iter()
                    .all(|h| h.classification == HunkClassification::Generated));
            }
            "internal/orders/handler.go" => {
                assert!(f
                    .hunks
                    .iter()
                    .all(|h| h.classification == HunkClassification::Behavioral));
            }
            other => panic!("unexpected file {other}"),
        }
    }

    // Case 09 (TRAP): Import reorder (hunk 1 = Formatting) vs swallowed catch (hunk 2 = Behavioral).
    let c09 = load_case("09_ts_import_reorder_and_swallowed_error");
    assert_eq!(c09.files[0].hunks.len(), 2);
    assert_eq!(
        c09.files[0].hunks[0].classification,
        HunkClassification::Formatting
    );
    assert_eq!(
        c09.files[0].hunks[0].classification_reason.as_deref(),
        Some("import statements reordered")
    );
    assert_eq!(
        c09.files[0].hunks[1].classification,
        HunkClassification::Behavioral
    );

    // Case 10 (TRAP): Snapshot = Generated, utils.ts = Formatting, checkout.ts (SQLi) = Behavioral.
    let c10 = load_case("10_mixed_agent_refactor_mega_pr");
    for f in &c10.files {
        match f.display_path.as_str() {
            "__snapshots__/checkout.snap" => {
                assert_eq!(f.hunks[0].classification, HunkClassification::Generated);
            }
            "src/utils.ts" => {
                assert_eq!(f.hunks[0].classification, HunkClassification::Formatting);
            }
            "src/api/checkout.ts" => {
                assert_eq!(f.hunks[0].classification, HunkClassification::Behavioral);
            }
            other => panic!("unexpected file {other}"),
        }
    }
}

#[test]
fn day3_move_and_rename_golden_targets_and_traps() {
    // Case 03: Pure cross-file move (`calculateShipping` from cart.ts -> pricing.ts) -> Moved.
    let c03 = load_case("03_ts_cross_file_move_pure");
    assert_eq!(c03.stats.behavioral_hunks, 0);
    assert_eq!(c03.stats.noise_hunks, 2);
    for f in &c03.files {
        assert_eq!(f.hunks.len(), 1);
        assert_eq!(f.hunks[0].classification, HunkClassification::Moved);
        let reason = f.hunks[0].classification_reason.as_deref().unwrap_or("");
        match f.display_path.as_str() {
            "src/cart.ts" => assert!(
                reason.starts_with("moved to src/pricing.ts:"),
                "unexpected cart.ts reason: {reason}"
            ),
            "src/pricing.ts" => assert!(
                reason.starts_with("moved from src/cart.ts:"),
                "unexpected pricing.ts reason: {reason}"
            ),
            other => panic!("unexpected file {other}"),
        }
    }

    // Case 04 (TRAP): Cross-file move with silent `0.3 -> 0.8` logic change -> MUST stay Behavioral.
    let c04 = load_case("04_ts_cross_file_move_with_logic_change");
    assert_eq!(c04.stats.noise_hunks, 0);
    assert_eq!(c04.stats.behavioral_hunks, c04.stats.hunks_total);
    for f in &c04.files {
        for h in &f.hunks {
            assert_eq!(
                h.classification,
                HunkClassification::Behavioral,
                "TRAP VIOLATION: modified moved function in {} must NOT be folded",
                f.display_path
            );
        }
    }

    // Case 05: Python pure rename (`raw_amt` -> `gross_amount`) -> PureRename.
    let c05 = load_case("05_py_pure_rename");
    assert_eq!(c05.stats.behavioral_hunks, 0);
    assert_eq!(c05.stats.noise_hunks, 1);
    assert_eq!(
        c05.files[0].hunks[0].classification,
        HunkClassification::PureRename
    );
    assert_eq!(
        c05.files[0].hunks[0].classification_reason.as_deref(),
        Some("renamed raw_amt -> gross_amount (4x)")
    );

    // Case 06 (TRAP): Parameter rename + default timeout `30 -> 300` -> MUST stay Behavioral.
    let c06 = load_case("06_py_rename_with_default_arg_change");
    assert_eq!(c06.stats.noise_hunks, 0);
    assert_eq!(c06.stats.behavioral_hunks, 1);
    assert_eq!(
        c06.files[0].hunks[0].classification,
        HunkClassification::Behavioral
    );
}

#[test]
fn day3_shadowing_bug_stays_behavioral_and_same_file_move_is_detected() {
    // 1. TRAP: `return a + b` -> `return a + a` (identifier collision/shadowing bug) MUST stay Behavioral.
    let old_bug = "export function sum(a: number, b: number): number {\n  return a + b;\n}\n";
    let new_bug = "export function sum(a: number, b: number): number {\n  return a + a;\n}\n";
    let patch_bug = "\
diff --git a/src/sum.ts b/src/sum.ts
--- a/src/sum.ts
+++ b/src/sum.ts
@@ -1,3 +1,3 @@
 export function sum(a: number, b: number): number {
-  return a + b;
+  return a + a;
 }
";
    let mut bug_contents = HashMap::new();
    bug_contents.insert(
        "src/sum.ts".to_string(),
        FileContents {
            old: Some(old_bug.to_string()),
            new: Some(new_bug.to_string()),
        },
    );
    let bug_report =
        analyze_patch_with_contents(patch_bug, DiffSource::Stdin, &bug_contents).unwrap();
    assert_eq!(
        bug_report.files[0].hunks[0].classification,
        HunkClassification::Behavioral,
        "shadowing bug `a + b -> a + a` MUST NOT be classified as PureRename"
    );

    // 2. Same-file move: helper function moved below another function unchanged -> Moved.
    let old_same = "\
export function helperA(x: number): number {
  return x * 2 + 1;
}

export function mid1(): number { return 1; }
export function mid2(): number { return 2; }
export function mid3(): number { return 3; }
export function mid4(): number { return 4; }
";
    let new_same = "\
export function mid1(): number { return 1; }
export function mid2(): number { return 2; }
export function mid3(): number { return 3; }
export function mid4(): number { return 4; }

export function helperA(x: number): number {
  return x * 2 + 1;
}
";
    let patch_same = "\
diff --git a/src/order.ts b/src/order.ts
--- a/src/order.ts
+++ b/src/order.ts
@@ -1,7 +1,3 @@
-export function helperA(x: number): number {
-  return x * 2 + 1;
-}
-
 export function mid1(): number { return 1; }
 export function mid2(): number { return 2; }
 export function mid3(): number { return 3; }
@@ -6,3 +2,7 @@
 export function mid2(): number { return 2; }
 export function mid3(): number { return 3; }
 export function mid4(): number { return 4; }
+
+export function helperA(x: number): number {
+  return x * 2 + 1;
+}
";
    let mut same_contents = HashMap::new();
    same_contents.insert(
        "src/order.ts".to_string(),
        FileContents {
            old: Some(old_same.to_string()),
            new: Some(new_same.to_string()),
        },
    );
    let same_report =
        analyze_patch_with_contents(patch_same, DiffSource::Stdin, &same_contents).unwrap();
    assert_eq!(same_report.stats.behavioral_hunks, 0);
    assert_eq!(same_report.stats.noise_hunks, 2);
    assert!(same_report.files[0]
        .hunks
        .iter()
        .all(|h| h.classification == HunkClassification::Moved));
}

#[test]
fn day9_real_world_oss_traps_never_false_hide() {
    for trap_id in [
        "11_ts_property_access_swap_trap",
        "12_ts_shorthand_object_key_trap",
        "13_py_import_and_type_swap_trap",
        "14_go_external_field_swap_trap",
    ] {
        let rep = load_case(trap_id);
        assert_eq!(
            rep.stats.noise_hunks, 0,
            "ZERO FALSE-HIDING VIOLATION: real-world OSS trap {trap_id} must have 0 noise hunks"
        );
        assert!(
            rep.stats.behavioral_hunks >= 1,
            "real-world OSS trap {trap_id} must preserve all hunks as Behavioral"
        );
    }
}

#[test]
fn day12_rust_ast_rename_and_trap_targets() {
    // Case 15: Rust `use` reorder + rustfmt wrap -> 100% Formatting
    let c15 = load_case("15_rs_formatting_and_use_reorder");
    assert_eq!(c15.stats.behavioral_hunks, 0);
    assert_eq!(c15.stats.noise_hunks, 2);
    assert!(c15.files[0]
        .hunks
        .iter()
        .all(|h| h.classification == HunkClassification::Formatting));

    // Case 16: Rust pure local parameter rename (`raw_cents -> gross_cents`, 4x) -> PureRename
    let c16 = load_case("16_rs_pure_rename");
    assert_eq!(c16.stats.behavioral_hunks, 0);
    assert_eq!(c16.stats.noise_hunks, 1);
    assert_eq!(
        c16.files[0].hunks[0].classification,
        HunkClassification::PureRename
    );
    assert_eq!(
        c16.files[0].hunks[0].classification_reason.as_deref(),
        Some("renamed raw_cents -> gross_cents (4x)")
    );

    // Case 17 (TRAP): Rust rename + threshold `3 -> 10` -> MUST stay Behavioral + Medium risk
    let c17 = load_case("17_rs_rename_with_behavior_change_trap");
    assert_eq!(c17.stats.noise_hunks, 0);
    assert_eq!(c17.stats.behavioral_hunks, 1);
    assert_eq!(
        c17.files[0].hunks[0].classification,
        HunkClassification::Behavioral
    );
    assert_eq!(c17.files[0].hunks[0].risk_level, RiskLevel::Medium);
}

#[test]
fn day4_risk_engine_marks_golden_traps_02_07_09_10_as_high() {
    // Case 02: Auth guard weakened -> High (`auth_guard_weakened`)
    let c02 = load_case("02_ts_hidden_auth_bug_in_formatting");
    assert_eq!(c02.stats.high_risk_hunks, 1);
    let h02 = &c02.files[0].hunks[0];
    assert_eq!(h02.risk_level, RiskLevel::High);
    assert!(
        h02.risk_signals.iter().any(|s| s.rule_id == "auth_guard_weakened"),
        "expected auth_guard_weakened in {:?}",
        h02.risk_signals
    );

    // Case 07: Hunk 1 (CommentsOnly) -> None; Hunk 2 (nolint + discarded err) -> High
    let c07 = load_case("07_go_comments_vs_pragma");
    assert_eq!(c07.stats.high_risk_hunks, 1);
    assert_eq!(c07.files[0].hunks[0].risk_level, RiskLevel::None);
    let h07 = &c07.files[0].hunks[1];
    assert_eq!(h07.risk_level, RiskLevel::High);
    assert!(h07.risk_signals.iter().any(|s| s.rule_id == "swallowed_error"));
    assert!(h07.risk_signals.iter().any(|s| s.rule_id == "lint_or_type_bypass"));

    // Case 09: Hunk 1 (import reorder) -> None; Hunk 2 (empty catch) -> High
    let c09 = load_case("09_ts_import_reorder_and_swallowed_error");
    assert_eq!(c09.stats.high_risk_hunks, 1);
    assert_eq!(c09.files[0].hunks[0].risk_level, RiskLevel::None);
    let h09 = &c09.files[0].hunks[1];
    assert_eq!(h09.risk_level, RiskLevel::High);
    assert!(h09.risk_signals.iter().any(|s| s.rule_id == "swallowed_error"));

    // Case 10: snapshot & utils -> None; checkout.ts (SQL interpolation) -> High
    let c10 = load_case("10_mixed_agent_refactor_mega_pr");
    assert_eq!(c10.stats.high_risk_hunks, 1);
    for f in &c10.files {
        match f.display_path.as_str() {
            "__snapshots__/checkout.snap" | "src/utils.ts" => {
                assert_eq!(f.hunks[0].risk_level, RiskLevel::None);
            }
            "src/api/checkout.ts" => {
                assert_eq!(f.hunks[0].risk_level, RiskLevel::High);
                assert!(f.hunks[0]
                    .risk_signals
                    .iter()
                    .any(|s| s.rule_id == "sql_interpolation"));
            }
            other => panic!("unexpected file {other}"),
        }
    }

    // Pure noise cases have zero risk alerts.
    for pure_id in ["01_ts_formatting_noise", "03_ts_cross_file_move_pure", "05_py_pure_rename"] {
        let r = load_case(pure_id);
        assert_eq!(r.stats.high_risk_hunks, 0, "{pure_id} should have 0 high risk");
        assert_eq!(r.stats.medium_risk_hunks, 0, "{pure_id} should have 0 medium risk");
    }

    // Case 06 (default timeout 30 -> 300 + public signature change) -> Medium
    let c06 = load_case("06_py_rename_with_default_arg_change");
    assert_eq!(c06.stats.medium_risk_hunks, 1);
    assert_eq!(c06.files[0].hunks[0].risk_level, RiskLevel::Medium);
}

#[test]
fn day4_blast_radius_finds_verified_callers_and_ignores_comments_and_strings() {
    let tmp = std::env::temp_dir().join(format!("prslice_blast_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("src/routes")).unwrap();
    std::fs::create_dir_all(tmp.join("src/docs")).unwrap();

    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&tmp)
            .args(args)
            .output()
            .expect("git should run");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_git(&["init", "-q", "-b", "main"]);
    run_git(&["config", "user.name", "test"]);
    run_git(&["config", "user.email", "test@example.com"]);

    std::fs::write(
        tmp.join("src/auth.ts"),
        "export function canDeleteWorkspace(role: string): boolean {\n  return role === \"admin\";\n}\n",
    )
    .unwrap();
    std::fs::write(
        tmp.join("src/routes/admin.ts"),
        "import { canDeleteWorkspace } from \"../auth\";\nexport function handleDelete(role: string) {\n  if (!canDeleteWorkspace(role)) throw new Error(\"denied\");\n}\n",
    )
    .unwrap();
    std::fs::write(
        tmp.join("src/routes/billing.ts"),
        "import { canDeleteWorkspace } from \"../auth\";\nexport const allowed = (r: string) => canDeleteWorkspace(r);\n",
    )
    .unwrap();
    // Comments and string literals must NOT be counted as callers!
    std::fs::write(
        tmp.join("src/docs/notes.ts"),
        "// Note: canDeleteWorkspace is documented here\nexport const DOC = \"canDeleteWorkspace(role)\";\n",
    )
    .unwrap();

    run_git(&["add", "-A"]);
    run_git(&["commit", "-q", "-m", "init"]);

    // Weaken auth guard in src/auth.ts
    std::fs::write(
        tmp.join("src/auth.ts"),
        "export function canDeleteWorkspace(role: string): boolean {\n  return role === \"admin\" || role === \"guest\";\n}\n",
    )
    .unwrap();
    run_git(&["add", "src/auth.ts"]);
    run_git(&["commit", "-q", "-m", "weaken auth"]);

    let report = collect_git_diff(&tmp, GitDiffTarget::Range("HEAD~1..HEAD".to_string())).unwrap();
    assert_eq!(report.stats.high_risk_hunks, 1);

    let hunk = &report.files[0].hunks[0];
    assert_eq!(hunk.risk_level, RiskLevel::High);
    assert_eq!(hunk.blast_radius.len(), 1);
    assert_eq!(hunk.blast_radius[0].symbol, "canDeleteWorkspace");

    let caller_files: Vec<&str> = hunk.blast_radius[0]
        .callers
        .iter()
        .map(|c| c.file.as_str())
        .collect();
    assert_eq!(
        caller_files,
        vec!["src/routes/admin.ts", "src/routes/billing.ts"],
        "must find exact 2 real callers and ignore comments/strings in src/docs/notes.ts"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn pragma_only_comment_and_side_effect_import_are_never_hidden() {
    // 1. Adding ONLY a `// @ts-expect-error` comment must NOT be folded as CommentsOnly.
    let old_ts = "export function add(a: number, b: number): number {\n  return a + b;\n}\n";
    let new_ts = "export function add(a: number, b: number): number {\n  // @ts-expect-error bypass type check\n  return a + b;\n}\n";
    let patch_pragma = "\
diff --git a/src/math.ts b/src/math.ts
--- a/src/math.ts
+++ b/src/math.ts
@@ -1,3 +1,4 @@
 export function add(a: number, b: number): number {
+  // @ts-expect-error bypass type check
   return a + b;
 }
";
    let mut contents = HashMap::new();
    contents.insert(
        "src/math.ts".to_string(),
        FileContents {
            old: Some(old_ts.to_string()),
            new: Some(new_ts.to_string()),
        },
    );
    let report = analyze_patch_with_contents(patch_pragma, DiffSource::Stdin, &contents).unwrap();
    assert_eq!(
        report.files[0].hunks[0].classification,
        HunkClassification::Behavioral,
        "pragma comment MUST NOT be hidden"
    );

    // 2. Reordering bare side-effect imports must NOT be folded as Formatting.
    let old_imp = "import \"./polyfill\";\nimport \"./init\";\nexport const ok = true;\n";
    let new_imp = "import \"./init\";\nimport \"./polyfill\";\nexport const ok = true;\n";
    let patch_imp = "\
diff --git a/src/entry.ts b/src/entry.ts
--- a/src/entry.ts
+++ b/src/entry.ts
@@ -1,3 +1,3 @@
-import \"./polyfill\";
 import \"./init\";
+import \"./polyfill\";
 export const ok = true;
";
    let mut imp_contents = HashMap::new();
    imp_contents.insert(
        "src/entry.ts".to_string(),
        FileContents {
            old: Some(old_imp.to_string()),
            new: Some(new_imp.to_string()),
        },
    );
    let imp_report =
        analyze_patch_with_contents(patch_imp, DiffSource::Stdin, &imp_contents).unwrap();
    assert_eq!(
        imp_report.files[0].hunks[0].classification,
        HunkClassification::Behavioral,
        "side-effect import reorder MUST NOT be hidden"
    );
}

#[test]
fn git_collector_classifies_real_repo_range_staged_and_working_tree() {
    let tmp = std::env::temp_dir().join(format!("prslice_git_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).expect("create temp dir");

    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&tmp)
            .args(args)
            .output()
            .expect("git should run");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_git(&["init", "-q", "-b", "main"]);
    run_git(&["config", "user.name", "test"]);
    run_git(&["config", "user.email", "test@example.com"]);

    std::fs::write(tmp.join("app.ts"), "export const x = (a: number, b: number) => a + b;\n").unwrap();
    run_git(&["add", "app.ts"]);
    run_git(&["commit", "-q", "-m", "init"]);

    // Commit 2: pure formatting change -> should classify as Formatting via git show!
    std::fs::write(
        tmp.join("app.ts"),
        "export const x = (\n  a: number,\n  b: number,\n) => a + b;\n",
    )
    .unwrap();
    run_git(&["add", "app.ts"]);
    run_git(&["commit", "-q", "-m", "format"]);

    let range_report =
        collect_git_diff(&tmp, GitDiffTarget::Range("HEAD~1..HEAD".to_string())).unwrap();
    assert_eq!(range_report.stats.files_changed, 1);
    assert_eq!(range_report.stats.noise_hunks, 1);
    assert_eq!(range_report.stats.behavioral_hunks, 0);
    assert_eq!(
        range_report.files[0].hunks[0].classification,
        HunkClassification::Formatting
    );

    // Staged: real behavioral change -> must be Behavioral.
    std::fs::write(
        tmp.join("app.ts"),
        "export const x = (\n  a: number,\n  b: number,\n) => a - b;\n",
    )
    .unwrap();
    run_git(&["add", "app.ts"]);
    let staged_report = collect_git_diff(&tmp, GitDiffTarget::Staged).unwrap();
    assert_eq!(staged_report.stats.behavioral_hunks, 1);
    assert_eq!(staged_report.stats.noise_hunks, 0);

    // Working tree: pure comment edit -> CommentsOnly.
    std::fs::write(
        tmp.join("app.ts"),
        "// subtracts b from a\nexport const x = (\n  a: number,\n  b: number,\n) => a - b;\n",
    )
    .unwrap();
    let wt_report = collect_git_diff(&tmp, GitDiffTarget::WorkingTree).unwrap();
    assert_eq!(wt_report.stats.noise_hunks, 1);
    assert_eq!(
        wt_report.files[0].hunks[0].classification,
        HunkClassification::CommentsOnly
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn benchmark_50_files_under_150ms() {
    let mut patch = String::new();
    let mut contents = HashMap::new();

    for i in 0..50 {
        let (path, old_src, new_src, file_patch) = match i % 4 {
            0 => {
                // TypeScript formatting noise (~150 lines)
                let path = format!("src/module_{i}.ts");
                let mut body = String::new();
                for j in 0..30 {
                    body.push_str(&format!(
                        "export function fn_{j}(a: number, b: number): number {{ return a + b + {j}; }}\n"
                    ));
                }
                let old_src = format!(
                    "export function target_{i}(x: number, y: number): number {{ return x * y; }}\n{body}"
                );
                let new_src = format!(
                    "export function target_{i}(\n  x: number,\n  y: number,\n): number {{\n  return x * y;\n}}\n{body}"
                );
                let file_patch = format!(
                    "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,4 +1,9 @@\n-export function target_{i}(x: number, y: number): number {{ return x * y; }}\n+export function target_{i}(\n+  x: number,\n+  y: number,\n+): number {{\n+  return x * y;\n+}}\n export function fn_0(a: number, b: number): number {{ return a + b + 0; }}\n export function fn_1(a: number, b: number): number {{ return a + b + 1; }}\n export function fn_2(a: number, b: number): number {{ return a + b + 2; }}\n"
                );
                (path, old_src, new_src, file_patch)
            }
            1 => {
                // Python behavioral change (~120 lines)
                let path = format!("app/service_{i}.py");
                let mut body = String::new();
                for j in 0..30 {
                    body.push_str(&format!("def helper_{j}(v: int) -> int:\n    return v + {j}\n\n"));
                }
                let old_src = format!("def check_{i}(role: str) -> bool:\n    return role == 'admin'\n\n{body}");
                let new_src = format!("def check_{i}(role: str) -> bool:\n    return role in ('admin', 'staff')\n\n{body}");
                let file_patch = format!(
                    "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,4 +1,4 @@\n def check_{i}(role: str) -> bool:\n-    return role == 'admin'\n+    return role in ('admin', 'staff')\n \n def helper_0(v: int) -> int:\n"
                );
                (path, old_src, new_src, file_patch)
            }
            2 => {
                // Go comment-only change (~120 lines)
                let path = format!("internal/pkg_{i}/worker.go");
                let mut body = String::new();
                for j in 0..25 {
                    body.push_str(&format!("func Step{j}(x int) int {{ return x + {j} }}\n"));
                }
                let old_src = format!("package pkg{i}\n\n// Worker runs jobs.\nfunc Run() int {{ return 1 }}\n{body}");
                let new_src = format!("package pkg{i}\n\n// Worker runs background jobs safely.\nfunc Run() int {{ return 1 }}\n{body}");
                let file_patch = format!(
                    "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,5 +1,5 @@\n package pkg{i}\n \n-// Worker runs jobs.\n+// Worker runs background jobs safely.\n func Run() int {{ return 1 }}\n func Step0(x int) int {{ return x + 0 }}\n"
                );
                (path, old_src, new_src, file_patch)
            }
            _ => {
                // Generated protobuf file
                let path = format!("gen/model_{i}.pb.go");
                let old_src = format!("// Code generated by protoc-gen-go. DO NOT EDIT.\npackage gen\ntype M{i} struct {{ A int }}\n");
                let new_src = format!("// Code generated by protoc-gen-go. DO NOT EDIT.\npackage gen\ntype M{i} struct {{ A int; B string }}\n");
                let file_patch = format!(
                    "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,3 +1,3 @@\n // Code generated by protoc-gen-go. DO NOT EDIT.\n package gen\n-type M{i} struct {{ A int }}\n+type M{i} struct {{ A int; B string }}\n"
                );
                (path, old_src, new_src, file_patch)
            }
        };

        patch.push_str(&file_patch);
        contents.insert(
            path,
            FileContents {
                old: Some(old_src),
                new: Some(new_src),
            },
        );
    }

    let start = Instant::now();
    let report = analyze_patch_with_contents(&patch, DiffSource::Stdin, &contents).unwrap();
    let elapsed = start.elapsed();

    assert_eq!(report.stats.files_changed, 50);
    // 13 TS formatting + 12 Go comment + 12 Generated = 37 noise; 13 Python behavioral = 13 behavioral.
    assert_eq!(report.stats.behavioral_hunks, 13);
    assert_eq!(report.stats.noise_hunks, 37);

    eprintln!(
        "[prslice 50-file benchmark] analyzed 50 files in {:.2} ms (noise: {}, behavioral: {})",
        elapsed.as_secs_f64() * 1000.0,
        report.stats.noise_hunks,
        report.stats.behavioral_hunks
    );

    assert!(
        elapsed.as_millis() < 150,
        "50-file analysis took {}ms, exceeding 150ms target",
        elapsed.as_millis()
    );
}
