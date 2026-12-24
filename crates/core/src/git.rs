use crate::classify::{classify_files, FileContents};
use crate::model::{DiffReport, DiffSource, FileDiff};
use crate::parser::{parse_unified_diff, ParseError};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum GitError {
    #[error("failed to execute git: {0}")]
    Io(#[from] std::io::Error),
    #[error("git command failed ({args}): {stderr}")]
    CommandFailed { args: String, stderr: String },
    #[error("diff parse error: {0}")]
    Parse(#[from] ParseError),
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

/// Runs `git diff` safely, loads old/new file contents in parallel for AST analysis,
/// and returns a classified `DiffReport`.
pub fn collect_git_diff(cwd: &Path, target: GitDiffTarget) -> Result<DiffReport, GitError> {
    let root = repo_root(cwd)?;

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

    let contents = load_git_file_contents(Path::new(&root), &target, &files);
    classify_files(&mut files, &contents);
    crate::risk::score_risks(&mut files);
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

fn load_git_file_contents(
    root: &Path,
    target: &GitDiffTarget,
    files: &[FileDiff],
) -> HashMap<String, FileContents> {
    let (old_spec, new_spec) = resolve_content_specs(root, target);

    files
        .par_iter()
        .filter(|f| !f.is_binary)
        .map(|f| {
            let old = f
                .old_path
                .as_deref()
                .and_then(|p| read_content(root, &old_spec, p));
            let new = f
                .new_path
                .as_deref()
                .and_then(|p| read_content(root, &new_spec, p));
            (f.display_path.clone(), FileContents { old, new })
        })
        .collect()
}

fn read_content(root: &Path, spec: &ContentSpec, rel_path: &str) -> Option<String> {
    match spec {
        ContentSpec::Worktree => std::fs::read_to_string(root.join(rel_path)).ok(),
        ContentSpec::Index => git_show_object(root, &format!(":{rel_path}")),
        ContentSpec::GitRef(rev) => git_show_object(root, &format!("{rev}:{rel_path}")),
    }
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
