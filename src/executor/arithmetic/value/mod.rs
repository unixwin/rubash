mod assign;
mod variable_eval;
use assign::{leading_zero_digit_string, strlong_leading_zero_octal};

use crate::shell::ShellValue;

fn is_indexed_cell(value: &ShellValue) -> bool {
    matches!(value, ShellValue::IndexedArray(_))
}

use super::{ArithEvalDiag, ArithLValue, ConditionalArithParser, SubscriptIndex};
use crate::executor::arithmetic::element_write;
use crate::executor::arithmetic::{
    bash_arith, eval_mutable_arith_value_with_random, strip_arith_double_quotes,
};
use crate::executor::arrays::{
    arith_cells_usable, arith_logged_element, arith_max_index, arith_note_foreign_write, ElementKey,
};
use crate::executor::{
    array_value_at, assoc_entries, assoc_value_at, current_epoch_seconds,
    env_derived_dynamic_parameter_value, format_assoc_storage, format_indexed_array_storage,
    is_array_storage, is_live_noassign_bash_array, is_marked_var, is_shell_name,
    is_shell_name_char, mark_env_name, next_random_from_state, next_srandom_from_state,
    parse_array_subscript, set_session_env, sync_shell_assignment_session_env, unmark_env_name,
    ARRAY_VARS, ASSOC_128_VARS, ASSOC_VARS, DECLARED_UNSET_VARS, NAMEREF_VARS, READONLY_VARS,
    SECONDS_OFFSET, SHELL_START_EPOCH, UNSET_DYNAMIC_VARS,
};

impl ConditionalArithParser<'_> {
    /// Element text for an indexed arithmetic read. PIPESTATUS
    /// consults the live-cell snapshot first (rubash#1364 R3): the
    /// env mirror never carries pipeline results — the completion
    /// writer updates the cell state only — so the mirror leg would
    /// read a stale assignment-era value (or nothing). Every other
    /// array reads through the mirror storage as before.
    ///
    /// rubash#2384: the snapshot owns the read only until THIS
    /// evaluation writes PIPESTATUS. GNU has one store (the array
    /// object set_pipestatus_array writes, variables.c:6291), so a
    /// read after `PIPESTATUS[i]=v` in the same evaluation must see
    /// the write; the write lands in the mirror (set_array_element),
    /// so once a PIPESTATUS write is recorded the mirror legs below
    /// own the read, exactly like ${PIPESTATUS[i]} expansion sharing
    /// the cell with statement-level writes.
    fn indexed_element_text(&self, name: &str, index: i128) -> Option<String> {
        if name == "PIPESTATUS" && !super::super::arith_write_recorded(name) {
            if let Some(verdict) = self
                .dynamic_values
                .and_then(|context| context.pipestatus_element(index))
            {
                return verdict;
            }
        }
        // GNU get_array_value -> arrayfunc.c:1580-1586
        // array_value_internal: a negative subscript rebases ONLY
        // against a real array cell; a scalar (or unset) base keeps
        // the negative index, which is INDEX_ERROR and reads as
        // unset. The mirror resolve below is dense (it rebases
        // against the storage length), so guard the non-array base
        // here; the diagnostic itself is the caller's (see
        // arith_negative_subscript_is_bad, rubash#1555).
        if index < 0 && !self.arith_base_is_array(name) {
            return None;
        }
        // Typed-cell leg: when the Executor supplied the store and no
        // unsynced mirror write is pending, the complete cell (rubash#616
        // Phase 1a invariant) answers in O(log n) — the mirror leg below
        // re-hashes the whole serialized array per read (Θ(bytes)), which
        // is what made arithmetic reads scale linearly with array size.
        // PIPESTATUS is excluded: its reads are owned by the dynamic
        // context snapshot above (rubash#1364 R3). A cell miss falls
        // through to the mirror leg unchanged (holes in a sparse cell
        // and mirror-only arrays keep their existing answers).
        if name != "PIPESTATUS" && arith_cells_usable(self.env_vars) {
            if let Some(cells) = self.cells {
                let logged = |typed_index| {
                    arith_logged_element(self.env_vars, name, &ElementKey::Index(typed_index))
                };
                if index >= 0 {
                    if let Ok(typed_index) = i64::try_from(index) {
                        if let Some(text) = logged(typed_index) {
                            return Some(text);
                        }
                        if let Some(text) = cells.indexed_element(name, typed_index) {
                            return Some(crate::executor::arrays::normalize_array_expanded_value(
                                text.to_string(),
                            ));
                        }
                    }
                } else if cells.indexed_array_shape(name).is_some() {
                    let max_index = arith_max_index(self.env_vars, cells, name);
                    // Negative subscript: the cell shape rebases exactly
                    // like resolve_indexed_array_subscript does against
                    // the mirror's max index. A still-negative result is
                    // INDEX_ERROR (the caller diagnoses it); an absent
                    // resolved index is an unset element — both are the
                    // mirror leg's answers, reached without the parse.
                    let resolved = match max_index {
                        Some(max) => i128::from(max) + 1 + index,
                        None => -1,
                    };
                    if resolved < 0 {
                        return None;
                    }
                    if let Ok(typed_index) = i64::try_from(resolved) {
                        if let Some(text) = logged(typed_index) {
                            return Some(text);
                        }
                        if let Some(text) = cells.indexed_element(name, typed_index) {
                            return Some(crate::executor::arrays::normalize_array_expanded_value(
                                text.to_string(),
                            ));
                        }
                        return None;
                    }
                }
            }
        }
        // A current cell is complete, so a miss is an unset element. Parsing
        // the string to agree would cost Θ(n) on every new key.
        if index >= 0 && self.complete_cell(name).is_some_and(is_indexed_cell) {
            return None;
        }
        // The parsed view, not the storage string: an in-place element
        // write patches it, so this read parses nothing.
        let entries = self.env_vars.indexed_view(name)?;
        let resolved = crate::executor::arrays::resolve_indexed_subscript_in(&entries, index)?;
        entries
            .get(&resolved)
            .map(|value| crate::executor::arrays::normalize_array_expanded_value(value.clone()))
    }

    /// The typed cell of `name`, when a miss in it (and in the log laid over
    /// it) proves the element unset.
    fn complete_cell(&self, name: &str) -> Option<&ShellValue> {
        if !arith_cells_usable(self.env_vars)
            || crate::executor::dynamic_arrays::is_dynamic_array_name(name)
        {
            return None;
        }
        self.cells?.get(name).map(|variable| &variable.value)
    }

    /// Whether the arithmetic base cell for `name` is a real array
    /// (GNU array_p(var)): the ARRAY_VARS mark or array-shaped
    /// mirror storage. Assoc cells take the string-key paths and
    /// never reach the indexed reads.
    fn arith_base_is_array(&self, name: &str) -> bool {
        is_marked_var(self.env_vars, ARRAY_VARS, name)
            || self
                .env_vars
                .get(name)
                .is_some_and(|value| is_array_storage(value))
    }

    /// GNU array_value_internal's INDEX_ERROR verdict for a
    /// negative arithmetic subscript (rubash#1555): a non-array base
    /// is always bad; an array base is bad only when the max-index
    /// rebase still lands below zero (an empty array is bad for
    /// every negative subscript).
    fn arith_negative_subscript_is_bad(&self, name: &str, index: i128) -> bool {
        // rubash#2384: same ownership rule as indexed_element_text —
        // after an in-evaluation PIPESTATUS write the mirror's shape
        // (below) decides the rebase, not the pre-write snapshot.
        if name == "PIPESTATUS" && !super::super::arith_write_recorded(name) {
            return self
                .dynamic_values
                .is_none_or(|context| context.pipestatus_negative_is_bad(index));
        }
        if !self.arith_base_is_array(name) {
            return true;
        }
        // The typed cell's shape carries the same max index the mirror
        // parse below would fold to, without building the entry map.
        if name != "PIPESTATUS" && arith_cells_usable(self.env_vars) {
            if let Some(cells) = self.cells {
                if cells.indexed_array_shape(name).is_some() {
                    return match arith_max_index(self.env_vars, cells, name) {
                        Some(max_index) => i128::from(max_index) + 1 + index < 0,
                        None => true,
                    };
                }
            }
        }
        let Some(entries) = self.env_vars.indexed_view(name) else {
            return true;
        };
        match entries.keys().next_back() {
            Some(&max_index) => max_index as i128 + 1 + index < 0,
            None => true,
        }
    }

    /// GNU expr.c:1183-1190 expr_streval: the variable cell is looked up
    /// first — for an array reference (`e == ']'`) `array_variable_part`
    /// finds the ARRAY variable before any subscript is evaluated — and
    /// `v == 0 || invisible_p (v)` under `set -u` raises `err_unboundvar`
    /// naming the variable (`array_variable_name` for a reference). Absent, or declared without a
    /// value (`declare -a e` / `declare -A h`: att_invisible, rubash
    /// `DECLARED_UNSET_VARS` over an empty mirror), is unbound; an
    /// assigned empty array (`h=()`) is visible and reads its element
    /// as 0. Returns true (category + name recorded) on a trap.
    /// The nounset verdict reads the RESOLVED cell (`name` — GNU
    /// expr.c:1183-1190 array_variable_part follows the nameref before
    /// the `v == 0 || invisible_p (v)` check), but err_unboundvar names
    /// the reference as written (expr.c:1194 array_variable_name(tok)
    /// cuts the token at `[` without resolving), so `report_name` is
    /// what gets recorded for the diagnostic (rubash#3563: a read of
    /// `r[0]` through `declare -n r=zz` reports `r`, not `zz`).
    fn trap_unbound_variable_cell_reporting(&mut self, name: &str, report_name: &str) -> bool {
        let unbound = match self.env_vars.get(name) {
            None => {
                super::super::arithmetic_name_is_unbound(name, self.env_vars)
                    && crate::executor::session_env::active_session_env_var(name).is_none()
            }
            Some(value) => {
                value.is_empty() && is_marked_var(self.env_vars, DECLARED_UNSET_VARS, name)
            }
        };
        if unbound && self.env_vars.shell_option_enabled("nounset") {
            self.error_category = Some(super::super::ArithmeticErrorCategory::UnboundVariable);
            super::super::record_arith_unbound_name(report_name.to_string());
            return true;
        }
        false
    }

    pub(super) fn lvalue_value(&mut self, lvalue: &ArithLValue) -> Option<i128> {
        // GNU expr.c:1164-1167 expr_streval: under noeval the whole read
        // (array lookup, subscript evaluation, dynamic special variables)
        // short-circuits to 0 before any side effect runs.
        if self.noeval > 0 {
            return Some(0);
        }
        if let ArithLValue::Indexed { name, written, .. }
        | ArithLValue::IndexedRaw { name, written, .. }
        | ArithLValue::Assoc { name, written, .. }
        | ArithLValue::AssocEmptyKey { name, written, .. } = lvalue
        {
            if self.trap_unbound_variable_cell_reporting(name, written) {
                return None;
            }
        }
        match lvalue {
            ArithLValue::Scalar { name, .. } => self.variable_value(name),
            ArithLValue::Indexed { name, index, .. } => {
                let value = self.indexed_element_text(name, *index);
                // GNU get_array_value -> array_value_internal
                // INDEX_ERROR: an unresolvable negative subscript
                // reports `name: bad array subscript` and reads as 0
                // (rubash#1555; the dense mirror resolve used to hand
                // back the scalar value / stay silent).
                if *index < 0 && self.arith_negative_subscript_is_bad(name, *index) {
                    self.record_diag(ArithEvalDiag::BadSubscript(name.clone()));
                }
                let value = value.unwrap_or_default();
                self.evaluate_variable_text(&format!("{name}[{index}]"), &value)
            }
            ArithLValue::IndexedRaw {
                name, subscript, ..
            } => {
                // Read context: GNU expr_streval evaluates the subscript at
                // STR-token time (expr.c:1183 array_variable_part ->
                // array_expand_index), once — `a[i++]` reads a[0] and
                // increments i once (verified GNU 5.3).
                let index = match self.eval_subscript_index(subscript)? {
                    SubscriptIndex::Value(index) => index,
                    // The empty-bracket token reads exactly like the
                    // literal `name[]` (InvalidElement below): GNU
                    // reports `name[]: bad array subscript` twice —
                    // array_variable_part and get_array_value each
                    // diagnose the empty subscript (expr.c:1183/1224)
                    // — then yields 0 (rubash#3252).
                    SubscriptIndex::Empty => {
                        self.record_diag(ArithEvalDiag::BadSubscript(format!("{name}[]")));
                        self.record_diag(ArithEvalDiag::BadSubscript(format!("{name}[]")));
                        return Some(0);
                    }
                };
                let value = self.indexed_element_text(name, index);
                if index < 0 && self.arith_negative_subscript_is_bad(name, index) {
                    self.record_diag(ArithEvalDiag::BadSubscript(name.clone()));
                }
                let value = value.unwrap_or_default();
                self.evaluate_variable_text(&format!("{name}[{index}]"), &value)
            }
            ArithLValue::InvalidElement { display } => {
                // `a[]` read: GNU reports `a[]: bad array subscript` twice —
                // array_variable_part and get_array_value each diagnose the
                // empty subscript (expr.c:1183/1224) — then yields 0.
                self.record_diag(ArithEvalDiag::BadSubscript(display.clone()));
                self.record_diag(ArithEvalDiag::BadSubscript(display.clone()));
                Some(0)
            }
            ArithLValue::BadSubscriptElement { display } => {
                // `a[@]`/`a[*]` read: GNU array_expand_index diagnoses
                // `a[@]: bad array subscript` ONCE and the element reads
                // as 0 (arrayfunc.c; verified GNU 5.3.20, rubash#1136).
                self.record_diag(ArithEvalDiag::BadSubscript(display.clone()));
                Some(0)
            }
            ArithLValue::AssocEmptyKey { name, .. } => {
                // `C['']` read: the akey failed `*akey == 0` inside
                // array_value_internal — GNU INDEX_ERROR diagnoses the bare
                // NAME once (arrayfunc.c:1462-1470 err_badarraysub(var->name))
                // and the element reads as 0.
                self.record_diag(ArithEvalDiag::BadSubscript(name.clone()));
                Some(0)
            }
            ArithLValue::Assoc { name, key, .. } => {
                // Typed-cell leg, same discipline as indexed_element_text:
                // a hit answers from the complete cell; a miss keeps the
                // mirror leg (which also owns mirror-only assoc state).
                if arith_cells_usable(self.env_vars) {
                    if let Some(cells) = self.cells {
                        let logged = arith_logged_element(
                            self.env_vars,
                            name,
                            &ElementKey::Assoc(key.clone()),
                        );
                        if let Some(value) = logged
                            .or_else(|| cells.associative_element(name, key).map(str::to_string))
                        {
                            return self.evaluate_variable_text(&format!("{name}[{key}]"), &value);
                        }
                    }
                }
                let unset = matches!(
                    self.complete_cell(name),
                    Some(ShellValue::AssociativeArray(_))
                );
                let value = if unset {
                    String::new()
                } else {
                    self.env_vars
                        .assoc_view(name)
                        .and_then(|entries| entries.get(key).cloned())
                        .unwrap_or_default()
                };
                self.evaluate_variable_text(&format!("{name}[{key}]"), &value)
            }
        }
    }

    /// Evaluate a raw array-subscript expression, adopting the nested
    /// evaluation's evalerror record (GNU array_expand_index runs the
    /// subscript through its own evalexp frame, so the diagnostic names
    /// the subscript text — arrayfunc.c:1356-1391 — and a failure jumps
    /// DISCARD, which the `__RUBASH_ARITH_SUBSCRIPT_EXPR` marker lets the
    /// caller reproduce).
    pub(super) fn eval_subscript_index(&mut self, subscript: &str) -> Option<SubscriptIndex> {
        // GNU expr.c:1164-1167: subscript evaluation lives inside
        // expr_streval (array_variable_part -> array_expand_index), which
        // returns 0 under noeval before touching the subscript — so
        // `0?a[n++]+=5:2` never bumps n.
        if self.noeval > 0 {
            return Some(SubscriptIndex::Value(0));
        }
        // \x1e-marker subscripts were already expanded by the caller's
        // array_expand_index-equivalent pass (mod.rs
        // expand_arith_indexed_subscripts). Whether an empty expansion
        // is a bad subscript depends on the entry (rubash#3252): in an
        // entry that already ran expand_arith_string (`(( ))`, `$(( ))`,
        // `[[ ]]`) the empty expansion IS the empty-bracket token
        // `name[]` — array_variable_name (arrayfunc.c:1405-1416) fails
        // it — while in a no-expand entry (`let`, EXP_EXPANDED) the
        // same empty expansion is array_expand_index's index 0 (the
        // token reached evalexp as `name[$undef]`, non-empty bracket
        // text). A whitespace-only expansion is index 0 in both
        // entries: GNU's `ni <= ind + 1` check passes it and evalexp
        // of the blanks yields 0 (`(( b[ $undef ]++ ))` binds b[0]).
        let stripped = match super::super::decode_arithmetic_assoc_key(subscript) {
            Some(decoded) => {
                if decoded.is_empty() && self.expanded_entry {
                    return Some(SubscriptIndex::Empty);
                }
                decoded
            }
            None => {
                // GNU expr.c:1171: when `array_expand_once` is set and the
                // operand was already expanded (EXP_EXPANDED — `let`'s
                // operand; the `__RUBASH_ARITH_EXP_EXPANDED` marker is set
                // by eval_arithmetic_command_value_with_flags), the
                // subscript reaches evalexp verbatim (AV_NOEXPAND) — a
                // `""`/`" "` subscript is junk, not a quote-removed empty
                // (`let 'a[""]=26'` -> `""`: operand expected, verified GNU
                // 5.3). Otherwise the subscript's expand_arith_string pass
                // removes the double quotes here.
                if self
                    .env_vars
                    .get("__RUBASH_ARITH_EXP_EXPANDED")
                    .is_some_and(|v| v == "1")
                {
                    subscript.to_string()
                } else {
                    let resolved = strip_arith_double_quotes(subscript);
                    // GNU array_expand_index (arrayfunc.c:1356-1391) runs the
                    // subscript text through expand_arith_string before
                    // evalexp, so `$name`/`${name}`/`$((...))` inside a
                    // variable value's subscript (`x='b[$d]'; $((x))`)
                    // expands once here (array17.sub). The \x1e-marked path
                    // above already received this pass at the top-level
                    // expression; nested frames reach raw text only. Command
                    // substitution cannot run without an Executor context,
                    // so `$(...)`/backquotes are left for evalexp to reject
                    // (the same failure shape as before).
                    self.expand_subscript_dollar_text(&resolved)
                }
            }
        };
        if stripped.trim().is_empty() {
            return Some(SubscriptIndex::Value(0));
        }
        // GNU arrayfunc.c:1373-1377 array_expand_index clears
        // this_command_name around evalexp — the subscript's own
        // diagnostics carry no command label even inside an
        // enclosing `(( ))` (rubash#3295).
        let (value, category) = {
            let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
            eval_mutable_arith_value_with_random(
                &stripped,
                self.env_vars,
                self.random_state,
                self.dynamic_values,
                self.cells,
            )
        };
        // GNU expr.c:1190-1216 expr_streval: an unbound read inside the
        // subscript's own evalexp frame does not evalerror — it
        // err_unboundvar()s and jumps to top level (FORCE_EOF) straight
        // out of every enclosing frame, so array_expand_index never
        // sees a failed subscript. Carry the category out unchanged
        // (the name already rides ARITH_UNBOUND_NAME) instead of
        // turning it into a subscript evalerror.
        if category == Some(super::super::ArithmeticErrorCategory::UnboundVariable) {
            self.error_category = category;
            return None;
        }
        self.adopt_error(super::super::take_arith_eval_error());
        // Nested-frame diagnostics already sit in the shared
        // evaluation-order event log at their production points
        // (rubash#3078); only the evalerror record needs adoption.
        if value.is_none() {
            self.env_vars.insert(
                "__RUBASH_ARITH_SUBSCRIPT_EXPR".to_string(),
                stripped.clone(),
            );
        }
        value.map(SubscriptIndex::Value)
    }

    /// expand_arith_string's parameter/arithmetic expansion over subscript
    /// text that reached evalexp unexpanded (variable-value recursion):
    /// `$name`, `${name}` and `$((...))` resolve against env_vars; anything
    /// else (`$(...)`, backquotes, `$@`, escapes) is left verbatim.
    fn expand_subscript_dollar_text(&mut self, text: &str) -> String {
        if text.contains('`') || text.contains("$(") || text.contains("${") {
            arith_note_foreign_write();
        }
        if !text.contains('$') {
            return text.to_string();
        }
        let bytes = text.as_bytes();
        let mut output = String::with_capacity(text.len());
        let mut index = 0usize;
        while index < bytes.len() {
            if bytes[index] != b'$' {
                let ch = text[index..].chars().next().unwrap_or_default();
                output.push(ch);
                index += ch.len_utf8();
                continue;
            }
            match bytes.get(index + 1) {
                // $((...)) evaluates in place.
                Some(b'(') if bytes.get(index + 2) == Some(&b'(') => {
                    let mut depth = 0usize;
                    let mut end = index + 1;
                    while end < bytes.len() {
                        if bytes[end] == b'(' {
                            depth += 1;
                        } else if bytes[end] == b')' {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        end += 1;
                    }
                    let inner = text[index + 3..end.saturating_sub(1)].to_string();
                    // GNU subst.c:10873-10878 arithsub clears
                    // this_command_name around evalexp
                    // (rubash#3295).
                    let (value, _cat) = {
                        let _arith_label =
                            crate::executor::arithmetic::arith_eval_label_scope(None);
                        eval_mutable_arith_value_with_random(
                            &inner,
                            self.env_vars,
                            self.random_state,
                            self.dynamic_values,
                            self.cells,
                        )
                    };
                    match value {
                        Some(value) => {
                            output.push_str(&value.to_string());
                            index = end + 1;
                        }
                        None => {
                            output.push('$');
                            index += 1;
                        }
                    }
                }
                Some(b'{') => {
                    let rest = &text[index + 2..];
                    let close = rest.find('}');
                    match close {
                        Some(close) if rest[..close].chars().all(is_shell_name_char) => {
                            let value = element_write::string_value(self.env_vars, &rest[..close])
                                .unwrap_or_default();
                            output.push_str(&value);
                            index += 2 + close + 1;
                        }
                        _ => {
                            output.push('$');
                            index += 1;
                        }
                    }
                }
                Some(&next) if next.is_ascii_alphabetic() || next == b'_' => {
                    let mut end = index + 1;
                    while end < bytes.len() && is_shell_name_char(bytes[end] as char) {
                        end += 1;
                    }
                    let value = element_write::string_value(self.env_vars, &text[index + 1..end])
                        .unwrap_or_default();
                    output.push_str(&value);
                    index = end;
                }
                _ => {
                    output.push('$');
                    index += 1;
                }
            }
        }
        output
    }
}
