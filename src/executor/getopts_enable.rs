use super::*;

impl Executor {
    pub(in crate::executor) fn execute_getopts_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stderr = Vec::new();
        let status = self.execute_getopts(cmd, &mut stderr);
        if !stderr.is_empty() || !cmd.redirects.is_empty() {
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        }
        Ok(status)
    }

    pub(in crate::executor) fn execute_getopts<W>(
        &mut self,
        cmd: &CommandNode,
        stderr: &mut W,
    ) -> i32
    where
        W: Write,
    {
        self.getopts_optind_arith_fatal = false;
        // getopts.def getopts_builtin: no_options rejects builtin-level
        // options BEFORE the operand count is examined — bare
        // `getopts --badflag` reports `--: invalid option` plus usage,
        // not usage alone (rubash#1259). sh_invalidopt names `-` plus
        // the first character after the dash, so `--badflag` gives `--`.
        if cmd.words.len() >= 2
            && cmd.words[1] != "--"
            && cmd.words[1].starts_with('-')
            && cmd.words[1].len() > 1
        {
            let option = cmd.words[1].chars().nth(1).unwrap_or('-');
            let _ = writeln!(
                stderr,
                "{}getopts: -{option}: invalid option",
                self.diagnostic_prefix()
            );
            let _ = writeln!(stderr, "getopts: usage: getopts optstring name [arg ...]");
            return 2;
        }

        if cmd.words.len() < 3 {
            let _ = writeln!(stderr, "getopts: usage: getopts optstring name [arg ...]");
            return 2;
        }

        // `list = loptend` skips over a leading `--`, so
        // `getopts -- optstring name ...` parses the next word as the
        // optstring instead of failing with a usage error.
        let mut word_index = 1usize;
        if cmd.words[1] == "--" {
            if cmd.words.len() < 4 {
                let _ = writeln!(stderr, "getopts: usage: getopts optstring name [arg ...]");
                return 2;
            }
            word_index = 2;
        }

        let optstring = cmd.words[word_index].as_str();
        // getopts.def dogetopts: the option scan (sh_getopt) runs and binds
        // OPTIND before any variable binding, so OPTIND still advances when
        // the name fails to bind afterwards (getopts7.sub:
        // `getopts :ab: opt-var "$@"` consumes -a, reports the identifier
        // error, and the loop stops with the option consumed).
        let variable = cmd.words[word_index + 1].as_str();
        // Borrow the argument window instead of cloning it: every read
        // below completes before the binding calls (the current word's
        // option char and optional inline tail are extracted before mutating
        // shell state, the separate-argument value is cloned at its read
        // point, and `args.len()` is a by-value read), so no call observes a
        // window the binds could move.
        let args: &[String] = if cmd.words.len() > word_index + 2 {
            &cmd.words[word_index + 2..]
        } else {
            self.shell_state.positional_window()
        };

        let silent = optstring.starts_with(':');
        let optspec: &str = if silent { &optstring[1..] } else { optstring };
        let mut optind = self.getopts_start_optind();
        let prev_offset = self
            .shell_state
            .env_vars
            .get("__RUBASH_GETOPTS_OFFSET")
            .and_then(|value| parse_positive_usize(value))
            .unwrap_or(1);
        let mut offset = prev_offset;

        let Some(current) = args.get(optind.saturating_sub(1)) else {
            self.getopts_finish_eof(variable, args.len() + 1, stderr);
            return 1;
        };
        if offset == 1 {
            if current == "--" {
                self.getopts_finish_eof(variable, optind + 1, stderr);
                return 1;
            }
            if current == "-" || !current.starts_with('-') {
                self.getopts_finish_eof(variable, optind, stderr);
                return 1;
            }
        }

        // Extract the option character and the byte offset immediately after
        // it without allocating a `Vec<char>`.
        let (option, after_opt_byte) = if current.is_ascii() {
            let bytes = current.as_bytes();
            let Some(&b) = bytes.get(offset) else {
                self.getopts_finish_eof(variable, optind + 1, stderr);
                return 1;
            };
            (char::from(b), offset + 1)
        } else {
            let mut chars = current.char_indices();
            let Some((byte_idx, ch)) = chars.nth(offset) else {
                self.getopts_finish_eof(variable, optind + 1, stderr);
                return 1;
            };
            (ch, byte_idx + ch.len_utf8())
        };

        let consumed_arg = after_opt_byte >= current.len();
        if consumed_arg {
            optind += 1;
            offset = 1;
        } else {
            offset += 1;
        }

        let mut opt_buf = [0u8; 4];
        let option_str = option.encode_utf8(&mut opt_buf);

        // GNU lib/sh/getopt.c sh_getopt: ':' is never a valid option letter
        // even when it appears in optspec (e.g. `::a`, `a:`, `:a:`).
        let spec_index = if option == ':' {
            None
        } else {
            optspec.find(option)
        };
        let Some(spec_index) = spec_index else {
            // getopts.def G_INVALID_OPT: the OPTIND bind (line 243)
            // precedes every outcome branch; bind name "?" next (invalid
            // identifiers report here and fail the call), then either
            // bind OPTARG = option character (silent) or unbind OPTARG.
            // A name bind that died in the OPTIND arithmetic evaluation
            // (name == "OPTIND", value "?") abandons the call before the
            // OPTARG step runs (rubash#1270).
            self.write_getopts_offset(offset, prev_offset);
            // The scan-time diagnostic comes out of sh_getopt itself,
            // BEFORE dogetopts binds OPTIND (line 243) — with a readonly
            // OPTIND the `illegal option` line precedes the readonly
            // report (rubash#1268/#1270).
            if !silent && self.getopts_opterr_enabled() {
                let _ = writeln!(stderr, "{}", self.getopts_invalid_option_diagnostic(option));
            }
            self.set_optind(optind, stderr);
            return self.getopts_finish_question_binds(variable, silent.then_some(option), stderr);
        };

        let requires_arg = optspec[spec_index + option.len_utf8()..].starts_with(':');
        if requires_arg {
            let argument = if !consumed_arg {
                // Inline argument: `after_opt_byte` already points right past
                // the option character in `current`.
                let value = current[after_opt_byte..].to_string();
                optind += 1;
                offset = 1;
                Some(value)
            } else {
                let value = args.get(optind.saturating_sub(1)).cloned();
                if value.is_some() {
                    optind += 1;
                }
                value
            };

            let Some(argument) = argument else {
                // getopts.def G_ARG_MISSING: the scan-time diagnostic
                // comes first; silent then binds name ":" and OPTARG =
                // option character, otherwise name "?" with OPTARG
                // unbound. The OPTIND bind (line 243) precedes all of it,
                // and an OPTIND arithmetic death at the name bind skips
                // the OPTARG step (rubash#1270).
                self.write_getopts_offset(offset, prev_offset);
                if !silent && self.getopts_opterr_enabled() {
                    let _ = writeln!(
                        stderr,
                        "{}: option requires an argument -- {option}",
                        self.script_name_value()
                    );
                }
                self.set_optind(optind, stderr);
                if silent {
                    let status = self.getopts_bind_name(variable, ":", stderr);
                    if !self.take_getopts_optind_arith_fatal() {
                        self.getopts_bind_optarg_checked(option_str, stderr);
                    }
                    return status;
                }
                let status = self.getopts_bind_name(variable, "?", stderr);
                if !self.take_getopts_optind_arith_fatal() {
                    self.getopts_unbind_optarg();
                }
                return status;
            };

            // Success (getopts.def): the OPTIND bind (line 243) lands
            // first, then OPTARG (line 301), then the option character
            // into name (line 305); the return code is the name bind's.
            // Binding the counter first is what lets a name of OPTIND be
            // overwritten by the arith-evaluated option character
            // (rubash#1270).
            self.set_optind(optind, stderr);
            self.write_getopts_offset(offset, prev_offset);
            if option == '?' {
                // GNU builtins/getopts.def dogetopts: sh_getopt returns '?'
                // for a declared '?' option too, so dogetopts enters the
                // ret == '?' branch (silent sets OPTARG="?", noisy unbinds
                // OPTARG) without emitting an illegal-option diagnostic.
                return self.getopts_finish_question_binds(variable, silent.then_some('?'), stderr);
            }
            self.getopts_bind_optarg_checked(&argument, stderr);
            return self.getopts_bind_name(variable, option_str, stderr);
        }

        self.set_optind(optind, stderr);
        self.write_getopts_offset(offset, prev_offset);
        if option == '?' {
            return self.getopts_finish_question_binds(variable, silent.then_some('?'), stderr);
        }
        // getopts.def:301: the valid-option path binds OPTARG
        // unconditionally — with sh_optarg == NULL for a no-argument
        // option, i.e. bound with no value, NOT unbound (rubash#2970).
        // The unbind belongs only to the G_EOF / non-silent
        // G_INVALID_OPT / G_ARG_MISSING paths above.
        self.getopts_bind_optarg_null(stderr);
        self.getopts_bind_name(variable, option_str, stderr)
    }

    fn getopts_finish_question_binds<W>(
        &mut self,
        variable: &str,
        optarg_char: Option<char>,
        stderr: &mut W,
    ) -> i32
    where
        W: Write,
    {
        let status = self.getopts_bind_name(variable, "?", stderr);
        if !self.take_getopts_optind_arith_fatal() {
            if let Some(ch) = optarg_char {
                let mut ch_buf = [0u8; 4];
                self.getopts_bind_optarg_checked(ch.encode_utf8(&mut ch_buf), stderr);
            } else {
                self.getopts_unbind_optarg();
            }
        }
        status
    }

    pub(in crate::executor) fn getopts_invalid_option_diagnostic(&self, option: char) -> String {
        if self.getopts_uses_ash_diagnostics() {
            format!("Illegal option -{option}")
        } else {
            format!("{}: illegal option -- {option}", self.script_name_value())
        }
    }

    fn getopts_uses_ash_diagnostics(&self) -> bool {
        self.shell_state
            .env_vars
            .get("__RUBASH_SHELL_NAME")
            .is_some_and(|name| is_ash_shell_name(name))
    }

    /// getopts.def getopts_bind_variable: bind through the assignment path;
    /// invalid identifiers report sh_invalidid and fail the call, while a
    /// disallowed (readonly) assignment returns EX_MISCERROR. The readonly
    /// diagnostic is reported through the builtin's error stream at the point
    /// of the call (getopts10.sub line 33), not through the deferred
    /// assignment-error path, to keep it ordered with the caller's output.
    fn getopts_bind_name<W>(&mut self, variable: &str, value: &str, stderr: &mut W) -> i32
    where
        W: Write,
    {
        if !is_shell_name(variable) {
            let _ = writeln!(
                stderr,
                "{}getopts: `{variable}': not a valid identifier",
                self.diagnostic_prefix()
            );
            return 1;
        }
        let attrs = self.shell_state.env_vars.attr_of(variable);
        if attrs.readonly {
            let _ = writeln!(
                stderr,
                "{}{}: readonly variable",
                self.error_prefix(),
                variable
            );
            return 2;
        }
        let starts_upper = variable
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_uppercase);
        // GNU getopts.def (getopts_bind_variable -> bind_variable): an
        // att_noassign name variable fails the bind silently and the
        // call reports failure (oracle: `getopts "a" BASH_SOURCE -a`
        // exits 2 with no output) (rubash#2369).
        if (starts_upper || attrs.nameref) && self.assignment_target_is_noassign(variable) {
            return 2;
        }
        if starts_upper && variable == "OPTIND" {
            return self.getopts_bind_optind_name(value, stderr);
        }
        if self.getopts_apply_bind_with_attrs("getopts", variable, value, attrs, stderr) {
            0
        } else {
            2
        }
    }

    /// The name bind for name == "OPTIND" (rubash#1270): GNU creates
    /// OPTIND with att_integer, so bind_variable arith-evaluates the
    /// option character on its way in. A letter evaluates as an
    /// identifier (an unset name is 0; a set one's integer value is
    /// used) and overwrites the counter bound moments earlier, while
    /// `?`/`:` are evalexp syntax errors — the diagnostic prints, the
    /// call fails with status 1, OPTIND keeps the counter value, and
    /// the caller skips the pending OPTARG step.
    fn getopts_bind_optind_name<W>(&mut self, value: &str, stderr: &mut W) -> i32
    where
        W: Write,
    {
        let evaluated: i64 = match value {
            "?" | ":" => {
                let _ = writeln!(
                    stderr,
                    "{}getopts: {value}: arithmetic syntax error: operand expected (error token is \"{value}\")",
                    self.diagnostic_prefix()
                );
                self.getopts_optind_arith_fatal = true;
                return 1;
            }
            _ if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) => {
                value.parse().unwrap_or(0)
            }
            _ if value.len() == 1
                && (value.as_bytes()[0].is_ascii_alphabetic() || value.as_bytes()[0] == b'_') =>
            {
                self.shell_state
                    .env_vars
                    .get(value)
                    .and_then(|current| current.trim().parse::<i64>().ok())
                    .unwrap_or(0)
            }
            _ => 0,
        };
        self.write_optind_value(evaluated.to_string());
        0
    }

    /// GNU getopts binds through bind_variable whose diagnostics go to the
    /// builtin's stderr — route them through a Diag over the buffered
    /// stream so they keep their position relative to diagnostics the
    /// caller already buffered (e.g. `illegal option -- h` precedes
    /// `getopts: `?': not a valid identifier`, nameref11.sub:31).
    /// Stage-2 ④ Phase 4 (A3-R1): this replaces the deleted
    /// buffer_assignment_diagnostics mechanism.
    fn getopts_apply_bind_with_attrs<W>(
        &mut self,
        command: &str,
        variable: &str,
        value: &str,
        attrs: crate::shell::var_table::VarAttrs,
        stderr: &mut W,
    ) -> bool
    where
        W: Write,
    {
        if self.try_getopts_bind_plain_scalar_with_attrs(variable, value, attrs) {
            return true;
        }
        let row = crate::executor::builtin_table::builtin_table_row(command)
            .or_else(|| crate::executor::builtin_table::builtin_table_row("getopts"));
        let Some(row) = row else {
            return false;
        };
        let mut diag = crate::executor::builtin_diag::Diag::new(row, stderr);
        self.apply_shell_assignment_command(command, variable, value.to_string(), Some(&mut diag))
    }

    /// Zero-allocation fast path for plain scalar `getopts` binds (`OPTARG`
    /// or lowercase loop variables without special attributes, array storage,
    /// or `set -a` allexport). Anything carrying attributes, uppercase
    /// special-variable hooks, or compound markers falls back to
    /// `apply_shell_assignment_command`.
    fn try_getopts_bind_plain_scalar_with_attrs(
        &mut self,
        variable: &str,
        value: &str,
        attrs: crate::shell::var_table::VarAttrs,
    ) -> bool {
        if self.shell_state.env_vars.shell_option_enabled("allexport") {
            return false;
        }
        let is_safe_name = variable == "OPTARG"
            || (variable != "ignoreeof"
                && !variable
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_uppercase));
        if !is_safe_name
            || crate::executor::local_helpers::shell_assignment_needs_session_env(variable)
            || value.starts_with(crate::executor::markers::COMPOUND_ASSIGNMENT_MARKER)
        {
            return false;
        }
        if attrs.readonly
            || attrs.nameref
            || attrs.integer
            || attrs.uppercase
            || attrs.lowercase
            || attrs.array
            || attrs.assoc
            || attrs.exported
            || attrs.trace
            || self.shell_state.env_vars.is_marked(CAPCASE_VARS, variable)
        {
            return false;
        }
        if let Some(slot) = self.shell_state.env_vars.get_mut(variable) {
            if is_array_storage(slot) {
                return false;
            }
            if slot != value {
                slot.clear();
                slot.push_str(value);
            }
            if attrs.declared_unset {
                unmark_env_name(
                    &mut self.shell_state.env_vars,
                    DECLARED_UNSET_VARS,
                    variable,
                );
            }
        } else {
            if attrs.declared_unset {
                unmark_env_name(
                    &mut self.shell_state.env_vars,
                    DECLARED_UNSET_VARS,
                    variable,
                );
            }
            self.shell_state
                .env_vars
                .insert(variable.to_string(), value.to_string());
        }
        if let Some(var) = self.shell_state.variables.get_mut(variable) {
            match &mut var.value {
                crate::shell::ShellValue::Scalar(existing) => {
                    if existing != value {
                        existing.clear();
                        existing.push_str(value);
                    }
                }
                other => *other = crate::shell::ShellValue::Scalar(value.to_string()),
            }
        } else {
            let _ = self
                .shell_state
                .variables
                .set_scalar(variable, value.to_string());
        }
        true
    }

    /// bind_variable("OPTARG", ...): a readonly OPTARG reports the
    /// "readonly variable" error through the builtin's stderr at the position
    /// of the getopts call and stays unset (getopts10.sub line 16), without
    /// changing the getopts return status.
    fn getopts_bind_optarg_checked<W>(&mut self, value: &str, stderr: &mut W)
    where
        W: Write,
    {
        let attrs = self.shell_state.env_vars.attr_of("OPTARG");
        if attrs.readonly {
            let _ = writeln!(stderr, "{}OPTARG: readonly variable", self.error_prefix());
            return;
        }
        self.getopts_apply_bind_with_attrs("getopts", "OPTARG", value, attrs, stderr);
    }

    /// The NULL-valued half of getopts.def:301's unconditional
    /// bind_variable ("OPTARG", sh_optarg, 0): for a no-argument
    /// option sh_optarg is NULL, so OPTARG ends up BOUND WITH NO
    /// VALUE — any earlier value is replaced, and `declare -p OPTARG`
    /// prints `declare -- OPTARG` (rubash#2970). The representation
    /// is the same one a value-less `declare OPTARG` leaves: no
    /// stored value, presence carried by the DECLARED_UNSET mark.
    /// A readonly OPTARG reports the error and keeps its value,
    /// exactly like the valued bind above; a nameref OPTARG binds
    /// through to its target (bind_variable follows namerefs),
    /// unlike getopts_unbind_optarg below, whose GNU model
    /// (getopts_unbind_variable) unsets the ref itself.
    fn getopts_bind_optarg_null<W>(&mut self, stderr: &mut W)
    where
        W: Write,
    {
        let attrs = self.shell_state.env_vars.attr_of("OPTARG");
        if attrs.readonly {
            let _ = writeln!(stderr, "{}OPTARG: readonly variable", self.error_prefix());
            return;
        }
        if !attrs.nameref {
            let has_env = self.shell_state.env_vars.contains_key("OPTARG");
            let has_var = self.shell_state.variables.get("OPTARG").is_some();
            if !has_env && !has_var && attrs.declared_unset {
                return;
            }
            if has_env {
                self.shell_state.env_vars.remove("OPTARG");
            }
            if has_var {
                self.shell_state.variables.remove("OPTARG");
            }
            if !attrs.declared_unset {
                mark_env_name(
                    &mut self.shell_state.env_vars,
                    DECLARED_UNSET_VARS,
                    "OPTARG",
                );
            }
            return;
        }
        let target = self.nameref_target_name("OPTARG");
        let name = target.as_deref().unwrap_or("OPTARG");
        self.remove_env(name);
        self.shell_state.variables.remove(name);
        mark_env_name(&mut self.shell_state.env_vars, DECLARED_UNSET_VARS, name);
    }

    /// getopts.def getopts_unbind_variable -> unbind_variable_noref: the
    /// variable is removed entirely, even with the readonly attribute (the
    /// unset builtin, not the variable layer, enforces readonly). getopts10.sub
    /// relies on this: the EOF unbind clears a readonly OPTARG so a later
    /// `typeset -n OPTARG=...` succeeds, and a nameref OPTARG is unset
    /// itself instead of following to its target.
    fn getopts_unbind_optarg(&mut self) {
        self.shell_state.env_vars.remove("OPTARG");
        if self.shell_state.variables.get("OPTARG").is_some() {
            self.shell_state.variables.remove("OPTARG");
        }
        let attrs = self.shell_state.env_vars.attr_of("OPTARG");
        if attrs.readonly {
            unmark_env_name(&mut self.shell_state.env_vars, READONLY_VARS, "OPTARG");
        }
        if attrs.nameref {
            unmark_env_name(&mut self.shell_state.env_vars, NAMEREF_VARS, "OPTARG");
        }
    }

    /// variables.c sv_opterr: sh_opterr = OPTERR set and non-empty ?
    /// atoi(OPTERR) : 1. A non-numeric value parses as 0 (suppressed).
    fn getopts_opterr_enabled(&self) -> bool {
        match self.shell_state.env_vars.get("OPTERR") {
            Some(value) if !value.is_empty() => value
                .trim()
                .parse::<i64>()
                .map(|parsed| parsed != 0)
                .unwrap_or(false),
            _ => true,
        }
    }

    /// getopts.def G_EOF: OPTARG is unbound, name is bound to "?" (invalid
    /// identifiers report here too), and the return code is
    /// EXECUTION_FAILURE regardless of the bind result.
    fn getopts_finish_eof<W>(&mut self, variable: &str, optind: usize, stderr: &mut W)
    where
        W: Write,
    {
        // getopts.def: the OPTIND bind (line 243) precedes the G_EOF
        // branch too — a readonly OPTIND reports on the EOF call as well
        // (rubash#1268).
        self.set_optind(optind, stderr);
        self.getopts_unbind_optarg();
        let _ = self.getopts_bind_name(variable, "?", stderr);
        let _ = self.take_getopts_optind_arith_fatal();
        if self
            .shell_state
            .env_vars
            .get("__RUBASH_GETOPTS_OFFSET")
            .map(String::as_str)
            != Some("1")
        {
            self.shell_state
                .env_vars
                .insert("__RUBASH_GETOPTS_OFFSET".to_string(), "1".to_string());
        }
    }

    #[inline]
    fn write_getopts_offset(&mut self, offset: usize, prev_offset: usize) {
        if offset == prev_offset
            && self
                .shell_state
                .env_vars
                .contains_key("__RUBASH_GETOPTS_OFFSET")
        {
            return;
        }
        let mut buf = [0u8; 20];
        let value = format_usize_stack(offset, &mut buf);
        if let Some(slot) = self.shell_state.env_vars.get_mut("__RUBASH_GETOPTS_OFFSET") {
            if slot != value {
                slot.clear();
                slot.push_str(value);
            }
        } else {
            self.shell_state
                .env_vars
                .insert("__RUBASH_GETOPTS_OFFSET".to_string(), value.to_string());
        }
    }

    fn take_getopts_optind_arith_fatal(&mut self) -> bool {
        std::mem::take(&mut self.getopts_optind_arith_fatal)
    }

    /// The counter the next getopts call resumes from. GNU keeps it in
    /// the internal sh_optind (getopts.def dogetopts reads the OPTIND
    /// variable only through getopts_reset when the user assigns it);
    /// when OPTIND is readonly the variable can never carry the counter,
    /// so the advancing value rides in a shadow key instead
    /// (rubash#1268).
    fn getopts_start_optind(&self) -> usize {
        if self.shell_state.env_vars.attr_of("OPTIND").readonly {
            if let Some(shadow) = self
                .shell_state
                .env_vars
                .get("__RUBASH_GETOPTS_OPTIND")
                .and_then(|value| parse_positive_usize(value))
            {
                return shadow;
            }
        }
        self.shell_state
            .env_vars
            .get("OPTIND")
            .and_then(|value| parse_positive_usize(value))
            .unwrap_or(1)
    }

    pub(in crate::executor) fn set_optind<W>(&mut self, optind: usize, stderr: &mut W)
    where
        W: Write,
    {
        // GNU getopts.def:243: dogetopts binds OPTIND through
        // bind_variable on every call. A readonly OPTIND reports
        // `OPTIND: readonly variable`, keeps its value, and the internal
        // counter still advances (rubash#1268) — the shadow key carries
        // it to the next call (see getopts_start_optind).
        if self.shell_state.env_vars.attr_of("OPTIND").readonly {
            let _ = writeln!(stderr, "{}OPTIND: readonly variable", self.error_prefix());
            self.shell_state
                .env_vars
                .insert("__RUBASH_GETOPTS_OPTIND".to_string(), optind.to_string());
            return;
        }
        if self
            .shell_state
            .env_vars
            .contains_key("__RUBASH_GETOPTS_OPTIND")
        {
            self.shell_state.env_vars.remove("__RUBASH_GETOPTS_OPTIND");
        }
        let mut buf = [0u8; 20];
        let optind_str = format_usize_stack(optind, &mut buf);
        self.write_optind_value_str(optind_str);
    }

    fn write_optind_value(&mut self, value: String) {
        self.write_optind_value_str(&value);
    }

    fn write_optind_value_str(&mut self, value: &str) {
        if let Some(slot) = self.shell_state.env_vars.get_mut("OPTIND") {
            if slot != value {
                slot.clear();
                slot.push_str(value);
            }
        } else {
            self.shell_state
                .env_vars
                .insert("OPTIND".to_string(), value.to_string());
        }

        // Also sync to shell_state.variables so parameter expansion sees the update
        if let Some(variable) = self.shell_state.variables.get_mut("OPTIND") {
            match &mut variable.value {
                crate::shell::ShellValue::Scalar(existing) => {
                    if existing != value {
                        existing.clear();
                        existing.push_str(value);
                    }
                }
                other => *other = crate::shell::ShellValue::Scalar(value.to_string()),
            }
        } else {
            let _ = self
                .shell_state
                .variables
                .set_scalar("OPTIND", value.to_string());
        }
    }

    pub(in crate::executor) fn execute_enable(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let status = if let Some(row) = super::builtin_table::builtin_table_row("enable") {
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let status = crate::builtins::enable::execute_with_io_in_dir(
                row,
                &cmd.words[1..],
                &mut self.shell_state.env_vars,
                &self.shell_state.cwd,
                &mut diag,
                &mut stdout,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            status?
        } else {
            1
        };
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        Ok(status)
    }
}

#[inline]
fn parse_positive_usize(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    if bytes.len() == 1 {
        let d = bytes[0].wrapping_sub(b'0');
        return (1..=9).contains(&d).then_some(usize::from(d));
    }
    s.parse::<usize>().ok().filter(|&v| v > 0)
}

#[inline]
fn format_usize_stack(mut n: usize, buf: &mut [u8; 20]) -> &str {
    if n < 10 {
        buf[19] = b'0' + (n as u8);
        return std::str::from_utf8(&buf[19..]).unwrap_or("0");
    }
    let mut pos = buf.len();
    while n > 0 {
        pos -= 1;
        buf[pos] = b'0' + ((n % 10) as u8);
        n /= 10;
    }
    std::str::from_utf8(&buf[pos..]).unwrap_or("0")
}

fn is_ash_shell_name(name: &str) -> bool {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or(name);
    matches!(leaf.to_ascii_lowercase().as_str(), "ash" | "ash.exe")
}
