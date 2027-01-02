use super::*;
use std::borrow::Cow;

/// Plain non-negative ASCII decimal literal (`0` or `[1-9][0-9]*`, <= 18 digits)
/// that both arithmetic evaluation and Rust parse identically without base-0
/// octal ambiguity or variable/expansion side effects.
#[inline]
fn fast_plain_decimal_subscript(subscript: &str) -> Option<i128> {
    let bytes = subscript.as_bytes();
    if bytes.is_empty() || bytes.len() > 18 {
        return None;
    }
    if bytes[0] == b'0' {
        return (bytes.len() == 1).then_some(0);
    }
    let mut acc: i128 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc * 10 + i128::from(b - b'0');
    }
    Some(acc)
}

/// Non-empty associative subscript containing only safe literal key bytes
/// (no quotes, backslashes, expansions, globs, or tilde) so deferred
/// `quote_remove_ansi_c_spans` + `resolve_array_subscript` is an identity op.
#[inline]
fn is_plain_literal_assoc_subscript(subscript: &str) -> bool {
    !subscript.is_empty()
        && subscript
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Fast split for plain `name[sub]` operands without nested brackets, quotes,
/// backslashes, or backticks. Falls back to `parse_array_subscript` otherwise.
#[inline]
fn fast_plain_array_subscript(name: &str) -> Option<(&str, &str)> {
    let bytes = name.as_bytes();
    if bytes.last() != Some(&b']') {
        return None;
    }
    let open = bytes.iter().position(|&b| b == b'[')?;
    let base = &name[..open];
    if !is_shell_name(base) {
        return None;
    }
    let sub = &name[open + 1..bytes.len() - 1];
    if sub.is_empty()
        || sub
            .bytes()
            .any(|b| matches!(b, b'[' | b']' | b'\'' | b'"' | b'\\' | b'`'))
    {
        return None;
    }
    Some((base, sub))
}

impl Executor {
    /// GNU variables.c:2051-2075 find_variable_last_nameref (as used by
    /// `unset -n`, builtins/set.def:925): the variable the nounset/readonly
    /// checks run against — the last nameref in the chain, or NAME itself
    /// when it is not a nameref. Returns None when NAME does not exist or
    /// the chain hits an empty nameref cell (variables.c:2065-2066 returns
    /// NULL with vflags=0), which is why GNU silently unbinds a readonly
    /// nameref whose cell is empty.
    pub(super) fn last_nameref_for_unset(&self, name: &str) -> Option<String> {
        if !self.shell_state.env_vars.contains_key(name)
            && self.shell_state.variables.get(name).is_none()
        {
            return None;
        }
        if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name) {
            return Some(name.to_string());
        }
        let mut last = name.to_string();
        let mut seen = HashSet::from([last.clone()]);
        // GNU variables.h:181 NAMEREF_MAX.
        for _ in 0..8 {
            // GNU variables.c:2064-2066: a missing or empty nameref cell
            // ends the search with NULL (vflags=0), so the caller skips the
            // nounset/readonly checks yet still unbinds NAME itself.
            let cell = self.shell_state.env_vars.get(&last)?;
            if cell.is_empty() {
                return None;
            }
            if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, cell) {
                break;
            }
            if !seen.insert(cell.clone()) {
                return None;
            }
            last = cell.clone();
        }
        Some(last)
    }

    /// GNU builtins/set.def:990-1010 (unset_builtin): `unset -v` of a
    /// nameref whose cell is an array reference unbinds the referenced
    /// element and keeps the nameref; a subscripted name whose base is a
    /// nameref resolves the subscript against the referenced array
    /// (nameref3/nameref15.sub). Returns Some(status) when this call handled
    /// the operand and the ordinary variable path must be skipped.
    /// `oneword` carries the operand's W_ARRAYREF flag (builtins/
    /// common.c:1050-1051 VA_ONEWORD|VA_NOEXPAND): GNU threads the same
    /// vflags through find_variable's nameref walk into
    /// unbind_array_element (builtins/set.def:887), so the subscripted
    /// arm below must split verbatim and re-call with the same
    /// (arrayref, oneword) pair as the direct W_ARRAYREF call site
    /// (rubash#3521). The plain-cell arm keeps (false, false): GNU
    /// applies valid_array_reference(cell, 0) there (set.def:990-1010),
    /// and a quote/backtick-key cell cannot even be created
    /// (`declare -n` rejects it), so no verbatim split is reachable.
    pub(in crate::executor) fn unset_through_nameref(
        &mut self,
        name: &str,
        oneword: bool,
        diag: &mut crate::executor::builtin_diag::Diag,
    ) -> Option<u8> {
        if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name) {
            // GNU builtins/set.def:925/990-1014: `unset` of a nameref walks to
            // the LAST nameref in the chain (find_variable_last_nameref) and
            // unbinds its cell -- a plain-name cell unbinds that variable, an
            // `x[i]` cell unbinds the element. Intermediate namerefs are
            // kept (nameref15.sub: `unset a` on a->b->a[1] keeps both).
            let mut last = name.to_string();
            let mut seen = HashSet::from([name.to_string()]);
            for _ in 0..8 {
                let Some(cell) = self.shell_state.env_vars.get(&last).cloned() else {
                    break;
                };
                if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, &cell)
                    || !seen.insert(cell.clone())
                {
                    break;
                }
                last = cell;
            }
            let cell = self
                .shell_state
                .env_vars
                .get(&last)
                .cloned()
                .unwrap_or_default();
            if parse_array_subscript(&cell).is_some() {
                return self
                    .unset_array_element(&cell, false, false, diag)
                    .or(Some(0));
            }
            // GNU set.def:936-937 + 962-966: the resolved referent is
            // unbound by name; a readonly referent is an error on the
            // referent's name, and a missing referent is a silent no-op.
            if !cell.is_empty() && is_shell_name(&cell) {
                if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &cell) {
                    diag.free(format_args!("{cell}: cannot unset: readonly variable"));
                    return Some(1);
                }
                self.shell_state.env_vars.remove(&cell);
                crate::executor::local_helpers::remove_session_env(&cell);
                self.shell_state.variables.remove(&cell);
                for key in [
                    EXPORTED_VARS,
                    READONLY_VARS,
                    ARRAY_VARS,
                    ASSOC_VARS,
                    ASSOC_128_VARS,
                    INTEGER_VARS,
                    UPPERCASE_VARS,
                    LOWERCASE_VARS,
                    NAMEREF_VARS,
                    DECLARED_UNSET_VARS,
                ] {
                    unmark_env_name(&mut self.shell_state.env_vars, key, &cell);
                }
                return Some(0);
            }
            return None;
        }
        // rubash#3521: a W_ARRAYREF operand (oneword) binds its subscript
        // verbatim — GNU tokenize_array_reference with VA_ONEWORD takes
        // everything up to the LAST `]` (arrayfunc.c:1312-1313), so the
        // quote-aware parse_array_subscript scan misreads quote/backslash/
        // backtick keys here exactly as it did on the direct path (#3493).
        // Split verbatim when oneword, falling back to the quote-aware
        // scan exactly as unset_array_element's oneword arm does.
        let open = name.find('[')?;
        let candidate_base = &name[..open];
        if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, candidate_base) {
            return None;
        }
        let (base, subscript) = (if oneword {
            split_oneword_array_subscript(name).or_else(|| parse_array_subscript(name))
        } else {
            fast_plain_array_subscript(name).or_else(|| parse_array_subscript(name))
        })?;
        if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, base) {
            return None;
        }
        // GNU builtins/set.def:887 + variables.c find_variable: the
        // nameref CHAIN is followed to the referenced array before the
        // element unbinds (the plain-cell arm above already walks it the
        // same way). A single hop leaves `n1[x]` with n1->n2->dict
        // rebuilding `n2[x]` — a name no array arm owns.
        let mut referent = base.to_string();
        let mut seen = HashSet::from([referent.clone()]);
        for _ in 0..8 {
            let Some(cell) = self.shell_state.env_vars.get(&referent).cloned() else {
                break;
            };
            if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, &cell)
                || !seen.insert(cell.clone())
            {
                break;
            }
            referent = cell;
        }
        let cell = self
            .shell_state
            .env_vars
            .get(&referent)
            .filter(|cell| is_shell_name(cell))?;
        let cell = cell.clone();
        // GNU builtins/set.def:887 + builtins/common.c:1050-1051: the
        // W_ARRAYREF word's vflags (VA_ONEWORD|VA_NOEXPAND) travel with
        // the operand through find_variable's nameref walk into
        // unbind_array_element — the two halves of that one vflags word
        // are this call's (arrayref, oneword) pair, so a W_ARRAYREF
        // operand re-calls with (true, true), the same pair the direct
        // W_ARRAYREF call site uses; a non-W_ARRAYREF operand keeps
        // (false, false). With oneword a None must fall through rather
        // than .or(Some(0)): for an indexed/scalar referent the
        // quote-aware re-parse fails, and the caller's validity gate
        // then reports GNU's `not a valid identifier` (probes A8/A9).
        let status =
            self.unset_array_element(&format!("{cell}[{subscript}]"), oneword, oneword, diag);
        if oneword {
            status
        } else {
            status.or(Some(0))
        }
    }

    pub(in crate::executor) fn unset_outer_local_variable(&mut self, name: &str) -> bool {
        if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
            return false;
        }
        // GNU variables.c:makunbound / unbind_variable: if an active tempenv
        // frame sits inside every local scope that shadows `name`, `unset`
        // pops that tempenv binding and immediately reveals the underlying
        // binding (outer local, outer tempenv, or global) without touching
        // outer local scopes or letting command-exit restore clobber later
        // writes (rubash#4681).
        let local_index = self.visible_local_scope_index(name);
        if let Some(tempenv_idx) = self
            .tempenv_frame_snapshots
            .iter()
            .rposition(|frame| frame.saved.contains_key(name))
        {
            let scope_depth = self.tempenv_frame_snapshots[tempenv_idx].scope_depth;
            if local_index.is_none_or(|li| scope_depth > li) {
                if let Some((prev_env, prev_typed, prev_attrs)) =
                    self.tempenv_frame_snapshots[tempenv_idx].saved.remove(name)
                {
                    self.tempenv_frame_snapshots[tempenv_idx]
                        .unset_names
                        .insert(name.to_string());
                    if let Some(&mark) = self.tempenv_marks.get(tempenv_idx) {
                        if let Some(pos) = self.tempenv_names[mark..]
                            .iter()
                            .rposition(|saved| saved == name)
                        {
                            self.tempenv_names.remove(mark + pos);
                        }
                    }
                    restore_optional_shell_var(&mut self.shell_state.env_vars, name, prev_env);
                    self.shell_state.variables.remove(name);
                    if let Some(variable) = prev_typed {
                        let _ = self.shell_state.variables.set(name.to_string(), variable);
                    }
                    set_var_attrs(&mut self.shell_state.env_vars, name, prev_attrs);
                    if matches!(name, "IGNOREEOF" | "ignoreeof") {
                        crate::builtins::set::sync_shell_option_flag(
                            &mut self.shell_state.env_vars,
                            "ignoreeof",
                            false,
                        );
                    }
                    return true;
                }
            }
        }
        let Some(current_scope_index) = self.shell_state.local_var_scopes.len().checked_sub(1)
        else {
            return false;
        };
        let Some(scope_index) = local_index else {
            return false;
        };
        // GNU variables.c:3984-4001 makunbound: unsetting a local in its own
        // context (context == variable_context) — or, with localvar_unset,
        // an outer-context local — disposes the value and reinserts the
        // binding invisible in its owning context. The live binding
        // disappears (lookups report unset instead of falling through to the
        // outer binding), `declare -p` still reports the name's attributes,
        // the local attribute survives a later reassignment, and the frame's
        // saved snapshot still restores the pre-local value at function
        // end. The frame snapshots stay untouched.
        if scope_index == current_scope_index
            || crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "localvar_unset")
        {
            // GNU resets the attributes wholesale — att_local +
            // att_invisible — preserving att_exported only when the local
            // came from a temporary environment (exported_p && tempvar_p).
            // A live tempenv binding of the same name is the provenance
            // marker (`v=t f` where f runs `local v=x` keeps -x; an exported
            // outer variable's local copy does not).
            let keep_exported = is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name)
                && self.tempenv_names.iter().any(|tempenv| tempenv == name);
            self.shell_state.env_vars.remove(name);
            crate::executor::local_helpers::remove_session_env(name);
            self.shell_state.variables.remove(name);
            let mut attrs = VarAttrs {
                declared_unset: true,
                ..VarAttrs::default()
            };
            attrs.exported = keep_exported;
            set_var_attrs(&mut self.shell_state.env_vars, name, attrs);
            // GNU variables.c:6205-6217 sv_ignoreeof: unbinding the variable
            // drives the ignoreeof option off.
            if matches!(name, "IGNOREEOF" | "ignoreeof") {
                crate::builtins::set::sync_shell_option_flag(
                    &mut self.shell_state.env_vars,
                    "ignoreeof",
                    false,
                );
            }
            return true;
        }
        let previous = self.shell_state.local_var_scopes[scope_index].remove(name);
        let attrs = self.shell_state.local_attr_scopes[scope_index]
            .remove(name)
            .unwrap_or_default();
        // GNU variables.c:3959-3980 makunbound: the binding is removed at
        // the context that holds it, so the pre-local binding becomes
        // visible again. The typed owner needs the same restore — leaving
        // the local's stale cell makes `${res-word}` report the variable as
        // still set (varenv10.sub inner/outer).
        let typed_previous = self
            .shell_state
            .local_typed_scopes
            .get_mut(scope_index)
            .and_then(|scope| scope.remove(name));
        restore_optional_shell_var(&mut self.shell_state.env_vars, name, previous.flatten());
        self.shell_state.variables.remove(name);
        if let Some(variable) = typed_previous.flatten() {
            let _ = self.shell_state.variables.set(name.to_string(), variable);
        }
        set_var_attrs(&mut self.shell_state.env_vars, name, attrs);
        // Same sv_ignoreeof hook as the invisible-local branch above.
        if matches!(name, "IGNOREEOF" | "ignoreeof") {
            crate::builtins::set::sync_shell_option_flag(
                &mut self.shell_state.env_vars,
                "ignoreeof",
                false,
            );
        }
        true
    }

    /// `unset name[sub]` for a bracketed operand. Returns Some(status) when
    /// the operand is a bracketed lvalue so it doesn't fall through to
    /// scalar unbinding; the status propagates subscript-expansion errors
    /// (GNU arrayfunc.c:1290-1317 unbind_array_element -> arrayfunc.c:420
    /// expand_array_subscript sets return_code=1 on eval failure).
    /// `arrayref` models `VA_NOEXPAND` from `builtin_arrayref_flags`
    /// (builtins/common.c:1040): the operand word carried W_ARRAYREF, so
    /// `unbind_array_element` (arrayfunc.c:1165) binds the assoc subscript
    /// verbatim — `akey = sub` — instead of running the deferred
    /// `expand_subscript_string` pass.
    /// GNU `variables.c` `shell_compatibility_level` — the single derived
    /// level from `crate::builtins::shopt` (compatNN shopt flags win, else
    /// the strict `BASH_COMPAT` parse, else the 5.3 default). See
    /// `src/builtins/shopt/compat.rs`.
    fn shell_compatibility_level(&self) -> u32 {
        crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars)
    }

    /// Associative twin of `unset_indexed_element_in_place` (assoc.c
    /// assoc_remove: one hash unlink).
    fn unset_assoc_element_in_place(&mut self, name: &str, key: &str) -> bool {
        let state = &mut self.shell_state;
        if state.env_vars.array_cells_dirty() && !state.env_vars.cell_is_fresh(name) {
            return false;
        }
        let Some(crate::shell::ShellValue::AssociativeArray(cell)) =
            state.variables.get(name).map(|variable| &variable.value)
        else {
            return false;
        };
        let Some(element) = cell.get(key) else {
            // Nothing is bound there; on a canonical string a rewrite would
            // change nothing either.
            return state.env_vars.is_canonical_array(name) && !matches!(key, "@" | "*");
        };
        if !crate::executor::arrays::remove_assoc_mirror_segment(
            &mut state.env_vars,
            name,
            key,
            element,
            cell.len(),
        ) {
            return false;
        }
        if !matches!(
            state.variables.remove_associative_element(name, key),
            Ok(Some(_))
        ) {
            crate::executor::arrays::drop_typed_assoc_array(&mut state.variables, name);
        }
        self.note_typed_cell_synced(name);
        true
    }

    /// One-element unset as GNU does it (array.c:611 array_remove): drop the
    /// node from a live structured cell and its segment from the mirror,
    /// leaving every other element unparsed and unrendered. `false` means
    /// nothing changed and the full parse/render path must run.
    fn unset_indexed_element_in_place(&mut self, name: &str, index: i128) -> bool {
        let state = &mut self.shell_state;
        // The same trust gate the typed element reads use.
        if state.env_vars.array_cells_dirty() && !state.env_vars.cell_is_fresh(name) {
            return false;
        }
        let Some(crate::shell::ShellValue::IndexedArray(entries)) =
            state.variables.get(name).map(|variable| &variable.value)
        else {
            return false;
        };
        let count = entries.len();
        // A negative subscript counts back from one past the maximum index.
        let resolved = if index >= 0 {
            index
        } else {
            match entries.keys().next_back().copied() {
                Some(max) => i128::from(max) + 1 + index,
                None => return false,
            }
        };
        let (Ok(typed), Ok(position)) = (i64::try_from(resolved), usize::try_from(resolved)) else {
            return false;
        };
        let Some(element) = entries.get(&typed) else {
            // Nothing is bound there; on a canonical string a rewrite would
            // change nothing either.
            return state.env_vars.is_canonical_array(name) && resolved >= 0;
        };
        if !crate::executor::arrays::remove_indexed_mirror_segment(
            &mut state.env_vars,
            name,
            position,
            element,
            count,
        ) {
            return false;
        }
        if !matches!(
            state.variables.remove_indexed_element(name, typed),
            Ok(Some(_))
        ) {
            crate::executor::arrays::drop_typed_indexed_array(&mut state.variables, name);
        }
        self.note_typed_cell_synced(name);
        true
    }

    pub(in crate::executor) fn unset_array_element(
        &mut self,
        name: &str,
        arrayref: bool,
        oneword: bool,
        diag: &mut crate::executor::builtin_diag::Diag,
    ) -> Option<u8> {
        // rubash#2657: a W_ARRAYREF word (oneword) binds its subscript
        // verbatim - GNU tokenize_array_reference with VA_ONEWORD takes
        // everything up to the LAST `]` (arrayfunc.c:1166, akey = sub
        // verbatim), so the expanded text's quote, backslash and
        // backtick bytes are literal key data, not syntax. The
        // quote-aware parse_array_subscript scan misreads them: a lone
        // quote opens a span that never closes, a backslash escapes the
        // closer, a backtick opens a span - all three fail the scan and
        // the element survives (the quote/backslash cases via the
        // `not a valid identifier` gate below, the backtick silently
        // via the lib fallback). The verbatim split applies only when
        // the base is an associative array: GNU rejects the same
        // spellings for indexed arrays and scalars with
        // `not a valid identifier` (oracle probes 2026-11-13), and the
        // quote-aware path already produces exactly that - keep it. It
        // also stays off for the array_expand_once (VA_NOEXPAND-only,
        // no VA_ONEWORD) call: only W_ARRAYREF gets the last-`]` close.
        let (array_name, subscript) = (if oneword {
            split_oneword_array_subscript(name)
                .filter(|(base, _)| is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base))
                .or_else(|| fast_plain_array_subscript(name))
                .or_else(|| parse_array_subscript(name))
        } else {
            fast_plain_array_subscript(name).or_else(|| parse_array_subscript(name))
        })?;
        // rubash#3573: GNU variables.c:3839 — an unbound dynamic
        // variable's element unset is a silent no-op; the owner table
        // is a separate object and survives.
        if matches!(array_name, "BASH_ALIASES" | "BASH_CMDS")
            && is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, array_name)
        {
            return Some(0);
        }
        if array_name == "BASH_ALIASES" {
            let key = subscript.trim_matches('\'').trim_matches('"');
            if self.shell_state.aliases.remove(key).is_some() {
                self.shell_state.bump_alias_generation();
            }
            self.sync_dynamic_assoc_vars();
            return Some(0);
        }
        if array_name == "BASH_CMDS" {
            let key = subscript.trim_matches('\'').trim_matches('"');
            crate::builtins::hash::remove_hashed_path(&mut self.shell_state.env_vars, key);
            self.sync_dynamic_assoc_vars();
            return Some(0);
        }
        // Borrowed until a path needs to rewrite it: a one-element unset
        // must not copy the whole array.
        if !self.shell_state.env_vars.contains_key(array_name) {
            return None;
        }

        // GNU unset.def:975-977: with shell_compatibility_level <= 51
        // (BASH_COMPAT=51 or lower) unset passes VA_ALLOWALL, and
        // unbind_array_element (arrayfunc.c:1153-1162) then unbinds the
        // WHOLE variable for `arr[@]'/`arr[*]' (behavior 1) instead of
        // flushing elements or treating @ as a literal assoc key.
        if (subscript == "@" || subscript == "*")
            && self.shell_compatibility_level() <= 51
            && (is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, array_name)
                || is_marked_array_var(&self.shell_state.env_vars, array_name)
                || self
                    .shell_state
                    .env_vars
                    .get(array_name)
                    .is_some_and(|value| is_array_storage(value)))
        {
            self.shell_state.env_vars.remove(array_name);
            crate::executor::local_helpers::remove_session_env(array_name);
            self.shell_state.variables.remove(array_name);
            for key in [
                EXPORTED_VARS,
                READONLY_VARS,
                ARRAY_VARS,
                ASSOC_VARS,
                ASSOC_128_VARS,
                INTEGER_VARS,
                UPPERCASE_VARS,
                LOWERCASE_VARS,
                NAMEREF_VARS,
                DECLARED_UNSET_VARS,
            ] {
                unmark_env_name(&mut self.shell_state.env_vars, key, array_name);
            }
            return Some(0);
        }

        let attrs = self.shell_state.env_vars.attr_of(array_name);
        if attrs.assoc {
            // GNU arrayfunc.c:1241-1251 unbind_array_element assoc branch:
            // the operand's subscript already went through word expansion
            // once; with array_expand_once (ASS_NOEXPAND) that text is the
            // literal key, otherwise unbind performs the deferred
            // expand_subscript_string pass here.
            // GNU's deferred expand_subscript_string pass does NOT
            // re-recognize a quoted-source `$'...'` spelling as ANSI-C —
            // it quote-removes it (quotes drop, dollar stays literal,
            // content verbatim), so `unset 'A[$'"'"'x\ty'"'"']'` resolves
            // the key `$x\ty` and the `$'...'`-written cell SURVIVES
            // (rubash#847; the divergence #839 pinned as CR Nit 2).
            let key: Cow<'_, str> = if is_plain_literal_assoc_subscript(subscript) {
                Cow::Borrowed(subscript)
            } else if arrayref {
                // VA_NOEXPAND: akey = sub verbatim (arrayfunc.c:1166) — the
                // `'`/`"` inside `dict["$k"]` already dequoted to data.
                Cow::Owned(self.resolve_array_subscript(SubscriptSource::Protected(subscript)))
            } else {
                let deferred =
                    crate::executor::subscript_expansion::quote_remove_ansi_c_spans(subscript);
                Cow::Owned(self.resolve_array_subscript(SubscriptSource::ExpandedOnce(&deferred)))
            };
            if !arrayref && key.is_empty() && !subscript.is_empty() {
                // GNU arrayfunc.c:1160-1178 unbind_array_element: a
                // non-verbatim assoc subscript whose deferred expansion
                // produces an empty key fails array_expand_index, which
                // reports "[%s]: bad array subscript" via builtin_error
                // (e.g. `unset 'dict[$b]'` with b unset → `[$b]: bad
                // array subscript`) and returns -1 → status 1.
                // Was written straight to the process stderr: the
                // diagnostic bypassed the command's own `2>f` redirect
                // entirely (A3-R1, rubash#2707). It now travels through
                // the Diag, whose sink is the command's bound fd 2.
                diag.free(format_args!("[{subscript}]: bad array subscript"));
                diag.flush_with(|| self.diagnostic_prolog());
                return Some(1);
            }
            if self.unset_assoc_element_in_place(array_name, &key) {
                return Some(0);
            }
            let current = self.shell_state.env_vars.get(array_name).cloned()?;
            let mut entries = assoc_entries(&current);
            let before = entries.len();
            entries.retain(|(entry_key, _)| entry_key.as_str() != key.as_ref());
            // Typed-cell sync (assoc read fast path): the retained entries
            // are the post-unset unique-key list, so sync the structured
            // cell from the same list instead of leaving it shadowing the
            // removed binding.
            sync_typed_assoc_array(&mut self.shell_state.variables, array_name, &entries);
            if entries.len() != before
                || !is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, array_name)
            {
                self.shell_state
                    .env_vars
                    .insert(array_name.to_string(), format_assoc_storage(entries));
            }
            return Some(0);
        }

        if attrs.array
            || self
                .shell_state
                .env_vars
                .get(array_name)
                .is_some_and(|value| is_array_storage(value))
        {
            // GNU unbind_array_element (arrayfunc.c:1180-1200): with the
            // default compat level (> 51), `unset arr[*]` / `unset arr[@]`
            // FLUSHES every element (behavior 2) instead of unsetting the
            // variable or treating * as an index; the variable itself stays
            // declared as an empty array (array.tests: `unset e[*]` then
            // `declare -a e=()`).
            if subscript == "*" || subscript == "@" {
                if array_name == "PIPESTATUS" {
                    // rubash#1364 R3: the @/* flush empties the sparse
                    // state list together with the mirror (see the
                    // element-unset sync below).
                    self.shell_state.pipestatus.clear();
                }
                self.shell_state.env_vars.insert(
                    array_name.to_string(),
                    format_indexed_array_storage(Default::default()),
                );
                // The mirror is flushed but the structured cell still holds
                // the old count — `${#a[@]}` reads the cell (rubash#651,
                // same dual-store class as #638). Sync it empty like the
                // element-unset path below does.
                sync_typed_indexed_array(
                    &mut self.shell_state.variables,
                    array_name,
                    &Default::default(),
                );
                return Some(0);
            }
            let index = if let Some(plain) = fast_plain_decimal_subscript(subscript) {
                plain
            } else {
                match self.eval_indexed_subscript(if arrayref {
                    SubscriptSource::Protected(subscript)
                } else {
                    SubscriptSource::ExpandedOnce(subscript)
                }) {
                    IndexedSubscript::Index(index) => index,
                    // GNU: a literally empty `unset 'a[]'` is a silent
                    // no-op. But an expanded-to-empty subscript evaluates
                    // to 0 (arrayfunc.c:1141 unbind_array_element ->
                    // array_expand_index -> expr.c:417 evalexp -> subexpr
                    // returns 0 on empty text), so `unset 'a[$j]'` with an
                    // empty $j unsets element 0. (#1009)
                    IndexedSubscript::Empty if subscript.is_empty() => return Some(0),
                    IndexedSubscript::Empty => 0,
                    IndexedSubscript::Error => {
                        // A nounset trap aborts with the fatal status; other
                        // failures keep status 1 (rubash#639).
                        self.raise_nounset_subscript_abort();
                        return Some(1);
                    }
                }
            };
            if array_name != "PIPESTATUS" && self.unset_indexed_element_in_place(array_name, index)
            {
                return Some(0);
            }
            // GNU arrayfunc.c:1207-1211: negative subscripts to indexed arrays
            // count back from end; if still negative, report "bad array
            // subscript" via builtin_error ("[%s]: %s", sub, ...).
            let current = self.shell_state.env_vars.get(array_name).cloned()?;
            let Some(resolved) = resolve_indexed_array_subscript(&current, index) else {
                // Same A3-R1 fix as the assoc arm above: through
                // the Diag, never the process stderr.
                diag.free(format_args!("[{subscript}]: bad array subscript"));
                diag.flush_with(|| self.diagnostic_prolog());
                return Some(1);
            };
            let mut entries = indexed_array_entries(&current);
            entries.remove(&resolved);
            if array_name == "PIPESTATUS" {
                // rubash#1364 R3: the PIPESTATUS cell's authoritative
                // store is the sparse state list, not the mirror — an
                // element unset must remove the entry there too, or
                // the unset command's own completion (fast case:
                // count == nproc == 1) would rewrite the status into
                // the removed index instead of rebuilding densely.
                self.shell_state.pipestatus = entries
                    .iter()
                    .map(|(index, element)| {
                        (*index as i64, element.trim().parse::<i32>().unwrap_or(0))
                    })
                    .collect();
            }
            // rubash#616 (1a): element unset rewrites the mirror — the
            // structured cell must follow (count drops by one) or the
            // `${#a[@]}` fast path would shadow the removal.
            sync_typed_indexed_array(&mut self.shell_state.variables, array_name, &entries);
            self.shell_state.env_vars.insert(
                array_name.to_string(),
                format_indexed_array_storage(entries),
            );
            return Some(0);
        }

        // GNU arrayfunc.c:1218-1231 unbind_array_element scalar branch: for
        // a non-array variable the subscript is evaluated arithmetically and
        // subscript 0 IS the variable itself, so the whole variable is
        // unbound (array.tests: unset 'v[0]' on a scalar removes v). Any
        // other subscript returns -2, which unset.def reports as "not an
        // array variable" -- reached by returning None here, as does an
        // @/* subscript (arrayfunc.c:1163-1164).
        if subscript == "*" || subscript == "@" {
            return None;
        }
        if let Some(plain) = fast_plain_decimal_subscript(subscript) {
            if plain != 0 {
                return None;
            }
        } else {
            match self.eval_indexed_subscript(if arrayref {
                SubscriptSource::Protected(subscript)
            } else {
                SubscriptSource::ExpandedOnce(subscript)
            }) {
                IndexedSubscript::Index(0) => {}
                IndexedSubscript::Index(_) => return None,
                // Same expanded-to-empty rule as the element arm above:
                // `unset 'v[$j]'` with an empty $j unsets the whole
                // variable (subscript 0 IS the variable,
                // arrayfunc.c:1218-1231); a literal `unset 'v[]'` is a
                // silent no-op. (#1009)
                IndexedSubscript::Empty if subscript.is_empty() => return Some(0),
                IndexedSubscript::Empty => {}
                IndexedSubscript::Error => {
                    // Same nounset-abort routing (rubash#639).
                    self.raise_nounset_subscript_abort();
                    return Some(1);
                }
            }
        }
        if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, array_name) {
            return None;
        }
        self.shell_state.env_vars.remove(array_name);
        crate::executor::local_helpers::remove_session_env(array_name);
        self.shell_state.variables.remove(array_name);
        for key in [
            EXPORTED_VARS,
            READONLY_VARS,
            ARRAY_VARS,
            ASSOC_VARS,
            ASSOC_128_VARS,
            INTEGER_VARS,
            UPPERCASE_VARS,
            LOWERCASE_VARS,
            NAMEREF_VARS,
            DECLARED_UNSET_VARS,
        ] {
            unmark_env_name(&mut self.shell_state.env_vars, key, array_name);
        }
        Some(0)
    }
}
