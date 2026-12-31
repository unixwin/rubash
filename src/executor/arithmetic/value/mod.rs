mod assign;
use assign::{leading_zero_digit_string, strlong_leading_zero_octal};

use crate::shell::ShellValue;

fn is_indexed_cell(value: &ShellValue) -> bool {
    matches!(value, ShellValue::IndexedArray(_))
}

use super::{ArithEntry, ArithEvalDiag, ArithLValue, ConditionalArithParser, SubscriptIndex};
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
                if decoded.is_empty() && self.entry != ArithEntry::Verbatim {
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

    /// GNU expr.c:269-272 pushexp: evaluation depth reaching
    /// MAX_EXPR_RECURSION_LEVEL (1024) evalerrors "expression recursion
    /// level exceeded" — and since pushexp runs before subexpr installs the
    /// new frame's globals, the diagnostic still describes frame 1023: its
    /// expression text and lasttp.
    ///
    /// Rubash detects the same failure either on a variable-value cycle
    /// (the C equivalent of GNU's longjmp arriving when the depth limit is
    /// reached inside the cycle) or on sheer depth. For a cycle
    /// `C = resolving[j..k]` of length L detected at depth k, frame 1023
    /// evaluates the value of `C[(1022 - k) mod L]` and its error token is
    /// the STR read there, `C[(1023 - k) mod L]` — for `a=b; b=a` GNU
    /// prints `b: expression recursion level exceeded (error token is
    /// "b")`.
    fn record_recursion_error(&mut self, name: &str) {
        if self.error.is_some() {
            return;
        }
        let (expr, tok_name) = match self.resolving.iter().position(|r| r == name) {
            Some(j) => {
                let l = self.resolving.len() - j;
                // The cycle resolving[j..] repeats: name at depth d is
                // resolving[j + (d - j) % l]. GNU fails in pushexp before
                // frame 1024 installs, so the diagnostic describes frame
                // 1023: the expression is the value of the name resolved at
                // depth 1022, the error token the STR read at depth 1023.
                let expr_name = self.resolving[j + (1022usize - j) % l].clone();
                let tok_name = self.resolving[j + (1023usize - j) % l].clone();
                (
                    element_write::string_value(self.env_vars, &expr_name).unwrap_or(expr_name),
                    tok_name,
                )
            }
            // Depth hit without a detected cycle: this frame is 1023, so
            // its own input is the displayed expression and the STR being
            // resolved is the error token.
            None => (
                String::from_utf8_lossy(self.input).into_owned(),
                name.to_string(),
            ),
        };
        let tok_start = expr.find(tok_name.as_str()).unwrap_or(0);
        let display_end = expr.len();
        self.error = Some(super::ArithEvalError {
            expr,
            msg: "expression recursion level exceeded".to_string(),
            tok_start,
            display_end,
        });
    }

    pub(super) fn variable_value(&mut self, name: &str) -> Option<i128> {
        // GNU expr.c:271 pushexp: only DEPTH is bounded — a name resolving
        // to itself is legal while the recursion converges
        // (arith6.sub: `a[0]` holding `(a[n]=++n)<7&&a[0]` recurses until
        // n reaches 7; `a=a` errors only at depth 1024).
        if self.resolving.len() >= 1023 {
            self.record_recursion_error(name);
            return None;
        }
        // Every dynamic shell variable (RANDOM, SRANDOM, LINENO, SECONDS,
        // EPOCH*, BASH*, FUNCNAME, GROUPS, HISTCMD, SHELLOPTS, PIPESTATUS)
        // starts with an ASCII uppercase letter. Lowercase loop counters
        // and scalars skip the dynamic checks entirely.
        if name.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
            // rubash#2720: a name a plain local/tempenv binding owned when
            // the context was built reads as that plain cell (find_variable
            // precedes the global dynamic cell) — skip every dynamic leg
            // below and let the stored-value legs answer.
            let shadowed = self
                .dynamic_values
                .is_some_and(|context| context.name_shadowed(name));
            // GNU variables.c:3839 unbind_variable: `unset -v` unbinds a
            // dynamic variable permanently — the name then reads like an
            // ordinary unset variable through the env fallback below.
            if !shadowed && !is_marked_var(self.env_vars, UNSET_DYNAMIC_VARS, name) {
                if name == "RANDOM" {
                    return self
                        .random_state
                        .map(|state| i128::from(next_random_from_state(state, self.env_vars)));
                }
                if name == "SRANDOM" {
                    return self
                        .random_state
                        .map(|state| i128::from(next_srandom_from_state(state)));
                }
                if name == "LINENO" {
                    return self
                        .env_vars
                        .get("__RUBASH_CURRENT_LINE")
                        .and_then(|line| line.parse::<i128>().ok())
                        .or(Some(1));
                }
                // Dynamic parameters ($SECONDS, $EPOCHSECONDS, ...) never have a
                // stored env_vars entry, so the fallback below would read them as 0.
                // Resolve them through the same path parameter expansion uses.
                if let Some(value) = env_derived_dynamic_parameter_value(self.env_vars, name) {
                    if let Ok(number) = value.parse::<i128>() {
                        return Some(bash_arith(number));
                    }
                }
                // Executor-injected dynamic values (BASHPID, BASH_SUBSHELL,
                // ...) — GNU expr.c:1150 expr_streval reaches them through
                // find_variable; the evaluator has no Executor handle, so they
                // arrive as a lazily-resolved context (the INIT_DYNAMIC_VAR
                // getter port). String values (SHELLOPTS, BASH_COMMAND)
                // re-enter as nested expressions, matching expr_streval's
                // evalexp recursion.
                if let Some(context) = self.dynamic_values {
                    // rubash#2384: a bare PIPESTATUS read is element 0 of
                    // the same store the indexed reads use — after an
                    // in-evaluation write the snapshot's first element is
                    // stale, so yield to the mirror legs below.
                    if name != "PIPESTATUS" || !super::super::arith_write_recorded(name) {
                        if let Some(value) = context.resolve(self.env_vars, name) {
                            return self.evaluate_variable_text(name, &value);
                        }
                    }
                }
            }
        }

        // Single lookup + attr_of probe for the common scalar read path:
        // preserves GNU expr.c:1190 nounset/invisible_p, bare indexed-array
        // element-0 read (niubash#508), and session-env fallback while
        // avoiding redundant HashMap probes and String clones on plain
        // numeric scalars.
        let attrs = self.env_vars.attr_of(name);
        match self.env_vars.get(name) {
            Some(stored) => {
                if stored.is_empty()
                    && attrs.declared_unset
                    && self.env_vars.shell_option_enabled("nounset")
                {
                    self.error_category =
                        Some(super::super::ArithmeticErrorCategory::UnboundVariable);
                    super::super::record_arith_unbound_name(name.to_string());
                    return None;
                }
                if attrs.array {
                    return match array_value_at(stored, 0) {
                        Some(elem) => self.evaluate_variable_text(name, &elem),
                        None => Some(0),
                    };
                }
                if attrs.assoc {
                    return match assoc_value_at(stored, "0") {
                        Some(elem) => self.evaluate_variable_text(name, &elem),
                        None => Some(0),
                    };
                }
                let trimmed = stored.trim();
                if trimmed.is_empty() {
                    return Some(0);
                }
                if let Some(number) = strlong_leading_zero_octal(trimmed) {
                    return Some(bash_arith(number));
                }
                if !leading_zero_digit_string(trimmed) {
                    if let Ok(number) = trimmed.parse::<i128>() {
                        return Some(bash_arith(number));
                    }
                }
                let owned = stored.clone();
                self.evaluate_variable_text(name, &owned)
            }
            None => {
                let session_val = crate::executor::session_env::active_session_env_var(name);
                if session_val.is_none()
                    && super::super::arithmetic_name_is_unbound(name, self.env_vars)
                    && self.env_vars.shell_option_enabled("nounset")
                {
                    self.error_category =
                        Some(super::super::ArithmeticErrorCategory::UnboundVariable);
                    super::super::record_arith_unbound_name(name.to_string());
                    return None;
                }
                if attrs.array || attrs.assoc {
                    return Some(0);
                }
                match session_val {
                    Some(value) => self.evaluate_variable_text(name, &value),
                    None => Some(0),
                }
            }
        }
    }

    pub(super) fn evaluate_variable_text(
        &mut self,
        resolving_name: &str,
        value: &str,
    ) -> Option<i128> {
        // GNU expr.c:271: same depth-only bound as variable_value —
        // re-entering a name is how convergent self-recursion works.
        if self.resolving.len() >= 1023 {
            self.record_recursion_error(resolving_name);
            return None;
        }

        // GNU expr.c:1241 expr_streval hands the RAW value to subexpr,
        // whose `expression' global is the value verbatim (expr.c:469):
        // evalerror echoes it with only leading blanks skipped
        // (expr.c:1528-1530) and lasttp runs to its end, so a trailing
        // blank is part of both the echoed text and the error token
        // (`A="4 + "; $(( A ))` reports `4 + ' / token `+ '`). The trim
        // below therefore feeds only the empty check and the strlong /
        // plain-decimal shortcuts; the nested parser's input is the
        // value as stored (rubash#3184).
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Some(0);
        }
        // GNU expr.c:1557 strlong (contract at expr.c:1539: "0nnn ->
        // base 8"): a variable value with a leading zero and only octal
        // digits re-parses octal — `x=010; $((x))` is 8 (rubash#341).
        // `0x` hex and `base#n` forms keep flowing to the nested
        // expression parser below.
        if let Some(number) = strlong_leading_zero_octal(trimmed) {
            return Some(bash_arith(number));
        }
        // rubash#1101: a leading-zero digit string containing 8/9 (`08`,
        // `-08`, `+09`) is NOT decimal — GNU strlong takes the octal arm
        // for every `0nnn` value and evalerrors "value too great for
        // base" (expr.c:1539-1557). The plain-decimal shortcut must not
        // swallow it; let it fall through to the nested expression parser,
        // whose literal reader raises exactly that error (the same path
        // that already handles `08x` / `0x1g` values correctly).
        if !leading_zero_digit_string(trimmed) {
            if let Ok(number) = trimmed.parse::<i128>() {
                return Some(bash_arith(number));
            }
        }

        let mut resolving = self.resolving.clone();
        resolving.push(resolving_name.to_string());
        let mut parser = ConditionalArithParser {
            input: value.as_bytes(),
            pos: 0,
            env_vars: &mut *self.env_vars,
            resolving,
            random_state: self.random_state,
            dynamic_values: self.dynamic_values,
            cells: self.cells,
            error_category: None,
            // Variable-value recursion: the value text reaches subexpr
            // verbatim (expr.c:1241), so a non-empty bracket span there
            // never diagnoses on expansion (rubash#3252).
            entry: ArithEntry::Verbatim,
            error: None,
            last_tok_start: 0,
            last_tok_operand: false,
            noeval: 0,
        };
        let value = parser.parse_comma();
        parser.skip_ws();
        let complete = parser.pos == parser.input.len();
        if !complete {
            // GNU expr.c:484-485: the nested frame's subexpr evalerrors on
            // its own trailing input ("in expression") before unwinding.
            parser.record_trailing();
        }
        if let Some(category) = parser.error_category {
            self.error_category = Some(category);
        }
        // GNU expr.c: the nested subexpr frame's evalerror ran through the
        // shared globals — its expression text and lasttp are what the
        // diagnostic prints (expr.c:1241 expr_streval -> subexpr).
        let inner_error = parser.error.take();
        self.adopt_error(inner_error);
        // The nested frame's diagnostics were recorded directly
        // into the shared event log at their production points
        // (rubash#3078).
        if !complete {
            return None;
        }
        value
    }
}
