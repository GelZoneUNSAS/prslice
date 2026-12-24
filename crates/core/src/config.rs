use crate::model::RiskLevel;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use thiserror::Error;

pub const DEFAULT_CONFIG_FILENAME: &str = ".prslice.toml";

/// Canonical list of all 10 built-in deterministic risk rule IDs.
pub const KNOWN_RISK_RULES: &[&str] = &[
    "sql_interpolation",
    "auth_guard_weakened",
    "swallowed_error",
    "lint_or_type_bypass",
    "sensitive_path_change",
    "public_signature_changed",
    "unsafe_escape_hatch",
    "hardcoded_secret",
    "timeout_or_limit_changed",
    "destructive_db_or_fs_op",
];

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("config file not found: {0}")]
    NotFound(PathBuf),
    #[error("failed to read config file {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid TOML in {path}: {message}")]
    Parse { path: String, message: String },
    #[error("unknown risk rule '{rule}' in {path} (valid rules: {})", KNOWN_RISK_RULES.join(", "))]
    UnknownRiskRule { path: String, rule: String },
    #[error("invalid severity '{severity}' for rule '{rule}' in {path} (expected: high, medium, or low)")]
    InvalidSeverity {
        path: String,
        rule: String,
        severity: String,
    },
    #[error("empty path pattern in '{field}' of {path}")]
    EmptyPattern { path: String, field: String },
}

/// Top-level `.prslice.toml` configuration.
///
/// Uses `deny_unknown_fields` so typos never silently fail.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct PrsliceConfig {
    pub noise: NoiseConfig,
    pub risk: RiskConfig,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct NoiseConfig {
    /// Additional glob patterns treated as `generated` noise (e.g. `**/openapi/*.ts`, `src/gen/**`).
    pub generated_paths: Vec<String>,
    /// Additional glob patterns folded as ignored/generated noise (e.g. `docs/auto/**`).
    pub ignore_paths: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct RiskConfig {
    /// Built-in risk rule IDs to disable.
    pub disable_rules: Vec<String>,
    /// Additional path substrings/globs flagged by `sensitive_path_change`.
    pub extra_sensitive_paths: Vec<String>,
    /// Override severity of built-in risk rules (`high`, `medium`, `low`).
    pub severity_overrides: HashMap<String, String>,
}

impl PrsliceConfig {
    /// Loads `<repo_root>/.prslice.toml` if present; returns `Default` if the file does not exist.
    /// Any syntax or validation error in an existing `.prslice.toml` is returned loudly (never ignored).
    pub fn load_from_repo(repo_root: &Path) -> Result<Self, ConfigError> {
        let path = repo_root.join(DEFAULT_CONFIG_FILENAME);
        if !path.exists() {
            return Ok(Self::default());
        }
        Self::load_from_file(&path)
    }

    /// Loads and validates an explicit config file path. Errors if the file is missing or invalid.
    pub fn load_from_file(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            return Err(ConfigError::NotFound(path.to_path_buf()));
        }
        let raw = std::fs::read_to_string(path).map_err(|source| ConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse_str_with_label(&raw, &path.display().to_string())
    }

    /// Parses and validates a `.prslice.toml` string.
    pub fn parse_str(raw: &str) -> Result<Self, ConfigError> {
        Self::parse_str_with_label(raw, DEFAULT_CONFIG_FILENAME)
    }

    fn parse_str_with_label(raw: &str, label: &str) -> Result<Self, ConfigError> {
        let cfg: PrsliceConfig = toml::from_str(raw).map_err(|e| ConfigError::Parse {
            path: label.to_string(),
            message: e.to_string(),
        })?;
        cfg.validate(label)?;
        Ok(cfg)
    }

    fn validate(&self, label: &str) -> Result<(), ConfigError> {
        for pat in &self.noise.generated_paths {
            if pat.trim().is_empty() {
                return Err(ConfigError::EmptyPattern {
                    path: label.to_string(),
                    field: "noise.generated_paths".to_string(),
                });
            }
        }
        for pat in &self.noise.ignore_paths {
            if pat.trim().is_empty() {
                return Err(ConfigError::EmptyPattern {
                    path: label.to_string(),
                    field: "noise.ignore_paths".to_string(),
                });
            }
        }
        for pat in &self.risk.extra_sensitive_paths {
            if pat.trim().is_empty() {
                return Err(ConfigError::EmptyPattern {
                    path: label.to_string(),
                    field: "risk.extra_sensitive_paths".to_string(),
                });
            }
        }

        let known: HashSet<&str> = KNOWN_RISK_RULES.iter().copied().collect();
        for rule in &self.risk.disable_rules {
            if !known.contains(rule.as_str()) {
                return Err(ConfigError::UnknownRiskRule {
                    path: label.to_string(),
                    rule: rule.clone(),
                });
            }
        }
        for (rule, sev) in &self.risk.severity_overrides {
            if !known.contains(rule.as_str()) {
                return Err(ConfigError::UnknownRiskRule {
                    path: label.to_string(),
                    rule: rule.clone(),
                });
            }
            if parse_override_severity(sev).is_none() {
                return Err(ConfigError::InvalidSeverity {
                    path: label.to_string(),
                    rule: rule.clone(),
                    severity: sev.clone(),
                });
            }
        }

        Ok(())
    }

    /// Checks whether `path` matches a user-configured `noise.generated_paths` or `noise.ignore_paths` rule.
    pub fn match_custom_noise_path(&self, path: &str) -> Option<String> {
        for pat in &self.noise.generated_paths {
            if glob_match(pat, path) {
                return Some(format!("generated by .prslice.toml: {pat}"));
            }
        }
        for pat in &self.noise.ignore_paths {
            if glob_match(pat, path) {
                return Some(format!("ignored by .prslice.toml: {pat}"));
            }
        }
        None
    }

    /// Checks whether `path` matches a user-configured `risk.extra_sensitive_paths` entry.
    pub fn match_extra_sensitive_path(&self, path: &str) -> Option<String> {
        let lower_path = path.to_ascii_lowercase();
        for pat in &self.risk.extra_sensitive_paths {
            let lower_pat = pat.to_ascii_lowercase();
            let has_glob = lower_pat.contains('*') || lower_pat.contains('?');
            if (has_glob && glob_match(&lower_pat, &lower_path))
                || (!has_glob && lower_path.contains(&lower_pat))
            {
                return Some(pat.clone());
            }
        }
        None
    }

    pub fn is_rule_disabled(&self, rule_id: &str) -> bool {
        self.risk.disable_rules.iter().any(|r| r == rule_id)
    }

    pub fn override_severity(&self, rule_id: &str, default: RiskLevel) -> RiskLevel {
        self.risk
            .severity_overrides
            .get(rule_id)
            .and_then(|s| parse_override_severity(s))
            .unwrap_or(default)
    }
}

fn parse_override_severity(s: &str) -> Option<RiskLevel> {
    match s.trim().to_ascii_lowercase().as_str() {
        "high" => Some(RiskLevel::High),
        "medium" => Some(RiskLevel::Medium),
        "low" => Some(RiskLevel::Low),
        _ => None,
    }
}

/// Deterministic path glob matcher supporting:
/// - `**` matching zero or more path segments (including `/`)
/// - `*` matching zero or more characters within a single segment (excluding `/`)
/// - `?` matching any single character (excluding `/`)
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let p_norm = pattern.replace('\\', "/");
    let s_norm = path.replace('\\', "/");
    let p: Vec<char> = p_norm.chars().collect();
    let s: Vec<char> = s_norm.chars().collect();
    glob_match_rec(&p, &s)
}

fn glob_match_rec(p: &[char], s: &[char]) -> bool {
    let mut pi = 0;
    let mut si = 0;

    while pi < p.len() {
        // Handle `**` (cross-segment wildcard)
        if pi + 1 < p.len() && p[pi] == '*' && p[pi + 1] == '*' {
            let mut next_pi = pi + 2;
            // Skip optional trailing `/` after `**` so `**/foo.ts` also matches `foo.ts` at root.
            if next_pi < p.len() && p[next_pi] == '/' {
                next_pi += 1;
            }
            if next_pi == p.len() {
                return true;
            }
            for k in si..=s.len() {
                if glob_match_rec(&p[next_pi..], &s[k..]) {
                    return true;
                }
            }
            return false;
        }

        // Handle `*` (single-segment wildcard, stops at `/`)
        if p[pi] == '*' {
            let next_pi = pi + 1;
            for k in si..=s.len() {
                if k > si && s[k - 1] == '/' {
                    break;
                }
                if glob_match_rec(&p[next_pi..], &s[k..]) {
                    return true;
                }
            }
            return false;
        }

        if si >= s.len() {
            return false;
        }

        if (p[pi] == '?' && s[si] != '/') || p[pi] == s[si] {
            pi += 1;
            si += 1;
        } else {
            return false;
        }
    }

    si == s.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_matches_segments_and_double_star() {
        assert!(glob_match("*.pb.go", "orders.pb.go"));
        assert!(!glob_match("*.pb.go", "gen/orders.pb.go"));
        assert!(glob_match("**/*.pb.go", "gen/orders.pb.go"));
        assert!(glob_match("**/*.pb.go", "orders.pb.go"));
        assert!(glob_match("src/gen/**", "src/gen/v1/client.ts"));
        assert!(!glob_match("src/gen/**", "src/api/client.ts"));
        assert!(glob_match("**/openapi/*.ts", "packages/sdk/openapi/types.ts"));
    }

    #[test]
    fn rejects_unknown_fields_and_invalid_rules_loudly() {
        let typo = "[noise]\ngeneratd_paths = [\"*.gen.ts\"]\n";
        let err = PrsliceConfig::parse_str(typo).unwrap_err().to_string();
        assert!(err.contains("generatd_paths"), "err: {err}");

        let bad_rule = "[risk]\ndisable_rules = [\"nonexistent_rule\"]\n";
        let err = PrsliceConfig::parse_str(bad_rule).unwrap_err().to_string();
        assert!(err.contains("nonexistent_rule"), "err: {err}");
        assert!(err.contains("sql_interpolation"), "err should list valid rules: {err}");

        let bad_sev = "[risk.severity_overrides]\nunsafe_escape_hatch = \"critical\"\n";
        let err = PrsliceConfig::parse_str(bad_sev).unwrap_err().to_string();
        assert!(err.contains("critical"), "err: {err}");
    }
}
