use serde::{Deserialize, Serialize};

/// Top-level structured report emitted by `prslice`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffReport {
    pub schema_version: String,
    pub source: DiffSource,
    pub stats: DiffStats,
    pub files: Vec<FileDiff>,
}

impl DiffReport {
    pub const SCHEMA_VERSION: &'static str = "0.1.0";

    pub fn from_files(source: DiffSource, files: Vec<FileDiff>) -> Self {
        let stats = DiffStats::compute(&files);
        Self {
            schema_version: Self::SCHEMA_VERSION.to_string(),
            source,
            stats,
            files,
        }
    }
}

/// Describes where the analyzed diff came from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiffSource {
    GitRange {
        repo_root: String,
        range: String,
    },
    GitStaged {
        repo_root: String,
    },
    GitWorkingTree {
        repo_root: String,
    },
    PatchFile {
        path: String,
    },
    Stdin,
}

/// Summary metrics for the diff.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffStats {
    pub files_changed: usize,
    pub hunks_total: usize,
    pub additions: usize,
    pub deletions: usize,
    pub behavioral_hunks: usize,
    pub noise_hunks: usize,
    pub behavioral_lines: usize,
    pub noise_lines: usize,
    pub high_risk_hunks: usize,
    pub medium_risk_hunks: usize,
    pub binary_files: usize,
}

impl DiffStats {
    pub fn compute(files: &[FileDiff]) -> Self {
        let mut hunks_total = 0;
        let mut additions = 0;
        let mut deletions = 0;
        let mut behavioral_hunks = 0;
        let mut noise_hunks = 0;
        let mut behavioral_lines = 0;
        let mut noise_lines = 0;
        let mut high_risk_hunks = 0;
        let mut medium_risk_hunks = 0;
        let mut binary_files = 0;

        for file in files {
            if file.is_binary {
                binary_files += 1;
            }
            additions += file.additions;
            deletions += file.deletions;
            hunks_total += file.hunks.len();
            for hunk in &file.hunks {
                let changed = hunk.additions + hunk.deletions;
                if hunk.classification.is_noise() {
                    noise_hunks += 1;
                    noise_lines += changed;
                } else {
                    behavioral_hunks += 1;
                    behavioral_lines += changed;
                    match hunk.risk_level {
                        RiskLevel::High => high_risk_hunks += 1,
                        RiskLevel::Medium => medium_risk_hunks += 1,
                        RiskLevel::Low | RiskLevel::None => {}
                    }
                }
            }
        }

        Self {
            files_changed: files.len(),
            hunks_total,
            additions,
            deletions,
            behavioral_hunks,
            noise_hunks,
            behavioral_lines,
            noise_lines,
            high_risk_hunks,
            medium_risk_hunks,
            binary_files,
        }
    }
}

/// Structured representation of a single file's diff.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileDiff {
    pub old_path: Option<String>,
    pub new_path: Option<String>,
    pub display_path: String,
    pub status: FileStatus,
    pub language: Language,
    pub is_binary: bool,
    pub similarity_index: Option<u8>,
    pub additions: usize,
    pub deletions: usize,
    pub hunks: Vec<Hunk>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[serde(rename = "typescript")]
    TypeScript,
    #[serde(rename = "javascript")]
    JavaScript,
    Python,
    Go,
    Rust,
    Json,
    Yaml,
    Toml,
    Markdown,
    Unknown,
}

impl Language {
    pub fn from_path(path: &str) -> Self {
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".ts") || lower.ends_with(".tsx") || lower.ends_with(".mts") || lower.ends_with(".cts") {
            Self::TypeScript
        } else if lower.ends_with(".js") || lower.ends_with(".jsx") || lower.ends_with(".mjs") || lower.ends_with(".cjs") {
            Self::JavaScript
        } else if lower.ends_with(".py") || lower.ends_with(".pyi") {
            Self::Python
        } else if lower.ends_with(".go") {
            Self::Go
        } else if lower.ends_with(".rs") {
            Self::Rust
        } else if lower.ends_with(".json") {
            Self::Json
        } else if lower.ends_with(".yml") || lower.ends_with(".yaml") {
            Self::Yaml
        } else if lower.ends_with(".toml") {
            Self::Toml
        } else if lower.ends_with(".md") || lower.ends_with(".mdx") {
            Self::Markdown
        } else {
            Self::Unknown
        }
    }
}

/// A single unified diff hunk.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Hunk {
    pub id: String,
    pub old_start: usize,
    pub old_count: usize,
    pub new_start: usize,
    pub new_count: usize,
    pub header: String,
    pub classification: HunkClassification,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub classification_reason: Option<String>,
    pub risk_level: RiskLevel,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub risk_signals: Vec<RiskSignal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blast_radius: Vec<BlastRadiusEntry>,
    pub additions: usize,
    pub deletions: usize,
    pub lines: Vec<DiffLine>,
}

/// Deterministic risk severity assigned to a hunk.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    None,
    Low,
    Medium,
    High,
}

/// An explainable deterministic risk rule match.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RiskSignal {
    pub rule_id: String,
    pub severity: RiskLevel,
    pub message: String,
}

/// 1-hop local callers affected by a modified symbol in this hunk.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BlastRadiusEntry {
    pub symbol: String,
    pub callers: Vec<CallerSite>,
}

/// A verified AST call/reference site in the local repository.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallerSite {
    pub file: String,
    pub line: usize,
    pub snippet: String,
}

/// Conservative classification for a hunk.
///
/// Safety invariant (Zero False-Hiding):
/// Every hunk defaults to `Behavioral` unless a deterministic analyzer
/// proves with 100% certainty that it belongs to a pure-noise category.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HunkClassification {
    Behavioral,
    Formatting,
    CommentsOnly,
    Generated,
    Moved,
    PureRename,
}

impl HunkClassification {
    pub fn is_noise(self) -> bool {
        !matches!(self, Self::Behavioral)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    pub content: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Context,
    Add,
    Delete,
}
