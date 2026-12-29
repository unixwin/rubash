use super::*;

/// Split a W_ARRAYREF operand `name[sub]` at the first `[` and the LAST
/// `]`, with no quote/escape/backquote scan: GNU tokenize_array_reference
/// with VA_ONEWORD (builtins/common.c:1040) binds the subscript verbatim
/// (arrayfunc.c:1166), so the expanded text's quoting bytes are literal
/// key data - a `]` inside the key (`a]b`) is data, never the closer, and
/// an empty subscript is not a reference (arrayfunc.c:1322 len == 1).
/// None when there is no `[`, no trailing `]`, or an empty subscript.
fn split_oneword_array_subscript(name: &str) -> Option<(&str, &str)> {
    let (base, rest) = name.split_once('[')?;
    let sub = rest.strip_suffix(']')?;
    if sub.is_empty() {
        return None;
    }
    Some((base, sub))
}

fn is_plain_ascii_ident(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    (first == b'_' || first.is_ascii_alphabetic())
        && bytes[1..]
            .iter()
            .all(|&b| b == b'_' || b.is_ascii_alphanumeric())
}

#[inline]
fn parse_clean_nonneg_i128(s: &str) -> Option<i128> {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 18 || (bytes.len() > 1 && bytes[0] == b'0') {
        return None;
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

impl Executor {
    fn unset_name_has_special_hook(&self, name: &str) -> bool {
        let first = name.as_bytes()[0];
        if first == b'i' {
            return name == "ignoreeof";
        }
        if !first.is_ascii_uppercase() {
            return false;
        }
        matches!(
            name,
            "POSIXLY_CORRECT"
                | "PIPESTATUS"
                | "IGNOREEOF"
                | "GLOBIGNORE"
                | "BASH_COMPAT"
                | "PATH"
                | "BASH_SOURCE"
                | "BASH_LINENO"
                | "BASH_ARGC"
                | "BASH_ARGV"
                | "DIRSTACK"
                | "BASH_ALIASES"
                | "BASH_CMDS"
                | "BASH_ARGV0"
        ) || self.dynamic_parameter_is_set(name)
    }

    pub(in crate::executor) fn execute_unset(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let args = &cmd.words[1..];
        let no_redirects = cmd.redirects.is_empty()
            && cmd.redirect_out.is_none()
            && cmd.append.is_none()
            && cmd.redirect_err.is_none()
            && cmd.redirect_err_append.is_none();

        // Fast path 1: plain `unset -f fn [fn2 ...]` when no readonly functions
        // are registered.
        if args.len() >= 2 && args[0] == "-f" {
            let operands = if args[1] == "--" {
                &args[2..]
            } else {
                &args[1..]
            };
            if !operands.is_empty()
                && self
                    .shell_state
                    .env_vars
                    .get(READONLY_FUNCTIONS)
                    .is_none_or(String::is_empty)
                && operands
                    .iter()
                    .all(|w| !w.is_empty() && !w.starts_with('-'))
            {
                for w in operands {
                    let name = w.as_str();
                    if self.shell_state.functions.contains_key(name) {
                        self.shell_state.functions.remove(name);
                        self.shell_state.function_definition_redirects.remove(name);
                        self.shell_state.function_def_infos.remove(name);
                        unmark_env_name(&mut self.shell_state.env_vars, EXPORTED_FUNCTIONS, name);
                        unmark_env_name(
                            &mut self.shell_state.env_vars,
                            UNSTREAMED_FUNCTION_BODIES,
                            name,
                        );
                    }
                }
                if !no_redirects {
                    let _ = self.write_buffered_builtin_output(cmd, &[], &[]);
                }
                return Ok(0);
            }
        }

        // Fast paths 2 & 3: plain `unset [-v] [--] ...` when no tempenv frame
        // is active.
        if self.tempenv_frame_snapshots.is_empty() && !args.is_empty() {
            let (variable_only, rest) = if args[0] == "-v" {
                (true, &args[1..])
            } else {
                (false, args)
            };
            let operands = if rest.first().map(String::as_str) == Some("--") {
                &rest[1..]
            } else {
                rest
            };

            // Fast path 2: plain scalar identifiers (top-level or inside a
            // function when none of the operands is shadowed by a local scope).
            if !operands.is_empty()
                && (variable_only
                    || self
                        .shell_state
                        .env_vars
                        .get(READONLY_FUNCTIONS)
                        .is_none_or(String::is_empty))
                && operands.iter().all(|w| {
                    let name = w.as_str();
                    is_plain_ascii_ident(name)
                        && !self.unset_name_has_special_hook(name)
                        && !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name)
                        && !is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name)
                        && (variable_only || !self.shell_state.functions.contains_key(name))
                        && (self.shell_state.local_var_scopes.is_empty()
                            || !self
                                .shell_state
                                .local_var_scopes
                                .iter()
                                .any(|scope| scope.contains_key(name)))
                })
            {
                for w in operands {
                    let name = w.as_str();
                    self.shell_state.env_vars.remove(name);
                    self.shell_state.variables.remove(name);
                    crate::executor::local_helpers::unset_session_env(name);
                    self.shell_state.env_vars.remove_unset_marks(name);
                }
                if !no_redirects {
                    let _ = self.write_buffered_builtin_output(cmd, &[], &[]);
                }
                return Ok(0);
            }

            // Fast path 3: single indexed or associative array element
            // (`unset "a[$i]"`, `unset "a[i]"`, `unset "m[key]"`).
            if operands.len() == 1 {
                let raw_name = crate::builtins::arrayref::take_arrayref_flag(&operands[0]).1;
                if let Some((base, sub)) = split_oneword_array_subscript(raw_name) {
                    let clean_sub = !sub.is_empty()
                        && sub != "*"
                        && sub != "@"
                        && sub.bytes().all(|b| {
                            b.is_ascii_alphanumeric()
                                || matches!(b, b'_' | b'-' | b'.' | b':' | b'/' | b'+')
                        });
                    if clean_sub
                        && is_plain_ascii_ident(base)
                        && !self.unset_name_has_special_hook(base)
                        && (variable_only
                            || (self
                                .shell_state
                                .env_vars
                                .get(READONLY_FUNCTIONS)
                                .is_none_or(String::is_empty)
                                && !self.shell_state.functions.contains_key(raw_name)))
                    {
                        let attrs = self.shell_state.env_vars.attr_of(base);
                        if !attrs.nameref
                            && !attrs.readonly
                            && self.shell_state.env_vars.contains_key(base)
                        {
                            if attrs.assoc {
                                if self.unset_assoc_element_in_place(base, sub) {
                                    if !no_redirects {
                                        let _ = self.write_buffered_builtin_output(cmd, &[], &[]);
                                    }
                                    return Ok(0);
                                }
                            } else if attrs.array {
                                let resolved_idx = parse_clean_nonneg_i128(sub).or_else(|| {
                                    if is_plain_ascii_ident(sub)
                                        && !self.unset_name_has_special_hook(sub)
                                    {
                                        let sub_attrs = self.shell_state.env_vars.attr_of(sub);
                                        if !sub_attrs.nameref
                                            && !sub_attrs.array
                                            && !sub_attrs.assoc
                                            && !sub_attrs.declared_unset
                                        {
                                            return self
                                                .shell_state
                                                .env_vars
                                                .get(sub)
                                                .and_then(|v| parse_clean_nonneg_i128(v));
                                        }
                                    }
                                    None
                                });
                                if let Some(idx) = resolved_idx {
                                    if self.unset_indexed_element_in_place(base, idx) {
                                        if !no_redirects {
                                            let _ =
                                                self.write_buffered_builtin_output(cmd, &[], &[]);
                                        }
                                        return Ok(0);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // GNU execute_cmd.c:4370 fix_arrayref_words: a word that is a valid
        // array reference at the SYNTACTIC level (flag-0
        // valid_array_reference on the unexpanded token — `name[` outside
        // quotes with a matched `]` at end) gets W_ARRAYREF. unset's
        // builtin_arrayref_flags (builtins/common.c:1040) then gives it
        // VA_ONEWORD|VA_NOEXPAND unconditionally, so the element subscript is
        // bound verbatim. A `[` inside quotes (`"dict[$k]"`) or single
        // quotes (`'dict[$k]'`) does not count — the expanded operand falls
        // back to the flag-0/VA_NOEXPAND validity scan.
        let has_bracket = args.iter().any(|w| w.as_bytes().contains(&b'['))
            || cmd
                .word_metadata
                .get(1..)
                .is_some_and(|m| m.iter().any(|md| md.raw.as_bytes().contains(&b'[')));
        let arrayref_flags: Vec<bool> = if has_bracket {
            (1..cmd.words.len())
                .map(|index| {
                    cmd.word_metadata.get(index).is_some_and(|metadata| {
                        crate::executor::subscript_expansion::valid_array_reference_env(
                            &metadata.raw,
                            false,
                            false,
                            &self.shell_state.env_vars,
                        )
                    })
                })
                .collect()
        } else {
            Vec::new()
        };

        // GNU execute_cmd.c:5606 (execute_builtin_or_function):
        // do_redirections binds the command's fds exactly ONCE, before
        // the builtin body runs, and builtin_error (builtins/common.c:98)
        // then writes to the bound fd 2 — an enclosing `exec 2>...`
        // binding, a dup (`2>&1`, the rubash#271 case), or a capture
        // contains it. rubash's single application is the ordered
        // buffered route below: the Diag speaks into a buffered stderr
        // and write_buffered_builtin_output resolves cmd's redirect
        // state once (dup/closed targets are fd-state resolutions,
        // never filename opens — a `&`-prefixed target must not become
        // a bogus file literally named `&1`, rubash#271). A target
        // that cannot be opened is settled before the body runs by
        // the dispatch pregate (probe_output_redirect), the same
        // suppression GNU's failed do_redirections produces.
        //
        // Regression shape this replaces: the pre-migration branches
        // opened a plain `2>file` target directly and returned; the
        // Phase 4 migration kept those branches but appended the
        // buffered route for the new stdout buffer (set.def
        // CASE_HELPOPT long help prints to stdout), so the route
        // re-applied the redirect — its second, truncating open
        // erased the diagnostic the Diag had just flushed into the
        // first handle, and `unset uv 2>f` lost it entirely (append
        // targets survived: no truncation). Every other migrated
        // family member (declare/readonly/export/local/alias) runs
        // this buffered shape; unset now does too (A3-R1, rubash#2707).
        let mut stdout_buf: Vec<u8> = Vec::new();
        let mut stderr = Vec::new();
        let status = self.execute_unset_with_stderr(
            &cmd.words[1..],
            &arrayref_flags,
            &mut stdout_buf,
            &mut stderr,
        )?;
        // GNU variables.c:5820/6257-6266 sv_strict_posix: unbinding
        // POSIXLY_CORRECT takes the `var == 0` arm — posixly_correct
        // re-derives from the name's CURRENT isset-ness (an outer
        // binding revealed by unsetting a local counts). Element
        // unsets (`unset 'POSIXLY_CORRECT[0]'`) leave the variable
        // itself bound and do not re-derive (rubash#3661).
        if cmd.words[1..]
            .iter()
            .any(|word| crate::builtins::arrayref::take_arrayref_flag(word).1 == "POSIXLY_CORRECT")
        {
            self.sync_posix_mode_from_variable();
        }
        let _ = self.write_buffered_builtin_output(cmd, &stdout_buf, &stderr);
        Ok(status)
    }

    pub(in crate::executor) fn execute_unset_with_stderr<S>(
        &mut self,
        args: &[String],
        arrayref_flags: &[bool],
        stdout: &mut S,
        stderr: &mut dyn crate::executor::builtin_diag::DiagSink,
    ) -> Result<i32, ExecuteError>
    where
        S: Write,
    {
        // TODO(builtins/set.def/variables.c/execute_cmd.c): `unset` searches
        // variables and functions with nuanced attributes. Keep function table
        // and variable table behavior aligned for builtins6.sub.
        if unset_args_need_builtin_diagnostics(args) {
            let status = crate::builtins::set::unset_with_stderr(
                args.iter().map(String::as_str),
                &mut self.shell_state.env_vars,
                stdout,
                stderr,
            )?;
            // Convert error statuses > EX_SHERRBASE (256) and set
            // special_builtin_failed (GNU execute_cmd.c:4886-4888).
            return Ok(if status > 256 {
                self.special_builtin_failed.set(true);
                match status {
                    258..=259 => 2,
                    _ => 1,
                }
            } else {
                status
            });
        }

        // The Diag's sink is the stderr the dispatcher bound for this
        // command (its redirect file, the sink, or the buffered Vec),
        // so every `unset:` diagnostic lands in the command's own fd 2
        // (A3-R1, rubash#2707) — including the bad-subscript lines
        // `unset_array_element` used to write to the process stderr.
        // Built after the branch above: that path builds its own Diag
        // over the same sink inside the builtin.
        let Some(row) = crate::executor::builtin_table::builtin_table_row("unset") else {
            return Ok(1);
        };
        let mut diag = crate::executor::builtin_diag::Diag::new(row, stderr);

        // rubash#3338: the mode words count only in the OPTION
        // REGION. GNU's scan stops at the first operand
        // (builtins/bashgetopt.c:77-84), so in `unset v -f` the
        // `-f` is a NAME and the variable is unset by the default
        // path; the old whole-list detectors read it as function
        // mode and the variable survived (same for `-v`/`-n`).
        let region = &args[..super::builtin_opt::option_region_end(args, false)];
        let function_only = region.iter().any(|arg| arg == "-f");
        let variable_only = region.iter().any(|arg| arg == "-v");
        // GNU builtins/set.def:866-867: `unset -f` cancels -n, and -n is
        // only meaningful for variables anyway.
        let nameref_only = region.iter().any(|arg| arg == "-n") && !function_only;
        // Operand words may carry the in-band W_ARRAYREF flag
        // (ARRAYREF_FLAG prefix — arrayref.rs); the syntactic flag was
        // already captured in `arrayref_flags` above, so strip the prefix
        // here before any name/subscript consumer sees it.
        // Borrowed names (no per-operand String alloc): the strip above
        // only trims the in-band ARRAYREF flag prefix, so the result
        // borrows `args` for the rest of this call.
        let names: Vec<(usize, &str)> = args
            .iter()
            .enumerate()
            .filter(|(_, arg)| !arg.starts_with('-'))
            .map(|(index, arg)| (index, crate::builtins::arrayref::take_arrayref_flag(arg).1))
            .collect();

        let mut function_status = 0;
        if !variable_only {
            for (_, name) in &names {
                let variable_exists = self.shell_state.env_vars.contains_key(*name)
                    || self.shell_state.variables.get(name).is_some();
                if !function_only && variable_exists {
                    continue;
                }
                if self
                    .shell_state
                    .env_vars
                    .get(READONLY_FUNCTIONS)
                    .is_some_and(|s| !s.is_empty())
                    && marked_env_names(&self.shell_state.env_vars, READONLY_FUNCTIONS)
                        .iter()
                        .any(|readonly| readonly.as_str() == *name)
                {
                    diag.free(format_args!("{name}: cannot unset: readonly function"));
                    function_status = 1;
                    continue;
                }
                if self.shell_state.functions.contains_key(name) {
                    self.shell_state.functions.remove(name);
                    self.shell_state.function_definition_redirects.remove(name);
                    self.shell_state.function_def_infos.remove(name);
                    unmark_env_name(&mut self.shell_state.env_vars, EXPORTED_FUNCTIONS, name);
                    unmark_env_name(
                        &mut self.shell_state.env_vars,
                        UNSTREAMED_FUNCTION_BODIES,
                        name,
                    );
                }
            }
        }

        if function_only {
            diag.flush_with(|| self.diagnostic_prolog());
            return Ok(function_status);
        }

        // Fall-through operand names, keyed by their position in `args`:
        // the lib re-scan below must see the arguments in the WRITTEN
        // order (assembled after this loop), not with every `-` word
        // hoisted ahead of the operands.
        let mut pushed: Vec<Option<&str>> = vec![None; args.len()];
        // GNU set.def:930-931/965-966: each failed name increments
        // posix_utility_error, so the first failure is reported while the
        // remaining names are still processed.
        let mut nameref_status = 0;
        let mut element_status = 0;
        for (arg_index, name) in names {
            // GNU builtins/set.def:925-968 + 1024 with nameref=1: the
            // non-unsettable and readonly checks run against
            // find_variable_last_nameref (the chain's last nameref, or the
            // variable itself), while the unbind is unbind_nameref
            // (variables.c:3807-3815) — it removes NAME only when NAME is
            // itself a nameref, so scalars and `a[sub]` names are a silent
            // no-op. Element/nameref-target unbinding must not run here.
            if nameref_only {
                if let Some(checked) = self.last_nameref_for_unset(name) {
                    if matches!(checked.as_str(), "BASH_LINENO" | "BASH_SOURCE")
                        && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, &checked)
                    {
                        diag.free(format_args!("{name}: cannot unset"));
                        nameref_status = 1;
                        continue;
                    }
                    if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &checked) {
                        diag.free(format_args!("{checked}: cannot unset: readonly variable"));
                        nameref_status = 1;
                        continue;
                    }
                }
                if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name)
                    && !self.unset_outer_local_variable(name)
                {
                    self.shell_state.env_vars.remove(name);
                    crate::executor::local_helpers::remove_session_env(name);
                    self.shell_state.variables.remove(name);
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
                        unmark_env_name(&mut self.shell_state.env_vars, key, name);
                    }
                }
                continue;
            }
            // GNU builtins/set.def:887-917: tokenize_array_reference(name,
            // vflags) runs before the identifier check. A `[`-shaped operand
            // that fails it is not an array reference at all — under
            // `unset -v` it reports `not a valid identifier` (sh_invalidid +
            // posix_utility_error), while a plain `unset` silently treats it
            // as a potential function name. A W_ARRAYREF word (syntactic
            // `name[` on the raw token) gets VA_ONEWORD|VA_NOEXPAND via
            // builtin_arrayref_flags (builtins/common.c:1040) and binds the
            // subscript verbatim.
            if name.contains('[') {
                let arrayref = arrayref_flags.get(arg_index).copied().unwrap_or(false);
                if arrayref {
                    // GNU builtins/set.def:924 find_variable follows the
                    // nameref chain, so `unset n[0]' with n -> v resolves the
                    // element against the REFERENCED array (nameref15.sub:
                    // v[0] is unbound and n survives) — resolve before the
                    // element path consumes the operand. The W_ARRAYREF
                    // flag travels with it (rubash#3521): the operand's
                    // VA_ONEWORD|VA_NOEXPAND vflags reach the resolved
                    // element unbind, so quote/backslash/backtick keys
                    // split verbatim through the nameref too.
                    if let Some(status) = self.unset_through_nameref(name, true, &mut diag) {
                        element_status = element_status.max(i32::from(status));
                        continue;
                    }
                    if let Some(status) = self.unset_array_element(name, true, true, &mut diag) {
                        element_status = element_status.max(i32::from(status));
                        continue;
                    }
                }
                let noexpand = crate::builtins::shopt::option_enabled(
                    &self.shell_state.env_vars,
                    "array_expand_once",
                );
                // rubash#3522: the flag-0 validity scan above runs through
                // scan_compound_subscript, which never opens a backquote
                // span, so `arr[`]` (a lone-backtick key) passed the gate
                // while GNU's skipsubscript (subst.c:2086-2177: backq
                // swallows `]` until the closing backtick) finds no
                // balance-0 `]` and tokenize_array_reference
                // (arrayfunc.c:1318) fails -> sh_invalidid. The element
                // path then could not parse the operand either
                // (parse_array_subscript, the faithful skipsubscript
                // port) and the operand fell through to the lib re-scan,
                // which silently succeeds for an existing array and
                // misdiagnoses a scalar as "not an array variable".
                // Require the quote-aware parse too whenever GNU would
                // run the flag-0 scan: every case except an assoc base
                // under VA_NOEXPAND, where GNU takes the first `]`
                // verbatim (arrayfunc.c:1323-1324) and a quote-aware
                // failure is legitimate (e.g. `dict[80's]` under
                // array_expand_once).
                let base = &name[..name.find('[').unwrap_or(name.len())];
                let gnu_flag0_scan =
                    !(noexpand && is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base));
                if !crate::executor::subscript_expansion::valid_array_reference_env(
                    name,
                    noexpand,
                    false,
                    &self.shell_state.env_vars,
                ) || (gnu_flag0_scan && parse_array_subscript(name).is_none())
                {
                    if variable_only {
                        diag.error(crate::executor::builtin_diag::DiagKind::InvalidId(
                            name.to_string(),
                        ));
                        element_status = element_status.max(1);
                    }
                    continue;
                }
            }
            // GNU builtins/set.def:927-935 + 990-1010 (unset_builtin): a
            // subscripted name whose base is a nameref unbinds the referenced
            // array's element (unset n[0] with n->v removes v[0]); a plain
            // nameref whose cell is an array reference unbinds that element
            // while keeping the nameref itself.
            if let Some(status) = self.unset_through_nameref(name, false, &mut diag) {
                element_status = element_status.max(i32::from(status));
                continue;
            }
            // GNU set.def:887 + unbind_array_element: a non-W_ARRAYREF word
            // still gets base_vflags = VA_NOEXPAND under array_expand_once,
            // so its subscript unbinds verbatim; only VA_ONEWORD (the last
            // `]` tokenize) is exclusive to W_ARRAYREF.
            let verbatim = crate::builtins::shopt::option_enabled(
                &self.shell_state.env_vars,
                "array_expand_once",
            );
            if let Some(status) = self.unset_array_element(name, verbatim, false, &mut diag) {
                element_status = element_status.max(i32::from(status));
                continue;
            }
            if self.unset_outer_local_variable(name) {
                continue;
            }
            // GNU builtins/set.def:928 + variables.h:161 non_unsettable_p:
            // att_nounset dynamic variables refuse unbinding outright
            // (BASH_SOURCE/BASH_LINENO/BASH_ARGC/BASH_ARGV report
            // "cannot unset"). All other dynamic variables unbind like
            // ordinary ones (variables.c:3839 unbind_variable) — they do
            // not re-materialize, and a later assignment binds a plain
            // variable. Rubash materializes dynamic values on demand, so
            // record the unbind in UNSET_DYNAMIC_VARS; readonly names
            // (SHELLOPTS/BASHOPTS) keep their attribute and fall through
            // to the readonly diagnostic below.
            // An imported cell preserved as a plain scalar (UNSET_DYNAMIC_VARS,
            // variables.c:1255 init_dynamic_array_var) never received
            // att_nounset, so it unsets like an ordinary variable (rubash#4062).
            if matches!(
                name,
                "BASH_SOURCE" | "BASH_LINENO" | "BASH_ARGC" | "BASH_ARGV"
            ) && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name)
            {
                diag.free(format_args!("{name}: cannot unset"));
                element_status = element_status.max(1);
                continue;
            }
            if !is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name)
                && (self.dynamic_parameter_is_set(name)
                    // DIRSTACK's dynamic value is not served by
                    // dynamic_parameter_is_set (its faces are the
                    // carrier-derived array views), but its unbind is
                    // the same variables.c:3839 act and must be recorded
                    // the same way, or the braced faces keep reading the
                    // carrier after the unset (rubash#2434). A live
                    // local/tempenv shadow owns the name: unsetting it
                    // removes the shadow, not the global dynamic var.
                    || (name == "DIRSTACK" && !self.dirstack_shadowed())
                    // rubash#3573: the two dynamic assoc variables are
                    // likewise not served by dynamic_parameter_is_set
                    // (owner-table-backed, not scalar-registry), but
                    // their unbind is the same variables.c:3839 act:
                    // without the record the #3220 door never stands
                    // down for an unset name and declare -p keeps
                    // serving the owner view for a plain post-unset bind.
                    || matches!(name, "BASH_ALIASES" | "BASH_CMDS"))
            {
                mark_env_name(&mut self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name);
                // unbind_variable destroys the BASH_ARGV0 cell itself
                // (variables.c:3839): the value a read stored into it is
                // gone with the cell, and a later `BASH_ARGV0=` bind
                // creates an ordinary VISIBLE variable — the INVISIBLE
                // mark was the dynamic cell's unset-value stand-in and
                // dies with it (rubash#3026).
                if name == "BASH_ARGV0" {
                    self.shell_state
                        .dynamic_cells
                        .borrow_mut()
                        .values
                        .remove("BASH_ARGV0");
                    unmark_env_name(&mut self.shell_state.env_vars, INVISIBLE_VARS, name);
                }
            }
            pushed[arg_index] = Some(name);
        }

        // GNU set.def internal_getopt stops at the first operand: a `-`
        // word after an operand is a NAME, not an option (`unset uv
        // --help` unsets uv silently; `unset -v uv --help` reports
        // `` `--help': not a valid identifier ``). The old code hoisted
        // every `-` word ahead of the operands, so `--help`/`-x` after
        // an operand were misread as options in the lib re-scan below.
        // Rebuild the lib's argument list in the WRITTEN order: the
        // option-region words (minus `-f`, whose functions the loop
        // above already handled), the fall-through operand names at
        // their own positions, and post-operand `-` words verbatim as
        // names. Operands the loop handled upstream (nameref/array
        // element) leave an empty slot — the lib must not re-unset
        // the whole variable. Borrowed names only; every later
        // consumer only reads them.
        // GNU set.def internal_getopt stops at the first operand, so
        // the lib's re-scan must end exactly where the original
        // option region ended: a `-` word behind the first operand is
        // a NAME, never an option. The rebuild preserves written
        // order, but an operand consumed upstream leaves its pushed
        // slot empty, and the next `-` word would slide into option
        // position for the lib (rubash#3343: `unset -n 1bad -f -v`
        // reported the -f/-v conflict; `unset v -x` on a nameref
        // reported an invalid option). Emit `--` before the first
        // such word when no operand and no `--` has been emitted yet
        // — BuiltinOpt consumes `--` as end-of-options, so the word
        // reaches the lib as an operand. The region is the shared
        // option_region_end prefix above, so no word inside it is
        // ever guarded.
        let mut variable_args: Vec<&str> = Vec::new();
        let mut seen_operand = false;
        let mut emitted_operand = false;
        let mut emitted_dashdash = false;
        for (index, arg) in args.iter().enumerate() {
            if !seen_operand && arg.starts_with('-') {
                if arg.as_str() != "-f" {
                    variable_args.push(arg.as_str());
                }
                if arg.as_str() == "--" {
                    seen_operand = true;
                    emitted_dashdash = true;
                }
                continue;
            }
            seen_operand = true;
            if let Some(name) = pushed[index] {
                variable_args.push(name);
                emitted_operand = true;
            } else if arg.starts_with('-') {
                if !emitted_operand && !emitted_dashdash {
                    variable_args.push("--");
                    emitted_dashdash = true;
                }
                variable_args.push(arg.as_str());
            }
        }

        // Flush first: the builtin builds its own Diag over the
        // same sink, and its lines must follow the ones recorded
        // above in the byte stream.
        diag.flush_with(|| self.diagnostic_prolog());
        let variable_status = {
            crate::builtins::set::unset_with_stderr(
                variable_args.iter().copied(),
                &mut self.shell_state.env_vars,
                stdout,
                diag.sink(),
            )
            .map_err(ExecuteError::from)?
        };
        // GNU builtins/set.def:995-1000: unsetting through a nameref removes
        // the referenced variable and keeps the nameref; drop the referenced
        // variable from the typed owner too so parameter expansion does not
        // see a stale value (unset foo with foo->bar must clear bar).
        for name in variable_args.iter().filter(|a| !a.starts_with('-')) {
            if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name) {
                if let Some(cell) = self
                    .shell_state
                    .env_vars
                    .get(*name)
                    .filter(|cell| is_shell_name(cell))
                    .cloned()
                {
                    self.shell_state.variables.remove(cell.as_str());
                }
            }
        }
        // Also remove from shell_state.variables so that shell_variable_value
        // does not return a stale value for an unset variable (the builtin
        // only cleans env_vars).  Without this, ${var-word} after
        // `var=""; unset var` still sees the old empty value.
        for name in variable_args.iter().filter(|a| !a.starts_with('-')) {
            self.shell_state.variables.remove(name);
        }
        // GNU variables.c:3839 unbind_variable removes the PIPESTATUS
        // cell outright (any shape — live array, scalar, valueless), so
        // the next command completion's set_pipestatus_array recreates a
        // live array from absent (rubash#1363). A readonly PIPESTATUS
        // keeps its cell: unset_with_stderr refused the unbind above and
        // the READONLY mark survives, which is the guard here.
        for name in variable_args.iter().filter(|a| !a.starts_with('-')) {
            if *name == "PIPESTATUS"
                && !is_marked_var(&self.shell_state.env_vars, READONLY_VARS, "PIPESTATUS")
            {
                self.shell_state.pipestatus_shape = crate::shell::state::PipestatusShape::Absent;
            }
        }
        // GNU variables.c:6205-6217 sv_ignoreeof: unbinding the IGNOREEOF
        // variable turns the ignoreeof option off (the option tracks
        // "the variable is set").
        for name in variable_args.iter().filter(|a| !a.starts_with('-')) {
            if matches!(*name, "IGNOREEOF" | "ignoreeof") {
                crate::builtins::set::sync_shell_option_flag(
                    &mut self.shell_state.env_vars,
                    "ignoreeof",
                    false,
                );
            }
        }
        let raw_status = if nameref_status != 0 {
            nameref_status
        } else if function_status != 0 {
            function_status
        } else {
            variable_status
        }
        .max(element_status);
        // GNU execute_cmd.c:4886-4888: builtin_status converts error statuses
        // (> EX_SHERRBASE = 256) to the final exit code, and sets
        // special_builtin_failed for special builtins. EX_USAGE (258) → 2,
        // EX_UTILERROR (263) → 1 (EXECUTION_FAILURE).
        diag.flush_with(|| self.diagnostic_prolog());
        if raw_status > 256 {
            self.special_builtin_failed.set(true);
            let converted = match raw_status {
                258..=259 => 2, // EX_USAGE, EX_BADSYNTAX → EX_BADUSAGE
                _ => 1,         // EX_UTILERROR, etc. → EXECUTION_FAILURE
            };
            Ok(converted)
        } else {
            Ok(raw_status)
        }
    }
}

mod elements_and_nameref;
