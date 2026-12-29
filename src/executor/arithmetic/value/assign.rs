//! Lvalue/variable/array assignment helpers and octal-literal parsing for `ConditionalArithParser`.

use super::*;
use crate::executor::arrays::{
    arith_begin_write, arith_cells_usable, arith_max_index, arith_note_foreign_write,
    arith_note_rebuilt, arith_write_element, ElementKey,
};
use crate::executor::{indexed_array_entries, resolve_indexed_array_subscript};

impl ConditionalArithParser<'_> {
    pub(in super::super) fn update_lvalue(
        &mut self,
        lvalue: &ArithLValue,
        delta: i128,
        prefix: bool,
    ) -> Option<i128> {
        // GNU expr.c:1081-1105: under noeval the STR's value came from the
        // expr_streval short-circuit (0) and the ++/-- bind is skipped
        // entirely — `7||x++` leaves x untouched and evaluates to 0.
        if self.noeval > 0 {
            return Some(0);
        }
        // GNU expr.c:1081-1105: post-inc/dec reads the STR's value via
        // expr_streval first (an IndexedRaw subscript evaluates here, once),
        // then binds the saved lvalue.
        let lvalue = self.resolve_raw_subscript(lvalue)?;
        if !self.lvalue_is_writable(&lvalue) {
            return None;
        }
        let current = self.lvalue_value(&lvalue)?;
        let updated = bash_arith(current + delta);
        self.set_lvalue(&lvalue, updated);
        self.record_locale_bind(&lvalue, updated);
        Some(if prefix { updated } else { current })
    }

    /// `precaptured` is the lvalue's value read BEFORE the RHS was parsed
    /// (GNU expassign's expcond read, expr.c:511-626); compound assignment
    /// must combine THAT value with the RHS, not a post-RHS re-read
    /// (rubash#1113). Callers that evaluate the RHS before ever seeing the
    /// lvalue pass None and keep the re-read.
    pub(in super::super) fn assign_lvalue_precaptured(
        &mut self,
        lvalue: &ArithLValue,
        op: &str,
        rhs: i128,
        precaptured: Option<i128>,
    ) -> Option<i128> {
        // GNU expr.c:607-615 expassign: the bind is skipped under noeval —
        // no readonly check, no current-value read, no write. The computed
        // value is still returned to the caller.
        if self.noeval > 0 {
            return Some(rhs);
        }
        // Resolve a deferred (raw) subscript now — after the RHS has been
        // evaluated, so side effects in the RHS are visible to the subscript
        // (GNU expr.c:1395-1401 + expr_bind_variable re-evaluation).
        let lvalue = self.resolve_raw_subscript(lvalue)?;
        if !self.lvalue_is_writable(&lvalue) {
            return None;
        }
        if op == "=" {
            self.set_lvalue(&lvalue, rhs);
            self.record_locale_bind(&lvalue, rhs);
            return Some(rhs);
        }
        let current = match precaptured {
            Some(value) => value,
            None => self.lvalue_value(&lvalue)?,
        };
        let value = match op {
            "+=" => bash_arith(current + rhs),
            "-=" => bash_arith(current - rhs),
            "*=" => bash_arith(current * rhs),
            // GNU expr.c expshift C-shift semantics (rubash#1135): the
            // count wraps modulo the word size; it never evalerrors.
            "<<=" => bash_arith((current as i64).wrapping_shl(rhs as u32) as i128),
            ">>=" => bash_arith((current as i64).wrapping_shr(rhs as u32) as i128),
            "&=" => bash_arith(current & rhs),
            "^=" => bash_arith(current ^ rhs),
            "|=" => bash_arith(current | rhs),
            "/=" if rhs != 0 => bash_arith((current as i64).wrapping_div(rhs as i64) as i128),
            "%=" if rhs != 0 => {
                // GNU expr.c:923-926: INTMAX_MIN % -1 is 0.
                if current == i128::from(i64::MIN) && rhs == -1 {
                    0
                } else {
                    current % rhs
                }
            }
            "/=" | "%=" => return None,
            _ => return None,
        };
        self.set_lvalue(&lvalue, value);
        self.record_locale_bind(&lvalue, value);
        Some(value)
    }

    /// Evaluate a deferred raw subscript into a concrete `Indexed` lvalue.
    /// Non-raw lvalues borrow unchanged without cloning.
    fn resolve_raw_subscript<'b>(
        &mut self,
        lvalue: &'b ArithLValue,
    ) -> Option<std::borrow::Cow<'b, ArithLValue>> {
        match lvalue {
            ArithLValue::IndexedRaw {
                name,
                written,
                subscript,
            } => {
                let index = match self.eval_subscript_index(subscript)? {
                    SubscriptIndex::Value(index) => index,
                    // The bind side of the empty-bracket token: no read
                    // diagnostic is recorded here — the read already
                    // recorded it (`++`/`+=` read before binding), or
                    // no read runs at all (plain `=` skips expr_streval,
                    // expr.c:1395-1401). set_lvalue diagnoses the failed
                    // bind as `` `name[]': not a valid identifier ``
                    // (rubash#3252).
                    SubscriptIndex::Empty => {
                        return Some(std::borrow::Cow::Owned(ArithLValue::InvalidElement {
                            display: format!("{name}[]"),
                        }));
                    }
                };
                Some(std::borrow::Cow::Owned(ArithLValue::Indexed {
                    bind_display: format!("{name}[{subscript}]"),
                    name: name.clone(),
                    written: written.clone(),
                    index,
                }))
            }
            other => Some(std::borrow::Cow::Borrowed(other)),
        }
    }

    fn lvalue_is_writable(&mut self, lvalue: &ArithLValue) -> bool {
        let name: &str = match lvalue {
            ArithLValue::Scalar { name, .. }
            | ArithLValue::Indexed { name, .. }
            | ArithLValue::IndexedRaw { name, .. }
            | ArithLValue::Assoc { name, .. } => name.as_str(),
            // `a[]` has no writable name — GNU's bind fails later with
            // `not a valid identifier`; there is no readonly check.
            ArithLValue::InvalidElement { .. } => return true,
            // `a[@]` bind likewise fails as a bad subscript, never as a
            // readonly error (rubash#1136).
            ArithLValue::BadSubscriptElement { .. } => return true,
            // GNU rejects the empty akey at arrayfunc.c:402-407 BEFORE the
            // readonly check inside bind_assoc_variable, so the empty-key
            // bind is never a readonly failure.
            ArithLValue::AssocEmptyKey { .. } => return true,
        };
        if is_marked_var(self.env_vars, READONLY_VARS, name) {
            self.env_vars.insert(
                "__RUBASH_ARITH_READONLY_ERROR".to_string(),
                name.to_string(),
            );
            super::super::super::record_arith_readonly_event(name);
            return false;
        }
        // GNU expr.c:350 (expr_bind_variable -> bind_variable): an
        // att_noassign lvalue fails the evaluation the same way
        // (sh_longjmp out of evalexp) but with NO diagnostic — the
        // drain in arithmetic/mod.rs latches the failure silently
        // (rubash#2369).
        if is_live_noassign_bash_array(self.env_vars, name) {
            self.env_vars.insert(
                "__RUBASH_ARITH_NOASSIGN_ERROR".to_string(),
                name.to_string(),
            );
            return false;
        }
        true
    }

    /// GNU expr.c:352: expr_bind_variable's post-bind hook
    /// (stupidly_hack_special_variables) is keyed on the WRITTEN lhs,
    /// so only a Scalar lvalue records, with the value the bind just
    /// stored (rubash#3059). Element lvalues carry the literal text
    /// `name[sub]` as their GNU lhs, which matches no special_vars
    /// entry, and a nameref lvalue records under its own name — the
    /// hook never sees the resolved target.
    fn record_locale_bind(&self, lvalue: &ArithLValue, stored: i128) {
        if let ArithLValue::Scalar { written, .. } = lvalue {
            if !crate::locale::is_locale_family_name(written) {
                return;
            }
            let lc_all_attrs = self.env_vars.attr_of("LC_ALL");
            super::super::super::record_arith_locale_bind(
                written,
                &bash_arith(stored).to_string(),
                self.env_vars
                    .get("LC_ALL")
                    .map(String::as_str)
                    .unwrap_or(""),
                lc_all_attrs.array,
                lc_all_attrs.assoc,
            );
        }
    }

    pub(in super::super) fn set_lvalue(&mut self, lvalue: &ArithLValue, value: i128) {
        // GNU variables.c:5820/6257-6266 sv_strict_posix via
        // expr.c:352 expr_bind_variable: the post-bind hook is keyed on
        // the WRITTEN lhs text, so only a scalar lvalue spelled exactly
        // POSIXLY_CORRECT re-derives the mode once the store below
        // lands; an element lvalue's written text carries the subscript
        // and matches no special variable. The diag-only lvalue shapes
        // store nothing and never fire it (rubash#3661).
        let posix_bind = matches!(
            lvalue,
            ArithLValue::Scalar { written, .. } if written == "POSIXLY_CORRECT"
        );
        match lvalue {
            ArithLValue::Scalar { name, .. } => self.set_variable(name, value),
            ArithLValue::Indexed {
                name,
                index,
                bind_display,
                ..
            } => self.set_array_element(name, *index, value, bind_display),
            ArithLValue::IndexedRaw { .. } => {
                // Should have been resolved by resolve_raw_subscript; no-op.
            }
            ArithLValue::InvalidElement { display } => {
                // `a[]` on the bind side: GNU expr_bind_variable ->
                // bind_variable fails the `a[]` name via sh_invalidid —
                // `` `a[]': not a valid identifier `` (non-fatal; the
                // expression value is unaffected).
                self.record_diag(ArithEvalDiag::InvalidIdentifier(display.clone()));
            }
            ArithLValue::BadSubscriptElement { display } => {
                // `a[@] = v` bind: GNU diagnoses `a[@]: bad array
                // subscript` once and stores nothing (rubash#1136).
                self.record_diag(ArithEvalDiag::BadSubscript(display.clone()));
            }
            ArithLValue::AssocEmptyKey { bind_display, .. } => {
                // `C['']` on the bind side: GNU assign_array_element_internal
                // fails the empty akey with err_badarraysub —
                // `C['']: bad array subscript` (arrayfunc.c:402-407) — and
                // binds nothing.
                self.record_diag(ArithEvalDiag::BadSubscript(bind_display.clone()));
            }
            ArithLValue::Assoc { name, key, .. } => self.set_assoc_element(name, key, value),
        }
        if posix_bind {
            let isset = self.env_vars.contains_key("POSIXLY_CORRECT");
            crate::builtins::set::sync_posix_mode_from_variable(self.env_vars, isset);
        }
    }

    pub(in super::super) fn set_variable(&mut self, name: &str, value: i128) {
        let starts_upper = name.as_bytes().first().is_some_and(u8::is_ascii_uppercase);
        if starts_upper && is_live_noassign_bash_array(self.env_vars, name) {
            return;
        }
        let attrs = self.env_vars.attr_of(name);
        arith_begin_write(self.env_vars);
        // Only an ordinary variable is fully described by the log: special
        // names (all upper case) run hooks, a nameref writes elsewhere.
        if !name.bytes().any(|byte| byte.is_ascii_lowercase())
            || matches!(name, "histchars" | "auto_resume")
            || attrs.nameref
        {
            arith_note_foreign_write();
        }
        // A scalar bind over an array-shaped binding replaces the
        // variable wholesale: the typed cell still holds the old array,
        // so — exactly like the element binds in set_array_element /
        // set_assoc_element — mark the cells dirty so element reads
        // later in this evaluation take the (updated) mirror instead
        // of trusting the cell.
        if attrs.array
            || attrs.assoc
            || self
                .env_vars
                .get(name)
                .is_some_and(|old| is_array_storage(old))
        {
            // Re-rendered by the element write below; a shape with no
            // array mark is replaced outright and nothing rebuilds it.
            if !is_marked_var(self.env_vars, ARRAY_VARS, name)
                && !is_marked_var(self.env_vars, ASSOC_VARS, name)
            {
                arith_note_foreign_write();
            }
            self.env_vars.mark_array_cells_dirty();
        }
        let value = bash_arith(value).to_string();
        if starts_upper {
            // rubash#2720: the dynamic assignment hooks below live on the
            // global dynamic cell; a name owned by a plain local/tempenv
            // binding takes the generic store like any ordinary variable.
            let shadowed = self
                .dynamic_values
                .is_some_and(|context| context.name_shadowed(name));
            if name == "SECONDS" && !shadowed {
                // Assignment resets the reference point so the dynamic value
                // becomes the assigned number and grows from there, matching
                // the parameter-assignment path in temporary_assignments.rs.
                let assigned = value.parse::<i64>().unwrap_or(0);
                let start = self
                    .env_vars
                    .get(SHELL_START_EPOCH)
                    .and_then(|value| value.parse::<i64>().ok())
                    .unwrap_or_else(current_epoch_seconds);
                let elapsed = current_epoch_seconds() - start;
                self.env_vars
                    .insert(SECONDS_OFFSET.to_string(), (assigned - elapsed).to_string());
                set_session_env(name, value);
                return;
            }
            if name == "RANDOM" && !shadowed {
                if let Some(state) = self.random_state {
                    // GNU variables.c:1393-1408 assign_random: a non-numeric
                    // value fails valid_number and returns without reseeding;
                    // a numeric seed runs sbrand — rseed = seed,
                    // last_random_value = 0.
                    if let Ok(seed) = value.trim().parse::<i64>() {
                        state.rseed.set(seed as u32);
                        state.last_value.set(0);
                    }
                }
            }
            if name == "SRANDOM" && !shadowed {
                return;
            }
        }
        // GNU expr.c assigns through bind_variable: a nameref lvalue resolves
        // to its cell — an empty cell adopts the assigned text after
        // valid_nameref_value (invalid -> sh_invalidid, recorded in the
        // evaluation-order event log at this production point), an
        // already-invalid cell stays unchanged, and a valid cell forwards
        // the write to the referenced variable or element.
        if attrs.nameref {
            let cell = self.env_vars.get(name).cloned().unwrap_or_default();
            let cell_valid = is_shell_name(&cell) || parse_array_subscript(&cell).is_some();
            if !cell_valid {
                if cell.is_empty() {
                    if is_shell_name(&value) || parse_array_subscript(&value).is_some() {
                        let old_value = self.env_vars.get(name).cloned();
                        self.env_vars.insert(name.to_string(), value.clone());
                        super::super::super::record_arith_write(name, old_value);
                        sync_shell_assignment_session_env(self.env_vars, name, &value);
                        // rubash#1551 sv_path: initializing a nameref
                        // cell named PATH is still a PATH bind.
                        if name == "PATH" {
                            crate::builtins::hash::flush_command_hash_table(self.env_vars);
                        }
                    } else {
                        // rubash#3246: GNU variables.c:3076-3079
                        // bind_variable_internal fails an empty-cell
                        // nameref adoption of an invalid value via
                        // sh_invalidid(value)
                        // (builtins/common.c:208), and expr.c:331-354
                        // expr_bind_variable does NOT longjmp on the
                        // NULL bind — evaluation continues and the
                        // assignment yields its RHS value. Record the
                        // diagnostic in the evaluation-order event log
                        // here, at the bind point, like the `a[]` bind
                        // above: the old single-slot nameref marker
                        // could only hold the last failure, was
                        // reported after the boundary (out of order
                        // with the locale warnings), forced status 1
                        // on the (( ))/let reporters, and leaked into
                        // the next command on the fast-assignment
                        // route. One failed bind is one event: two
                        // namerefs in one expression print two lines,
                        // in order.
                        self.record_diag(ArithEvalDiag::InvalidIdentifier(value));
                    }
                }
                return;
            }
            // Follow the chain to the last resolvable cell (NAMEREF_MAX=8).
            let mut target = cell;
            for _ in 0..8 {
                let base = target.split('[').next().unwrap_or(target.as_str());
                if !is_marked_var(self.env_vars, NAMEREF_VARS, base) {
                    break;
                }
                let next = self.env_vars.get(base).cloned().unwrap_or_default();
                if next.is_empty() || next == target {
                    break;
                }
                target = next;
            }
            if let Some((elem_base, subscript)) = target.split_once('[') {
                if let Some(subscript) = subscript.strip_suffix(']') {
                    let stripped = strip_arith_double_quotes(subscript);
                    // GNU arrayfunc.c:1373-1377 array_expand_index
                    // clears this_command_name around evalexp
                    // (rubash#3295).
                    let (index, _cat) = {
                        let _arith_label =
                            crate::executor::arithmetic::arith_eval_label_scope(None);
                        eval_mutable_arith_value_with_random(
                            &stripped,
                            self.env_vars,
                            self.random_state,
                            self.dynamic_values,
                            self.cells,
                        )
                    };
                    if let Some(index) = index {
                        self.set_array_element(
                            elem_base,
                            index,
                            value.parse::<i128>().unwrap_or(0),
                            &format!("{elem_base}[{subscript}]"),
                        );
                        return;
                    }
                }
            }
            let base_target = target.split('[').next().unwrap_or(target.as_str());
            if is_marked_var(self.env_vars, READONLY_VARS, base_target) {
                self.env_vars.insert(
                    "__RUBASH_ARITH_READONLY_ERROR".to_string(),
                    base_target.to_string(),
                );
                super::super::super::record_arith_readonly_event(base_target);
                return;
            }
            // GNU expr.c:350: a nameref chain ending at an att_noassign
            // variable fails the bind silently (rubash#2369).
            if is_live_noassign_bash_array(self.env_vars, base_target) {
                self.env_vars.insert(
                    "__RUBASH_ARITH_NOASSIGN_ERROR".to_string(),
                    base_target.to_string(),
                );
                return;
            }
            let numeric = value.parse::<i128>().unwrap_or(0);
            self.set_variable(base_target, numeric);
            return;
        }
        // GNU expr.c: an unsubscripted array name in arithmetic denotes
        // element 0 for writes as well as reads — the bind lands on that
        // element and the remaining elements survive; rebinding the name
        // to the scalar text collapses the whole array (rubash#1614). An
        // associative name takes key "0" the same way (verified GNU
        // 5.3.20: declare -A m=([x]=1 [y]=2); $((m=5)) leaves
        // m=([0]="5" [y]="2" [x]="1")).
        if attrs.array {
            let numeric = value.parse::<i128>().unwrap_or(0);
            self.set_array_element(name, 0, numeric, &format!("{name}[0]"));
            return;
        }
        if attrs.assoc {
            let numeric = value.parse::<i128>().unwrap_or(0);
            self.set_assoc_element(name, "0", numeric);
            return;
        }
        // GNU expr.c's assignment lands on the shell variable; the process
        // env mirror only tracks exported (or host-special) names — same
        // rule as sync_shell_assignment_session_env. Run before moving `value`
        // into `env_vars` to avoid cloning `value`.
        sync_shell_assignment_session_env(self.env_vars, name, &value);
        let old_value = if let Some(slot) = self.env_vars.get_mut(name) {
            Some(std::mem::replace(slot, value))
        } else {
            self.env_vars.insert(name.to_string(), value)
        };
        super::super::super::record_arith_write(name, old_value);
        // GNU variables.c:5819/5919 sv_path -> phash_flush (rubash#1551):
        // an arithmetic bind of PATH is a bind.
        if starts_upper && name == "PATH" {
            crate::builtins::hash::flush_command_hash_table(self.env_vars);
        }
    }

    pub(in super::super) fn set_array_element(
        &mut self,
        name: &str,
        index: i128,
        value: i128,
        bind_display: &str,
    ) {
        if is_live_noassign_bash_array(self.env_vars, name) {
            return;
        }
        arith_begin_write(self.env_vars);
        if self.append_array_element(name, index, value) {
            return;
        }
        let mut entries = self
            .env_vars
            .get(name)
            .map(|value| indexed_array_entries(value))
            .unwrap_or_default();
        let index = if index < 0 {
            let storage = format_indexed_array_storage(entries.clone());
            let Some(index) = resolve_indexed_array_subscript(&storage, index) else {
                // GNU assign_array_element_internal (arrayfunc.c:425-435):
                // a negative subscript that stays negative after the
                // count-back-from-end wrap fails the bind with
                // err_badarraysub on the full lvalue token as written
                // (`a[0-4]`, `a[ -4 ]` — the name assign_array_element
                // received) and stores nothing (rubash#2341; the read
                // side's bare-name INDEX_ERROR line is a separate diag).
                self.record_diag(ArithEvalDiag::BadSubscript(bind_display.to_string()));
                return;
            };
            index
        } else {
            let Ok(index) = usize::try_from(index) else {
                return;
            };
            index
        };
        entries.insert(index, value.to_string());
        let value = format_indexed_array_storage(entries);
        let old_value = self.env_vars.get(name).cloned();
        self.env_vars.insert(name.to_string(), value);
        super::super::super::record_arith_write(name, old_value);
        mark_env_name(self.env_vars, ARRAY_VARS, name);
        // No structured store here (parser context): mark typed cells
        // dirty so reads re-parse instead of trusting a stale cell.
        arith_note_rebuilt(name);
        self.env_vars.mark_array_cells_dirty();
    }

    /// The one-element form of the indexed store. A negative subscript counts
    /// from the end; one that stays negative is left to the general path,
    /// which words the diagnostic.
    fn append_array_element(&mut self, name: &str, index: i128, value: i128) -> bool {
        let Some(cells) = self.cells else {
            return false;
        };
        let index = if index >= 0 {
            index
        } else if arith_cells_usable(self.env_vars) {
            match arith_max_index(self.env_vars, cells, name) {
                Some(max) => i128::from(max) + 1 + index,
                None => return false,
            }
        } else {
            return false;
        };
        let Ok(index) = i64::try_from(index) else {
            return false;
        };
        index >= 0
            && arith_write_element(
                self.env_vars,
                cells,
                name,
                ElementKey::Index(index),
                &value.to_string(),
            )
    }

    pub(in super::super) fn set_assoc_element(&mut self, name: &str, key: &str, value: i128) {
        if key.is_empty() {
            // GNU arrayfunc.c:402-407 assign_array_element_internal: an empty
            // akey fails err_badarraysub and returns NULL before
            // bind_assoc_variable — nothing is stored. (The `(( C['']=1 ))`
            // family reaches its own diagnostic through ArithLValue::
            // AssocEmptyKey; this guard covers any other caller spelling.)
            return;
        }
        arith_begin_write(self.env_vars);
        if let Some(cells) = self.cells {
            let key = ElementKey::Assoc(key.to_string());
            if arith_write_element(self.env_vars, cells, name, key, &value.to_string()) {
                return;
            }
        }
        let mut entries = self
            .env_vars
            .get(name)
            .map(|value| assoc_entries(value))
            .unwrap_or_default();
        let value = value.to_string();
        if let Some((_, existing)) = entries.iter_mut().find(|(entry_key, _)| entry_key == key) {
            *existing = value;
        } else {
            entries.push((key.to_string(), value));
        }
        let had_value = self.env_vars.contains_key(name);
        self.env_vars
            .insert(name.to_string(), format_assoc_storage(entries));
        // The name stays out of the write log: the boundary would turn an
        // assoc cell into a scalar. The element log owns it.
        arith_note_rebuilt(name);
        if !is_marked_var(self.env_vars, ASSOC_VARS, name) {
            // GNU arrayfunc.c:481/497 find_or_make_array_variable: an
            // existing scalar converts through convert_var_to_assoc (a
            // 128-bucket table); an unbound name takes a fresh
            // ASSOC_HASH_BUCKETS table.
            if had_value {
                mark_env_name(self.env_vars, ASSOC_128_VARS, name);
            } else {
                unmark_env_name(self.env_vars, ASSOC_128_VARS, name);
            }
        }
        mark_env_name(self.env_vars, ASSOC_VARS, name);
        // No structured store here (parser context): mark typed cells
        // dirty so assoc reads re-parse instead of trusting a stale cell
        // (same discipline as the indexed element store above).
        self.env_vars.mark_array_cells_dirty();
    }
}

/// Whether a variable value is a pure digit string (optional sign) with
/// a leading zero and more than one digit (`08`, `010`, `-09`): GNU
/// strlong reads every such value in the octal arm, never as decimal.
pub(super) fn leading_zero_digit_string(value: &str) -> bool {
    let digits = match value.as_bytes().first() {
        Some(b'-' | b'+') => &value[1..],
        _ => value,
    };
    digits.len() > 1 && digits.starts_with('0') && digits.bytes().all(|byte| byte.is_ascii_digit())
}

/// GNU expr.c:1539/1557 strlong's `0nnn -> base 8` arm for variable
/// VALUES: a leading zero followed only by octal digits (with an optional
/// sign) is octal. Returns None for `0`, `0x...`, non-octal tails like
/// `09`, and non-numeric text so those keep their existing paths.
pub(super) fn strlong_leading_zero_octal(value: &str) -> Option<i128> {
    let (sign, digits) = match value.as_bytes().first() {
        Some(b'-') => (-1i128, &value[1..]),
        Some(b'+') => (1i128, &value[1..]),
        _ => (1i128, value),
    };
    let rest = digits.strip_prefix('0')?;
    if rest.is_empty() || !rest.bytes().all(|byte| (b'0'..=b'7').contains(&byte)) {
        return None;
    }
    i128::from_str_radix(rest, 8)
        .ok()
        .map(|number| sign * number)
}
