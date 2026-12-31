mod helpers;
use helpers::*;

use std::borrow::Cow;
use std::fmt::Write as _;
use std::io;

use super::bare_diag_line;
use super::marks::{mark_typed, unmark_typed};
use super::names::valid_nameref_value;
use super::storage::{
    append_array_value, append_assoc_scalar_append_value, append_assoc_value,
    append_baseline_mirror, eval_integer_value, format_assoc_storage, format_indexed_array_storage,
    indexed_array_entries, is_noassign_bash_array, quote_assoc_storage_value,
};
use super::{
    ARRAY_VARS, ASSOC_128_VARS, ASSOC_VARS, COMPOUND_ASSIGNMENT_MARKER, DECLARED_UNSET_VARS,
    EXECUTION_FAILURE, EXECUTION_SUCCESS, INTEGER_VARS, NAMEREF_VARS, READONLY_VARS,
};
use crate::executor::arithmetic::eval_conditional_arith_value;
use crate::executor::builtin_diag::DiagKind;
use crate::executor::local_helpers::sync_shell_assignment_session_env;
use crate::executor::markers::STORAGE_WORD_PREFIX;

/// Per-operand record of the locale-funnel fires this assign pass
/// itself performs (rubash#3066/#3097). GNU declare runs
/// stupidly_hack_special_variables after EVERY variable it processes
/// (builtins/declare.def:1105); declare::execute owes that hack fire
/// exactly for the operands whose assign-phase fire was not already
/// playing the hack's role:
///
/// * a plain scalar bind fires once here and that fire IS the
///   declare-side hack (GNU's bind_variable_value does not fire on
///   its own) — no second fire is owed;
/// * a compound bind fires here for the pre-declaration assignment
///   (subst.c:8169's do_assignment hack, which the expanded compound
///   word runs before the builtin sees it) — the declare hack is
///   still owed on top;
/// * operands with no assign-phase fire at all (attribute-only
///   conversions, element binds) are owed the hack outright.
///
/// Keyed by operand INDEX, not name: GNU's loop is per operand, so
/// two operands naming the same variable are adjudicated separately.
#[derive(Default)]
pub(super) struct LocaleFunnelRecord {
    pub(super) fired: std::collections::HashSet<usize>,
    pub(super) compound: std::collections::HashSet<usize>,
}

impl LocaleFunnelRecord {
    fn note(&mut self, operand_index: usize, compound: bool) {
        self.fired.insert(operand_index);
        if compound {
            self.compound.insert(operand_index);
        }
    }
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(super) fn assign_declare_names(
    _command_name: &str,
    names: &[&str],
    variables: &mut crate::shell::var_table::VarTable,
    frame_locals: &[String],
    nameref: bool,
    in_function: bool,
    force_global: bool,
    array: bool,
    assoc: bool,
    integer: bool,
    mark_unset_declarations: bool,
    deleted_names: &mut std::collections::HashSet<String>,
    diag: &mut crate::executor::builtin_diag::Diag<'_>,
    prolog: &crate::executor::builtin_diag::PrologParts,
    oob_word: &mut Option<String>,
    written_hints: &mut super::WrittenOperandHints,
    locale_funnel: &mut LocaleFunnelRecord,
) -> io::Result<i32> {
    let mut status = EXECUTION_SUCCESS;
    // GNU variables.c:5760 { "BASH_COMPAT", sv_shcompat }: a declare-family
    // operand rebinding BASH_COMPAT re-syncs the compatNN shopt flags (the
    // declare path writes VarTable directly, bypassing bind_variable's
    // hook). The hook runs on every rebinding — even a value-identical one
    // (verified oracle: repeated `declare BASH_COMPAT=99` re-reports).
    let binds_bashcompat = names
        .iter()
        .any(|name| crate::builtins::shopt::binds_bashcompat_operand(name));
    for (current_index, &name) in names.iter().enumerate() {
        // The enumerate index is taken before any `continue` below so
        // every operand keeps its own index for the LocaleFunnelRecord.
        let Some((var_name, value)) = name.split_once('=') else {
            // GNU declare.def: a "name[subscript]" operand without '=' is a
            // declaration with a size hint; the subscript is discarded and
            // the variable is recorded under the bare name ("declare -a
            // b[256]" then prints as "declare -a b"). declare.def:605 sets
            // making_array_special for ANY subscripted operand and 959-962
            // converts the variable to an indexed array even without -a, so
            // "declare -r c[100]" lists as "declare -ar c" (array.tests:62).
            let stripped = name.strip_suffix('+').unwrap_or(name);
            let bare = declare_indexed_element(stripped)
                .map(|(base, _)| base)
                .unwrap_or(stripped);
            if bare != stripped && !variables.is_marked(ASSOC_VARS, bare) {
                mark_typed(variables, ARRAY_VARS, bare);
            }
            // GNU declare.def -> get_universal_initial_value / assocconvert:
            // converting an existing scalar to an associative array moves
            // the value into element "0" (assoc.tests: assoc=assoc;
            // declare -A assoc then prints [0]="assoc" and ${assoc[@]}).
            if variables.is_marked(ASSOC_VARS, bare) {
                if let Some(current) = variables.get(bare).cloned() {
                    let is_array_storage = current.starts_with(STORAGE_WORD_PREFIX)
                        || (current.starts_with('(') && current.ends_with(')'));
                    if !current.is_empty() && !is_array_storage {
                        let converted =
                            super::storage::format_assoc_storage(vec![("0".to_string(), current)]);
                        variables.insert(bare.to_string(), converted);
                    }
                }
            }
            // GNU declare.def:810-823: att_invisible is (re)set only when the
            // create path's bind_variable actually returns a variable. A
            // visible empty-cell nameref makes that bind return NULL
            // (variables.c:3061-3069), so the operand is skipped without
            // touching visibility; only a truly absent name gets marked
            // declared-unset here.
            if mark_unset_declarations
                && !variables.contains_key(bare)
                && !variables.is_marked(NAMEREF_VARS, bare)
            {
                mark_typed(variables, DECLARED_UNSET_VARS, bare);
            }
            continue;
        };
        let (raw_target, append_elem) = var_name
            .strip_suffix('+')
            .map(|base| (base, true))
            .unwrap_or((var_name, false));
        // GNU subst.c:13084 expand_declaration_argument performs an unquoted
        // compound list (parser CA-marked) as a separate assignment before
        // the builtin sees the operand, and subst.c:3599-3605 rejects a list
        // to a subscripted member ("cannot assign list to array member");
        // the word is then truncated to the bare name[sub], so the array is
        // only declared and no element is assigned (array.tests:
        // declare -a e[10]=(test) leaves "declare -a e").
        if value.starts_with(COMPOUND_ASSIGNMENT_MARKER) && raw_target.contains('[') {
            let (base, _) = declare_indexed_element(raw_target).unwrap_or((raw_target, ""));
            // GNU expand_compound_array_assignment (arrayfunc.c:557) expands
            // the list's element words BEFORE the assignment is rejected:
            // under failglob an unmatched element reports `no match:` and the
            // operand never reaches the member check, leaving the variable
            // unset (`declare -a e[10]=(zzz-*)` -> `declare: e: not found`).
            // Under nullglob the (possibly emptied) list still fails the
            // member check below.
            let list = value
                .strip_prefix(COMPOUND_ASSIGNMENT_MARKER)
                .unwrap_or(value);
            let expanded_value = expand_compound_array_value(list, variables);
            if let Err(pattern) =
                append_array_value("()", &expanded_value, integer, variables, oob_word)
            {
                bare_diag_line(diag, prolog, variables, &format!("no match: {pattern}"));
                status = EXECUTION_FAILURE;
                deleted_names.insert(raw_target.to_string());
                continue;
            }
            // GNU err_badarraysub + any_failed (arrayfunc.c:804-809,
            // rubash#635): an out-of-range subscript stops the whole
            // declaration; the word travels up for the fatal diagnostic.
            if oob_word.is_some() {
                return Ok(EXECUTION_FAILURE);
            }
            bare_diag_line(
                diag,
                prolog,
                variables,
                &format!("{raw_target}: cannot assign list to array member"),
            );
            status = EXECUTION_FAILURE;
            if !assoc && !variables.is_marked(ASSOC_VARS, base) {
                mark_typed(variables, ARRAY_VARS, base);
            }
            if mark_unset_declarations && !variables.contains_key(base) {
                mark_typed(variables, DECLARED_UNSET_VARS, base);
            }
            continue;
        }
        if let Some((base, index_expression)) = declare_indexed_element(raw_target) {
            // GNU declare.def:927/935-948: a parenthesized value on a
            // subscript operand is a COMPOUND assignment on the whole
            // variable — the subscript is discarded — only when
            // creating_array (an -a/-A flag on this command) holds
            // (`declare -a a[1]='(var)' -> [0]="var"; `declare -A
            // c[k]='(v1 v2)' -> [v1]="v2"). Otherwise it is a literal
            // element value; a fresh variable without an array flag also
            // gets the deprecated-compound warning
            // (`declare a[1]='(var)' -> [1]="(var)" + warning).
            let paren_value = !append_elem && value.starts_with('(') && value.ends_with(')');
            if paren_value && (array || assoc) {
                let expanded_value = expand_compound_array_value(value, variables);
                if assoc || variables.is_marked(ASSOC_VARS, base) {
                    if let Some(bare) = assoc_bare_element(&expanded_value) {
                        diag.free(format_args!(
                            "{base}: {bare}: must use subscript when assigning associative array"
                        ));
                        status = EXECUTION_FAILURE;
                        continue;
                    }
                    let current = variables
                        .get(base)
                        .cloned()
                        .unwrap_or_else(|| "()".to_string());
                    let appended =
                        append_assoc_value(&current, &expanded_value, integer, variables);
                    variables.insert(base.to_string(), appended);
                    mark_typed(variables, ASSOC_VARS, base);
                } else {
                    match append_array_value("()", &expanded_value, integer, variables, oob_word) {
                        Ok(storage) => {
                            variables.insert(base.to_string(), storage);
                            mark_typed(variables, ARRAY_VARS, base);
                        }
                        Err(pattern) => {
                            bare_diag_line(
                                diag,
                                prolog,
                                variables,
                                &format!("no match: {pattern}"),
                            );
                            status = EXECUTION_FAILURE;
                            deleted_names.insert(raw_target.to_string());
                        }
                    }
                    if oob_word.is_some() {
                        return Ok(EXECUTION_FAILURE);
                    }
                }
                unmark_typed(variables, DECLARED_UNSET_VARS, base);
                continue;
            }
            if paren_value
                && !variables.is_marked(ARRAY_VARS, base)
                && !variables.is_marked(ASSOC_VARS, base)
                && !variables.get(base).is_some_and(|v| {
                    v.starts_with(STORAGE_WORD_PREFIX) || (v.starts_with('(') && v.ends_with(')'))
                })
            {
                bare_diag_line(
                    diag,
                    prolog,
                    variables,
                    &format!("warning: {name}: quoted compound array assignment deprecated"),
                );
            }
            if assoc || variables.is_marked(ASSOC_VARS, base) {
                if index_expression.is_empty() {
                    // `name[]=value` on an assoc target: the declare.rs
                    // empty-subscript gate already printed err_badarraysub;
                    // GNU still ran making_array_special /
                    // convert_var_to_assoc and VSETATTR before
                    // assign_array_element rejected the empty subscript
                    // (declare.def:988-1011 -> arrayfunc.c:1422
                    // array_variable_name), leaving `a` bound as an assoc.
                    if !variables.is_marked(ASSOC_VARS, base) {
                        mark_typed(variables, ASSOC_VARS, base);
                        if variables.contains_key(base) {
                            if !variables.is_marked(DECLARED_UNSET_VARS, base) {
                                // convert_var_to_assoc: an existing scalar
                                // value — empty included — moves into
                                // element "0" (the same conversion the
                                // valueless `declare -A` operand performs
                                // above; `a=; declare -A 'a[]=x'` leaves
                                // `declare -A a=([0]="" )`).
                                let current = variables.get(base).cloned().unwrap_or_default();
                                let is_storage = current.starts_with('(') && current.ends_with(')');
                                if !is_storage {
                                    variables.insert(
                                        base.to_string(),
                                        format_assoc_storage(vec![("0".to_string(), current)]),
                                    );
                                }
                            }
                        } else if !variables.is_marked(DECLARED_UNSET_VARS, base) {
                            if in_function {
                                // Function-scope creation is
                                // attribute-only: `f() { declare 'a[]=x';
                                // declare -p a; }` prints `declare -a a`
                                // where the global form prints
                                // `declare -a a=()` (make_local_variable
                                // binds no cell before the element
                                // assignment fails).
                                mark_typed(variables, DECLARED_UNSET_VARS, base);
                            } else {
                                variables
                                    .insert(base.to_string(), format_assoc_storage(Vec::new()));
                            }
                        }
                    }
                    status = EXECUTION_FAILURE;
                    continue;
                }
                if variables.is_marked(READONLY_VARS, base) {
                    diag.error(DiagKind::Readonly(base.to_string()));
                    status = EXECUTION_FAILURE;
                } else {
                    // The executor pre-resolved the operand under
                    // ExpandedOnce rules and marker-encoded the key so a
                    // `]`/`=`/whitespace inside it cannot corrupt this
                    // re-parse; decode it and re-quote for the compound
                    // element text.
                    let key: Cow<'_, str> =
                        match crate::executor::arithmetic::decode_arithmetic_assoc_key(
                            index_expression,
                        ) {
                            Some(decoded) => Cow::Owned(decoded),
                            None => Cow::Borrowed(index_expression),
                        };
                    // rubash#1400: the bind converts through the
                    // variable's own case attribute, set by an earlier
                    // declare (`declare -uA h; declare h[k]=abc`
                    // stores ABC) — the attrs.rs pass only converts
                    // for attributes this command itself sets.
                    let converted = declare_case_convert_cow(value, variables, base);
                    // O(1) in-place append fast path (rubash#618): when `base`
                    // is already a marked canonical `(...)` associative array
                    // under the compaction threshold and neither key nor value
                    // carries control/marker bytes, append `[k]=v` right before
                    // the closing `)` instead of re-parsing the whole array.
                    let can_fast_append = variables.is_marked(ASSOC_VARS, base)
                        && !variables.is_marked(DECLARED_UNSET_VARS, base)
                        && key.bytes().all(|b| b >= 0x20)
                        && converted.bytes().all(|b| b >= 0x20)
                        && variables.get(base).is_some_and(|s| {
                            s.len() >= 2
                                && s.len() < 131_072
                                && s.starts_with('(')
                                && s.ends_with(')')
                                && (s.len() == 2 || s.as_bytes()[1] == b'[')
                        });
                    if can_fast_append {
                        let stored_val: Cow<'_, str> = if integer {
                            if parse_plain_decimal_i64(&converted).is_some() {
                                converted
                            } else {
                                Cow::Owned(
                                    eval_conditional_arith_value(&converted, variables)
                                        .unwrap_or(0)
                                        .to_string(),
                                )
                            }
                        } else {
                            converted
                        };
                        let qkey = super::storage::quote_assoc_key(&key);
                        let qval = quote_assoc_storage_value(&stored_val);
                        if let Some(storage) = variables.get_mut(base) {
                            storage.pop();
                            if storage.len() > 1 {
                                storage.push(' ');
                            }
                            storage.push('[');
                            storage.push_str(&qkey);
                            storage.push_str("]=");
                            storage.push_str(&qval);
                            storage.push(')');
                        }
                    } else {
                        let current = match variables.get(base) {
                            Some(raw)
                                if (!in_function || force_global)
                                    && !variables.is_marked(ASSOC_VARS, base)
                                    && !variables.is_marked(ARRAY_VARS, base)
                                    && !variables.is_marked(DECLARED_UNSET_VARS, base)
                                    && !raw.starts_with(STORAGE_WORD_PREFIX) =>
                            {
                                // GNU arrayfunc.c:111 convert_var_to_assoc: at global
                                // scope an existing scalar moves into key "0" before
                                // the subscript element assignment runs (rubash#4681).
                                format_assoc_storage(vec![("0".to_string(), raw.clone())])
                            }
                            Some(raw) => raw.clone(),
                            None => "()".to_string(),
                        };
                        let element = format!(
                            "([{}]={})",
                            super::storage::quote_assoc_key(&key),
                            quote_assoc_storage_value(&converted)
                        );
                        let appended = append_assoc_value(&current, &element, integer, variables);
                        variables.insert(base.to_string(), appended);
                        mark_typed(variables, ASSOC_VARS, base);
                        if variables.is_marked(DECLARED_UNSET_VARS, base) {
                            unmark_typed(variables, DECLARED_UNSET_VARS, base);
                        }
                    }
                }
                continue;
            }
            if !assoc {
                // GNU declare.def:927: if the operand has a subscript, the
                // array already exists, and creating_array==0 (no -a/-A
                // flag), it is a simple_array_assign — the value (even if
                // parenthesized) is assigned as a STRING to the element,
                // not parsed as a compound assignment. This is why
                // `declare foo[1]='(4 5 6)'` stores "(4 5 6)" at index 1
                // when foo already exists without -a, while `declare -a
                // e[10]='(test)'` (with -a, creating_array=1) discards the
                // subscript and stores [0]="test".
                // GNU arrayfunc.c:464-475 find_or_make_array_variable: an
                // element assignment that lands on a nameref (declare a=v
                // where a -> b -> a[1] rewrites the operand to a[1]=v)
                // removes the attribute with a warning and drops the cell --
                // it never becomes element 0 (nameref15.sub).
                if variables.is_marked(NAMEREF_VARS, base) {
                    bare_diag_line(
                        diag,
                        prolog,
                        variables,
                        &format!("warning: {base}: removing nameref attribute"),
                    );
                    unmark_typed(variables, NAMEREF_VARS, base);
                    // Removing the cell entirely keeps the scalar-to-array
                    // conversion below from seeding it at element 0.
                    variables.remove(base);
                }
                // GNU make_new_array_variable creates an indexed array
                // with no elements; only convert_var_to_array (an existing
                // scalar promoted by the declare operand) lands the scalar
                // in [0] (array.tests: m=; declare -a m[10]=v keeps
                // [0]=""). Parsing "" as one empty word materialized a
                // phantom [0]="" element in every freshly created array.
                // The snapshot is taken before the subscript resolves
                // because GNU assign_array_element (arrayfunc.c:382-390)
                // wraps a negative subscript against the array's CURRENT
                // maximum index — the same entries the bind below writes,
                // including elements bound by earlier operands of this
                // same command.
                let evaluated_index = if index_expression.is_empty() {
                    // `name[]=value` reaches here only through the
                    // declare.rs empty-subscript gate, which already
                    // printed err_badarraysub; like the sentinel arm
                    // below the element assignment fails AFTER the
                    // variable was created/converted and flagged
                    // (declare.def:988-1011 -> arrayfunc.c:1422
                    // array_variable_name rejects `ni <= ind + 1`).
                    None
                } else if let Some(idx) = parse_plain_nonneg_decimal_usize(index_expression) {
                    Some(idx as i128)
                } else if index_expression.trim().is_empty() {
                    Some(0)
                } else if index_expression == crate::executor::types::FAILED_SUBSCRIPT_SENTINEL {
                    // The executor's subscript pass already evaluated this
                    // subscript and printed the diagnostic (declare.def:
                    // assign_error after assign_array_element fails).
                    None
                } else {
                    {
                        // GNU arrayfunc.c:1373-1377 array_expand_index
                        // clears this_command_name around evalexp
                        // (rubash#3295).
                        let _arith_label =
                            crate::executor::arithmetic::arith_eval_label_scope(None);
                        eval_conditional_arith_value(index_expression, variables)
                    }
                };
                // O(1) in-place fast path for non-append writes to an already
                // marked indexed array storage string (rubash#616): avoids
                // parsing and re-rendering the full BTreeMap on every element.
                if !append_elem {
                    if let Some(index) = evaluated_index
                        .filter(|&v| v >= 0)
                        .and_then(|v| usize::try_from(v).ok())
                    {
                        let prefix_len = STORAGE_WORD_PREFIX.len_utf8();
                        let can_fast_indexed = variables.is_marked(ARRAY_VARS, base)
                            && variables.get(base).is_some_and(|s| {
                                s.starts_with(STORAGE_WORD_PREFIX)
                                    && s.len() >= prefix_len + 2
                                    && s.len() < 131_072
                                    && s.as_bytes()[prefix_len] == b'('
                                    && s.ends_with(')')
                            });
                        if can_fast_indexed {
                            let element = declare_case_convert_cow(value, variables, base);
                            let quoted = super::storage::quote_array_element_value(&element);
                            if let Some(storage) = variables.get_mut(base) {
                                if storage.len() == prefix_len + 2 {
                                    storage.pop();
                                    let _ = write!(storage, "[{index}]={quoted})");
                                } else {
                                    // Fast in-place overwrite when storage holds a
                                    // single whitespace-free segment at `index`
                                    // (e.g. `declare a[0]=$i` in a loop).
                                    let inner = &storage[prefix_len + 1..storage.len() - 1];
                                    let mut overwrite_pos = None;
                                    if let Some(after_bracket) = inner.strip_prefix('[') {
                                        if let Some((idx_str, rest)) =
                                            after_bracket.split_once("]=")
                                        {
                                            if idx_str.parse::<usize>().ok() == Some(index)
                                                && !rest.bytes().any(|b| b.is_ascii_whitespace())
                                            {
                                                overwrite_pos =
                                                    Some(prefix_len + 1 + 1 + idx_str.len() + 2);
                                            }
                                        }
                                    }
                                    if let Some(pos) = overwrite_pos {
                                        storage.truncate(pos);
                                        storage.push_str(&quoted);
                                        storage.push(')');
                                    } else {
                                        storage.pop();
                                        let _ = write!(storage, " [{index}]={quoted})");
                                    }
                                }
                            }
                            continue;
                        }
                    }
                }
                let mut entries = match variables.get(base) {
                    Some(current) if current.starts_with(STORAGE_WORD_PREFIX) => {
                        indexed_array_entries(current)
                    }
                    Some(current)
                        if !current.is_empty() || !variables.is_marked(ARRAY_VARS, base) =>
                    {
                        indexed_array_entries(current)
                    }
                    _ => Default::default(),
                };
                let index = match evaluated_index {
                    Some(value) if value >= 0 => usize::try_from(value).ok(),
                    Some(value) => {
                        // GNU arrayfunc.c:382-390 (assign_array_element):
                        // ind < 0 wraps with ind = array_max_index + 1 +
                        // ind; if it is STILL negative, err_badarraysub
                        // (error.c:440-443) reports the WRITTEN
                        // name[subscript] and this operand fails while the
                        // remaining operands still bind. A scalar counts
                        // as a one-element array (its value sits at index
                        // 0 in the snapshot above); an empty or unset
                        // array has no maximum and always fails.
                        let wrapped = entries
                            .keys()
                            .max()
                            .and_then(|max| usize::try_from(*max as i128 + 1 + value).ok());
                        if wrapped.is_none() {
                            let word = written_element_word(name, written_hints);
                            bare_diag_line(
                                diag,
                                prolog,
                                variables,
                                &format!("{word}: bad array subscript"),
                            );
                        }
                        wrapped
                    }
                    None => None,
                };
                if let Some(index) = index {
                    // GNU bind_array_element: appends through a nameref land
                    // on the referenced element, arithmetically when the
                    // referenced array carries the integer attribute
                    // (nameref23.sub: declare -ai a; a[0]=4; declare -n
                    // b='a[0]'; declare b+=1 bumps a[0] to 5).
                    let element = if append_elem {
                        let current_element = entries.get(&index).cloned().unwrap_or_default();
                        if integer || variables.is_marked(INTEGER_VARS, base) {
                            let left = eval_conditional_arith_value(&current_element, variables)
                                .unwrap_or(0);
                            let right = eval_conditional_arith_value(value, variables).unwrap_or(0);
                            (left + right).to_string()
                        } else {
                            format!("{current_element}{value}")
                        }
                    } else {
                        value.to_string()
                    };
                    // rubash#1400: same bind-time case conversion as
                    // the assoc branch (`declare -u a; declare
                    // a[0]=abc` stores ABC).
                    let element = declare_case_convert(&element, variables, base);
                    entries.insert(index, element);
                    variables.insert(base.to_string(), format_indexed_array_storage(entries));
                    mark_typed(variables, ARRAY_VARS, base);
                    continue;
                }
                // GNU declare.def:988-1011: VSETATTR applied the flags and
                // the operand's `name[subscript]` made the variable an
                // indexed array (making_array_special, declare.def:605 ->
                // convert_var_to_array at 961) BEFORE assign_array_element
                // evaluated the subscript — a bad subscript leaves the
                // variable bound with its attributes (`declare -i
                // a[$bad]=42` -> `declare -ai a=()`; an already
                // declared-but-unset target keeps its null cell ->
                // `declare -ai a`).
                if !variables.is_marked(ASSOC_VARS, base) {
                    mark_typed(variables, ARRAY_VARS, base);
                    if variables.contains_key(base)
                        && !variables.is_marked(DECLARED_UNSET_VARS, base)
                    {
                        // convert_var_to_array on an existing scalar
                        // promotes the scalar to element [0] — rewrite
                        // the mirror in storage form so it carries the
                        // promoted element; leaving the bare scalar
                        // string under an ARRAY mark desyncs the typed
                        // cell (which promotes the same way) from the
                        // mirror on the executor's post-command sync. A
                        // declared-but-unset variable has no value to
                        // promote and stays cell-less, like GNU.
                        let current = variables.get(base).cloned().unwrap_or_default();
                        if !current.starts_with(STORAGE_WORD_PREFIX) {
                            variables
                                .insert(base.to_string(), format_indexed_array_storage(entries));
                        }
                    } else if !variables.is_marked(DECLARED_UNSET_VARS, base) {
                        if in_function {
                            // Function-scope creation is attribute-only
                            // (see the assoc arm above): `f() { local
                            // 'a[]=x'; declare -p a; }` -> `declare -a a`.
                            mark_typed(variables, DECLARED_UNSET_VARS, base);
                        } else {
                            variables.insert(
                                base.to_string(),
                                format_indexed_array_storage(Default::default()),
                            );
                        }
                    }
                }
                status = EXECUTION_FAILURE;
                continue;
            }
        }
        let (var_name, append) = var_name
            .strip_suffix('+')
            .map(|base| (base, true))
            .unwrap_or((var_name, false));
        // GNU declare.def:806-825 -> variables.c bind_variable_internal: a
        // `name=value` operand naming a nameref with an unresolvable (empty)
        // cell resolves to NULL through find_variable_nameref, so it takes
        // the created_var path whose bind_variable(name, NULL, ASS_FORCE)
        // materializes the variable BEFORE the assignment is attempted. For
        // an invisible nameref the variables.c:3074-3081 first clause clears
        // att_invisible (declare.def:821-822 re-sets it only when offset==0),
        // so a later readonly failure leaves a VISIBLE empty-cell nameref.
        // For an already-visible nameref the variables.c:3061-3069
        // global-table clause resolves the chain, finds nothing, returns
        // NULL, and declare.def:816 silently skips the operand
        // (nameref17.sub: `typeset foo1=bar` errors but materializes foo1;
        // a later `typeset foo1=bar2` is a silent no-op).
        if !append
            && !var_name.contains('[')
            && variables.is_marked(NAMEREF_VARS, var_name)
            && variables.get(var_name).is_none_or(|cell| cell.is_empty())
        {
            if variables.is_marked(DECLARED_UNSET_VARS, var_name) {
                if variables.is_marked(DECLARED_UNSET_VARS, var_name) {
                    unmark_typed(variables, DECLARED_UNSET_VARS, var_name);
                }
            } else if !in_function {
                continue;
            }
        }
        let base_name = var_name.split('[').next().unwrap_or(var_name);
        if is_noassign_bash_array(base_name)
            && !variables.is_marked(crate::executor::UNSET_DYNAMIC_VARS, base_name)
        {
            continue;
        }
        if variables.is_marked(READONLY_VARS, var_name) {
            // GNU declare.def:881-890: ASSIGN_DISALLOWED assignments fail via
            // sh_readonly (bare `name: readonly variable`). Scalar operands
            // fail earlier through the builtin_error path, which keeps the
            // `declare:` command prefix.
            if value.starts_with(COMPOUND_ASSIGNMENT_MARKER) {
                diag.err_readonly(&prolog.build(variables).render(), var_name);
            } else {
                diag.error(DiagKind::Readonly(var_name.to_string()));
            }
            status = EXECUTION_FAILURE;
            continue;
        }
        // GNU variables.c bind_variable_internal (the invisible-nameref
        // first clause + the visible-nameref cell validation): an
        // assignment whose target is a nameref without a usable cell
        // validates the value as a nameref value; an invalid one reports
        // sh_invalidid (`` `value': not a valid identifier ``) and leaves
        // the nameref valueless (nameref12/nameref13.sub:
        // typeset -n foo; typeset foo=12345). This is the assignment path —
        // the `invalid variable name for name reference` wording belongs to
        // declare.def's `-n name=value` declaration-time check only.
        if variables.is_marked(NAMEREF_VARS, var_name) {
            let current = variables.get(var_name).cloned().unwrap_or_default();
            if !append && !valid_nameref_value(&current) {
                // B12: bind_variable_value validates the *converted* value.
                // Integer conversion always produces a decimal, which cannot
                // name a variable. Keep the original spelling for the error.
                let valid_target = valid_nameref_value(value);
                if !valid_target || integer {
                    // GNU declare.def:849-854: inside a function,
                    // declare_transform_name keeps the same-context local
                    // nameref as VAR (an empty cell fails
                    // nameref_transform_name's valid_nameref_value check), so
                    // the invalid value is rejected by the operand-level
                    // nameref check -- `invalid variable name for name
                    // reference` -- and the variable survives (nameref13.sub:
                    // `typeset -n foo; typeset foo=12345` keeps foo).
                    let local = frame_locals.iter().any(|name| name == var_name);
                    if valid_target {
                        diag.free(format_args!(
                            "{value}: expands to invalid variable name for name reference"
                        ));
                    } else if local {
                        diag.free(format_args!(
                            "`{value}': invalid variable name for name reference"
                        ));
                    } else {
                        diag.error(DiagKind::InvalidId(value.to_string()));
                    }
                    status = EXECUTION_FAILURE;
                    if local {
                        continue;
                    }
                    // GNU declare.def:1031-1034: when the variable was
                    // created by THIS declare invocation — an unusable-cell
                    // nameref reads as not-found to find_variable, so the
                    // declare path created it fresh (created_var) — a failed
                    // ASS_NAMEREF bind deletes the variable outright
                    // (nameref12.sub: `declare -n x; declare x=42` leaves x
                    // fully gone, not valueless).
                    variables.remove(var_name);
                    deleted_names.insert(var_name.to_string());
                    for marker in [
                        NAMEREF_VARS,
                        DECLARED_UNSET_VARS,
                        INTEGER_VARS,
                        ARRAY_VARS,
                        ASSOC_VARS,
                        ASSOC_128_VARS,
                        READONLY_VARS,
                    ] {
                        unmark_typed(variables, marker, var_name);
                    }
                    continue;
                }
                variables.insert(var_name.to_string(), value.to_string());
                // rubash#1531: same bind hook as the scalar path below —
                // gated names (locale family) must reach the process-env
                // mirror on a declare bind too.
                sync_shell_assignment_session_env(variables, var_name, value);
                // rubash#1692: a declare bind is bind_variable — GNU's
                // sv_locale watcher fires on it (variables.c:6272).
                if let Some(warning) = crate::locale::locale_assignment_warning(var_name, variables)
                {
                    bare_diag_line(diag, prolog, variables, &format!("warning: {warning}"));
                }
                locale_funnel.note(current_index, false);
                if variables.is_marked(DECLARED_UNSET_VARS, var_name) {
                    unmark_typed(variables, DECLARED_UNSET_VARS, var_name);
                }
                continue;
            }
        }
        // GNU subst.c:13084 expand_declaration_argument: a parser-marked
        // compound list (COMPOUND_ASSIGNMENT_MARKER, the W_COMPASSIGN flag)
        // is always an array assignment regardless of -a/-A flags; a bare
        // parenthesized STRING is only an array value when the variable is
        // (or is being made) an array (nameref20.sub: `declare ref=(X)`
        // creates `declare -a var`, nameref22.sub: `declare
        // array='(one two three)'` stays scalar).
        // rubash#788: GNU records the W_COMPASSIGN shape before the attribute
        // pass runs. `expand_declaration_argument` marks the operand as an
        // array assignment and `find_or_make_array_variable`
        // (arrayfunc.c:454-514) gives the variable att_array, so:
        //
        //   * a compound operand with NO -a/-A still becomes an array
        //     (`declare a=(x y)` -> `declare -a a`, attrs [a]); and
        //   * an explicit `+a` in the same command cannot undo it — the
        //     attribute pass sees the array bit and refuses
        //     (`declare +a a=(x y)` -> "cannot destroy array variables in
        //     this way", attrs stay [a]).
        //
        // rubash wrote the indexed storage word but never set ARRAY_VARS, so
        // the variable still READ as a scalar holding that raw storage text:
        // `${a[0]}` returned `([0]="x" [1]="y")`, `${#a[@]}` was 1 and
        // `${a[1]}` was empty (the golden_fnbody_strict_battery failure).
        // An associative target keeps -A: the same list binds as key/value
        // pairs there (`declare -A m; declare m=(x y)` -> `[x]="y"`).
        let compound_operand = value.starts_with(COMPOUND_ASSIGNMENT_MARKER);
        let (value, compound_marked) =
            if let Some(compound) = value.strip_prefix(COMPOUND_ASSIGNMENT_MARKER) {
                (compound, true)
            } else {
                (value, false)
            };
        let value: Cow<'_, str> = if append {
            // GNU variables.c: the integer attribute lives on the
            // VARIABLE (att_integer), not on this command's flags — a
            // flagless re-declare of an integer variable still appends
            // arithmetically (make_variable_value, variables.c:2905).
            // The declare option parse only reports -i spelled on THIS
            // command, so fold the existing mark in, the same fold the
            // subscript-element path applies below (rubash#1677).
            let integer = integer || variables.is_marked(INTEGER_VARS, var_name);
            let is_assoc_var = assoc || variables.is_marked(ASSOC_VARS, var_name);
            let is_indexed_var = !is_assoc_var
                && (compound_marked
                    || array
                    || variables.is_marked(ARRAY_VARS, var_name)
                    || variables
                        .get(var_name)
                        .is_some_and(|c| c.starts_with(STORAGE_WORD_PREFIX)));
            if is_assoc_var {
                let current = variables.get(var_name).cloned().unwrap_or_default();
                if value.starts_with('(') && value.ends_with(')') {
                    if let Some(bare) = assoc_bare_element(value) {
                        diag.free(format_args!("{var_name}: {bare}: must use subscript when assigning associative array"));
                        status = EXECUTION_FAILURE;
                        continue;
                    }
                }
                // GNU assign_assoc_from_kvlist (arrayfunc.c:644-650): a
                // kvpair word whose expanded key is empty reports `<word>:
                // bad array subscript` but does NOT set any_failed — the
                // pair is skipped and the assignment still succeeds.
                for word in crate::executor::assignment_helpers::assoc_empty_key_words(value) {
                    bare_diag_line(
                        diag,
                        prolog,
                        variables,
                        &format!("{word}: bad array subscript"),
                    );
                }
                Cow::Owned(if value.starts_with('(') && value.ends_with(')') {
                    append_assoc_value(&current, value, integer, variables)
                } else {
                    // A bare scalar word under += is NOT a kvlist
                    // operand: GNU variables.c:3138-3142 combines it
                    // with the old value at key "0" (rubash#1677).
                    append_assoc_scalar_append_value(&current, value, integer, variables)
                })
            } else if is_indexed_var {
                let current = variables.get(var_name).cloned().unwrap_or_default();
                let present = variables.contains_key(var_name);
                let is_existing_indexed = variables.is_marked(ARRAY_VARS, var_name)
                    || current.starts_with(STORAGE_WORD_PREFIX);
                let baseline = if !is_existing_indexed
                    && present
                    && !variables.is_marked(DECLARED_UNSET_VARS, var_name)
                {
                    format_indexed_array_storage(std::collections::BTreeMap::from([(
                        0,
                        current.clone(),
                    )]))
                } else {
                    append_baseline_mirror(
                        present.then_some(current.as_str()),
                        variables.is_marked(DECLARED_UNSET_VARS, var_name),
                    )
                };
                match append_array_value(&baseline, value, integer, variables, oob_word) {
                    Ok(storage) => Cow::Owned(storage),
                    Err(pattern) => {
                        bare_diag_line(diag, prolog, variables, &format!("no match: {pattern}"));
                        status = EXECUTION_FAILURE;
                        deleted_names.insert(var_name.to_string());
                        continue;
                    }
                }
            } else if integer {
                // The sum itself is intmax_t (variables.c:2936-2946
                // `rval += lval; retval = itos (rval)`), so it wraps at
                // INT64_MAX instead of storing the out-of-range i128
                // decimal (rubash#3782/#3866): `declare -i x+=1` and
                // `local -i y+=1` on INT64_MAX stored
                // "9223372036854775808" verbatim. The array arms self-heal
                // through their trailing re-eval; this scalar arm stores
                // the sum directly, so the narrowing must happen here.
                let cur_str = variables.get(var_name).map(String::as_str).unwrap_or("");
                let fast_l = if cur_str.is_empty() {
                    Some(0i64)
                } else {
                    parse_plain_decimal_i64(cur_str)
                };
                let sum = match (fast_l, parse_plain_decimal_i64(value)) {
                    (Some(l), Some(r)) => l.wrapping_add(r),
                    _ => crate::executor::arithmetic::intmax_append_sum(
                        eval_integer_value(cur_str, variables),
                        eval_integer_value(value, variables),
                    ),
                };
                Cow::Owned(sum.to_string())
            } else {
                let cur_str = variables.get(var_name).map(String::as_str).unwrap_or("");
                let mut combined = String::with_capacity(cur_str.len() + value.len());
                combined.push_str(cur_str);
                combined.push_str(value);
                Cow::Owned(combined)
            }
        } else if (assoc || variables.is_marked(ASSOC_VARS, var_name))
            && value.starts_with('(')
            && value.ends_with(')')
        {
            // GNU arrayfunc.c: assoc-ness decides the compound form first; the
            // integer attribute then only evaluates the element values, so
            // `declare -Ai chaff=([one]=3+7)` stores an associative 10 rather
            // than routing the compound through the indexed path.
            //
            // GNU Bash (array.c/arrayassign.c): every element of an associative
            // array compound assignment must use the [key]=value form. A bare
            // word (no subscript) is rejected with the must-use-subscript error.
            if let Some(bare) = assoc_bare_element(value) {
                diag.free(format_args!(
                    "{var_name}: {bare}: must use subscript when assigning associative array"
                ));
                status = EXECUTION_FAILURE;
                continue;
            }
            // GNU assign_assoc_from_kvlist (arrayfunc.c:644-650): same
            // kvpair empty-key diagnostic as the append path above.
            for word in crate::executor::assignment_helpers::assoc_empty_key_words(value) {
                bare_diag_line(
                    diag,
                    prolog,
                    variables,
                    &format!("{word}: bad array subscript"),
                );
            }
            Cow::Owned(append_assoc_value("()", value, integer, variables))
        } else if integer {
            if value.starts_with('(') && value.ends_with(')') {
                match append_array_value("()", value, true, variables, oob_word) {
                    Ok(storage) => Cow::Owned(storage),
                    Err(pattern) => {
                        bare_diag_line(diag, prolog, variables, &format!("no match: {pattern}"));
                        status = EXECUTION_FAILURE;
                        deleted_names.insert(var_name.to_string());
                        continue;
                    }
                }
            } else {
                let scalar: Cow<'_, str> = if parse_plain_decimal_i64(value).is_some() {
                    Cow::Borrowed(value)
                } else {
                    Cow::Owned(eval_integer_value(value, variables).to_string())
                };
                scalar_assign_to_array(var_name, &scalar, variables)
                    .map(Cow::Owned)
                    .unwrap_or(scalar)
            }
        } else if value.starts_with('(')
            && value.ends_with(')')
            && (compound_marked
                || array
                || variables.is_marked(ARRAY_VARS, var_name)
                || variables
                    .get(var_name)
                    .is_some_and(|current| current.starts_with(STORAGE_WORD_PREFIX)))
        {
            // GNU arrayfunc.c:557 expand_compound_array_assignment:
            // re-parse and expand the compound value (array.tests:115
            // declare -a f='("${d[@]}")' expands d into f). A quoted
            // parenthesized value only becomes an array assignment when the
            // variable is (or is being made) an array -- otherwise it is a
            // literal scalar (nameref22.sub: declare array='(one two three)'
            // prints `declare -- array="(one two three)"`).
            let expanded_value = expand_compound_array_value(value, variables);
            match append_array_value("()", &expanded_value, false, variables, oob_word) {
                Ok(storage) => Cow::Owned(storage),
                Err(pattern) => {
                    bare_diag_line(diag, prolog, variables, &format!("no match: {pattern}"));
                    status = EXECUTION_FAILURE;
                    deleted_names.insert(var_name.to_string());
                    continue;
                }
            }
        } else {
            // GNU variables.c:3415-3422 assign_in_env (implicitarray): a
            // scalar `name=value` operand whose target is already an array
            // binds through bind_array_variable(lhs, 0, rhs) — element/key
            // "0" is overwritten and every other element survives
            // (array19.sub: `declare -l foo="$value"` keeps [1]/[2]).
            if !append && !compound_marked {
                if variables.is_marked(ASSOC_VARS, var_name) {
                    let current = variables.get(var_name).cloned().unwrap_or_default();
                    let element = format!("([0]={})", quote_assoc_storage_value(value));
                    Cow::Owned(append_assoc_value(&current, &element, integer, variables))
                } else {
                    let is_indexed = variables.is_marked(ARRAY_VARS, var_name)
                        || variables
                            .get(var_name)
                            .is_some_and(|current| current.starts_with(STORAGE_WORD_PREFIX));
                    if is_indexed {
                        let current = variables.get(var_name).map(String::as_str).unwrap_or("");
                        let mut entries = indexed_array_entries(current);
                        entries.insert(0, value.to_string());
                        Cow::Owned(format_indexed_array_storage(entries))
                    } else {
                        Cow::Borrowed(value)
                    }
                }
            } else {
                Cow::Borrowed(value)
            }
        };
        // GNU variables.c:3341-3358 bind_variable_value: an ASS_NAMEREF
        // assignment runs check_selfref on the RESULTING cell, so
        // `typeset -n ref=re ref+=f` -- whose operand-level check on "f"
        // passed (declare.def:562) -- is still rejected once the append
        // produces "ref". Global scope errors and keeps the old cell;
        // function scope warns and keeps it (nameref15.sub).
        if nameref
            && append
            && (value.as_ref() == var_name
                || declare_indexed_element(&value).is_some_and(|(base, _)| base == var_name))
        {
            // The two arms differ in shape (declare.def:562-573):
            // function scope warns through error.c's unqualified
            // `warning:` voice; global scope errors with the variable
            // name but no builtin name. Both keep the single trailing
            // newline the old `write!` carried.
            let text = if in_function {
                format!("warning: {var_name}: circular name reference")
            } else {
                format!("{var_name}: nameref variable self references not allowed")
            };
            bare_diag_line(diag, prolog, variables, &text);
            status = EXECUTION_FAILURE;
            continue;
        }
        // rubash#1400: whole-variable binds convert through the
        // variable's own case attribute too (`declare -u s; declare
        // s=abc` stores ABC; compound values convert per element,
        // assoc keys never fold — rubash#1398).
        let value = declare_case_convert_storage(value, compound_operand, variables, var_name);
        if let Some(slot) = variables.get_mut(var_name) {
            slot.clear();
            slot.push_str(&value);
        } else {
            variables.insert(var_name.to_string(), value.as_ref().to_string());
        }
        // rubash#3097: the funnel below reads this binding through
        // locale.rs's stored_scalar_value, which judges array-ness
        // from the variable's attribute bits — the same bits every
        // other reader (scalar_parameter_value included) consults.
        // A compound operand's ARRAY/ASSOC bit, however, was only set
        // by the attribute pass AFTER this bind (and by the mark that
        // used to sit below the warning), so the funnel read the raw
        // storage render (`\x1d([0]="...")`, `(([0]=...))`) instead of
        // the scalar projection GNU's get_string_value hands
        // sv_locale (variables.c:2495). Align the bits with the bind
        // result BEFORE the funnel reads it — the exact state the
        // attribute pass would leave — and the warning names element
        // 0 / the "0" key, or takes the silent reset path when an
        // assoc bind has no "0" key.
        if compound_operand {
            if assoc || variables.is_marked(ASSOC_VARS, var_name) {
                mark_typed(variables, ASSOC_VARS, var_name);
            } else {
                mark_typed(variables, ARRAY_VARS, var_name);
            }
        } else if array && value.starts_with(STORAGE_WORD_PREFIX) {
            mark_typed(variables, ARRAY_VARS, var_name);
        } else if assoc && value.starts_with('(') && value.ends_with(')') {
            mark_typed(variables, ASSOC_VARS, var_name);
        }
        // rubash#1531: this path writes VarTable directly, bypassing
        // the assignment funnel (the BASH_COMPAT hook above exists for
        // the same reason), so fire the process-env mirror explicitly:
        // GNU bind_variable runs sv_locale on a declare bind, and a
        // plain `declare LC_COLLATE=de_DE.UTF-8` must re-collate at
        // once. The sync is gated (#916), so ordinary names pay only
        // the name check.
        sync_shell_assignment_session_env(variables, var_name, &value);
        // rubash#1692: same sv_locale bind hook as the nameref path
        // above (variables.c:6272).
        if let Some(warning) = crate::locale::locale_assignment_warning(var_name, variables) {
            bare_diag_line(diag, prolog, variables, &format!("warning: {warning}"));
        }
        locale_funnel.note(current_index, compound_operand);
        if variables.is_marked(DECLARED_UNSET_VARS, var_name) {
            unmark_typed(variables, DECLARED_UNSET_VARS, var_name);
        }
        // GNU err_badarraysub + any_failed (arrayfunc.c:804-809,
        // rubash#635): an out-of-range subscript stops the whole
        // declaration here; the partial store above stays, and the
        // recorded word travels up for the fatal diagnostic.
        if oob_word.is_some() {
            return Ok(EXECUTION_FAILURE);
        }
    }
    if binds_bashcompat {
        // GNU sv_shcompat error shape has no command prefix
        // (`script: line N: BASH_COMPAT: 99: ...`, verified oracle — even
        // via `export`/`declare`); the operand itself still binds and the
        // declare status is unaffected.
        if let Err(diagnostic) =
            crate::builtins::shopt::sync_compat_flags_from_bash_compat(variables)
        {
            bare_diag_line(diag, prolog, variables, &diagnostic);
        }
    }
    Ok(status)
}
