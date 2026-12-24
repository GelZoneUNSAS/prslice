use crate::classify::{
    collect_leaf_tokens, has_changed_pragma_comment, hunk_row_span, normalize_code_tokens,
    parse_without_errors, token_overlaps_rows, tree_sitter_language_for, FileContents,
};
use crate::model::{FileDiff, HunkClassification, Language, LineKind};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Minimum number of non-comment AST tokens required to classify a block as a pure move.
/// Prevents trivial 1-line boilerplate (e.g. `return null;`) from being misclassified as a move.
const MIN_MOVE_TOKENS: usize = 5;

use crate::classify::AstToken;

/// Detects a strict 1-to-1 local variable/parameter rename within a hunk's normalized AST token streams.
///
/// Safety invariants (Zero False-Hiding):
/// 1. `old_norm` and `new_norm` must have identical length and identical AST token kinds at every index.
/// 2. Every differing token MUST be a plain `"identifier"` (NEVER `property_identifier`,
///    `field_identifier`, `type_identifier`, or `shorthand_property_identifier`, which change
///    external contracts, struct fields, or JS object keys).
/// 3. Differing identifiers must form a strict 1-to-1 bijection (`old -> new` and `new -> old`).
/// 4. Every renamed identifier MUST occur at least 2 times (`>= 2`) in the hunk (blocks 1-line
///    argument/variable swaps like `importer -> importerString` or `Depends -> Dependency`).
/// 5. Every renamed identifier MUST be locally declared inside the hunk itself (parameter, local
///    variable declarator, Python assignment/parameter, Go short var decl/parameter).
/// 6. No renamed-from identifier may still appear unchanged in `new_norm`, and no renamed-to
///    identifier may already exist unchanged in `old_norm` (blocks shadowing bugs like `a + b -> a + a`).
pub(crate) fn detect_pure_rename(
    old_norm: &[(&'static str, String)],
    new_norm: &[(&'static str, String)],
    old_tokens: &[AstToken],
    new_tokens: &[AstToken],
) -> Option<String> {
    if old_norm.len() != new_norm.len() || old_norm.is_empty() {
        return None;
    }

    let mut old_to_new: HashMap<&str, &str> = HashMap::new();
    let mut new_to_old: HashMap<&str, &str> = HashMap::new();
    let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    let mut unchanged_idents: HashSet<&str> = HashSet::new();

    for ((old_kind, old_text), (new_kind, new_text)) in old_norm.iter().zip(new_norm.iter()) {
        if old_kind != new_kind {
            return None;
        }
        if old_text == new_text {
            if *old_kind == "identifier" {
                unchanged_idents.insert(old_text.as_str());
            }
            continue;
        }

        // Strict guard: only plain `identifier` nodes may be renamed (never properties/fields/types/shorthand).
        if *old_kind != "identifier" {
            return None;
        }

        if let Some(&mapped) = old_to_new.get(old_text.as_str()) {
            if mapped != new_text.as_str() {
                return None;
            }
        } else {
            old_to_new.insert(old_text.as_str(), new_text.as_str());
        }

        if let Some(&rev) = new_to_old.get(new_text.as_str()) {
            if rev != old_text.as_str() {
                return None;
            }
        } else {
            new_to_old.insert(new_text.as_str(), old_text.as_str());
        }

        *counts.entry((old_text.as_str(), new_text.as_str())).or_insert(0) += 1;
    }

    if counts.is_empty() {
        return None;
    }

    let old_declared = collect_locally_declared_idents(old_tokens);
    let new_declared = collect_locally_declared_idents(new_tokens);

    for (&(old_name, new_name), &count) in &counts {
        // Require >= 2 occurrences (declaration + at least one usage in the same hunk).
        if count < 2 {
            return None;
        }
        // Require local declaration inside the hunk on both sides.
        if !old_declared.contains(old_name) || !new_declared.contains(new_name) {
            return None;
        }
        // Shadowing & partial-rename guard.
        if unchanged_idents.contains(old_name) || unchanged_idents.contains(new_name) {
            return None;
        }
    }

    let summary: Vec<String> = counts
        .into_iter()
        .map(|((old_name, new_name), n)| format!("{old_name} -> {new_name} ({n}x)"))
        .collect();

    Some(format!("renamed {}", summary.join(", ")))
}

/// Collects plain `identifier` names that appear in a local declaration position
/// (function parameters, local variable declarators, Python typed/default parameters or assignments,
/// Go parameter/var/short-var declarations).
fn collect_locally_declared_idents(tokens: &[AstToken]) -> HashSet<&str> {
    let mut declared = HashSet::new();
    for tok in tokens {
        if tok.kind != "identifier" {
            continue;
        }
        if matches!(
            tok.parent_kind,
            // TypeScript / JavaScript
            "required_parameter"
                | "optional_parameter"
                | "formal_parameters"
                | "variable_declarator"
                | "catch_clause"
                // Python
                | "parameters"
                | "typed_parameter"
                | "default_parameter"
                | "typed_default_parameter"
                | "assignment"
                // Go
                | "parameter_declaration"
                | "var_spec"
                | "short_var_declaration"
                | "expression_list"
                // Rust
                | "parameter"
                | "let_declaration"
                | "closure_parameters"
                | "for_expression"
                | "mut_pattern"
                | "typed_pattern"
                | "tuple_pattern"
        ) {
            declared.insert(tok.text.as_str());
        }
    }
    declared
}

type MoveKey = (Language, Vec<(&'static str, String)>);

#[derive(Debug, Clone)]
struct MoveCandidate {
    file_idx: usize,
    hunk_idx: usize,
    display_path: String,
    first_changed_line: usize,
    key: MoveKey,
}

use rayon::prelude::*;

/// Detects pure 1-to-1 moved code blocks (both cross-file and same-file) among remaining
/// `Behavioral` hunks using exact normalized AST token sequence matching (zero hash collisions).
///
/// Any logic, literal, operator, or identifier edit inside a moved block breaks the exact match,
/// guaranteeing the modified block remains `Behavioral`.
pub(crate) fn detect_moved_hunks(files: &mut [FileDiff], contents: &HashMap<String, FileContents>) {
    // Only inspect files that still have at least one Behavioral hunk (zero wasted re-parsing).
    let per_file: Vec<(Vec<MoveCandidate>, Vec<MoveCandidate>)> = files
        .par_iter()
        .enumerate()
        .filter(|(_, file)| {
            !file.is_binary
                && file
                    .hunks
                    .iter()
                    .any(|h| h.classification == HunkClassification::Behavioral)
        })
        .map(|(file_idx, file)| {
            let mut file_deletions = Vec::new();
            let mut file_additions = Vec::new();

            let Some(ts_lang) = tree_sitter_language_for(&file.display_path, file.language) else {
                return (file_deletions, file_additions);
            };
            let Some(fc) = contents.get(&file.display_path) else {
                return (file_deletions, file_additions);
            };

            let old_parsed = fc
                .old
                .as_deref()
                .and_then(|src| parse_without_errors(src, &ts_lang).map(|tree| (src, tree)));
            let new_parsed = fc
                .new
                .as_deref()
                .and_then(|src| parse_without_errors(src, &ts_lang).map(|tree| (src, tree)));

            for (hunk_idx, hunk) in file.hunks.iter().enumerate() {
                if hunk.classification != HunkClassification::Behavioral {
                    continue;
                }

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

                // Check if this hunk is a pure-deletion candidate (zero added non-comment code tokens).
                if !old_changed_rows.is_empty() {
                    let added_has_code_or_pragma = if new_changed_rows.is_empty() {
                        false
                    } else if let Some((new_src, new_tree)) = &new_parsed {
                        let span = hunk_row_span(hunk.new_start, hunk.new_count);
                        let toks = collect_leaf_tokens(new_tree.root_node(), new_src, span);
                        has_changed_pragma_comment(&toks, &new_changed_rows)
                            || toks
                                .iter()
                                .any(|t| !t.is_comment && token_overlaps_rows(t, &new_changed_rows))
                    } else {
                        true
                    };

                    if !added_has_code_or_pragma {
                        if let Some((old_src, old_tree)) = &old_parsed {
                            let span = hunk_row_span(hunk.old_start, hunk.old_count);
                            let toks = collect_leaf_tokens(old_tree.root_node(), old_src, span);
                            if !has_changed_pragma_comment(&toks, &old_changed_rows) {
                                let deleted_toks: Vec<_> = toks
                                    .into_iter()
                                    .filter(|t| {
                                        !t.is_comment && token_overlaps_rows(t, &old_changed_rows)
                                    })
                                    .collect();
                                let norm = normalize_code_tokens(&deleted_toks, file.language);
                                if norm.len() >= MIN_MOVE_TOKENS {
                                    let first_line =
                                        old_changed_rows.iter().min().copied().unwrap_or(0) + 1;
                                    file_deletions.push(MoveCandidate {
                                        file_idx,
                                        hunk_idx,
                                        display_path: file.display_path.clone(),
                                        first_changed_line: first_line,
                                        key: (file.language, norm),
                                    });
                                }
                            }
                        }
                    }
                }

                // Check if this hunk is a pure-addition candidate (zero deleted non-comment code tokens).
                if !new_changed_rows.is_empty() {
                    let deleted_has_code_or_pragma = if old_changed_rows.is_empty() {
                        false
                    } else if let Some((old_src, old_tree)) = &old_parsed {
                        let span = hunk_row_span(hunk.old_start, hunk.old_count);
                        let toks = collect_leaf_tokens(old_tree.root_node(), old_src, span);
                        has_changed_pragma_comment(&toks, &old_changed_rows)
                            || toks
                                .iter()
                                .any(|t| !t.is_comment && token_overlaps_rows(t, &old_changed_rows))
                    } else {
                        true
                    };

                    if !deleted_has_code_or_pragma {
                        if let Some((new_src, new_tree)) = &new_parsed {
                            let span = hunk_row_span(hunk.new_start, hunk.new_count);
                            let toks = collect_leaf_tokens(new_tree.root_node(), new_src, span);
                            if !has_changed_pragma_comment(&toks, &new_changed_rows) {
                                let added_toks: Vec<_> = toks
                                    .into_iter()
                                    .filter(|t| {
                                        !t.is_comment && token_overlaps_rows(t, &new_changed_rows)
                                    })
                                    .collect();
                                let norm = normalize_code_tokens(&added_toks, file.language);
                                if norm.len() >= MIN_MOVE_TOKENS {
                                    let first_line =
                                        new_changed_rows.iter().min().copied().unwrap_or(0) + 1;
                                    file_additions.push(MoveCandidate {
                                        file_idx,
                                        hunk_idx,
                                        display_path: file.display_path.clone(),
                                        first_changed_line: first_line,
                                        key: (file.language, norm),
                                    });
                                }
                            }
                        }
                    }
                }
            }

            (file_deletions, file_additions)
        })
        .collect();

    let mut deletions: HashMap<MoveKey, VecDeque<MoveCandidate>> = HashMap::new();
    let mut additions: Vec<MoveCandidate> = Vec::new();
    for (dels, adds) in per_file {
        for del in dels {
            deletions.entry(del.key.clone()).or_default().push_back(del);
        }
        additions.extend(adds);
    }

    // Perform strict 1-to-1 pairing between deletion candidates and addition candidates.
    for add in additions {
        if let Some(queue) = deletions.get_mut(&add.key) {
            if let Some(del) = queue.pop_front() {
                let del_reason = format!("moved to {}:{}", add.display_path, add.first_changed_line);
                let add_reason = format!("moved from {}:{}", del.display_path, del.first_changed_line);

                let del_hunk = &mut files[del.file_idx].hunks[del.hunk_idx];
                del_hunk.classification = HunkClassification::Moved;
                del_hunk.classification_reason = Some(del_reason);

                let add_hunk = &mut files[add.file_idx].hunks[add.hunk_idx];
                add_hunk.classification = HunkClassification::Moved;
                add_hunk.classification_reason = Some(add_reason);
            }
        }
    }
}
