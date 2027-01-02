use std::collections::BTreeMap;

use std::fmt::Write as _;

use super::{
    eval_arith_value, eval_integer_value, parse_array_tokens, parse_array_words,
    split_indexed_tagged_token, split_storage_words, token_needs_indexed_split,
    unquote_storage_value,
};
use crate::executor::glob::{pathname_expand_word, PathnameExpansion};
use crate::executor::markers::STORAGE_WORD_PREFIX;
use crate::executor::markers::STORAGE_WORD_PREFIX_STR;

/// GNU arrayfunc.c quote_array_assignment_chars (arrayfunc.c:1107+) marks
/// `[subscript]=value` / `[subscript]+=value` compound words W_NOGLOB: they
/// are assignment words, never pathname-expanded (niubash #121:
/// `declare -a a=([0]=nope-*)` keeps the literal element under nullglob).
fn token_is_subscript_assignment(unquoted_token: &str) -> bool {
    if let Some((left, _)) = unquoted_token.split_once('=') {
        if array_assignment_has_subscript(left) {
            return true;
        }
    }
    if let Some((left, _)) = unquoted_token.split_once("+=") {
        if array_assignment_has_subscript(left) {
            return true;
        }
    }
    false
}

/// How `[sub]` on an indexed compound element resolves (GNU
/// arrayfunc.c:753-809 assign_compound_array_list, rubash#635): a plain
/// index, a non-subscript bare word, or an out-of-range negative that must
/// break the scan with the elements written so far (any_failed).
/// A `[]` empty header keeps its historical append-next meaning here;
/// GNU's err_badarraysub for it is a separate concern, deliberately
/// untouched.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::builtins) enum ArrayAssignmentIndex {
    Index(usize),
    NoHeader,
    NegativeOutOfRange,
}

/// GNU assign_compound_array_list (arrayfunc.c:700+). `Err(pattern)`
/// reports a failglob pathname-expansion failure on one element word —
/// expand_compound_array_assignment (arrayfunc.c:557) aborts the operand
/// before bind, so `declare -a g=(zzz-*)` leaves g unset.
pub(in crate::builtins) fn append_array_value(
    current: &str,
    value: &str,
    integer: bool,
    env_vars: &crate::shell::var_table::VarTable,
    bad_subscript: &mut Option<String>,
) -> Result<String, String> {
    let mut entries = indexed_array_entries(current);
    let mut next_index = entries
        .keys()
        .next_back()
        .map(|index| index + 1)
        .unwrap_or(0);
    let scalar_append = !value.starts_with('(');

    let ifs = env_vars.get("IFS").map(String::as_str);
    let mut cached_cwd: Option<std::path::PathBuf> = None;
    for token in parse_array_tokens(value).into_iter().flat_map(|token| {
        if token_needs_indexed_split(&token) {
            split_indexed_tagged_token(&token, ifs)
        } else {
            vec![token]
        }
    }) {
        // GNU arrayfunc.c:753 assign_compound_array_list: only words with
        // the W_ASSIGNMENT flag (set during parsing) are checked for
        // [subscript]=value form. Words produced by field-splitting an
        // expanded parameter (tagged with ARRAY_FIELD_SPLIT_MARKER \x10)
        // are stored as bare elements even if they look like [2]=2]
        // (array19.sub: declare -a var=($value) with value containing
        // "[2]=2]" stores [3]="[2]=2]", not [2]="2]").
        let from_field_split =
            token.starts_with(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER);
        let token = token
            .strip_prefix(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER)
            .unwrap_or(&token);
        // GNU arrayfunc.c assign_compound_array_list: the raw compound word
        // keeps its quote characters, but [subscript]=value detection must
        // see through outer quotes (array19.sub: "0)]=1" is a bare element,
        // not a [0)]= assignment; "[2]=2]" IS a [2]= assignment).
        let unquoted_token = unquote_storage_value(token);
        // GNU arrayfunc.c:557 expand_compound_array_assignment runs the real
        // pathname expansion on every element word that is not an
        // assignment word (W_NOGLOB): nullglob removes unmatched words,
        // failglob aborts the assignment, slash-bearing patterns match
        // path components (niubash #121). The element text was re-parsed
        // (arrayfunc.c:574), so raw parse tokens get their quote operators
        // re-encoded into the glob engine's escape model before globbing
        // (`declare -a x=("dir"/*.txt)` stores the matches); field-split
        // products carry quotes as DATA and skip the re-encoding.
        // Scalar appends (`name+=word`, no parens) skip the glob branch
        // and both [subscript] operator arms below: GNU binds the word to
        // element 0 verbatim (see the executor-side append_array_value;
        // assign_compound_array_list runs only for parenthesized values).
        if !scalar_append && (from_field_split || !token_is_subscript_assignment(&unquoted_token)) {
            let may_glob = if from_field_split {
                unquoted_token
                    .bytes()
                    .any(|b| matches!(b, b'*' | b'?' | b'[' | b'('))
            } else {
                token
                    .bytes()
                    .any(|b| matches!(b, b'*' | b'?' | b'[' | b'('))
            };
            if may_glob {
                let glob_word = if from_field_split {
                    // A field-split product's quote characters are storage
                    // serialization DATA, so the glob gate must run on the
                    // DEQUOTED field (the executor-side marker arm in
                    // executor/arrays.rs does the same
                    // unquote_storage_value-then-glob): GNU glob_expand_word_
                    // list (subst.c:13264) globs the expanded word AFTER quote
                    // removal, so `declare -a d=($x)` with x='*' stores the
                    // matches (rubash#377). Handing the raw quoted token to
                    // pathname_expand_word made every `\x10`-tagged field a
                    // literal (pathname_expand_word's leading-quote bail).
                    unquoted_token.to_string()
                } else {
                    crate::executor::glob::compound_element_glob_pattern(token)
                };
                let cwd =
                    cached_cwd.get_or_insert_with(|| crate::executor::glob::env_cwd_path(env_vars));
                match pathname_expand_word(&glob_word, env_vars, cwd, &[]) {
                    PathnameExpansion::Matches(matches) => {
                        for value in matches {
                            entries.insert(next_index, value);
                            next_index += 1;
                        }
                        continue;
                    }
                    PathnameExpansion::NoMatch => {}
                    PathnameExpansion::Fail(pattern) => return Err(pattern),
                }
            }
        }
        if !scalar_append && !from_field_split {
            if let Some((left, rhs)) = unquoted_token.split_once("+=") {
                match array_assignment_index(left, &entries) {
                    ArrayAssignmentIndex::NegativeOutOfRange => {
                        // GNU err_badarraysub + any_failed + break
                        // (arrayfunc.c:804-809, rubash#635): stop the scan
                        // with the elements written so far; the caller
                        // aborts the declaration from the recorded word.
                        *bad_subscript = Some(unquoted_token.clone());
                        break;
                    }
                    ArrayAssignmentIndex::NoHeader => {}
                    ArrayAssignmentIndex::Index(index) => {
                        let current = entries.get(&index).cloned().unwrap_or_default();
                        // GNU assign_compound_array_list (arrayfunc.c:839-842)
                        // stores the value text that the ONE expansion pass
                        // (expand_words_no_vars, arrayfunc.c:610) already
                        // dequoted; unquoted_token IS that post-removal text,
                        // so the split-out rhs is final and a second
                        // unquote_storage_value pass would re-read literal
                        // backslashes as escape syntax (rubash#288:
                        // `declare -a D=([0]='\[\e[33m\]Z')` stored
                        // `[e[33m]Z`). Only the CTLESC sentinel strip that
                        // dequote_string (subst.c:4807) performs after globbing
                        // remains.
                        let rhs = crate::executor::markers::dequote_ctlesc_pairs(rhs);
                        let value = if integer {
                            (eval_integer_value(&current, env_vars)
                                + eval_integer_value(&rhs, env_vars))
                            .to_string()
                        } else {
                            format!("{current}{rhs}")
                        };
                        entries.insert(index, value);
                        next_index = index + 1;
                        continue;
                    }
                }
                if array_assignment_has_subscript(left) {
                    continue;
                }
            }

            if let Some((left, rhs)) = unquoted_token.split_once('=') {
                // The left side may carry CTLESC protection from a
                // quote-serialized field (issue377 producer): dequote it
                // for the subscript parse (no-op when absent), so a
                // protected "[2]" still binds index 2.
                match array_assignment_index(
                    &crate::executor::markers::dequote_ctlesc_pairs(left),
                    &entries,
                ) {
                    ArrayAssignmentIndex::NegativeOutOfRange => {
                        // Same GNU break as the `+=` arm (rubash#635).
                        *bad_subscript = Some(crate::executor::markers::dequote_ctlesc_pairs(
                            &unquoted_token,
                        ));
                        break;
                    }
                    ArrayAssignmentIndex::NoHeader => {}
                    ArrayAssignmentIndex::Index(index) => {
                        // Same single-removal invariant as the `+=` arm above:
                        // unquoted_token already lost its quote syntax, the rhs
                        // is stored verbatim (arrayfunc.c:839-842 `val = w +
                        // len + 2`), and dequote_string's CTLESC strip
                        // (subst.c:4807) is the only remaining cleanup
                        // (`declare -a x=([0]="*y")` stores `*y`).
                        let stored = crate::executor::markers::dequote_ctlesc_pairs(rhs);
                        entries.insert(index, stored);
                        next_index = index + 1;
                        continue;
                    }
                }
                if array_assignment_has_subscript(left) {
                    continue;
                }
            }
        }

        // GNU keeps whitespace inside a quoted compound word as ONE element
        // for both quote families ('a b' and "a b" each store a single
        // element; only unquoted whitespace splits). The ANSI-C form is
        // the third quoting family: a whole-token `$'...'` is one quoted
        // word (parse.y read_token_word), and unquote_storage_value
        // decodes it to bytes whose whitespace (e.g. the \n in `$'d\ne'`,
        // the serialized form of a quoted element holding a newline) is
        // DATA. Missing it here re-split the decoded element at that
        // whitespace (rubash#1504: `local -a a=("$1")`, $1=$'d\ne',
        // stored two elements).
        let quoted_token = (token.starts_with('"') && token.ends_with('"'))
            || (token.starts_with('\'') && token.ends_with('\''))
            || (token.len() >= 3 && token.starts_with("$'") && token.ends_with('\''));
        let unquoted_command_substitution = unquoted_token.starts_with(STORAGE_WORD_PREFIX);
        let token = if unquoted_command_substitution {
            let stripped = unquoted_token
                .strip_prefix(STORAGE_WORD_PREFIX)
                .unwrap_or(&unquoted_token);
            if stripped.as_bytes().contains(&0x11) {
                crate::executor::markers::dequote_ctlesc_pairs(stripped)
            } else {
                stripped.to_string()
            }
        } else if unquoted_token.as_bytes().contains(&0x11) {
            // Same dequote_string strip for plain elements: quoted glob
            // metacharacters keep their data, never the \x11 sentinel.
            crate::executor::markers::dequote_ctlesc_pairs(&unquoted_token)
        } else {
            unquoted_token
        };
        if token.contains(char::is_whitespace) && (!quoted_token || unquoted_command_substitution) {
            for value in token.split_whitespace() {
                entries.insert(next_index, value.to_string());
                next_index += 1;
            }
            continue;
        }

        if scalar_append && !entries.is_empty() {
            let current = entries.get(&0).cloned().unwrap_or_default();
            let appended = if integer {
                (eval_integer_value(&current, env_vars) + eval_integer_value(&token, env_vars))
                    .to_string()
            } else {
                format!("{current}{token}")
            };
            entries.insert(0, appended);
        } else {
            entries.insert(next_index, token);
            next_index += 1;
        }
    }

    if integer {
        for element in entries.values_mut() {
            *element = eval_integer_value(element, env_vars).to_string();
        }
    }

    Ok(format_indexed_array_storage(entries))
}

pub(in crate::builtins) fn indexed_array_entries(value: &str) -> BTreeMap<usize, String> {
    if value.is_empty() || value == "()" {
        return BTreeMap::new();
    }
    if let Some(rendered) = value.strip_prefix(STORAGE_WORD_PREFIX) {
        if rendered == "()" {
            return BTreeMap::new();
        }
        return rendered_array_entries(rendered);
    }

    parse_array_words(value).into_iter().enumerate().collect()
}

fn rendered_array_entries(rendered: &str) -> BTreeMap<usize, String> {
    let inner = rendered
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
        .unwrap_or(rendered);
    let mut default_index = 0;
    split_storage_words(inner)
        .map(|part| {
            if let Some((left, right)) = part.split_once('=') {
                if let Some(index) = left
                    .strip_prefix('[')
                    .and_then(|value| value.strip_suffix(']'))
                    .and_then(|value| value.parse::<usize>().ok())
                {
                    default_index = index + 1;
                    return (index, super::decode_ansic_storage_value(right));
                }
            }
            let index = default_index;
            default_index += 1;
            (index, super::decode_ansic_storage_value(&part))
        })
        .collect()
}

pub(in crate::builtins) fn format_indexed_array_storage(
    entries: BTreeMap<usize, String>,
) -> String {
    let capacity =
        STORAGE_WORD_PREFIX_STR.len() + 2 + entries.values().map(|v| v.len() + 7).sum::<usize>();
    let mut rendered = String::with_capacity(capacity);
    rendered.push_str(STORAGE_WORD_PREFIX_STR);
    rendered.push('(');
    for (position, (index, value)) in entries.into_iter().enumerate() {
        if position > 0 {
            rendered.push(' ');
        }
        let _ = write!(rendered, "[{index}]=");
        if super::is_plain_printable(&value) {
            rendered.push('"');
            rendered.push_str(&value);
            rendered.push('"');
        } else {
            rendered.push_str(&super::quote_array_element_value(&value));
        }
    }
    rendered.push(')');
    rendered
}

/// Fold transient duplicate index segments before printing (rubash#616).
/// The element-write path appends one segment per write until the next
/// budget-seeded compaction, so a verbatim print would show `[i]=old ...
/// [i]=new` where GNU prints a single binding. Parsing already folds
/// (BTreeMap last-wins, same as every other reader); re-render only when
/// the segment count exceeds the distinct count, so canonical mirrors keep
/// printing byte-identical bytes to before.
/// A3-F1: the same verbatim path also prints sparse out-of-order mirrors
/// in insertion order (`a[5]=x; a[2]=y` -> `([5]="x" [2]="y")`), where
/// GNU array.c:948 array_to_assign walks the element list in ascending
/// index order. Re-render through the sorted BTreeMap exactly when the
/// verbatim segment order is not ascending, so in-order mirrors still
/// print byte-identical bytes.
pub(in crate::builtins) fn fold_indexed_storage_dupes(value: &str, rendered: &str) -> String {
    let entries = indexed_array_entries(value);
    let inner = rendered
        .strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
        .unwrap_or(rendered);
    if inner.is_empty() {
        return rendered.to_string();
    }
    let mut next_implicit = 0usize;
    let mut prev: Option<usize> = None;
    let mut ascending = true;
    for part in split_storage_words(inner) {
        let index = match part.split_once('=') {
            Some((left, _))
                if left
                    .strip_prefix('[')
                    .and_then(|head| head.strip_suffix(']'))
                    .and_then(|head| head.parse::<usize>().ok())
                    .is_some() =>
            {
                let index = left[1..left.len() - 1].parse::<usize>().unwrap_or(0);
                next_implicit = index + 1;
                index
            }
            _ => {
                let index = next_implicit;
                next_implicit += 1;
                index
            }
        };
        if let Some(prev_index) = prev {
            if index <= prev_index {
                ascending = false;
                break;
            }
        }
        prev = Some(index);
    }
    // niubash#1312 storage round 3: an element holding a registry-zone
    // char is serialized in the storage ansic form, an internal
    // representation that must not print verbatim; the display face
    // re-renders such mirrors through the display quoter, which decodes
    // the element back to the GNU form. Mirrors without zone chars keep
    // the byte-identical verbatim print.
    let holds_zone_char = entries.values().any(|value| {
        value
            .chars()
            .any(crate::executor::markers::is_marker_zone_char)
    });
    if split_storage_words(inner).count() > entries.len() || !ascending || holds_zone_char {
        // The re-render carries the storage prefix for store-shape
        // consistency, but print output never shows it (the verbatim path
        // above strips it) — GNU prints `([i]="v" ...)`.
        let folded = format_indexed_array_storage(entries);
        return folded
            .strip_prefix(STORAGE_WORD_PREFIX)
            .unwrap_or(&folded)
            .to_string();
    }
    // rubash#840 divergence 1: the stored mirror may still carry `E400 + c`
    // literal-char pairs for typed registry-zone data (`a=($'\uE314')`).
    // The display string is user-visible text, so the pair resolves to the
    // char itself here — a cell-side decode would violate the
    // transport-text parity the typed-read debug_assert checks.
    // rubash#3921: resolve ONLY pairs outside the raw-byte marker range.
    // A blanket decode turns `E400 E000 E400 E001` into a lone
    // U+E000+payload pair, and the flush's exactly-once decode folds it
    // to a NUL byte; keeping the pair lets the flush resolve it exactly
    // once to the literal char. Pairs outside the range (U+E314) must
    // still resolve here — the flush only decodes when U+E000 is
    // present, so an unresolved `E400 + E314` would print the
    // introducer verbatim.
    crate::executor::markers::decode_bare_sentinels_keep_raw_byte_pairs(rendered, &[])
}

fn array_assignment_index(left: &str, entries: &BTreeMap<usize, String>) -> ArrayAssignmentIndex {
    let Some(expression) = left
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
    else {
        // A `[` without its closer is not a subscript at all.
        return ArrayAssignmentIndex::NoHeader;
    };
    if expression.trim().is_empty() {
        return ArrayAssignmentIndex::Index(
            entries
                .keys()
                .next_back()
                .map(|index| index + 1)
                .unwrap_or(0),
        );
    }
    let index = eval_arith_value(expression);
    if index >= 0 {
        return usize::try_from(index)
            .map(ArrayAssignmentIndex::Index)
            .unwrap_or(ArrayAssignmentIndex::NoHeader);
    }
    let Some(max_index) = entries.keys().next_back().copied() else {
        return ArrayAssignmentIndex::NegativeOutOfRange;
    };
    let resolved = i128::try_from(max_index)
        .ok()
        .and_then(|max| max.checked_add(1))
        .and_then(|base| base.checked_add(index));
    match resolved.and_then(|value| usize::try_from(value).ok()) {
        Some(resolved) => ArrayAssignmentIndex::Index(resolved),
        // Still negative past the array start: GNU err_badarraysub +
        // any_failed + break (arrayfunc.c:804-809, rubash#635).
        None => ArrayAssignmentIndex::NegativeOutOfRange,
    }
}

fn array_assignment_has_subscript(left: &str) -> bool {
    // GNU arrayfunc.c:753 assign_compound_array_list: a word is a
    // [subscript]=value assignment only when it starts with `[`. A bare
    // value like `0)]=1` (array19.sub) contains `]` but is not a subscript
    // assignment.
    left.starts_with('[')
}
