use crate::model::{
    DiffLine, FileDiff, FileStatus, Hunk, HunkClassification, Language, LineKind, RiskLevel,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ParseError {
    #[error("invalid hunk header at line {line}: {header}")]
    InvalidHunkHeader { line: usize, header: String },
}

/// Parses a standard `git diff` unified patch into structured `FileDiff` entries.
pub fn parse_unified_diff(input: &str) -> Result<Vec<FileDiff>, ParseError> {
    let mut files: Vec<FileDiff> = Vec::new();
    let mut current_file: Option<FileBuilder> = None;
    let mut current_hunk: Option<HunkBuilder> = None;

    for (idx, raw_line) in input.lines().enumerate() {
        let line_no = idx + 1;

        if let Some(rest) = raw_line.strip_prefix("diff --git ") {
            flush_hunk(&mut current_file, &mut current_hunk);
            flush_file(&mut files, &mut current_file);

            let (old_p, new_p) = parse_diff_git_paths(rest);
            current_file = Some(FileBuilder::new(old_p, new_p));
            continue;
        }

        // Support plain unified diffs that start with `--- ` without a `diff --git` header.
        if current_file.is_none() && raw_line.starts_with("--- ") {
            let old_p = normalize_patch_path(raw_line.trim_start_matches("--- "));
            current_file = Some(FileBuilder::new(old_p, None));
            continue;
        }

        let Some(file) = current_file.as_mut() else {
            continue;
        };

        if let Some(hunk) = current_hunk.as_mut() {
            // Check if a new hunk starts.
            if raw_line.starts_with("@@ ") {
                flush_hunk(&mut current_file, &mut current_hunk);
                let file = current_file.as_mut().expect("file exists");
                let hunk_index = file.hunks.len() + 1;
                current_hunk = Some(HunkBuilder::parse_header(
                    raw_line,
                    line_no,
                    &file.display_path(),
                    hunk_index,
                )?);
                continue;
            }

            if raw_line.starts_with("\\ No newline at end of file") {
                continue;
            }

            if let Some(content) = raw_line.strip_prefix('+') {
                hunk.push_add(content);
                continue;
            }
            if let Some(content) = raw_line.strip_prefix('-') {
                hunk.push_delete(content);
                continue;
            }
            if let Some(content) = raw_line.strip_prefix(' ') {
                hunk.push_context(content);
                continue;
            }
            if raw_line.is_empty() && hunk.expects_more_lines() {
                hunk.push_context("");
                continue;
            }

            // Fallback: if hunk already consumed expected lines and a non-diff header appears,
            // flush the hunk and let file-level parsing handle it.
            if !hunk.expects_more_lines() {
                flush_hunk(&mut current_file, &mut current_hunk);
                if raw_line.starts_with("--- ") {
                    flush_file(&mut files, &mut current_file);
                    let old_p = normalize_patch_path(raw_line.trim_start_matches("--- "));
                    current_file = Some(FileBuilder::new(old_p, None));
                }
                continue;
            }

            // Conservative fallback: treat unexpected line inside hunk as context so nothing is dropped.
            hunk.push_context(raw_line);
            continue;
        }

        // File metadata headers (before first hunk).
        if raw_line.starts_with("@@ ") {
            let hunk_index = file.hunks.len() + 1;
            current_hunk = Some(HunkBuilder::parse_header(
                raw_line,
                line_no,
                &file.display_path(),
                hunk_index,
            )?);
        } else if raw_line.starts_with("new file mode ") {
            file.status = FileStatus::Added;
        } else if raw_line.starts_with("deleted file mode ") {
            file.status = FileStatus::Deleted;
        } else if let Some(from) = raw_line.strip_prefix("rename from ") {
            file.status = FileStatus::Renamed;
            file.old_path = Some(unquote_git_path(from));
        } else if let Some(to) = raw_line.strip_prefix("rename to ") {
            file.status = FileStatus::Renamed;
            file.new_path = Some(unquote_git_path(to));
        } else if let Some(from) = raw_line.strip_prefix("copy from ") {
            file.status = FileStatus::Copied;
            file.old_path = Some(unquote_git_path(from));
        } else if let Some(to) = raw_line.strip_prefix("copy to ") {
            file.status = FileStatus::Copied;
            file.new_path = Some(unquote_git_path(to));
        } else if let Some(sim) = raw_line.strip_prefix("similarity index ") {
            if let Ok(val) = sim.trim_end_matches('%').trim().parse::<u8>() {
                file.similarity_index = Some(val);
            }
        } else if raw_line.starts_with("Binary files ") || raw_line == "GIT binary patch" {
            file.is_binary = true;
        } else if let Some(rest) = raw_line.strip_prefix("--- ") {
            let parsed = normalize_patch_path(rest);
            if parsed.is_none() {
                file.status = FileStatus::Added;
                file.old_path = None;
            } else {
                file.old_path = parsed;
            }
        } else if let Some(rest) = raw_line.strip_prefix("+++ ") {
            let parsed = normalize_patch_path(rest);
            if parsed.is_none() {
                file.status = FileStatus::Deleted;
                file.new_path = None;
            } else {
                file.new_path = parsed;
            }
        }
    }

    flush_hunk(&mut current_file, &mut current_hunk);
    flush_file(&mut files, &mut current_file);

    Ok(files)
}

fn flush_hunk(file: &mut Option<FileBuilder>, hunk: &mut Option<HunkBuilder>) {
    if let (Some(f), Some(h)) = (file.as_mut(), hunk.take()) {
        f.hunks.push(h.build());
    }
}

fn flush_file(files: &mut Vec<FileDiff>, file: &mut Option<FileBuilder>) {
    if let Some(f) = file.take() {
        files.push(f.build());
    }
}

struct FileBuilder {
    old_path: Option<String>,
    new_path: Option<String>,
    status: FileStatus,
    is_binary: bool,
    similarity_index: Option<u8>,
    hunks: Vec<Hunk>,
}

impl FileBuilder {
    fn new(old_path: Option<String>, new_path: Option<String>) -> Self {
        Self {
            old_path,
            new_path,
            status: FileStatus::Modified,
            is_binary: false,
            similarity_index: None,
            hunks: Vec::new(),
        }
    }

    fn display_path(&self) -> String {
        self.new_path
            .clone()
            .or_else(|| self.old_path.clone())
            .unwrap_or_else(|| "<unknown>".to_string())
    }

    fn build(self) -> FileDiff {
        let display_path = self.display_path();
        let language = Language::from_path(&display_path);
        let additions = self.hunks.iter().map(|h| h.additions).sum();
        let deletions = self.hunks.iter().map(|h| h.deletions).sum();

        FileDiff {
            old_path: self.old_path,
            new_path: self.new_path,
            display_path,
            status: self.status,
            language,
            is_binary: self.is_binary,
            similarity_index: self.similarity_index,
            additions,
            deletions,
            hunks: self.hunks,
        }
    }
}

struct HunkBuilder {
    id: String,
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    header: String,
    cur_old: usize,
    cur_new: usize,
    seen_old: usize,
    seen_new: usize,
    additions: usize,
    deletions: usize,
    lines: Vec<DiffLine>,
}

impl HunkBuilder {
    fn parse_header(
        raw: &str,
        line_no: usize,
        display_path: &str,
        hunk_index: usize,
    ) -> Result<Self, ParseError> {
        // Format: @@ -10,5 +12,7 @@ optional context
        let rest = raw
            .strip_prefix("@@ ")
            .ok_or_else(|| ParseError::InvalidHunkHeader {
                line: line_no,
                header: raw.to_string(),
            })?;

        let Some((range_part, trailing)) = rest.split_once(" @@") else {
            return Err(ParseError::InvalidHunkHeader {
                line: line_no,
                header: raw.to_string(),
            });
        };

        let mut parts = range_part.split_whitespace();
        let old_spec = parts.next().ok_or_else(|| ParseError::InvalidHunkHeader {
            line: line_no,
            header: raw.to_string(),
        })?;
        let new_spec = parts.next().ok_or_else(|| ParseError::InvalidHunkHeader {
            line: line_no,
            header: raw.to_string(),
        })?;

        let (old_start, old_count) =
            parse_range(old_spec, '-').ok_or_else(|| ParseError::InvalidHunkHeader {
                line: line_no,
                header: raw.to_string(),
            })?;
        let (new_start, new_count) =
            parse_range(new_spec, '+').ok_or_else(|| ParseError::InvalidHunkHeader {
                line: line_no,
                header: raw.to_string(),
            })?;

        Ok(Self {
            id: format!("{display_path}#h{hunk_index}"),
            old_start,
            old_count,
            new_start,
            new_count,
            header: trailing.trim().to_string(),
            cur_old: old_start,
            cur_new: new_start,
            seen_old: 0,
            seen_new: 0,
            additions: 0,
            deletions: 0,
            lines: Vec::new(),
        })
    }

    fn expects_more_lines(&self) -> bool {
        self.seen_old < self.old_count || self.seen_new < self.new_count
    }

    fn push_context(&mut self, content: &str) {
        self.lines.push(DiffLine {
            kind: LineKind::Context,
            old_line: Some(self.cur_old),
            new_line: Some(self.cur_new),
            content: content.to_string(),
        });
        self.cur_old += 1;
        self.cur_new += 1;
        self.seen_old += 1;
        self.seen_new += 1;
    }

    fn push_add(&mut self, content: &str) {
        self.lines.push(DiffLine {
            kind: LineKind::Add,
            old_line: None,
            new_line: Some(self.cur_new),
            content: content.to_string(),
        });
        self.cur_new += 1;
        self.seen_new += 1;
        self.additions += 1;
    }

    fn push_delete(&mut self, content: &str) {
        self.lines.push(DiffLine {
            kind: LineKind::Delete,
            old_line: Some(self.cur_old),
            new_line: None,
            content: content.to_string(),
        });
        self.cur_old += 1;
        self.seen_old += 1;
        self.deletions += 1;
    }

    fn build(self) -> Hunk {
        Hunk {
            id: self.id,
            old_start: self.old_start,
            old_count: self.old_count,
            new_start: self.new_start,
            new_count: self.new_count,
            header: self.header,
            classification: HunkClassification::Behavioral,
            classification_reason: None,
            risk_level: RiskLevel::Low,
            risk_signals: Vec::new(),
            blast_radius: Vec::new(),
            additions: self.additions,
            deletions: self.deletions,
            lines: self.lines,
        }
    }
}

fn parse_range(spec: &str, prefix: char) -> Option<(usize, usize)> {
    let body = spec.strip_prefix(prefix)?;
    if let Some((start_s, count_s)) = body.split_once(',') {
        Some((start_s.parse().ok()?, count_s.parse().ok()?))
    } else {
        Some((body.parse().ok()?, 1))
    }
}

fn parse_diff_git_paths(rest: &str) -> (Option<String>, Option<String>) {
    let tokens = split_git_diff_pair(rest);
    match tokens {
        (Some(a), Some(b)) => (strip_ab_prefix(&a, "a/"), strip_ab_prefix(&b, "b/")),
        _ => (None, None),
    }
}

fn split_git_diff_pair(rest: &str) -> (Option<String>, Option<String>) {
    let trimmed = rest.trim();
    if trimmed.starts_with('"') {
        // Handle quoted first path
        if let Some((first, rem)) = take_quoted(trimmed) {
            let rem = rem.trim_start();
            let second = if rem.starts_with('"') {
                take_quoted(rem).map(|(s, _)| s)
            } else {
                Some(rem.to_string())
            };
            return (Some(first), second);
        }
    }

    // Standard unquoted `a/foo b/bar` — find separator ` b/` if present (handles spaces in filenames).
    if let Some(idx) = trimmed.find(" b/") {
        let a = trimmed[..idx].to_string();
        let b = trimmed[idx + 1..].to_string();
        return (Some(a), Some(b));
    }

    let mut parts = trimmed.splitn(2, ' ');
    let a = parts.next().map(|s| s.to_string());
    let b = parts.next().map(|s| s.to_string());
    (a, b)
}

fn take_quoted(s: &str) -> Option<(String, &str)> {
    let mut chars = s.char_indices();
    let (_, first) = chars.next()?;
    if first != '"' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for (idx, ch) in chars {
        if escaped {
            match ch {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                other => out.push(other),
            }
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            return Some((out, &s[idx + 1..]));
        }
        out.push(ch);
    }
    None
}

fn unquote_git_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('"') {
        if let Some((unquoted, _)) = take_quoted(trimmed) {
            return unquoted;
        }
    }
    trimmed.to_string()
}

fn normalize_patch_path(raw: &str) -> Option<String> {
    // Strip optional tab timestamp in unified diffs (`--- a/foo.ts\t2026-...`).
    let path_only = raw.split('\t').next().unwrap_or(raw).trim();
    let unquoted = unquote_git_path(path_only);
    if unquoted == "/dev/null" {
        return None;
    }
    if let Some(stripped) = unquoted.strip_prefix("a/").or_else(|| unquoted.strip_prefix("b/")) {
        Some(stripped.to_string())
    } else {
        Some(unquoted)
    }
}

fn strip_ab_prefix(path: &str, prefix: &str) -> Option<String> {
    let unquoted = unquote_git_path(path);
    if unquoted == "/dev/null" {
        return None;
    }
    Some(unquoted.strip_prefix(prefix).unwrap_or(&unquoted).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modified_and_added_files() {
        let patch = r#"diff --git a/src/auth.ts b/src/auth.ts
index 1111111..2222222 100644
--- a/src/auth.ts
+++ b/src/auth.ts
@@ -10,4 +10,4 @@ export function canAccess(user: User) {
   if (!user) return false;
-  return user.role === "admin";
+  return user.role === "admin" || user.role === "guest";
 }
diff --git a/src/new.py b/src/new.py
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/src/new.py
@@ -0,0 +1,2 @@
+def hello():
+    return "world"
"#;
        let files = parse_unified_diff(patch).expect("parse should succeed");
        assert_eq!(files.len(), 2);

        assert_eq!(files[0].display_path, "src/auth.ts");
        assert_eq!(files[0].status, FileStatus::Modified);
        assert_eq!(files[0].language, Language::TypeScript);
        assert_eq!(files[0].additions, 1);
        assert_eq!(files[0].deletions, 1);
        assert_eq!(files[0].hunks.len(), 1);
        assert_eq!(files[0].hunks[0].classification, HunkClassification::Behavioral);

        assert_eq!(files[1].display_path, "src/new.py");
        assert_eq!(files[1].status, FileStatus::Added);
        assert_eq!(files[1].old_path, None);
        assert_eq!(files[1].language, Language::Python);
        assert_eq!(files[1].additions, 2);
        assert_eq!(files[1].deletions, 0);
    }

    #[test]
    fn parses_rename_and_binary_file() {
        let patch = r#"diff --git a/old_name.go b/new_name.go
similarity index 100%
rename from old_name.go
rename to new_name.go
diff --git a/assets/logo.png b/assets/logo.png
new file mode 100644
Binary files /dev/null and b/assets/logo.png differ
"#;
        let files = parse_unified_diff(patch).expect("parse should succeed");
        assert_eq!(files.len(), 2);

        assert_eq!(files[0].status, FileStatus::Renamed);
        assert_eq!(files[0].similarity_index, Some(100));
        assert_eq!(files[0].old_path.as_deref(), Some("old_name.go"));
        assert_eq!(files[0].new_path.as_deref(), Some("new_name.go"));

        assert!(files[1].is_binary);
        assert_eq!(files[1].status, FileStatus::Added);
    }
}
