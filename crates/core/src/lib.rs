pub mod blast_radius;
pub mod classify;
pub mod config;
pub mod git;
pub mod model;
mod move_rename;
pub mod parser;
pub mod risk;

use crate::blast_radius::compute_blast_radius;
use crate::classify::{classify_files_with_config, FileContents};
use crate::config::PrsliceConfig;
use crate::model::{DiffReport, DiffSource};
use crate::parser::{parse_unified_diff, ParseError};
use crate::risk::score_risks_with_config;
use std::collections::HashMap;
use std::path::Path;

/// Parses a raw unified diff string and runs patch-only safe classifiers + risk scoring.
pub fn analyze_patch_str(raw: &str, source: DiffSource) -> Result<DiffReport, ParseError> {
    analyze_patch_str_with_config(raw, source, &PrsliceConfig::default())
}

/// Parses a raw unified diff string using an explicit `PrsliceConfig`.
pub fn analyze_patch_str_with_config(
    raw: &str,
    source: DiffSource,
    config: &PrsliceConfig,
) -> Result<DiffReport, ParseError> {
    let mut files = parse_unified_diff(raw)?;
    classify_files_with_config(&mut files, &HashMap::new(), config);
    score_risks_with_config(&mut files, config);
    Ok(DiffReport::from_files(source, files))
}

/// Parses a raw unified diff string with full old/new file contents and runs all classifiers + risk scoring.
pub fn analyze_patch_with_contents(
    raw: &str,
    source: DiffSource,
    contents: &HashMap<String, FileContents>,
) -> Result<DiffReport, ParseError> {
    analyze_patch_with_workspace(raw, source, contents, None)
}

/// Full analysis pipeline with optional `workspace_root` for 1-hop blast-radius scanning.
pub fn analyze_patch_with_workspace(
    raw: &str,
    source: DiffSource,
    contents: &HashMap<String, FileContents>,
    workspace_root: Option<&Path>,
) -> Result<DiffReport, ParseError> {
    analyze_patch_with_workspace_and_config(
        raw,
        source,
        contents,
        workspace_root,
        &PrsliceConfig::default(),
    )
}

/// Full analysis pipeline with optional `workspace_root` and explicit `PrsliceConfig`.
pub fn analyze_patch_with_workspace_and_config(
    raw: &str,
    source: DiffSource,
    contents: &HashMap<String, FileContents>,
    workspace_root: Option<&Path>,
    config: &PrsliceConfig,
) -> Result<DiffReport, ParseError> {
    let mut files = parse_unified_diff(raw)?;
    classify_files_with_config(&mut files, contents, config);
    score_risks_with_config(&mut files, config);
    compute_blast_radius(&mut files, contents, workspace_root);
    Ok(DiffReport::from_files(source, files))
}

/// Reads a unified patch file from disk and parses it into a `DiffReport`.
pub fn analyze_patch_file(path: &Path) -> Result<DiffReport, std::io::Error> {
    analyze_patch_file_with_config(path, &PrsliceConfig::default())
}

/// Reads a unified patch file from disk and analyzes it with an explicit `PrsliceConfig`.
pub fn analyze_patch_file_with_config(
    path: &Path,
    config: &PrsliceConfig,
) -> Result<DiffReport, std::io::Error> {
    let raw = std::fs::read_to_string(path)?;
    analyze_patch_str_with_config(
        &raw,
        DiffSource::PatchFile {
            path: path.display().to_string(),
        },
        config,
    )
    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Reads a unified patch file together with `before_dir` and `after_dir` snapshots
/// (used by golden fixtures and offline testing). Uses `after_dir` as the blast-radius workspace.
pub fn analyze_patch_with_dirs(
    patch_path: &Path,
    before_dir: &Path,
    after_dir: &Path,
) -> Result<DiffReport, std::io::Error> {
    analyze_patch_with_dirs_and_config(patch_path, before_dir, after_dir, &PrsliceConfig::default())
}

/// Reads a unified patch file together with `before_dir`, `after_dir`, and an explicit `PrsliceConfig`.
pub fn analyze_patch_with_dirs_and_config(
    patch_path: &Path,
    before_dir: &Path,
    after_dir: &Path,
    config: &PrsliceConfig,
) -> Result<DiffReport, std::io::Error> {
    let raw = std::fs::read_to_string(patch_path)?;
    let mut files = parse_unified_diff(&raw)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;

    let mut contents = HashMap::new();
    for file in &files {
        let old = file
            .old_path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(before_dir.join(p)).ok());
        let new = file
            .new_path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(after_dir.join(p)).ok());
        contents.insert(file.display_path.clone(), FileContents { old, new });
    }

    classify_files_with_config(&mut files, &contents, config);
    score_risks_with_config(&mut files, config);
    compute_blast_radius(&mut files, &contents, Some(after_dir));
    Ok(DiffReport::from_files(
        DiffSource::PatchFile {
            path: patch_path.display().to_string(),
        },
        files,
    ))
}
