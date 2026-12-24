use crate::config::PrsliceConfig;
use crate::model::{FileDiff, Hunk, HunkClassification, LineKind, RiskLevel, RiskSignal};
use rayon::prelude::*;

/// Evaluates all 10 deterministic risk rules across `files` with default configuration.
pub fn score_risks(files: &mut [FileDiff]) {
    score_risks_with_config(files, &PrsliceConfig::default());
}

/// Evaluates deterministic risk rules across `files` in parallel, honoring `.prslice.toml`
/// (`disable_rules`, `extra_sensitive_paths`, and `severity_overrides`).
pub fn score_risks_with_config(files: &mut [FileDiff], config: &PrsliceConfig) {
    files.par_iter_mut().for_each(|file| {
        let sensitive_path = detect_sensitive_path(&file.display_path)
            .map(|s| s.to_string())
            .or_else(|| config.match_extra_sensitive_path(&file.display_path));

        for hunk in &mut file.hunks {
            if hunk.classification != HunkClassification::Behavioral {
                hunk.risk_level = RiskLevel::None;
                hunk.risk_signals.clear();
                continue;
            }

            let mut signals =
                evaluate_hunk_rules(&file.display_path, hunk, sensitive_path.as_deref());

            // Apply `.prslice.toml` disable_rules and severity_overrides.
            signals.retain(|s| !config.is_rule_disabled(&s.rule_id));
            for sig in &mut signals {
                sig.severity = config.override_severity(&sig.rule_id, sig.severity);
            }

            // Deduplicate by rule_id while preserving order.
            let mut seen = std::collections::HashSet::new();
            signals.retain(|s| seen.insert(s.rule_id.clone()));

            let max_severity = signals
                .iter()
                .map(|s| s.severity)
                .max()
                .unwrap_or(RiskLevel::Low);

            hunk.risk_level = max_severity;
            hunk.risk_signals = signals;
        }
    });
}

fn evaluate_hunk_rules(
    path: &str,
    hunk: &Hunk,
    sensitive_path: Option<&str>,
) -> Vec<RiskSignal> {
    let mut signals = Vec::new();

    let added: Vec<&str> = hunk
        .lines
        .iter()
        .filter(|l| l.kind == LineKind::Add)
        .map(|l| l.content.as_str())
        .collect();
    let deleted: Vec<&str> = hunk
        .lines
        .iter()
        .filter(|l| l.kind == LineKind::Delete)
        .map(|l| l.content.as_str())
        .collect();
    let all_text: String = hunk
        .lines
        .iter()
        .map(|l| l.content.as_str())
        .collect::<Vec<_>>()
        .join("\n");

    let old_text: String = hunk
        .lines
        .iter()
        .filter(|l| matches!(l.kind, LineKind::Context | LineKind::Delete))
        .map(|l| l.content.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let new_text: String = hunk
        .lines
        .iter()
        .filter(|l| matches!(l.kind, LineKind::Context | LineKind::Add))
        .map(|l| l.content.as_str())
        .collect::<Vec<_>>()
        .join("\n");

    let deleted_joined = deleted.join("\n");

    // Rule 1: SQL string interpolation / dynamic query construction (High)
    if has_sql_interpolation(&added) {
        signals.push(RiskSignal {
            rule_id: "sql_interpolation".to_string(),
            severity: RiskLevel::High,
            message: "SQL query uses string interpolation or concatenation instead of parameterized bindings".to_string(),
        });
    }

    // Rule 2: Auth / permission guard weakened or early-return guard removed (High)
    if let Some(msg) = detect_auth_guard_weakened(path, &hunk.header, &all_text, &deleted, &added) {
        signals.push(RiskSignal {
            rule_id: "auth_guard_weakened".to_string(),
            severity: RiskLevel::High,
            message: msg,
        });
    }

    // Rule 3: Swallowed error (empty catch / except: pass / discarded Go err) (High)
    if let Some(msg) = detect_swallowed_error(&old_text, &new_text, &deleted_joined, &added) {
        signals.push(RiskSignal {
            rule_id: "swallowed_error".to_string(),
            severity: RiskLevel::High,
            message: msg,
        });
    }

    // Rule 4: Newly introduced compiler/linter/security suppression pragma (High)
    if let Some(pragma) = detect_new_suppression_pragma(&deleted_joined, &added) {
        signals.push(RiskSignal {
            rule_id: "lint_or_type_bypass".to_string(),
            severity: RiskLevel::High,
            message: format!("new suppression directive added: `{pragma}`"),
        });
    }

    // Rule 5: Sensitive path touched (Medium)
    if let Some(area) = sensitive_path {
        signals.push(RiskSignal {
            rule_id: "sensitive_path_change".to_string(),
            severity: RiskLevel::Medium,
            message: format!("behavioral change in sensitive area (`{area}`)"),
        });
    }

    // Rule 6: Public / exported function signature changed (Medium)
    if detect_public_signature_change(&deleted, &added) {
        signals.push(RiskSignal {
            rule_id: "public_signature_changed".to_string(),
            severity: RiskLevel::Medium,
            message: "public/exported function signature or default parameter changed".to_string(),
        });
    }

    // Rule 7: Unsafe escape hatch introduced (Medium)
    if let Some(hatch) = detect_unsafe_escape_hatch(&deleted_joined, &added) {
        signals.push(RiskSignal {
            rule_id: "unsafe_escape_hatch".to_string(),
            severity: RiskLevel::Medium,
            message: format!("unsafe or unchecked escape hatch introduced: `{hatch}`"),
        });
    }

    // Rule 8: Hardcoded secret or credential literal added (High)
    if let Some(kind) = detect_hardcoded_secret(&added) {
        signals.push(RiskSignal {
            rule_id: "hardcoded_secret".to_string(),
            severity: RiskLevel::High,
            message: format!("possible hardcoded secret or credential added ({kind})"),
        });
    }

    // Rule 9: Numeric timeout, rate, cap, or limit constant changed (Medium)
    if detect_timeout_or_limit_change(&deleted, &added) {
        signals.push(RiskSignal {
            rule_id: "timeout_or_limit_changed".to_string(),
            severity: RiskLevel::Medium,
            message: "numeric limit, timeout, cap, or rate threshold modified".to_string(),
        });
    }

    // Rule 10: Destructive DB or filesystem operation added (High)
    if let Some(op) = detect_destructive_op(&added) {
        signals.push(RiskSignal {
            rule_id: "destructive_db_or_fs_op".to_string(),
            severity: RiskLevel::High,
            message: format!("destructive database or filesystem operation added: `{op}`"),
        });
    }

    signals
}

fn has_sql_interpolation(added: &[&str]) -> bool {
    const SQL_KEYWORDS: &[&str] = &[
        "select ",
        "insert into ",
        "update ",
        "delete from ",
        "drop table ",
    ];
    for line in added {
        let lower = line.to_ascii_lowercase();
        let has_sql = SQL_KEYWORDS.iter().any(|kw| lower.contains(kw));
        if !has_sql {
            continue;
        }
        // Template literal `${...}`, Python f-string `f"...{...}"`, Go `fmt.Sprintf`, or string concat `+`
        let interpolated = line.contains("${")
            || lower.contains("fmt.sprintf")
            || ((lower.contains("f\"") || lower.contains("f'")) && line.contains('{'))
            || (line.contains(" + ") && (line.contains('"') || line.contains('\'')));
        if interpolated {
            return true;
        }
    }
    false
}

fn detect_auth_guard_weakened(
    path: &str,
    header: &str,
    all_text: &str,
    deleted: &[&str],
    added: &[&str],
) -> Option<String> {
    let context_lower = format!("{path}\n{header}\n{all_text}").to_ascii_lowercase();
    const AUTH_HINTS: &[&str] = &[
        "auth",
        "permission",
        "perm",
        "role",
        "admin",
        "guard",
        "session",
        "can_delete",
        "candelete",
        "canaccess",
        "can_access",
        "isallowed",
        "is_allowed",
        "authorize",
        "rbac",
        "token",
    ];
    let is_auth_context = AUTH_HINTS.iter().any(|h| context_lower.contains(h));
    if !is_auth_context {
        return None;
    }

    // Pattern A: return/if condition broadened with `||` or ` or ` or `in (` compared to deleted line.
    let del_or_count: usize = deleted
        .iter()
        .map(|l| l.matches("||").count() + l.matches(" or ").count())
        .sum();
    let add_or_count: usize = added
        .iter()
        .map(|l| l.matches("||").count() + l.matches(" or ").count())
        .sum();
    if add_or_count > del_or_count {
        let touches_return_or_if = added.iter().any(|l| {
            let t = l.trim();
            t.starts_with("return ") || t.starts_with("if ") || t.starts_with("if(")
        });
        if touches_return_or_if {
            return Some("authorization/role check broadened with additional OR branch".to_string());
        }
    }

    // Pattern B: early-return auth guard removed (`if (!...) return false / throw / return err`).
    let removed_guard = deleted.iter().any(|l| {
        let low = l.to_ascii_lowercase();
        (low.contains("if (!") || low.contains("if not ") || low.contains("!= nil"))
            && (low.contains("return false")
                || low.contains("return nil")
                || low.contains("return err")
                || low.contains("throw ")
                || low.contains("raise "))
    });
    let added_guard = added.iter().any(|l| {
        let low = l.to_ascii_lowercase();
        (low.contains("if (!") || low.contains("if not ") || low.contains("!= nil"))
            && (low.contains("return false")
                || low.contains("return nil")
                || low.contains("return err")
                || low.contains("throw ")
                || low.contains("raise "))
    });
    if removed_guard && !added_guard {
        return Some("early-return authorization guard removed".to_string());
    }

    None
}

fn detect_swallowed_error(
    old_text: &str,
    new_text: &str,
    deleted_joined: &str,
    added: &[&str],
) -> Option<String> {
    // 1. JS/TS empty catch block introduced (works even when closing `}` is a context line).
    let compact_old: String = old_text.chars().filter(|c| !c.is_whitespace()).collect();
    let compact_new: String = new_text.chars().filter(|c| !c.is_whitespace()).collect();
    let has_empty_catch = |s: &str| {
        (s.contains("catch(") && s.contains("){}")) || s.contains("catch{}")
    };
    if has_empty_catch(&compact_new) && !has_empty_catch(&compact_old) {
        return Some("empty catch block swallows thrown errors".to_string());
    }

    // 2. Python bare/broad `except ...: pass`
    if added.iter().any(|l| l.trim().starts_with("except"))
        && added.iter().any(|l| l.trim() == "pass")
    {
        return Some("`except: pass` swallows Python exceptions".to_string());
    }

    // 3. Go error check replaced by blank identifier `_ = ...`
    let del_checked_err =
        deleted_joined.contains("err != nil") || deleted_joined.contains("return err");
    let add_discards_err = added.iter().any(|l| l.trim().starts_with("_ = "));
    if del_checked_err && add_discards_err {
        return Some("error return value is now discarded with `_ = ...`".to_string());
    }

    None
}

fn detect_new_suppression_pragma(deleted_joined: &str, added: &[&str]) -> Option<&'static str> {
    const PRAGMAS: &[&str] = &[
        "nolint",
        "@ts-ignore",
        "@ts-expect-error",
        "@ts-nocheck",
        "eslint-disable",
        "noqa",
        "type: ignore",
        "nosec",
        "#[allow(",
    ];
    let del_lower = deleted_joined.to_ascii_lowercase();
    for line in added {
        let low = line.to_ascii_lowercase();
        for &p in PRAGMAS {
            if low.contains(p) && !del_lower.contains(p) {
                return Some(p);
            }
        }
    }
    None
}

fn detect_sensitive_path(path: &str) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();
    const PATTERNS: &[(&str, &str)] = &[
        ("auth", "auth"),
        ("security", "security"),
        ("crypto", "crypto"),
        ("permission", "permission"),
        ("rbac", "rbac"),
        ("migration", "migration"),
        ("schema", "schema"),
        ("dockerfile", "dockerfile"),
        (".github/workflows", "ci-workflow"),
        (".env", "env-config"),
        ("payment", "payment"),
        ("billing", "billing"),
        ("checkout", "checkout"),
    ];
    for &(needle, label) in PATTERNS {
        if lower.contains(needle) {
            return Some(label);
        }
    }
    None
}

fn detect_public_signature_change(deleted: &[&str], added: &[&str]) -> bool {
    fn is_pub_sig(line: &str) -> bool {
        let t = line.trim();
        t.starts_with("export function ")
            || t.starts_with("export async function ")
            || t.starts_with("pub fn ")
            || t.starts_with("pub async fn ")
            || t.starts_with("def ")
            || (t.starts_with("func ")
                && t.split_whitespace()
                    .nth(1)
                    .and_then(|s| s.chars().next())
                    .map(|c| c.is_ascii_uppercase())
                    .unwrap_or(false))
    }

    deleted.iter().any(|l| is_pub_sig(l)) && added.iter().any(|l| is_pub_sig(l))
}

fn detect_unsafe_escape_hatch(deleted_joined: &str, added: &[&str]) -> Option<&'static str> {
    const HATCHES: &[&str] = &[
        "as any",
        ": any",
        ".unwrap()",
        "unsafe {",
        "dangerouslysetinnerhtml",
        "shell=true",
        "eval(",
    ];
    let del_lower = deleted_joined.to_ascii_lowercase();
    for line in added {
        let low = line.to_ascii_lowercase();
        for &h in HATCHES {
            if low.contains(h) && !del_lower.contains(h) {
                return Some(h);
            }
        }
    }
    None
}

fn detect_hardcoded_secret(added: &[&str]) -> Option<&'static str> {
    for line in added {
        if line.contains("sk_live_") || line.contains("sk_test_") {
            return Some("Stripe key");
        }
        if line.contains("AKIA") && line.len() >= 20 {
            return Some("AWS access key");
        }
        if line.contains("-----BEGIN ") && line.contains("PRIVATE KEY") {
            return Some("private key block");
        }
        let low = line.to_ascii_lowercase();
        if (low.contains("api_key = \"")
            || low.contains("apikey = \"")
            || low.contains("secret = \"")
            || low.contains("password = \""))
            && !low.contains("process.env")
            && !low.contains("os.environ")
            && !low.contains("os.getenv")
        {
            return Some("hardcoded credential string");
        }
    }
    None
}

fn detect_timeout_or_limit_change(deleted: &[&str], added: &[&str]) -> bool {
    const KEYWORDS: &[&str] = &[
        "timeout", "limit", "max", "cap", "rate", "retry", "ttl", "discount", "quota",
    ];
    let del_nums: Vec<&str> = deleted
        .iter()
        .filter(|l| {
            let low = l.to_ascii_lowercase();
            KEYWORDS.iter().any(|k| low.contains(k)) && l.chars().any(|c| c.is_ascii_digit())
        })
        .copied()
        .collect();
    let add_nums: Vec<&str> = added
        .iter()
        .filter(|l| {
            let low = l.to_ascii_lowercase();
            KEYWORDS.iter().any(|k| low.contains(k)) && l.chars().any(|c| c.is_ascii_digit())
        })
        .copied()
        .collect();

    if del_nums.is_empty() || add_nums.is_empty() {
        return false;
    }

    extract_numbers(&del_nums.join(" ")) != extract_numbers(&add_nums.join(" "))
}

fn extract_numbers(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() || (ch == '.' && !cur.is_empty()) {
            cur.push(ch);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn detect_destructive_op(added: &[&str]) -> Option<&'static str> {
    const OPS: &[&str] = &[
        "drop table",
        "truncate table",
        "rm -rf",
        "remove_dir_all",
        "shutil.rmtree",
        "fs.rmsync",
    ];
    for line in added {
        let low = line.to_ascii_lowercase();
        for &op in OPS {
            if low.contains(op) {
                return Some(op);
            }
        }
    }
    None
}
