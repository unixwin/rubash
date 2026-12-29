use super::*;
use crate::executor::markers::{PARSE_ERROR_FIELD_SEP, STORAGE_WORD_PREFIX};

/// Fast byte pre-filter for `has_unclosed_command_substitution`:
/// every residual it can report is introduced by `` ` ``, `$(`, `${`, or `$'`.
pub(in crate::executor) fn raw_may_have_unclosed_comsub(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'`' => return true,
            b'$' => {
                if matches!(bytes.get(i + 1), Some(b'(' | b'{' | b'\'')) {
                    return true;
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// GNU redir.c:298 redirection_expand returns one unchanged word for
/// an unquoted literal with no expansion syntax. Require the source
/// spelling too: cooked text alone loses quoting and substitution sites.
pub(in crate::executor) fn is_literal_stdout_redirect(redirect: &Redirect) -> bool {
    use crate::parser::RedirectKind;
    matches!(
        (&redirect.kind, redirect.operator.as_str()),
        (RedirectKind::Output, ">") | (RedirectKind::Append, ">>")
    ) && matches!(redirect.fd, None | Some(1))
        && redirect.fd_var.is_none()
        && redirect.memo_source.is_none()
        && redirect.target_metadata.process_substitutions.is_empty()
        && redirect.target_metadata.raw == redirect.target
        && heredoc_and_errors::is_expansion_inert_literal_word(&redirect.target)
}

pub(in crate::executor) fn hot_test_command_is_fast(cmd: &CommandNode) -> bool {
    cmd.assignments.is_empty()
        && cmd.compound_assignments.is_empty()
        && cmd.array_element_assignments.is_empty()
        && cmd.redirects.is_empty()
        && cmd.redirect_in.is_none()
        && cmd.redirect_out.is_none()
        && cmd.append.is_none()
        && cmd.redirect_err.is_none()
        && cmd.redirect_err_append.is_none()
        && cmd.heredoc.is_none()
        && cmd.heredoc_body.is_none()
        && cmd.heredoc_redirects.is_empty()
        && cmd.here_string.is_none()
        && cmd.here_string_carrier.is_none()
        && cmd.process_substitutions.is_empty()
        && !cmd.background
        && cmd.pipe.is_none()
        && cmd.pipeline_command.is_none()
        && cmd.and_or.is_none()
        && cmd.and_or_list.is_none()
        && !cmd.inverted
        && cmd.inverted_command.is_none()
        && cmd.time_command.is_none()
        && cmd.background_command.is_none()
        && cmd.subshell_command.is_none()
        && !cmd.subshell
}

/// Clears GNU execute_cmd.c's `this_command_name` when the simple command
/// whose expansion installed it reaches `return_result` (execute_cmd.c:4952).
/// The guard is created only after word expansion selects a non-empty command
/// word; compound commands therefore do not clear the caller's label.
struct ThisCommandNameGuard {
    slot: std::rc::Rc<std::cell::RefCell<Option<String>>>,
}

impl Drop for ThisCommandNameGuard {
    fn drop(&mut self) {
        *self.slot.borrow_mut() = None;
    }
}

mod dispatch;
mod heredoc_and_errors;

use heredoc_and_errors::unterminated_extglob;
pub(in crate::executor) use heredoc_and_errors::{
    bash_style_unexpected_token_message, parse_error_source_display,
};

impl Executor {
    /// Zero-allocation fast path for bare 1-7 arg `[ ... ]` / `test ...`
    /// commands whose operands are fast-literals, quoted `""`, quoted `"$VAR"`,
    /// or safe unquoted `$VAR` scalar reads. Bypasses `expand_command_words`,
    /// `CommandNode` cloning, and `TestParser` while preserving `set -u`,
    /// `set -x`, `set -k`, aliases, functions, disabled builtins, `$_`, and
    /// `this_command_name` semantics; any doubt falls through unchanged.
    fn execute_bare_hot_test_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<Result<(), ExecuteError>> {
        let word0 = cmd.words.first()?;
        let bracket = match word0.as_str() {
            "[" => true,
            "test" => false,
            _ => return None,
        };
        let nwords = cmd.words.len();
        let inner_end = if bracket {
            if !(3..=9).contains(&nwords) || cmd.words[nwords - 1] != "]" {
                return None;
            }
            nwords - 1
        } else {
            if !(2..=8).contains(&nwords) {
                return None;
            }
            nwords
        };
        if cmd.word_metadata.len() != nwords
            || cmd.word_metadata[0].raw != *word0
            || !cmd.word_metadata[0].process_substitutions.is_empty()
            || (bracket
                && (cmd.word_metadata[nwords - 1].raw != "]"
                    || !cmd.word_metadata[nwords - 1]
                        .process_substitutions
                        .is_empty()))
            || !hot_test_command_is_fast(cmd)
            || Self::command_has_expandable_structure(cmd)
            || (self.alias_expansion_enabled() && self.shell_state.aliases.contains_key(word0))
            || self.shell_state.env_vars.shell_option_enabled("xtrace")
            || self.shell_state.env_vars.shell_option_enabled("keyword")
            || crate::builtins::enable::is_disabled(&self.shell_state.env_vars, word0)
            || self.shell_state.functions.contains_key(word0)
        {
            return None;
        }
        let nounset = self.shell_state.env_vars.shell_option_enabled("nounset");
        let mut resolved = [""; 7];
        let nargs = inner_end - 1;
        let (passed, last) = 'eval: {
            for (slot, index) in (1..inner_end).enumerate() {
                let Some(value) = self.resolve_bare_test_operand(
                    &cmd.words[index],
                    &cmd.word_metadata[index],
                    nounset,
                ) else {
                    if slot == 0 && nargs == 3 {
                        break 'eval self.eval_prefixed_test(cmd, nounset)?;
                    }
                    return None;
                };
                resolved[slot] = value;
            }
            let passed = crate::builtins::test::fast_test_eval(
                &resolved[..nargs],
                &self.shell_state.env_vars,
            )?;
            (passed, resolved[nargs - 1])
        };
        let mut last_buf = [0u8; 128];
        let mut last_len = 0usize;
        let mut last_owned: Option<String> = None;
        if !bracket {
            if last.len() <= last_buf.len() {
                last_len = last.len();
                last_buf[..last_len].copy_from_slice(last.as_bytes());
            } else {
                last_owned = Some(last.to_string());
            }
        }
        self.note_simple_command_dispatch(word0);
        self.note_builtin_dispatch(Self::builtin_dispatch_class(word0));
        let _profiler_command = super::profiler::enter_prepared_command(word0);
        self.special_builtin_failed.set(false);
        *self.shell_state.expansion_command_name.borrow_mut() =
            self.shell_state.this_command_name.borrow().clone();
        *self.shell_state.this_command_name.borrow_mut() = None;
        self.exit_code = if passed { 0 } else { 1 };
        if bracket {
            self.bind_underscore("]");
        } else if let Some(owned) = last_owned {
            self.bind_underscore(&owned);
        } else {
            // SAFETY: `last` was valid UTF-8 and all `last_len` bytes were copied.
            let copied = unsafe { std::str::from_utf8_unchecked(&last_buf[..last_len]) };
            self.bind_underscore(copied);
        }
        Some(Ok(()))
    }

    /// GNU subst.c:11531 expands the parameter after the literal prefix.
    /// With default IFS and only name characters, word_list_split (13113)
    /// and globbing leave one field. Only used for the left operand of
    /// test.c:805 three_arguments string comparisons. Quoting, special
    /// parameters and anything requiring splitting go to normal expansion.
    #[inline(never)]
    fn eval_prefixed_test<'a>(
        &'a self,
        cmd: &'a CommandNode,
        nounset: bool,
    ) -> Option<(bool, &'a str)> {
        let op = cmd.words[2].as_str();
        if !matches!(op, "=" | "==" | "!=") {
            return None;
        }
        let word = cmd.words[1].as_str();
        let meta = &cmd.word_metadata[1];
        let (prefix, name) = word.split_once('$')?;
        if meta.raw != word
            || !meta.process_substitutions.is_empty()
            || !is_shell_name(prefix)
            || !is_shell_name(name)
            || self
                .shell_state
                .env_vars
                .get("IFS")
                .is_some_and(|ifs| ifs != " \t\n")
        {
            return None;
        }
        let value = self.plain_scalar_value_ref(name)??;
        if !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return None;
        }
        let op = self.resolve_bare_test_operand(op, &cmd.word_metadata[2], nounset)?;
        let rhs = self.resolve_bare_test_operand(&cmd.words[3], &cmd.word_metadata[3], nounset)?;
        let equal = rhs.strip_prefix(prefix) == Some(value);
        Some((if op == "!=" { !equal } else { equal }, rhs))
    }

    fn resolve_bare_test_operand<'a>(
        &'a self,
        word: &'a str,
        meta: &crate::parser::WordMetadata,
        nounset: bool,
    ) -> Option<&'a str> {
        if !meta.process_substitutions.is_empty() {
            return None;
        }
        if meta.raw == word
            && (matches!(word, "!" | "!=" | "==" | "<" | ">" | "(" | ")")
                || crate::executor::assignment_helpers::is_expand_fast_literal_word(word))
        {
            return Some(word);
        }
        let raw_bytes = meta.raw.as_bytes();
        // Single-quoted literal `'...'` (including empty `''`):
        if raw_bytes.len() >= 2
            && raw_bytes[0] == b'\''
            && raw_bytes[raw_bytes.len() - 1] == b'\''
            && raw_bytes.len() == word.len() + 2
            && &meta.raw[1..meta.raw.len() - 1] == word
            && !crate::executor::markers::contains_word_marker_bytes(word)
        {
            return Some(word);
        }
        // Double-quoted literal `"..."` (including empty `""`) with no `$`, `` ` ``,
        // `\`, or internal marker bytes:
        if raw_bytes.len() >= 2
            && raw_bytes[0] == b'"'
            && raw_bytes[raw_bytes.len() - 1] == b'"'
            && raw_bytes.len() == word.len() + 2
            && &meta.raw[1..meta.raw.len() - 1] == word
            && !word.bytes().any(|b| matches!(b, b'$' | b'`' | b'\\'))
            && !crate::executor::markers::contains_word_marker_bytes(word)
        {
            return Some(word);
        }
        // Quoted `"$name"` or `"${name}"`:
        let quoted_var_name = if let Some(inner) =
            word.strip_suffix(crate::executor::markers::PARAM_NAME_END_MARKER)
        {
            inner.strip_prefix('$').filter(|name| {
                !name.is_empty()
                    && is_shell_name(name)
                    && raw_bytes.first() == Some(&b'"')
                    && raw_bytes.last() == Some(&b'"')
                    && raw_bytes.len() == inner.len() + 2
                    && &meta.raw[1..meta.raw.len() - 1] == inner
            })
        } else if let Some(inner) = word
            .strip_prefix(crate::executor::markers::STORAGE_WORD_PREFIX)
            .or_else(|| word.strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX))
        {
            inner
                .strip_prefix("${")
                .and_then(|rest| rest.strip_suffix('}'))
                .filter(|name| {
                    !name.is_empty()
                        && is_shell_name(name)
                        && raw_bytes.first() == Some(&b'"')
                        && raw_bytes.last() == Some(&b'"')
                        && raw_bytes.len() == inner.len() + 2
                        && &meta.raw[1..meta.raw.len() - 1] == inner
                })
        } else {
            None
        };
        if let Some(name) = quoted_var_name {
            let resolved = self.plain_scalar_value_ref(name)?;
            return match resolved {
                Some(s) => {
                    if crate::executor::markers::contains_word_marker_bytes(s) {
                        return None;
                    }
                    Some(s)
                }
                None => {
                    if nounset {
                        None
                    } else {
                        Some("")
                    }
                }
            };
        }
        // Unquoted `$name` or `${name}`: only safe when set, non-empty, and free
        // of IFS, glob metacharacters, and marker bytes (otherwise field
        // splitting / globbing / vanishing could change argument count or text).
        if meta.raw == word {
            let name = word
                .strip_prefix("${")
                .and_then(|rest| rest.strip_suffix('}'))
                .or_else(|| word.strip_prefix('$'))?;
            if name.is_empty() || !is_shell_name(name) {
                return None;
            }
            let Some(Some(s)) = self.plain_scalar_value_ref(name) else {
                return None;
            };
            let ifs_bytes = self
                .shell_state
                .env_vars
                .get("IFS")
                .map(String::as_bytes)
                .unwrap_or(b" \t\n");
            if s.is_empty()
                || crate::executor::markers::contains_word_marker_bytes(s)
                || s.as_bytes()
                    .iter()
                    .any(|&b| b == b'*' || b == b'?' || b == b'[' || ifs_bytes.contains(&b))
            {
                return None;
            }
            return Some(s);
        }
        None
    }

    fn execute_hot_test_builtin_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<Result<(), ExecuteError>> {
        let word = cmd.words.first()?;
        let bracket = match word.as_str() {
            "[" => true,
            "test" => false,
            _ => return None,
        };
        if !hot_test_command_is_fast(cmd)
            || self.shell_state.env_vars.shell_option_enabled("xtrace")
            || crate::builtins::enable::is_disabled(&self.shell_state.env_vars, word)
            || self.shell_state.functions.contains_key(word)
        {
            return None;
        }
        self.note_simple_command_dispatch(word);
        self.note_builtin_dispatch(Self::builtin_dispatch_class(word));
        // rubash#815 profiler: this fast entry replaces the dispatch funnel
        // that arms the tentative command frame in execute_prepared_command,
        // yet still dispatches a confirmed builtin. Arm the same seam here so
        // `[`/`test` stay visible (fixture demo.sh: `builtin:[` frames were
        // missing, 12 of 21 builtin calls). Off path: one relaxed load.
        let _profiler_command = super::profiler::enter_prepared_command(word);
        self.special_builtin_failed.set(false);
        *self.shell_state.expansion_command_name.borrow_mut() =
            self.shell_state.this_command_name.borrow().clone();
        *self.shell_state.this_command_name.borrow_mut() = Some(word.clone());
        let result = self.execute_test_words(&cmd.words[1..], bracket, cmd);
        if let Ok(status) = result {
            self.exit_code = status;
        }
        self.update_underscore_parameter(cmd);
        *self.shell_state.this_command_name.borrow_mut() = None;
        Some(result.map(|_| ()))
    }

    /// rubash#2082: the gate behind the EX_REDIRFAIL conversions —
    /// execute_command's IoError arm for the apply-layer channel and
    /// execute_materialized_command's reject-gate channel
    /// (command_dispatch.rs). GNU's condition is execute_cmd.c:4865-4875:
    /// `posixly_correct && builtin_is_special && interactive_shell
    /// == 0`. The `command` builtin's re-dispatch never carries
    /// builtin_is_special — the same depth gate the
    /// special_builtin_failed adjudication in
    /// execute_materialized_command applies (command_dispatch.rs;
    /// errors8.sub) — and a name the `enable` builtin disabled
    /// dispatches to the filesystem instead, where GNU's disk-command
    /// redirection failure stays a plain status 1 (execute_disk_command
    /// applies the redirections in the forked child).
    pub(in crate::executor) fn posix_special_redirect_failure_exits(
        &self,
        cmd: &CommandNode,
    ) -> bool {
        self.posix_mode_enabled()
            && self.command_builtin_depth == 0
            && !self.invocation_interactive()
            && cmd.words.first().is_some_and(|word| {
                is_posix_special_builtin(word)
                    && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, word)
            })
    }

    /// GNU builtins/evalstring.c:588-596 (parse_and_execute's parse-
    /// failure else-branch): when the parser reports EX_BADSYNTAX out of
    /// an evalstring, the shell jumps to top level with
    /// last_command_exit_value = EX_BADUSAGE (2) iff
    /// `interactive_shell == 0 && this_shell_builtin` is the source or
    /// eval builtin `&& posixly_correct && executing_command_builtin
    /// == 0`. report_syntax_error produces EX_BADSYNTAX only while
    /// `executing_builtin && parse_and_execute_level` (parse.y:6842),
    /// i.e. only for a string being parsed by eval/source — the tracker
    /// bit is what decides whether the CURRENT string's owner is the
    /// most recent dispatch (see the field's doc in shell/state.rs).
    /// executing_command_builtin is the caller-context bit: the
    /// `command` re-dispatch runs with it set, mirrored here by
    /// command_builtin_depth, exactly as for the #2082 gate.
    pub(crate) fn evalstring_syntax_error_exits(&self) -> bool {
        self.posix_mode_enabled()
            && self.command_builtin_depth == 0
            && !self.invocation_interactive()
            && self.shell_state.last_dispatch_was_eval_or_source
    }

    /// execute_cmd.c:4813 (`this_shell_builtin = ...`) reduced to the
    /// #2126 tracker bit: a simple-command dispatch of `eval`, `source`
    /// or `.` arms it, every other simple-command dispatch (builtin,
    /// function, disk command — including an eval/source name that is
    /// disabled and therefore resolves externally) disarms it. GNU
    /// assigns on dispatch and never restores on completion; the note
    /// points are the dispatch funnels (execute_prepared_command, the
    /// function fast path's commit point, and the `command`/`builtin`
    /// re-dispatch tables).
    pub(in crate::executor) fn note_simple_command_dispatch(&mut self, word: &str) {
        self.shell_state.last_dispatch_was_eval_or_source = matches!(word, "eval" | "source" | ".")
            && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, word);
    }

    /// execute_cmd.c:4810-4813 (`run_builtin`): `last_shell_builtin =
    /// this_shell_builtin; this_shell_builtin = builtin;` — the roll
    /// happens when a simple command RESOLVES to a builtin (this =
    /// that builtin) or to a function (this = NULL, projected here as
    /// `Other`); a disk command never reaches run_builtin and never
    /// rolls. The note points are the resolution-confirmed dispatch
    /// sites: the primary/late funnel entries, the function fast path,
    /// the `%` jobspec fg/bg dispatch, and the exit/logout/jobs arms
    /// of the `command`/`builtin` re-dispatch tables (whose outer
    /// dispatch already rolled `Other`, so only the classes the exit
    /// check distinguishes need an inner roll there). Read solely by
    /// the interactive exit/logout job check (builtins/exit.def
    /// `exit_or_logout`, rubash#2397).
    pub(in crate::executor) fn note_builtin_dispatch(
        &mut self,
        class: crate::shell::BuiltinDispatchClass,
    ) {
        self.shell_state.last_builtin_class = self.shell_state.this_builtin_class;
        self.shell_state.this_builtin_class = class;
    }

    /// The exit.def-distinguished class of a builtin name; every other
    /// builtin (and every function call) projects to `Other`.
    pub(in crate::executor) fn builtin_dispatch_class(
        word: &str,
    ) -> crate::shell::BuiltinDispatchClass {
        match word {
            "exit" => crate::shell::BuiltinDispatchClass::Exit,
            "logout" => crate::shell::BuiltinDispatchClass::Logout,
            "jobs" => crate::shell::BuiltinDispatchClass::Jobs,
            _ => crate::shell::BuiltinDispatchClass::Other,
        }
    }

    /// GNU shell.c reader_loop under `-n`/`set -n` (noexec): the reader
    /// still parses every command, so all parse-time diagnostics —
    /// `syntax error near ...`, unclosed-compound/cond `unexpected end of
    /// file`, unterminated comsub/extglob — fire exactly as the
    /// execute_command preamble reports them; only execution is skipped.
    /// Returns Ok(true) when a diagnostic already reported (and set the
    /// status or re-executed a repaired parse); Ok(false) lets the caller
    /// continue to the real dispatch.
    pub(in crate::executor) fn command_parse_diagnostics(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        if cmd.static_diag_clean.is_clean() {
            return Ok(false);
        }
        let _t_scans = super::exec_profile::PhaseTimer::new(&super::exec_profile::P_SCANS);

        // GNU parse.y:3249 alias_expand_token expands aliases in the reader
        // — inside a function body too — so an alias supplying a compound
        // opener (`alias forever='while :;'` → `while :; do`) parses
        // structurally. The token-level body parse is alias-blind; when it
        // failed, the body text is parked on
        // FunctionCommand::unparsed_body_source for one alias-aware retry
        // before the diagnostic fires (modernish `forever do` inside
        // sourced .mm module bodies).
        if !self.noexec_enabled() {
            if let Some(function) = &cmd.function_command {
                if let Some((source, base_line)) = function.unparsed_body_source.clone() {
                    if let Some(body) = self.retry_function_body_with_aliases(&source, base_line) {
                        let mut fixed_cmd = cmd.clone();
                        fixed_cmd
                            .assignments
                            .retain(|(name, _)| !name.starts_with("__RUBASH_PARSE"));
                        let mut fixed = function.as_ref().clone();
                        fixed.body = body;
                        // rubash#3209: same definition-line restamp
                        // as the parser path (bare `name()` only).
                        if !fixed.keyword && fixed.has_parentheses {
                            if let Some(definition_line) = cmd.line {
                                crate::parser::restamp_function_body_first_command(
                                    &mut fixed.body,
                                    definition_line,
                                );
                            }
                        }
                        fixed.unparsed_body_source = None;
                        fixed_cmd.function_command = Some(Box::new(fixed));
                        if let Some(fixed_function) = fixed_cmd.function_command.as_deref() {
                            self.define_function(&fixed_cmd, fixed_function)?;
                            return Ok(true);
                        }
                    }
                }
            }
        }

        let has_parse_marker = cmd
            .assignments
            .iter()
            .any(|(key, _)| key.starts_with("__RUBASH_"));
        if has_parse_marker {
            // GNU alias_expand_token during parse (parse.y): a reserved-word
            // alias such as `f=fi` can close a compound the first parse missed.
            // Nodes that parked their whole source span get one alias-expanded
            // retry before their diagnostic fires.
            if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE_SPAN__") {
                if !source.contains("<<") {
                    if let Some(reparsed) = self.reparse_reserved_word_aliases(source) {
                        let tokens = crate::lexer::tokenize(&reparsed);
                        let ast = crate::parser::parse(&tokens);
                        return self.execute_ast(&ast).map(|_| true);
                    }
                }
            }

            if let Some(message) = cmd.get_assignment("__RUBASH_COMPOUND_SYNTAX_ERROR__") {
                let message = bash_style_unexpected_token_message(message);
                let prefix = match cmd.line {
                    Some(line) => self.parser_error_prefix_for_line(line),
                    None => self.parser_error_prefix(),
                };
                self.write_diagnostic_fd2(
                    format!("{prefix}syntax error near {message}\n").as_bytes(),
                );
                self.record_run_diagnostic(format!("syntax error near {message}"), cmd.line);
                // GNU error.c:324-327: parser_error under live errexit prints
                // only the first line and exit_shell(2)s (rubash#306).
                if self.errexit_active_at_diagnostic() {
                    self.exit_code = 2;
                    return Err(ExecuteError::ExitCode(2));
                }
                if self.offending_line_echo_enabled() {
                    if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                        self.write_diagnostic_fd2(
                            format!("{prefix}`{}'\n", parse_error_source_display(source))
                                .as_bytes(),
                        );
                    }
                }
                self.exit_code = 1;
                if self.posix_mode_enabled() && !self.invocation_interactive() {
                    self.mark_parse_error();
                    return Err(ExecuteError::ExitCode(1));
                }
                return Ok(true);
            }

            if let Some(message) = cmd.get_assignment("__RUBASH_PARSE_ERROR_EOF_PAREN__") {
                // parse.y: an unclosed `name=(` compound assignment reports the
                // bare EOF diagnostic with status 1 and no source echo — but
                // GNU error.c:324-327 forces exit status 2 when errexit is live
                // at the parser_error (probe: `set -e; bad=(' exits 2 while
                // plain `bad=(' exits 1).
                self.mark_parse_error();
                self.write_diagnostic_fd2(
                    format!("{}{}\n", self.parser_error_prefix(), message).as_bytes(),
                );
                self.record_run_diagnostic(message.clone(), cmd.line);
                if self.errexit_active_at_diagnostic() {
                    self.exit_code = 2;
                    return Err(ExecuteError::ExitCode(2));
                }
                self.exit_code = 1;
                return Err(ExecuteError::ExitCode(1));
            }

            if let Some(spec) = cmd
                .get_assignment("__RUBASH_PARSE_ERROR_EOF_SUBSHELL__")
                .map(|value| format!("({PARSE_ERROR_FIELD_SEP}{value}"))
                .or_else(|| {
                    cmd.get_assignment("__RUBASH_PARSE_ERROR_EOF_COMPOUND__")
                        .cloned()
                })
            {
                // GNU parse.y:6890-6901 (yyerror EOF path): an unclosed compound
                // reports "unexpected end of file from `X' command on line N"
                // naming the innermost open compound (compoundcmd_lineno stack
                // top). Heredocs still pending inside the region issued their
                // gather warnings during the parse (make_cmd.c:626), so emit
                // them first.
                self.mark_parse_error();
                let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);
                let compound_name = fields.next().unwrap_or("(");
                let open_line = fields
                    .next()
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1);
                let eof_line = fields
                    .next()
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1);
                for index in 0usize.. {
                    let key = format!("__RUBASH_PARSE_ERROR_HD_WARN_{index}__");
                    let Some(warn) = cmd.get_assignment(&key) else {
                        break;
                    };
                    let mut parts = warn.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);
                    let delimiter = parts.next().unwrap_or("");
                    let at_line = parts
                        .next()
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(1);
                    let warn_line = parts
                        .next()
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(1);
                    self.write_diagnostic_fd2(
                    format!(
                        "{}warning: here-document at line {at_line} delimited by end-of-file (wanted `{delimiter}')\n",
                        self.error_prefix_for_line(warn_line)
                    )
                    .as_bytes(),
                );
                }
                self.write_diagnostic_fd2(
                format!(
                    "{}syntax error: unexpected end of file from `{compound_name}' command on line {open_line}\n",
                    self.parser_error_prefix_for_line(eof_line)
                )
                .as_bytes(),
            );
                self.record_run_diagnostic(
                format!(
                    "syntax error: unexpected end of file from `{compound_name}' command on line {open_line}"
                ),
                Some(eof_line),
            );
                // GNU error.c:324-327: parser_error + live errexit exits the
                // shell immediately (rubash#306).
                self.errexit_active_at_diagnostic();
                self.exit_code = 2;
                return Err(ExecuteError::ExitCode(2));
            }

            if let Some(spec) = cmd.get_assignment("__RUBASH_PARSE_ERROR_COND__") {
                // GNU parse.y conditional diagnostics: each parser_error message
                // first, then report_syntax_error — either `syntax error near
                // `X'` plus the offending source line, or at EOF the
                // `unexpected end of file from `[[' command on line N' tail.
                self.mark_parse_error();
                let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);
                let shape = fields.next().unwrap_or("near");
                let aux_a = fields.next().unwrap_or_default();
                let aux_b = fields
                    .next()
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1);
                for field in fields {
                    let (line, message) = field
                        .split_once('\u{1}')
                        .map(|(line, msg)| (line.parse::<usize>().unwrap_or(1), msg))
                        .unwrap_or((1, field));
                    self.write_diagnostic_fd2(
                        format!("{}{}\n", self.parser_error_prefix_for_line(line), message)
                            .as_bytes(),
                    );
                    self.record_run_diagnostic(message.to_string(), Some(line));
                    // GNU error.c:324-327: every one of these lines is a
                    // parser_error; with live errexit the first one already
                    // exit_shell(2)ed (rubash#306).
                    if self.errexit_active_at_diagnostic() {
                        self.exit_code = 2;
                        return Err(ExecuteError::ExitCode(2));
                    }
                }
                if shape == "eof" {
                    self.write_diagnostic_fd2(
                        format!(
                            "{}syntax error: unexpected end of file from `[[' command on line {aux_a}\n",
                            self.parser_error_prefix_for_line(aux_b)
                        )
                        .as_bytes(),
                    );
                    self.record_run_diagnostic(
                        format!(
                        "syntax error: unexpected end of file from `[[' command on line {aux_a}"
                    ),
                        Some(aux_b),
                    );
                    self.errexit_active_at_diagnostic();
                } else if shape == "bare" {
                    // PST_NOERROR shape (parse.y:3914 + 6724-6726): the messages
                    // above are the whole diagnostic — yyerror's tail is
                    // suppressed and nothing echoes.
                } else {
                    self.write_diagnostic_fd2(
                        format!(
                            "{}syntax error near `{aux_a}'\n",
                            self.parser_error_prefix_for_line(aux_b)
                        )
                        .as_bytes(),
                    );
                    self.record_run_diagnostic(format!("syntax error near `{aux_a}'"), Some(aux_b));
                    if self.errexit_active_at_diagnostic() {
                        self.exit_code = 2;
                        return Err(ExecuteError::ExitCode(2));
                    }
                    // parse.y:6865: no offending-line echo in an interactive
                    // shell.
                    if self.offending_line_echo_enabled() {
                        if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                            self.write_diagnostic_fd2(
                                format!(
                                    "{}`{}'\n",
                                    self.parser_error_prefix_for_line(aux_b),
                                    parse_error_source_display(source)
                                )
                                .as_bytes(),
                            );
                        }
                    }
                }
                self.exit_code = 2;
                return Err(ExecuteError::ExitCode(2));
            }

            if let Some(spec) = cmd.get_assignment("__RUBASH_PARSE_ERROR_NEAR__") {
                // rubash#1093: GNU reads and executes one line at a time, so a
                // runtime `shopt -s extglob` executed on an earlier line (via
                // a function, eval, or an if-block — none of which the lexer's
                // literal-shopt line scan can foresee) opens the parse gate
                // for this line. Rubash parsed the whole script up front with
                // the gate closed and stored a parse-error node; when the
                // gate is open NOW and was opened by an earlier line, reparse
                // the stored line with the live gate and execute that, which
                // is exactly the cadence GNU had. A same-line enable keeps
                // the error (GNU parses a full line before executing it).
                {
                    let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);
                    let token = fields.next().unwrap_or_default();
                    let line = fields
                        .next()
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(1);
                    let enabled_line = self
                        .shell_state
                        .env_vars
                        .get("__RUBASH_EXTGLOB_ENABLED_LINE")
                        .and_then(|value| value.parse::<usize>().ok());
                    if token == "("
                        && crate::builtins::shopt::option_enabled(
                            &self.shell_state.env_vars,
                            "extglob",
                        )
                        && enabled_line.is_some_and(|enabled| enabled < line)
                    {
                        if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                            if !source.contains("<<") {
                                let tokens = crate::lexer::tokenize(source);
                                let ast = crate::parser::parse(&tokens);
                                let still_errored = ast.commands.iter().any(|command| {
                                    command.has_assignment("__RUBASH_PARSE_ERROR__")
                                        || command.has_assignment("__RUBASH_PARSE_ERROR_NEAR__")
                                        || command.has_assignment("__RUBASH_PARSE_ERROR_EOF__")
                                });
                                if !still_errored && !ast.commands.is_empty() {
                                    return self.execute_ast(&ast).map(|_| true);
                                }
                            }
                        }
                    }
                }
                // GNU parse.y yyerror: `syntax error near unexpected token 'X'`
                // reported at the line of the offending token, with that input
                // line echoed (mismatched closer inside a compound command).
                self.mark_parse_error();
                let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);
                let token = fields.next().unwrap_or_default();
                let line = fields
                    .next()
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(1);
                // rubash#305: a pending here document that hit EOF warned during
                // gathering (make_cmd.c:626), i.e. BEFORE read_token returned
                // the NEWLINE whose rejection printed this error — emit any
                // carried warnings first, at the input-stream prefix GNU's
                // parser_error used for them (script name, not the parser's
                // `eval'/`-c' stream tag).
                for warn_index in 0usize.. {
                    let key = format!("__RUBASH_PARSE_ERROR_HD_WARN_{warn_index}__");
                    let Some(warn) = cmd.get_assignment(&key) else {
                        break;
                    };
                    let mut parts = warn.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);
                    let delimiter = parts.next().unwrap_or("");
                    let at_line = parts
                        .next()
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(1);
                    let warn_line = parts
                        .next()
                        .and_then(|value| value.parse::<usize>().ok())
                        .unwrap_or(1);
                    self.write_diagnostic_fd2(
                    format!(
                        "{}warning: here-document at line {at_line} delimited by end-of-file (wanted `{delimiter}')\n",
                        self.error_prefix_for_line(warn_line)
                    )
                    .as_bytes(),
                );
                }
                self.write_diagnostic_fd2(
                    format!(
                        "{}syntax error near unexpected token `{token}'\n",
                        self.parser_error_prefix_for_line(line)
                    )
                    .as_bytes(),
                );
                self.record_run_diagnostic(
                    format!("syntax error near unexpected token `{token}'"),
                    Some(line),
                );
                // GNU error.c:324-327: with exit_immediately_on_error live, the
                // offending-line echo (parse.y:6814 print_offending_line) never
                // runs — the first parser_error line already exit_shell(2)ed
                // (rubash#306).
                if self.errexit_active_at_diagnostic() {
                    self.exit_code = 2;
                    return Err(ExecuteError::ExitCode(2));
                }
                // The producer stores the verbatim physical line (parse.y
                // y.error echoes it as read); parse_error_source_display would
                // trim GNU's leading whitespace.
                // parse.y:6865: no offending-line echo in an interactive shell.
                if self.offending_line_echo_enabled() {
                    if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                        self.write_diagnostic_fd2(
                            format!("{}`{}'\n", self.parser_error_prefix_for_line(line), source)
                                .as_bytes(),
                        );
                    }
                }
                self.exit_code = 2;
                return Err(ExecuteError::ExitCode(2));
            }

            if cmd.has_assignment("__RUBASH_PARSE_ERROR_EOF__") {
                // GNU parse.y yyerror: input ended where a command was
                // expected (`x |` EOF) — "syntax error: unexpected end of
                // file" at the end-of-input line, with no token echo.
                self.mark_parse_error();
                let eof_line = cmd.line.map(|line| line + 1).unwrap_or(1);
                self.write_diagnostic_fd2(
                    format!(
                        "{}syntax error: unexpected end of file\n",
                        self.parser_error_prefix_for_line(eof_line)
                    )
                    .as_bytes(),
                );
                self.record_run_diagnostic(
                    "syntax error: unexpected end of file".to_string(),
                    Some(eof_line),
                );
                // Single-line parser_error: GNU error.c:324-327 still
                // exit_shell(2)s right after it under live errexit — record
                // that so eval containment propagates the exit (rubash#306).
                self.errexit_active_at_diagnostic();
                self.exit_code = 2;
                return Err(ExecuteError::ExitCode(2));
            }

            if cmd.has_assignment("__RUBASH_PARSE_ERROR__") {
                // rubash#1093: same runtime-extglob recovery as the NEAR arm
                // below, for producers that store the offending line.
                if cmd
                    .get_assignment("__RUBASH_PARSE_ERROR__")
                    .is_some_and(|message| message.contains("unexpected token `('"))
                    && crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extglob")
                    && self
                        .shell_state
                        .env_vars
                        .get("__RUBASH_EXTGLOB_ENABLED_LINE")
                        .and_then(|value| value.parse::<usize>().ok())
                        .is_some_and(|enabled| enabled < cmd.line.unwrap_or(1))
                {
                    if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                        if !source.contains("<<") {
                            let tokens = crate::lexer::tokenize(source);
                            let ast = crate::parser::parse(&tokens);
                            let still_errored = ast.commands.iter().any(|command| {
                                command.has_assignment("__RUBASH_PARSE_ERROR__")
                                    || command.has_assignment("__RUBASH_PARSE_ERROR_NEAR__")
                                    || command.has_assignment("__RUBASH_PARSE_ERROR_EOF__")
                            });
                            if !still_errored && !ast.commands.is_empty() {
                                return self.execute_ast(&ast).map(|_| true);
                            }
                        }
                    }
                }
                self.mark_parse_error();
                if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                    if !source.contains("<<") {
                        if let Some(reparsed) = self.reparse_reserved_word_aliases(source) {
                            let tokens = crate::lexer::tokenize(&reparsed);
                            let ast = crate::parser::parse(&tokens);
                            return self.execute_ast(&ast).map(|_| true);
                        }
                    }
                }
                self.report_command_parse_error(cmd);
                self.exit_code = 2;
                return Err(ExecuteError::ExitCode(2));
            }
        }

        {
            // GNU make_cmd.c gather_here_documents + parse.y:6883: warn on
            // any heredoc header the unclosed comsub swallowed, then report
            // `unexpected EOF` at the line after the last input line — not
            // the command's start line.
            let mut base_line = cmd.line.unwrap_or(1);
            let mut reported = false;
            for raw in cmd
                .assignment_values()
                .map(|v| v.as_str())
                .chain(cmd.word_metadata.iter().map(|m| m.raw.as_str()))
            {
                // Same composition as the driver's completeness gate
                // (lexer/mod.rs has_unclosed_input_syntax_posix): the
                // corrected skip::command_substitutions_balanced overrides
                // false positives from has_unclosed_command_substitution —
                // e.g. `$(cat <<< hi)` inside a double-quoted word, where
                // the here-string operator previously read as a `<<` heredoc
                // and swallowed the closing `)` (rubash#168). Without the
                // secondary check here the executor re-killed scripts the
                // driver had already accepted.
                // Admission whitelist (not a symptom blacklist): every
                // residual has_unclosed_command_substitution can report is
                // introduced by `$(`, `$'`, `${` or a backtick
                // (lexer/continuation.rs comsub_residuals), so a raw with
                // no `$` and no backtick is provably clean and the
                // char-by-char DFA never needs to run. A false admission
                // is impossible; a miss only costs the scan.
                if raw_may_have_unclosed_comsub(raw)
                    && crate::lexer::has_unclosed_command_substitution(raw)
                    && !crate::lexer::command_substitutions_balanced(raw)
                {
                    // parse.y:3105 push_heredoc: when the comsub body's own
                    // tokenize parked the HEREDOC_MAX overflow, GNU's nested
                    // parse died with the fatal before any of the body's own
                    // EOF diagnostics — this unclosed-comsub sweep and its
                    // per-body gather replay model exactly that dead parse.
                    // Report only the fatal, at the offending line.
                    if let Some(line) = crate::lexer::heredoc_overflow_line() {
                        self.mark_parse_error();
                        self.write_diagnostic_fd2(
                            format!(
                                "{}maximum here-document count exceeded\n",
                                self.parser_error_prefix_for_line(line)
                            )
                            .as_bytes(),
                        );
                        self.record_run_diagnostic(
                            "maximum here-document count exceeded".to_string(),
                            Some(line),
                        );
                        self.exit_code = 2;
                        return Err(ExecuteError::ExitCode(2));
                    }
                    self.mark_parse_error();
                    self.report_unclosed_comsub_eof(raw, base_line);
                    reported = true;
                    break;
                }
                base_line += raw.matches('\n').count();
            }
            if reported {
                self.exit_code = 2;
                return Err(ExecuteError::ExitCode(2));
            }
        }

        if cmd.function_command.is_none()
            && cmd
                .word_metadata
                .iter()
                // Same admission shape: unterminated_extglob can only
                // leave depth > 0 when an extglob operator is followed by
                // `(`, so a raw without `(` is provably clean.
                .any(|metadata| metadata.raw.contains('(') && unterminated_extglob(&metadata.raw))
        {
            self.mark_parse_error();
            self.write_diagnostic_fd2(
                format!(
                    "{}syntax error near unexpected token `('\n",
                    self.parser_error_prefix()
                )
                .as_bytes(),
            );
            self.record_run_diagnostic(
                "syntax error near unexpected token `('".to_string(),
                cmd.line,
            );
            self.exit_code = 2;
            return Err(ExecuteError::ExitCode(2));
        }

        // GNU adjudicates extglob legality at READ time: parse.y:5466
        // read_token_word consumes a `(` group as pattern text only
        // while the read-time `extended_glob` is on, and a group met
        // with the gate off fails the parse itself. At execution the
        // pattern text is inert data — pathname expansion and strmatch
        // consult the LIVE flag (pathexp.c unquoted_glob_pattern_p;
        // pathexp.h FNMATCH_EXTFLAG), so a group that WAS consumed as
        // a pattern at read time degrades to literal text/matching
        // when a same-unit `shopt -u extglob` has already executed
        // (rubash#3224) and must not be vetoed here. The diagnostic
        // below therefore belongs only to patterns whose producing
        // pass did not consume them as patterns
        // (ExtglobPattern::read_gate_on == false): for those, treating
        // the word as a literal would silently accept a script GNU
        // rejects at read time. Conditional RHS patterns are handled
        // separately and intentionally remain eligible for Bash's
        // conditional-pattern semantics.
        if cmd
            .extglob_patterns
            .iter()
            .any(|pattern| !pattern.read_gate_on)
            && cmd.conditional_command.is_none()
            && cmd.case_command.is_none()
            && !crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extglob")
        {
            self.mark_parse_error();
            self.write_diagnostic_fd2(
                format!(
                    "{}syntax error near unexpected token `('\n",
                    self.parser_error_prefix()
                )
                .as_bytes(),
            );
            self.record_run_diagnostic(
                "syntax error near unexpected token `('".to_string(),
                cmd.line,
            );
            self.exit_code = 2;
            return Err(ExecuteError::ExitCode(2));
        }

        if !has_parse_marker
            && cmd.extglob_patterns.is_empty()
            && cmd
                .function_command
                .as_ref()
                .is_none_or(|function| function.unparsed_body_source.is_none())
        {
            cmd.static_diag_clean.mark_clean();
        }
        Ok(false)
    }

    /// `set -k` harvest, mirroring GNU subst.c:12479-12535. The parser only
    /// recognises assignment words while the command still has no words
    /// (token_actions.rs, matching GNU's leading-run `subst_assign_varlist`),
    /// so every trailing `name=value` word sits in `cmd.words`. Under
    /// `set -k` each of them is moved to the end of the assignment list and
    /// dropped from the word list; the caller then sees either an
    /// assignment-only command (all assignments become permanent) or a command
    /// whose arguments no longer contain the assignments (they become the
    /// temporary environment, GNU execute_cmd.c tempenv path).
    fn command_with_keep_temporary_assignments(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<CommandNode> {
        if !self.shell_state.env_vars.shell_option_enabled("keyword") {
            return None;
        }

        let mut harvested: Vec<(String, String)> = Vec::new();
        let mut indexes: Vec<usize> = Vec::new();
        for (index, word) in cmd.words.iter().enumerate() {
            // GNU takes the assignment verdict at READ time, on the
            // raw token: parse.y stamps W_ASSIGNMENT via assignment()
            // (general.c:480) over the token exactly as read — quotes
            // included — and the sweep moves exactly the stamped
            // words. The cooked word cannot carry the verdict: a
            // quoted `"v=$v"` cooks to the same text as the bare
            // token but was never stamped, so judging the cooked
            // word harvested quoted arguments out of the command
            // line (rubash#2959). Judge the raw text with the
            // parser's own predicate (the same one the leading-run
            // classification reads, parse_loop.rs); the cooked word
            // only supplies the (name, value) pair. A synthetic word
            // has no raw token and is never stamped.
            let raw = cmd
                .word_metadata
                .get(index)
                .map(|meta| meta.raw.as_str())
                .unwrap_or("");
            if !crate::lexer::is_assignment(raw) {
                continue;
            }
            let Some((name, value)) = split_assignment_word(word) else {
                continue;
            };
            // `name=(...)` keeps its own storage path (compound_assignments)
            // and GNU rejects it in this position as a syntax error, so it is
            // never harvested.
            if value.starts_with(COMPOUND_ASSIGNMENT_MARKER) {
                continue;
            }
            harvested.push((name.to_string(), value.to_string()));
            indexes.push(index);
        }
        if harvested.is_empty() {
            return None;
        }

        let mut materialized = cmd.clone();
        for index in indexes.into_iter().rev() {
            if index < materialized.words.len() {
                materialized.words.remove(index);
            }
            if index < materialized.word_metadata.len() {
                materialized.word_metadata.remove(index);
            }
            if index < materialized.word_kinds.len() {
                materialized.word_kinds.remove(index);
            }
        }
        materialized.assignments.extend(harvested);
        Some(materialized)
    }

    /// GNU execute_cmd.c execute_simple_command + variables.c assign_in_env:
    /// array-style assignment prefixes like `var[0]=X` are recognized as
    /// assignment words by assignment() (general.c:480) and separated from
    /// command words at parse time. assign_in_env (variables.c:3536-3566)
    /// extracts the name before `=` (e.g. `var[0]`), calls valid_identifier()
    /// which fails for array-style names, and sh_invalidid (builtins/common.c:208)
    /// reports `` `var[0]': not a valid identifier ``. The assignment is
    /// skipped but execution continues with the remaining command word(s).
    ///
    /// Rubash's parser does not separate array-style assignment words from
    /// command words (is_assignment in classification.rs only recognizes
    /// simple `name=value`), so they remain in cmd.words. This function
    /// detects leading array-style assignment words, reports the diagnostic
    /// for each, strips them, and returns the modified command so the
    /// remaining command word(s) reach function/builtin/external dispatch.
    fn strip_invalid_env_assignment_prefixes<'a>(
        &mut self,
        cmd: &'a CommandNode,
    ) -> std::borrow::Cow<'a, CommandNode> {
        let (stripped, diagnostics) = self.strip_invalid_env_assignment_prefixes_collecting(cmd);
        for line in &diagnostics {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }
        stripped
    }

    /// The strip core, with the diagnostics returned instead of
    /// written: pipeline stages route them through the ambient fd 2
    /// (write_default_stderr) because GNU reports them during the
    /// element's word expansion, before the element's own
    /// redirections apply (execute_cmd.c:4617) — the same routing as
    /// the stage expansion-error checks (rubash#1568).
    pub(in crate::executor) fn strip_invalid_env_assignment_prefixes_collecting<'a>(
        &mut self,
        cmd: &'a CommandNode,
    ) -> (std::borrow::Cow<'a, CommandNode>, Vec<String>) {
        // Find the run of leading array-style assignment words.
        let mut prefix_end = 0usize;
        for index in 0..cmd.words.len() {
            if !command_word_is_array_element_assignment(cmd, index) {
                break;
            }
            prefix_end += 1;
        }
        // rubash#1568: when EVERY word is an assignment word (the
        // element run plus a following plain-assignment run), there
        // is no command word at all — GNU's assignment()
        // (general.c:480) classifies them all as assignment words,
        // so the node is an assignment STATEMENT whose words all
        // bind permanently (execute_mixed_assignment_statement),
        // never an invalidid prefix in front of a command. Leave
        // the node untouched (and silent) for that arm.
        if prefix_end > 0 {
            // The continuation run uses the mixed-statement
            // admission's own classification (a plain word of any
            // value shape, or another element word) — NOT the
            // harvest's, which additionally refuses compound values
            // it cannot move.
            let mut rest_run = 0usize;
            for index in prefix_end..cmd.words.len() {
                let is_assignment_word = split_assignment_word(&cmd.words[index]).is_some()
                    || command_word_is_array_element_assignment(cmd, index);
                if !is_assignment_word {
                    break;
                }
                rest_run += 1;
            }
            if prefix_end + rest_run == cmd.words.len() {
                return (std::borrow::Cow::Borrowed(cmd), Vec::new());
            }
        }
        // Only strip when there is at least one remaining command word.
        // If all words are array-style assignments, the command is
        // assignment-only and execute_array_element_assignment handles it.
        //
        // GNU execute_simple_command walks the WORD_LIST by pointer
        // (execute_cmd.c:4550+; the assignment/word classification is flag
        // tests on existing nodes, no command copy) — the common nothing-to-
        // strip case must not pay a whole-CommandNode deep copy, so borrow
        // instead of cloning (Cow; the copy exists only when words are
        // actually removed).
        if prefix_end == 0 || prefix_end >= cmd.words.len() {
            return (std::borrow::Cow::Borrowed(cmd), Vec::new());
        }
        // Report the diagnostic for each invalid identifier, mirroring
        // GNU assign_in_env -> sh_invalidid -> builtin_error. The name is
        // everything before `=` (with `+` stripped for append), which for
        // array-style words like `var[0]=X` is `var[0]` -- not a valid
        // identifier because `[` and `]` are not legal variable characters.
        let mut diagnostics = Vec::new();
        for word in &cmd.words[..prefix_end] {
            let Some((left, _)) = word.split_once('=') else {
                continue;
            };
            let name = left.strip_suffix('+').unwrap_or(left);
            if !is_shell_name(name) {
                let line = format!(
                    "{}`{}': not a valid identifier
",
                    self.diagnostic_prefix(),
                    name
                );
                diagnostics.push(line);
            }
        }
        // rubash#1556: the parser's assignment-run classification
        // also stops at the first array-style word, so simple
        // assignment words FOLLOWING the stripped run are still
        // sitting in cmd.words (`a[0]=5 b=2 declare -p b` dispatched
        // `b=2` as the command name and reported it not found).
        // GNU's assignment() recognizes every leading assignment
        // word regardless of an invalid sibling: assign_in_env
        // skips the invalid word and the remaining words still bind
        // as the temporary environment. Move the following
        // simple-assignment run into the assignment list (the shape
        // the set -k harvest uses), always keeping one word as the
        // command name.
        let mut harvested: Vec<(String, String)> = Vec::new();
        let mut harvest_end = prefix_end;
        while harvest_end + 1 < cmd.words.len() {
            let Some((name, value)) = split_assignment_word(&cmd.words[harvest_end]) else {
                break;
            };
            if value.starts_with(COMPOUND_ASSIGNMENT_MARKER) {
                break;
            }
            harvested.push((name.to_string(), value.to_string()));
            harvest_end += 1;
        }
        let mut stripped = cmd.clone();
        stripped.words = cmd.words[harvest_end..].to_vec();
        // rubash#2237: word_metadata entries address words by key
        // (WordMetadata::word_index), exactly like the array-element
        // records shifted below (#1568) — drop the removed words'
        // entries and shift the survivors' keys. Slicing the vector by
        // count instead assumed it is dense; it is not (a
        // process-substitution word carries no entry), so the surviving
        // words kept entries keyed to their pre-strip positions and a
        // keyed consumer read the wrong word's metadata.
        stripped.word_metadata = cmd
            .word_metadata
            .iter()
            .filter_map(|metadata| {
                metadata.word_index.checked_sub(harvest_end).map(|shifted| {
                    let mut metadata = metadata.clone();
                    metadata.word_index = shifted;
                    metadata
                })
            })
            .collect();
        stripped.assignments.extend(harvested);
        // rubash#1568: the parser's array-element records address
        // words by index; dropping the leading run leaves those
        // indexes pointing at the wrong words (a later consumer
        // re-classified the new head word `declare` as an element
        // word from the stale record and stripped it too). Drop the
        // removed words' records and shift the survivors' indexes.
        stripped.array_element_assignments = cmd
            .array_element_assignments
            .iter()
            .filter_map(|assignment| match assignment.word_index {
                None => Some(assignment.clone()),
                Some(word_index) => word_index.checked_sub(harvest_end).map(|shifted| {
                    let mut assignment = assignment.clone();
                    assignment.word_index = Some(shifted);
                    assignment
                }),
            })
            .collect();
        (std::borrow::Cow::Owned(stripped), diagnostics)
    }
}
