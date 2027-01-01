//! Fast-path scalar bind, integer literal evaluation, and compound-append helpers.

use super::assoc_in_place::{spells_apostrophe, splices_verbatim};
use super::*;

impl Executor {
    /// #609 slice 2: marks-free plain scalar bind. GNU subst.c:3524
    /// do_assignment_internal -> variables.c:3225 bind_variable (->:3054)
    /// is one hash insert with the value moved once; rubash pays two
    /// stores plus ten attribute probes. One attr_of probe (variables.h
    /// att_* word) whitelists the shape; identical values skip both
    /// stores, otherwise both are written together so the #616/#618
    /// mirror-must-never-go-stale rule holds. None = fall through.
    ///
    /// F7 widening: admission is by attribute SHAPE plus a closed
    /// registry of names whose bind semantics live INSIDE
    /// apply_shell_assignment_inner itself.
    /// - Attributes: only att_exported may be set, plus ONE further
    ///   shape — att_integer alone (with or without att_exported) when
    ///   the RHS is a pure numeric literal, whose evalexp result the
    ///   lane computes in closed form (eval_integer_literal, after
    ///   expr.c strlong()); every non-literal integer RHS still falls
    ///   through to the real evalexp. Every other bit makes the
    ///   generic tail perform work this lane must not skip
    ///   (att_integer with an expression RHS -> variables.c:2937
    ///   make_variable_value evalexp; att_uppercase / att_lowercase /
    ///   capcase -> the case conversion in the same function;
    ///   att_nameref -> find_variable_nameref resolution; att_array /
    ///   att_assoc -> arrayfunc.c storage machinery; att_readonly ->
    ///   the readonly refusal; att_declared_unset -> the tail's
    ///   DECLARED_UNSET unmark). An exported-only variable's generic
    ///   tail is exactly this lane's dual store: children are served
    ///   from the spawn env built off the EXPORTED mark (#916), and
    ///   set_session_env is gated to the process-env name set, which
    ///   is excluded separately below.
    /// - The name registry below holds only names with an INNER bind
    ///   arm in apply_shell_assignment_inner: dynamic write-back
    ///   (SECONDS / RANDOM / SRANDOM), swallow dynamics and noassign
    ///   arrays (BASHPID, BASH_SUBSHELL, FUNCNAME, LINENO, BASH_COMMAND,
    ///   BASH_ARGC / BASH_ARGV, BASH_LINENO, BASH_SOURCE, PIPESTATUS),
    ///   and the sv_ignoreeof option sync (IGNOREEOF / ignoreeof,
    ///   variables.c:6205). GLOBIGNORE is the one funnel-side name in
    ///   the registry: its sv_globignore dotglob sync (variables.c:5778)
    ///   runs in apply_shell_assignment AFTER the inner call, so a bind
    ///   performed here would still see the hook on the inner path —
    ///   but this lane's other caller (command_prepare's
    ///   bare-assignment fast path) never runs the funnel, so the name
    ///   is refused here to keep every bind of it on a hook-running
    ///   path. OPTIND is deliberately NOT in it: GNU
    ///   creates OPTIND with att_integer (`declare -i OPTIND="1"`),
    ///   so it reaches this lane through the integer-literal shape
    ///   above, not as a plain name — its only inner act beyond the
    ///   integer evaluation is dropping the __RUBASH_GETOPTS_OFFSET
    ///   shadow, and the sv_optind hook (variables.c:5817) is carried
    ///   by apply_shell_assignment's funnel, which drops BOTH getopts
    ///   shadows after every bind attempt on every path — so the dual
    ///   store of the evaluated value here is the whole observable
    ///   effect of an OPTIND bind.
    ///   (The tempenv shadow gate keeps its own copy of the wider list
    ///   for a different decision — whether a tempvar may shadow at
    ///   all — and is not synced with this registry.)
    /// - allexport no longer excludes: the generic tail's only extra
    ///   act for this shape is applying att_exported after the store
    ///   (GNU bind_variable_internal does the same under
    ///   mark_modified_vars, variables.c:3170), which the lane performs
    ///   on its success exits below.
    pub(in crate::executor) fn bind_marks_free_scalar(
        &mut self,
        base: &str,
        value: &str,
    ) -> Option<bool> {
        // Attribute shape: no att_* bit other than att_exported — plus
        // one shape more: att_integer ALONE (with or without exported)
        // whose RHS is a pure numeric literal. A GNU integer bind runs
        // evalexp (variables.c:2937-2946); for a literal-only RHS that
        // evaluation is a closed-form digit accumulation, reproduced
        // exactly by eval_integer_literal below (checked i64: overflow
        // or any non-literal shape falls through to the generic evalexp
        // path, so expression shapes, name references and every
        // error/DISCARD shape keep the generic behaviour bit-for-bit).
        // This is also OPTIND's lane: GNU creates OPTIND with
        // att_integer (`declare -i OPTIND="1"`), so `OPTIND=1` is an
        // integer-literal bind, not a plain one.
        let mut non_export_attrs = self.shell_state.env_vars.attr_of(base);
        non_export_attrs.exported = false;
        let integer_literal = if non_export_attrs.integer {
            let mut only_integer = non_export_attrs;
            only_integer.integer = false;
            if only_integer == VarAttrs::default() {
                self.eval_simple_integer_expr(value)
            } else {
                None
            }
        } else {
            None
        };
        if base.contains('[')
            || value.starts_with(COMPOUND_ASSIGNMENT_MARKER)
            || value.starts_with(STORAGE_WORD_PREFIX)
            || matches!(
                base,
                "IGNOREEOF"
                    | "ignoreeof"
                    | "SECONDS"
                    | "RANDOM"
                    | "SRANDOM"
                    | "BASHPID"
                    | "BASH_SUBSHELL"
                    | "FUNCNAME"
                    | "LINENO"
                    | "BASH_COMMAND"
                    | "BASH_ARGC"
                    | "BASH_ARGV"
                    | "BASH_LINENO"
                    | "BASH_SOURCE"
                    | "PIPESTATUS"
                    | "GLOBIGNORE"
            )
            || shell_assignment_needs_session_env(base)
            || (non_export_attrs != VarAttrs::default() && integer_literal.is_none())
            || is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, base)
        {
            return None;
        }
        let allexport = self.shell_state.env_vars.shell_option_enabled("allexport");
        self.pending_scalar_assignment = false;
        // For an integer-literal bind the stored form is the evaluated
        // canonical decimal, exactly what the generic tail stores; the
        // skip/store logic below then runs on that value unchanged.
        let mut int_buf = [0u8; 24];
        let value = match integer_literal {
            Some(evaluated) => Self::format_i64_stack(evaluated, &mut int_buf),
            None => value,
        };
        // Single lookup per store: check readonly, update in place only when
        // the existing string differs (skipping allocations and writes on
        // identical rebinds without doing separate `get` probes first).
        match self.shell_state.variables.get_mut(base) {
            Some(v) => {
                // The in-place write below skips VariableStore::set, so
                // enforce its readonly refusal here (the word above should
                // already have excluded it).
                if v.readonly {
                    return None;
                }
                match &mut v.value {
                    crate::shell::ShellValue::Scalar(cur) => {
                        if cur != value {
                            cur.clear();
                            cur.push_str(value);
                        }
                    }
                    _ => return None,
                }
            }
            None => {
                if self
                    .shell_state
                    .variables
                    .set(base.to_string(), crate::shell::Variable::scalar(value))
                    .is_err()
                {
                    return None;
                }
            }
        }
        if let Some(cur) = self.shell_state.env_vars.get_mut(base) {
            if cur != value {
                cur.clear();
                cur.push_str(value);
            }
        } else {
            self.shell_state
                .env_vars
                .insert(base.to_string(), value.to_string());
        }
        if allexport {
            self.mark_exported(base);
        }
        Some(true)
    }

    /// Read-only preflight matching `bind_marks_free_scalar`'s acceptance
    /// contract so multi-variable callers can validate every target before
    /// committing the first store.
    pub(in crate::executor) fn can_bind_marks_free_scalar(&self, base: &str, value: &str) -> bool {
        let mut non_export_attrs = self.shell_state.env_vars.attr_of(base);
        non_export_attrs.exported = false;
        let integer_literal = if non_export_attrs.integer {
            let mut only_integer = non_export_attrs;
            only_integer.integer = false;
            if only_integer == VarAttrs::default() {
                self.eval_simple_integer_expr(value)
            } else {
                None
            }
        } else {
            None
        };
        if base.contains('[')
            || value.starts_with(COMPOUND_ASSIGNMENT_MARKER)
            || value.starts_with(STORAGE_WORD_PREFIX)
            || matches!(
                base,
                "IGNOREEOF"
                    | "ignoreeof"
                    | "SECONDS"
                    | "RANDOM"
                    | "SRANDOM"
                    | "BASHPID"
                    | "BASH_SUBSHELL"
                    | "FUNCNAME"
                    | "LINENO"
                    | "BASH_COMMAND"
                    | "BASH_ARGC"
                    | "BASH_ARGV"
                    | "BASH_LINENO"
                    | "BASH_SOURCE"
                    | "PIPESTATUS"
                    | "GLOBIGNORE"
            )
            || shell_assignment_needs_session_env(base)
            || (non_export_attrs != VarAttrs::default() && integer_literal.is_none())
            || is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, base)
        {
            return false;
        }
        match self.shell_state.variables.get(base) {
            Some(v) => !v.readonly && matches!(v.value, crate::shell::ShellValue::Scalar(_)),
            None => true,
        }
    }

    #[inline]
    fn format_i64_stack(value: i64, buf: &mut [u8; 24]) -> &str {
        let mut cursor = std::io::Cursor::new(&mut buf[..]);
        use std::io::Write as _;
        let _ = write!(cursor, "{value}");
        let len = cursor.position() as usize;
        std::str::from_utf8(&buf[..len]).unwrap_or("0")
    }

    /// Zero-allocation fast path for simple `declare -i` RHS expressions:
    /// a single numeric literal, a single plain scalar variable holding a
    /// numeric literal (or empty/unset), or one binary `+`/`-`/`*`/`/`/`%`
    /// operation over two such atoms with checked `i64` arithmetic. Any
    /// overflow, division by zero, `set -u` unbound variable, nameref, array,
    /// dynamic variable, or compound expression returns `None` so the generic
    /// `evalexp` path handles it identically.
    pub(super) fn eval_simple_integer_expr(&self, value: &str) -> Option<i64> {
        if let Some(atom) = self.eval_simple_integer_atom(value) {
            return Some(atom);
        }
        let trimmed = value.trim_matches(|c: char| c.is_ascii_whitespace());
        let bytes = trimmed.as_bytes();
        if bytes.len() < 3 {
            return None;
        }
        let op_idx =
            bytes.iter().enumerate().skip(1).find_map(|(idx, &b)| {
                matches!(b, b'+' | b'-' | b'*' | b'/' | b'%').then_some(idx)
            })?;
        let op = bytes[op_idx];
        let lhs = &trimmed[..op_idx];
        let rhs = &trimmed[op_idx + 1..];
        if rhs
            .as_bytes()
            .first()
            .is_none_or(|b| matches!(b, b'+' | b'-' | b'*' | b'/' | b'%' | b'='))
        {
            return None;
        }
        let a = self.eval_simple_integer_atom(lhs)?;
        let b = self.eval_simple_integer_atom(rhs)?;
        match op {
            b'+' => a.checked_add(b),
            b'-' => a.checked_sub(b),
            b'*' => a.checked_mul(b),
            b'/' => {
                if b == 0 {
                    None
                } else {
                    a.checked_div(b)
                }
            }
            b'%' => {
                if b == 0 {
                    None
                } else {
                    a.checked_rem(b)
                }
            }
            _ => None,
        }
    }

    fn eval_simple_integer_atom(&self, raw: &str) -> Option<i64> {
        if let Some(n) = Self::eval_integer_literal(raw) {
            return Some(n);
        }
        let token = raw.trim_matches(|c: char| c.is_ascii_whitespace());
        if !is_shell_name(token)
            || matches!(
                token,
                "SECONDS"
                    | "RANDOM"
                    | "SRANDOM"
                    | "LINENO"
                    | "BASHPID"
                    | "BASH_SUBSHELL"
                    | "EPOCHSECONDS"
                    | "EPOCHREALTIME"
            )
        {
            return None;
        }
        let env = &self.shell_state.env_vars;
        let attrs = env.attr_of(token);
        if attrs.nameref || attrs.array || attrs.assoc || attrs.declared_unset {
            return None;
        }
        match env.get(token) {
            Some(stored) => {
                if stored.starts_with(STORAGE_WORD_PREFIX) {
                    return None;
                }
                if stored
                    .trim_matches(|c: char| c.is_ascii_whitespace())
                    .is_empty()
                {
                    Some(0)
                } else {
                    Self::eval_integer_literal(stored)
                }
            }
            None => {
                if env.shell_option_enabled("nounset") {
                    None
                } else {
                    Some(0)
                }
            }
        }
    }

    /// Closed-form evalexp for a PURE numeric literal RHS — the only
    /// integer-bind shape the scalar lane evaluates itself. The grammar
    /// is GNU expr.c `strlong()`'s single-literal token: optional
    /// surrounding whitespace, one optional sign, then decimal /
    /// 0-octal / 0x-hex / base#digits with strlong's digit values
    /// (bases <= 36 read letters case-insensitively; above that
    /// a-z = 10..35, A-Z = 36..61, @ = 62, _ = 63) and its base range
    /// (2..=64, written in plain decimal). Accumulation is CHECKED
    /// i64: overflow, an invalid digit for the base, an out-of-range
    /// or leading-zero base, or ANY other shape (names, operators,
    /// internal whitespace, empty) returns None, and the generic
    /// evalexp path then reproduces the true result or error — so
    /// this can only ever skip work, never change an outcome.
    fn eval_integer_literal(value: &str) -> Option<i64> {
        fn digit_value(c: char, base: i64) -> Option<i64> {
            let v = match c {
                '0'..='9' => i64::from(c as u32 - '0' as u32),
                'a'..='z' => 10 + i64::from(c as u32 - 'a' as u32),
                'A'..='Z' => {
                    if base <= 36 {
                        10 + i64::from(c as u32 - 'A' as u32)
                    } else {
                        36 + i64::from(c as u32 - 'A' as u32)
                    }
                }
                '@' => 62,
                '_' => 63,
                _ => return None,
            };
            (v < base).then_some(v)
        }
        fn accumulate(digits: &str, base: i64) -> Option<i64> {
            let mut acc: i64 = 0;
            for c in digits.chars() {
                acc = acc.checked_mul(base)?.checked_add(digit_value(c, base)?)?;
            }
            Some(acc)
        }
        let text = value.trim_matches(|c: char| c.is_ascii_whitespace());
        let (negative, rest) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        if rest.is_empty() {
            return None;
        }
        let magnitude = if let Some((base_text, digits)) = rest.split_once('#') {
            if digits.is_empty()
                || base_text.is_empty()
                || !base_text.bytes().all(|b| b.is_ascii_digit())
                || (base_text.len() > 1 && base_text.starts_with('0'))
            {
                return None;
            }
            let base: i64 = base_text.parse().ok()?;
            if !(2..=64).contains(&base) {
                return None;
            }
            accumulate(digits, base)?
        } else if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            if hex.is_empty() {
                return None;
            }
            accumulate(hex, 16)?
        } else if rest.len() > 1 && rest.starts_with('0') {
            accumulate(rest, 8)?
        } else {
            accumulate(rest, 10)?
        };
        if negative {
            magnitude.checked_neg()
        } else {
            Some(magnitude)
        }
    }

    /// rubash#616 (plan Phase 1c): apply a compound `a+=(...)` write straight
    /// to the canonical mirror and the structured cell. The decode was seeded
    /// from that same cell (`indexed_array_cell`), so `outcome.appended` is
    /// exactly what GNU's assign_compound_array_list (arrayfunc.c:700)
    /// stored; the mirror grows by those segments alone. An index at or below
    /// the old maximum shadows (or follows) earlier segments until the next
    /// render, which `array_splice_budget` bounds.
    ///
    /// Returns `false` — leaving the mirror and the cell untouched — when the
    /// cell is absent or readonly, when the mirror is not the canonical
    /// `STORAGE_WORD_PREFIX(...)` render the in-place segment patch requires,
    /// or when such a write is over budget or has a value to re-spell, so
    /// every other shape falls back to `render_indexed_outcome`. The mirror
    /// is extended BEFORE the cell: if the cell write is then refused, the
    /// caller's fallback re-renders and re-syncs from the mirror, landing on
    /// the correct value rather than a stale one.
    pub(super) fn apply_compound_append_in_place(
        &mut self,
        name: &str,
        outcome: &super::arrays::IndexedAppendOutcome,
    ) -> bool {
        if outcome.appended.is_empty() {
            return false;
        }
        let variables = &self.shell_state.variables;
        let Some((mut len, max)) = variables.indexed_array_shape(name) else {
            return false;
        };
        if variables
            .get(name)
            .is_some_and(|variable| variable.readonly)
        {
            return false;
        }
        let mut last = max;
        let tail = outcome.appended.iter().all(|(index, _)| {
            let index = i64::try_from(*index).unwrap_or(i64::MAX);
            last.replace(index).is_none_or(|last| last < index)
        });
        let segments = outcome.appended.iter();
        let segments = segments.map(|(index, value)| (*index, value.as_str()));
        if tail
            && append_indexed_tail_segments(&mut self.shell_state.env_vars, name, segments)
                .is_some()
        {
            // `all`: a refused cell write stops here, and the caller renders.
            return outcome.appended.iter().all(|(index, value)| {
                len += 1;
                let index = i64::try_from(*index).unwrap_or(i64::MAX);
                self.shell_state
                    .variables
                    .extend_indexed_element(name, index, value, len)
            });
        }
        let variables = &self.shell_state.variables;
        let mut below = 0u32;
        let mut shadowed = Vec::with_capacity(outcome.appended.len());
        for (index, value) in &outcome.appended {
            let typed_index = i64::try_from(*index).unwrap_or(i64::MAX);
            let old = variables.indexed_element(name, typed_index);
            if max.is_some_and(|max| typed_index <= max) {
                if !splices_verbatim(value) || !old.is_none_or(splices_verbatim) {
                    return false;
                }
                below += 1;
            }
            shadowed.push(old.is_some());
        }
        if below > 0 {
            let budget = self.shell_state.array_splice_budget.get(name).copied();
            if below > budget.unwrap_or(0) {
                // The full path renders canonically now.
                self.shell_state
                    .array_splice_budget
                    .insert(name.to_string(), len.max(1) as u32);
                return false;
            }
        }
        // One verdict for the whole list, before the first splice.
        let escapes = outcome
            .appended
            .iter()
            .any(|(_, value)| spells_apostrophe(value));
        let probe = if escapes { "\\'" } else { "" };
        if !self
            .shell_state
            .env_vars
            .admits_segment(name, probe, below > 0)
        {
            return false;
        }
        // Segment by segment through `edit_element`, which keeps the parsed
        // view and the canonical mark a tail `unset` relies on. A shadowing
        // segment or one a full render could spell differently drops the mark
        // there. Only the first call can refuse (the string's shape), leaving
        // it untouched.
        for ((index, value), replaced) in outcome.appended.iter().zip(&shadowed) {
            if !append_indexed_element_segment(
                &mut self.shell_state.env_vars,
                name,
                *index,
                value,
                *replaced,
            ) {
                return false;
            }
        }
        for ((index, value), replaced) in outcome.appended.iter().zip(&shadowed) {
            let typed_index = i64::try_from(*index).unwrap_or(i64::MAX);
            len += usize::from(!replaced);
            if !self
                .shell_state
                .variables
                .extend_indexed_element(name, typed_index, value, len)
            {
                return false;
            }
        }
        if let Some(budget) = self.shell_state.array_splice_budget.get_mut(name) {
            *budget = budget.saturating_sub(below);
        }
        true
    }
}

/// rubash#616 (plan Phase 1c): the render for an `append_array_value` outcome
/// that was NOT applied in place. An outcome without a full element map
/// (see `IndexedAppendOutcome::entries`), so the map is rebuilt from the
/// structured `cell` the scan read, or else the mirror `current`, and the written elements are folded back in — byte-identical
/// to what the scan would have rendered itself.
pub(super) fn render_indexed_outcome(
    current: &str,
    cell: Option<&BTreeMap<i64, String>>,
    outcome: super::arrays::IndexedAppendOutcome,
) -> String {
    match outcome.entries {
        Some(entries) => format_indexed_array_storage(entries),
        None => {
            let mut entries: BTreeMap<usize, String> = match cell {
                Some(cell) => cell
                    .iter()
                    .filter_map(|(index, value)| {
                        Some((usize::try_from(*index).ok()?, value.clone()))
                    })
                    .collect(),
                None => indexed_array_entries(current),
            };
            entries.extend(outcome.appended);
            format_indexed_array_storage(entries)
        }
    }
}
