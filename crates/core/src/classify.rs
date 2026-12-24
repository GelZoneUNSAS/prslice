use crate::config::PrsliceConfig;
use crate::model::{FileDiff, Hunk, HunkClassification, Language, LineKind};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tree_sitter::{Node, Parser, Tree};

/// Old and new full-file contents used for AST-level classification.
#[derive(Debug, Clone, Default)]
pub struct FileContents {
    pub old: Option<String>,
    pub new: Option<String>,
}

/// Runs all deterministic noise classifiers across `files` with default configuration.
pub fn classify_files(files: &mut [FileDiff], contents: &HashMap<String, FileContents>) {
    classify_files_with_config(files, contents, &PrsliceConfig::default());
}

/// Runs all deterministic noise classifiers across `files` using `config`:
/// 1. Per-file parallel pass (Custom `.prslice.toml` paths, Generated, CommentsOnly, Formatting, Import Reorder, PureRename)
/// 2. Cross-file / same-file 1-to-1 Move Detection across remaining Behavioral hunks
///
/// Safety invariant (Zero False-Hiding):
/// Any hunk that cannot be proven 100% pure noise remains `HunkClassification::Behavioral`.
pub fn classify_files_with_config(
    files: &mut [FileDiff],
    contents: &HashMap<String, FileContents>,
    config: &PrsliceConfig,
) {
    files.par_iter_mut().for_each(|file| {
        let file_content = contents.get(&file.display_path);
        classify_single_file(file, file_content, config);
    });

    crate::move_rename::detect_moved_hunks(files, contents);
}

fn classify_single_file(
    file: &mut FileDiff,
    contents: Option<&FileContents>,
    config: &PrsliceConfig,
) {
    if file.is_binary || file.hunks.is_empty() {
        return;
    }

    // 1. Custom `.prslice.toml` generated/ignore paths + built-in Generated / Lock / Snapshot detection.
    if let Some(reason) = config
        .match_custom_noise_path(&file.display_path)
        .or_else(|| detect_generated_file(file, contents))
    {
        for hunk in &mut file.hunks {
            hunk.classification = HunkClassification::Generated;
            hunk.classification_reason = Some(reason.clone());
        }
        return;
    }

    // 2. Tree-sitter AST classification requires both old and new file contents.
    let Some(fc) = contents else {
        return;
    };
    let (Some(old_src), Some(new_src)) = (fc.old.as_deref(), fc.new.as_deref()) else {
        return;
    };

    let Some(ts_lang) = tree_sitter_language_for(&file.display_path, file.language) else {
        return;
    };

    let (Some(old_tree), Some(new_tree)) = (
        parse_without_errors(old_src, &ts_lang),
        parse_without_errors(new_src, &ts_lang),
    ) else {
        // Conservative fallback: syntax errors or parse failure -> keep all hunks Behavioral.
        return;
    };

    for hunk in &mut file.hunks {
        if let Some((class, reason)) = classify_hunk_ast(
            hunk,
            old_src,
            &old_tree,
            new_src,
            &new_tree,
            file.language,
        ) {
            hunk.classification = class;
            hunk.classification_reason = Some(reason);
        }
    }
}

/// Fast path-only check for unambiguous lockfiles, snapshots, and generated suffixes.
/// Used to avoid fetching unneeded git blobs before classification.
pub(crate) fn is_generated_by_path(path: &str) -> Option<String> {
    let lower = path.to_ascii_lowercase();
    let file_name = Path::new(&lower)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");

    const LOCKFILES: &[&str] = &[
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "cargo.lock",
        "poetry.lock",
        "pipfile.lock",
        "composer.lock",
        "gemfile.lock",
        "go.sum",
        "flake.lock",
        "bun.lock",
        "bun.lockb",
        "uv.lock",
    ];
    if LOCKFILES.contains(&file_name) {
        return Some(format!("lockfile: {file_name}"));
    }

    if lower.contains("__snapshots__/") || lower.ends_with(".snap") {
        return Some("snapshot file".to_string());
    }

    const GENERATED_SUFFIXES: &[&str] = &[
        ".pb.go",
        "_pb2.py",
        "_pb2.pyi",
        ".generated.ts",
        ".generated.tsx",
        ".generated.js",
        ".gen.go",
        ".g.dart",
        ".min.js",
        ".min.css",
    ];
    for suffix in GENERATED_SUFFIXES {
        if lower.ends_with(suffix) {
            return Some(format!("generated file suffix: {suffix}"));
        }
    }

    None
}

/// Detects lockfiles, snapshots, and generated code files by path or header markers.
fn detect_generated_file(file: &FileDiff, contents: Option<&FileContents>) -> Option<String> {
    if let Some(reason) = is_generated_by_path(&file.display_path) {
        return Some(reason);
    }

    // Check first 12 lines of new or old file content for standard generated headers.
    if let Some(fc) = contents {
        for src in [fc.new.as_deref(), fc.old.as_deref()].into_iter().flatten() {
            if let Some(marker) = detect_generated_header(src) {
                return Some(format!("generated header: {marker}"));
            }
        }
    } else {
        // Fallback when only patch text is available: check early context/added lines in hunk 1.
        if let Some(first_hunk) = file.hunks.first() {
            if first_hunk.old_start <= 12 || first_hunk.new_start <= 12 {
                let sample: String = first_hunk
                    .lines
                    .iter()
                    .take(12)
                    .map(|l| l.content.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                if let Some(marker) = detect_generated_header(&sample) {
                    return Some(format!("generated header: {marker}"));
                }
            }
        }
    }

    None
}

fn detect_generated_header(src: &str) -> Option<&'static str> {
    for line in src.lines().take(12) {
        let lower = line.to_ascii_lowercase();
        if (lower.contains("code generated") || lower.contains("generated by") || lower.contains("auto-generated"))
            && lower.contains("do not edit")
        {
            return Some("DO NOT EDIT");
        }
        if lower.contains("@generated") {
            return Some("@generated");
        }
        if lower.contains("jest snapshot v1") || lower.contains("vitest snapshot v1") {
            return Some("snapshot header");
        }
    }
    None
}

pub(crate) fn tree_sitter_language_for(path: &str, lang: Language) -> Option<tree_sitter::Language> {
    let lower = path.to_ascii_lowercase();
    match lang {
        Language::TypeScript => {
            if lower.ends_with(".tsx") {
                Some(tree_sitter_typescript::LANGUAGE_TSX.into())
            } else {
                Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())
            }
        }
        Language::JavaScript => Some(tree_sitter_javascript::LANGUAGE.into()),
        Language::Python => Some(tree_sitter_python::LANGUAGE.into()),
        Language::Go => Some(tree_sitter_go::LANGUAGE.into()),
        Language::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
        _ => None,
    }
}

pub(crate) fn parse_without_errors(src: &str, ts_lang: &tree_sitter::Language) -> Option<Tree> {
    thread_local! {
        static PARSER: std::cell::RefCell<Parser> = std::cell::RefCell::new(Parser::new());
    }
    PARSER.with(|cell| {
        let mut parser = cell.borrow_mut();
        parser.set_language(ts_lang).ok()?;
        let tree = parser.parse(src, None)?;
        if tree.root_node().has_error() {
            return None;
        }
        Some(tree)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AstToken {
    pub(crate) kind: &'static str,
    pub(crate) text: String,
    pub(crate) is_comment: bool,
    pub(crate) start_row: usize,
    pub(crate) end_row: usize,
    pub(crate) start_byte: usize,
    pub(crate) end_byte: usize,
    pub(crate) parent_kind: &'static str,
}

/// Classifies a single hunk using old/new Tree-sitter syntax trees.
/// Returns `None` if the hunk has any behavioral change or cannot be proven pure noise.
fn classify_hunk_ast(
    hunk: &Hunk,
    old_src: &str,
    old_tree: &Tree,
    new_src: &str,
    new_tree: &Tree,
    lang: Language,
) -> Option<(HunkClassification, String)> {
    let old_changed_rows: HashSet<usize> = hunk
        .lines
        .iter()
        .filter(|l| l.kind == LineKind::Delete)
        .filter_map(|l| l.old_line.map(|n| n.saturating_sub(1)))
        .collect();
    let new_changed_rows: HashSet<usize> = hunk
        .lines
        .iter()
        .filter(|l| l.kind == LineKind::Add)
        .filter_map(|l| l.new_line.map(|n| n.saturating_sub(1)))
        .collect();

    if old_changed_rows.is_empty() && new_changed_rows.is_empty() {
        return None;
    }

    let old_span = hunk_row_span(hunk.old_start, hunk.old_count);
    let new_span = hunk_row_span(hunk.new_start, hunk.new_count);

    let old_tokens = collect_leaf_tokens(old_tree.root_node(), old_src, old_span);
    let new_tokens = collect_leaf_tokens(new_tree.root_node(), new_src, new_span);

    // 1. Pragma / directive comment guard: NEVER fold if any changed comment is a directive.
    if has_changed_pragma_comment(&old_tokens, &old_changed_rows)
        || has_changed_pragma_comment(&new_tokens, &new_changed_rows)
    {
        return None;
    }

    // 2. Pure CommentsOnly check:
    //    - Every token overlapping deleted/added rows must be a comment.
    //    - At least one comment token was touched.
    //    - All non-comment tokens in old_span and new_span must be strictly identical (no normalization).
    let old_touched_non_comment = old_tokens
        .iter()
        .any(|t| !t.is_comment && token_overlaps_rows(t, &old_changed_rows));
    let new_touched_non_comment = new_tokens
        .iter()
        .any(|t| !t.is_comment && token_overlaps_rows(t, &new_changed_rows));

    let old_touched_comment = old_tokens
        .iter()
        .any(|t| t.is_comment && token_overlaps_rows(t, &old_changed_rows));
    let new_touched_comment = new_tokens
        .iter()
        .any(|t| t.is_comment && token_overlaps_rows(t, &new_changed_rows));

    if !old_touched_non_comment
        && !new_touched_non_comment
        && (old_touched_comment || new_touched_comment)
    {
        let old_code: Vec<(&str, &str)> = old_tokens
            .iter()
            .filter(|t| !t.is_comment)
            .map(|t| (t.kind, t.text.as_str()))
            .collect();
        let new_code: Vec<(&str, &str)> = new_tokens
            .iter()
            .filter(|t| !t.is_comment)
            .map(|t| (t.kind, t.text.as_str()))
            .collect();
        if old_code == new_code {
            return Some((
                HunkClassification::CommentsOnly,
                "non-pragma comment only".to_string(),
            ));
        }
    }

    // 3. Pure Formatting / Whitespace / Quote / Trailing-comma / Semicolon check.
    let old_norm = normalize_code_tokens(&old_tokens, lang);
    let new_norm = normalize_code_tokens(&new_tokens, lang);
    if old_norm == new_norm {
        return Some((
            HunkClassification::Formatting,
            "AST-identical formatting".to_string(),
        ));
    }

    // 4. Pure Import Reordering check.
    if is_pure_import_reorder(
        old_tree.root_node(),
        old_src,
        &old_changed_rows,
        new_tree.root_node(),
        new_src,
        &new_changed_rows,
        lang,
    ) {
        return Some((
            HunkClassification::Formatting,
            "import statements reordered".to_string(),
        ));
    }

    // 5. Pure Rename check (strict 1-to-1 local identifier bijection: >=2x, locally declared, no property/field/shorthand).
    if let Some(reason) =
        crate::move_rename::detect_pure_rename(&old_norm, &new_norm, &old_tokens, &new_tokens)
    {
        return Some((HunkClassification::PureRename, reason));
    }

    None
}

pub(crate) fn hunk_row_span(start_1based: usize, count: usize) -> (usize, usize) {
    if count == 0 {
        let row = start_1based.saturating_sub(1);
        (row, row)
    } else {
        let start = start_1based.saturating_sub(1);
        (start, start + count - 1)
    }
}

pub(crate) fn token_overlaps_rows(token: &AstToken, rows: &HashSet<usize>) -> bool {
    (token.start_row..=token.end_row).any(|r| rows.contains(&r))
}

fn is_comment_kind(kind: &str) -> bool {
    kind == "comment" || kind == "line_comment" || kind == "block_comment"
}

fn is_pragma_comment(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const PRAGMAS: &[&str] = &[
        "nolint",
        "//go:",
        "@ts-ignore",
        "@ts-expect-error",
        "@ts-nocheck",
        "@ts-check",
        "eslint-disable",
        "eslint-enable",
        "prettier-ignore",
        "biome-ignore",
        "oxlint-disable",
        "noqa",
        "type: ignore",
        "pyright:",
        "mypy:",
        "pylint:",
        "flake8:",
        "ruff:",
        "nosec",
        "istanbul ignore",
        "c8 ignore",
        "v8 ignore",
        "noinspection",
        "pragma:",
    ];
    PRAGMAS.iter().any(|p| lower.contains(p))
}

pub(crate) fn has_changed_pragma_comment(tokens: &[AstToken], changed_rows: &HashSet<usize>) -> bool {
    tokens
        .iter()
        .any(|t| t.is_comment && token_overlaps_rows(t, changed_rows) && is_pragma_comment(&t.text))
}

/// Collects leaf AST tokens whose row range intersects `(start_row, end_row)`.
pub(crate) fn collect_leaf_tokens(root: Node, src: &str, span: (usize, usize)) -> Vec<AstToken> {
    let mut out = Vec::new();
    collect_leaf_tokens_rec(root, src, span, &mut out);
    out
}

fn collect_leaf_tokens_rec(node: Node, src: &str, span: (usize, usize), out: &mut Vec<AstToken>) {
    let start_row = node.start_position().row;
    let end_row = node.end_position().row;

    // Prune subtrees completely outside the hunk span.
    if end_row < span.0 || start_row > span.1 {
        return;
    }

    let kind = node.kind();
    let is_comment = is_comment_kind(kind);

    if node.child_count() == 0 || is_comment {
        let text = node.utf8_text(src.as_bytes()).unwrap_or("").to_string();
        if !text.trim().is_empty() {
            let parent_kind = node.parent().map(|p| p.kind()).unwrap_or("");
            out.push(AstToken {
                kind,
                text,
                is_comment,
                start_row,
                end_row,
                start_byte: node.start_byte(),
                end_byte: node.end_byte(),
                parent_kind,
            });
        }
        return;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_leaf_tokens_rec(child, src, span, out);
    }
}

/// Normalizes non-comment AST tokens to ignore pure formatting differences:
/// - trailing commas before `)`, `]`, `}`
/// - optional statement semicolons in JS/TS (never inside `for_statement`)
/// - plain single vs double quote delimiters in JS/TS/Python strings (only when no escapes)
pub(crate) fn normalize_code_tokens(tokens: &[AstToken], lang: Language) -> Vec<(&'static str, String)> {
    let code: Vec<&AstToken> = tokens.iter().filter(|t| !t.is_comment).collect();
    let mut normalized = Vec::with_capacity(code.len());

    let is_js_ts = matches!(lang, Language::TypeScript | Language::JavaScript);

    for (i, tok) in code.iter().enumerate() {
        // 1. Drop trailing commas immediately before closing delimiters.
        if tok.text == "," {
            if let Some(next) = code.get(i + 1) {
                if matches!(next.text.as_str(), ")" | "]" | "}") {
                    continue;
                }
            }
        }

        // 2. Drop optional semicolons in JS/TS outside `for (...)` headers.
        if is_js_ts && tok.text == ";" && tok.parent_kind != "for_statement" {
            continue;
        }

        // 3. Normalize plain single/double quote delimiters in JS/TS strings.
        if is_js_ts
            && tok.parent_kind == "string"
            && (tok.text == "'" || tok.text == "\"")
        {
            // Check neighboring string_fragment for escapes; only normalize if escape-free.
            let has_escape = code
                .get(i + 1)
                .map(|n| n.kind == "string_fragment" && n.text.contains('\\'))
                .unwrap_or(false)
                || i.checked_sub(1)
                    .and_then(|prev| code.get(prev))
                    .map(|p| p.kind == "string_fragment" && p.text.contains('\\'))
                    .unwrap_or(false);
            if !has_escape {
                normalized.push(("\"", "\"".to_string()));
                continue;
            }
        }

        normalized.push((tok.kind, tok.text.clone()));
    }

    normalized
}

/// Checks if a hunk strictly reorders equivalent import statements with zero side-effect risk.
fn is_pure_import_reorder(
    old_root: Node,
    old_src: &str,
    old_changed_rows: &HashSet<usize>,
    new_root: Node,
    new_src: &str,
    new_changed_rows: &HashSet<usize>,
    lang: Language,
) -> bool {
    if old_changed_rows.is_empty() || new_changed_rows.is_empty() {
        return false;
    }

    let Some(mut old_imports) = collect_touched_imports(old_root, old_src, old_changed_rows, lang)
    else {
        return false;
    };
    let Some(mut new_imports) = collect_touched_imports(new_root, new_src, new_changed_rows, lang)
    else {
        return false;
    };

    if old_imports.is_empty() || old_imports.len() != new_imports.len() {
        return false;
    }

    old_imports.sort();
    new_imports.sort();
    old_imports == new_imports
}

/// Returns `Some(vec_of_normalized_imports)` ONLY IF every non-comment changed token in
/// `changed_rows` belongs to a safe, non-side-effect import node.
fn collect_touched_imports(
    root: Node,
    src: &str,
    changed_rows: &HashSet<usize>,
    lang: Language,
) -> Option<Vec<Vec<(&'static str, String)>>> {
    let min_row = *changed_rows.iter().min()?;
    let max_row = *changed_rows.iter().max()?;

    // Verify all non-comment leaves on changed_rows are inside an import node.
    let leaves = collect_leaf_tokens(root, src, (min_row, max_row));
    let mut import_nodes: Vec<Node> = Vec::new();
    let mut seen_ids: HashSet<usize> = HashSet::new();

    for leaf in leaves
        .iter()
        .filter(|t| !t.is_comment && token_overlaps_rows(t, changed_rows))
    {
        // Find the exact AST node at this leaf byte range and walk up to an import node.
        let mut cursor_node = root.descendant_for_byte_range(leaf.start_byte, leaf.end_byte);
        // Walk up to find an enclosing import node.
        let mut found_import = None;
        while let Some(n) = cursor_node {
            if is_import_node(n.kind(), lang) {
                found_import = Some(n);
                break;
            }
            cursor_node = n.parent();
        }
        let imp = found_import?;

        // Safety guard: in JS/TS, never reorder bare side-effect imports (`import "./polyfill"`).
        if matches!(lang, Language::TypeScript | Language::JavaScript)
            && !has_child_kind(imp, "import_clause")
        {
            return None;
        }

        if seen_ids.insert(imp.id()) {
            import_nodes.push(imp);
        }
    }

    if import_nodes.is_empty() {
        return None;
    }

    let mut result = Vec::with_capacity(import_nodes.len());
    for imp in import_nodes {
        let span = (imp.start_position().row, imp.end_position().row);
        let tokens = collect_leaf_tokens(imp, src, span);
        result.push(normalize_code_tokens(&tokens, lang));
    }

    Some(result)
}

fn is_import_node(kind: &str, lang: Language) -> bool {
    match lang {
        Language::TypeScript | Language::JavaScript => kind == "import_statement",
        Language::Python => kind == "import_statement" || kind == "import_from_statement",
        Language::Go => kind == "import_spec",
        Language::Rust => kind == "use_declaration",
        _ => false,
    }
}

fn has_child_kind(node: Node, target_kind: &str) -> bool {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == target_kind {
            return true;
        }
    }
    false
}
