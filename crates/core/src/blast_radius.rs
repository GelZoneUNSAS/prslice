use crate::classify::{
    hunk_row_span, parse_without_errors, tree_sitter_language_for, FileContents,
};
use crate::model::{
    BlastRadiusEntry, CallerSite, FileDiff, HunkClassification, Language, LineKind,
};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use tree_sitter::Node;

const MAX_SCAN_FILE_BYTES: u64 = 512 * 1024;
const MAX_CALLERS_PER_SYMBOL: usize = 50;

/// Computes 1-hop local callers for every modified symbol in remaining `Behavioral` hunks.
///
/// Uses a fast 2-stage approach:
/// 1. Walk source files in `workspace_root` (pruning ignored dirs like `.git`, `node_modules`, `target`)
///    and run parallel substring pre-filtering.
/// 2. Only parse candidate files that contain a modified symbol with Tree-sitter to verify the match
///    is a real AST identifier reference/call (never a comment or string literal).
pub fn compute_blast_radius(
    files: &mut [FileDiff],
    contents: &HashMap<String, FileContents>,
    workspace_root: Option<&Path>,
) {
    let Some(root) = workspace_root else {
        return;
    };
    if !root.is_dir() {
        return;
    }

    // Stage 1: Extract modified symbol names for each Behavioral hunk.
    // Maps `(file_idx, hunk_idx) -> Vec<symbol_name>`.
    let mut hunk_symbols: Vec<(usize, usize, String, Vec<String>)> = Vec::new();
    let mut all_symbols: HashSet<String> = HashSet::new();

    for (file_idx, file) in files.iter().enumerate() {
        if file.is_binary {
            continue;
        }
        let Some(ts_lang) = tree_sitter_language_for(&file.display_path, file.language) else {
            continue;
        };
        let Some(fc) = contents.get(&file.display_path) else {
            continue;
        };
        // Prefer new_src; fall back to old_src for deleted files.
        let src_and_is_new = match (fc.new.as_deref(), fc.old.as_deref()) {
            (Some(new_src), _) => Some((new_src, true)),
            (None, Some(old_src)) => Some((old_src, false)),
            (None, None) => None,
        };
        let Some((src, is_new)) = src_and_is_new else {
            continue;
        };
        let Some(tree) = parse_without_errors(src, &ts_lang) else {
            continue;
        };

        for (hunk_idx, hunk) in file.hunks.iter().enumerate() {
            if hunk.classification != HunkClassification::Behavioral {
                continue;
            }
            let changed_rows: Vec<usize> = hunk
                .lines
                .iter()
                .filter_map(|l| {
                    if is_new && l.kind == LineKind::Add {
                        l.new_line.map(|n| n.saturating_sub(1))
                    } else if !is_new && l.kind == LineKind::Delete {
                        l.old_line.map(|n| n.saturating_sub(1))
                    } else {
                        None
                    }
                })
                .collect();

            let span = if is_new {
                hunk_row_span(hunk.new_start, hunk.new_count)
            } else {
                hunk_row_span(hunk.old_start, hunk.old_count)
            };

            let syms = extract_enclosing_symbols(
                tree.root_node(),
                src,
                file.language,
                &changed_rows,
                span,
            );
            if !syms.is_empty() {
                for s in &syms {
                    all_symbols.insert(s.clone());
                }
                hunk_symbols.push((file_idx, hunk_idx, file.display_path.clone(), syms));
            }
        }
    }

    if all_symbols.is_empty() {
        return;
    }

    // Stage 2: Collect source files in workspace_root and scan in parallel.
    let source_files = collect_source_files(root);
    let symbol_list: Vec<String> = all_symbols.into_iter().collect();

    let matches_per_file: Vec<HashMap<String, Vec<CallerSite>>> = source_files
        .par_iter()
        .filter_map(|abs_path| scan_file_for_symbols(root, abs_path, &symbol_list))
        .collect();

    // Merge per-file caller sites into `symbol -> Vec<CallerSite>`.
    let mut callers_by_symbol: BTreeMap<String, Vec<CallerSite>> = BTreeMap::new();
    for map in matches_per_file {
        for (sym, sites) in map {
            callers_by_symbol.entry(sym).or_default().extend(sites);
        }
    }
    for sites in callers_by_symbol.values_mut() {
        sites.sort_by(|a, b| a.file.cmp(&b.file).then_with(|| a.line.cmp(&b.line)));
        sites.dedup_by(|a, b| a.file == b.file && a.line == b.line);
        sites.truncate(MAX_CALLERS_PER_SYMBOL);
    }

    // Stage 3: Attach blast_radius entries to each modified hunk (excluding the hunk's own lines).
    for (file_idx, hunk_idx, def_file, syms) in hunk_symbols {
        let hunk = &mut files[file_idx].hunks[hunk_idx];
        let hunk_new_start = hunk.new_start;
        let hunk_new_end = hunk.new_start + hunk.new_count;

        for sym in syms {
            if let Some(all_sites) = callers_by_symbol.get(&sym) {
                let filtered: Vec<CallerSite> = all_sites
                    .iter()
                    .filter(|site| {
                        // Exclude lines inside the modified hunk itself.
                        !(site.file == def_file
                            && site.line >= hunk_new_start
                            && site.line <= hunk_new_end)
                    })
                    .cloned()
                    .collect();

                if !filtered.is_empty() {
                    hunk.blast_radius.push(BlastRadiusEntry {
                        symbol: sym,
                        callers: filtered,
                    });
                }
            }
        }
    }
}

/// Extracts enclosing named declaration symbols (functions, methods, classes, arrow consts)
/// overlapping `changed_rows` (or `span` if `changed_rows` is empty).
fn extract_enclosing_symbols(
    root: Node,
    src: &str,
    lang: Language,
    changed_rows: &[usize],
    span: (usize, usize),
) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();

    let rows: Vec<usize> = if changed_rows.is_empty() {
        (span.0..=span.1).collect()
    } else {
        changed_rows.to_vec()
    };

    for row in rows {
        let Some(node) = root.descendant_for_point_range(
            tree_sitter::Point::new(row, 0),
            tree_sitter::Point::new(row, 0),
        ) else {
            continue;
        };

        let mut cur = Some(node);
        while let Some(n) = cur {
            if let Some(name) = declaration_name(n, src, lang) {
                // Ignore very short 1-2 char names to avoid false-positive noise.
                if name.len() >= 3 && seen.insert(name.clone()) {
                    found.push(name);
                }
                break;
            }
            cur = n.parent();
        }
    }

    found
}

fn declaration_name(node: Node, src: &str, lang: Language) -> Option<String> {
    let kind = node.kind();
    let is_decl = match lang {
        Language::TypeScript | Language::JavaScript => matches!(
            kind,
            "function_declaration"
                | "method_definition"
                | "class_declaration"
                | "variable_declarator"
        ),
        Language::Python => matches!(kind, "function_definition" | "class_definition"),
        Language::Go => matches!(
            kind,
            "function_declaration" | "method_declaration" | "type_spec"
        ),
        Language::Rust => matches!(
            kind,
            "function_item" | "struct_item" | "enum_item" | "trait_item" | "type_item"
        ),
        _ => false,
    };
    if !is_decl {
        return None;
    }

    // For TS/JS `variable_declarator`, only treat it as a symbol if initialized to a function/arrow.
    if kind == "variable_declarator" {
        let val = node.child_by_field_name("value")?;
        if !matches!(val.kind(), "arrow_function" | "function_expression") {
            return None;
        }
    }

    let name_node = node.child_by_field_name("name")?;
    let name = name_node.utf8_text(src.as_bytes()).ok()?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn collect_source_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_dir(root, &mut out);
    out
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };

        if path.is_dir() {
            if is_ignored_dir(name) {
                continue;
            }
            walk_dir(&path, out);
        } else if path.is_file() {
            let lang = Language::from_path(name);
            if matches!(
                lang,
                Language::TypeScript
                    | Language::JavaScript
                    | Language::Python
                    | Language::Go
                    | Language::Rust
            ) {
                if let Ok(meta) = entry.metadata() {
                    if meta.len() <= MAX_SCAN_FILE_BYTES {
                        out.push(path);
                    }
                }
            }
        }
    }
}

fn is_ignored_dir(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | "node_modules"
            | "target"
            | "dist"
            | "build"
            | ".next"
            | "__pycache__"
            | ".venv"
            | "venv"
            | "vendor"
            | ".idea"
            | ".vscode"
    )
}

fn scan_file_for_symbols(
    root: &Path,
    abs_path: &Path,
    symbols: &[String],
) -> Option<HashMap<String, Vec<CallerSite>>> {
    let src = std::fs::read_to_string(abs_path).ok()?;

    // Fast Stage 1 pre-filter: skip Tree-sitter parsing completely if no symbol appears in text.
    let candidate_syms: HashSet<&str> = symbols
        .iter()
        .map(|s| s.as_str())
        .filter(|sym| src.contains(sym))
        .collect();
    if candidate_syms.is_empty() {
        return None;
    }

    let rel_path = abs_path
        .strip_prefix(root)
        .unwrap_or(abs_path)
        .to_string_lossy()
        .replace('\\', "/");

    let lang = Language::from_path(&rel_path);
    let ts_lang = tree_sitter_language_for(&rel_path, lang)?;
    let tree = parse_without_errors(&src, &ts_lang)?;

    let lines: Vec<&str> = src.lines().collect();
    let mut found: HashMap<String, Vec<CallerSite>> = HashMap::new();

    collect_verified_references(
        tree.root_node(),
        &src,
        &lines,
        &rel_path,
        &candidate_syms,
        &mut found,
    );

    if found.is_empty() {
        None
    } else {
        Some(found)
    }
}

fn collect_verified_references(
    node: Node,
    src: &str,
    lines: &[&str],
    rel_path: &str,
    symbols: &HashSet<&str>,
    out: &mut HashMap<String, Vec<CallerSite>>,
) {
    let kind = node.kind();

    // Never match inside comments or string literals.
    if kind == "comment"
        || kind == "line_comment"
        || kind == "block_comment"
        || kind == "string"
        || kind == "string_fragment"
        || kind == "string_literal"
        || kind == "char_literal"
        || kind == "template_string"
        || kind == "interpreted_string_literal"
        || kind == "raw_string_literal"
    {
        return;
    }

    if node.child_count() == 0 {
        if matches!(
            kind,
            "identifier" | "property_identifier" | "field_identifier" | "type_identifier"
        ) {
            if let Ok(text) = node.utf8_text(src.as_bytes()) {
                if symbols.contains(text) && !is_declaration_name_node(node) && !is_import_binding(node) {
                    let row = node.start_position().row;
                    let snippet = lines.get(row).copied().unwrap_or("").trim().to_string();
                    out.entry(text.to_string()).or_default().push(CallerSite {
                        file: rel_path.to_string(),
                        line: row + 1,
                        snippet,
                    });
                }
            }
        }
        return;
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_verified_references(child, src, lines, rel_path, symbols, out);
    }
}

fn is_declaration_name_node(node: Node) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let parent_kind = parent.kind();
    if matches!(
        parent_kind,
        "function_declaration"
            | "method_definition"
            | "class_declaration"
            | "function_definition"
            | "class_definition"
            | "method_declaration"
            | "type_spec"
            | "variable_declarator"
            | "function_item"
            | "struct_item"
            | "enum_item"
            | "trait_item"
            | "type_item"
    ) {
        if let Some(name_child) = parent.child_by_field_name("name") {
            return name_child.id() == node.id();
        }
    }
    false
}

fn is_import_binding(node: Node) -> bool {
    let mut cur = node.parent();
    while let Some(p) = cur {
        if matches!(
            p.kind(),
            "import_statement"
                | "import_from_statement"
                | "import_specifier"
                | "import_clause"
                | "use_declaration"
                | "use_list"
                | "scoped_use_list"
                | "use_as_clause"
        ) {
            return true;
        }
        cur = p.parent();
    }
    false
}
