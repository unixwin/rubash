use super::glob::{pathname_expand_word, source_literal_glob_pattern, PathnameExpansion};
use super::*;
use crate::executor::command_substitution_values::{
    decode_protected_ifs_chars, protect_ifs_field_chars,
};
use crate::executor::markers::{DATA_DOLLAR, STORAGE_WORD_PREFIX};

/// The name of a whole word that is exactly one unbraced `$name`
/// (after the same quote/storage-prefix normalization
/// `unbraced_nameref_at_values_for_target` applies), or None for every other
/// shape. Pure text: no store consultation.
fn whole_word_unbraced_parameter_name(word: &str) -> Option<&str> {
    let core = word
        .strip_prefix('"')
        .and_then(|word| word.strip_suffix('"'))
        .unwrap_or(word);
    let core = core.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(core);
    let name = core.strip_prefix('$')?;
    if name.starts_with('{') || !is_shell_name(name) {
        return None;
    }
    Some(name)
}

fn materialize_expanded_command_word(word: &str) -> String {
    // rubash#237 perf: when no carrier-family byte is present, every marker
    // replace below (CTLESC, carriers, protected/data backslash, ANSI-C
    // markers) is an identity copy, restore_pathname_escape_markers'
    // \u{1c}-prefix strips cannot match, and the comsub payload decode
    // cannot fire either — its U+E319 introducer is a registry-zone PUA
    // char the marker-byte probe covers (rubash#840 moved it off the
    // typeable ASCII prefix). One scan replaces ten allocations per plain
    // word.
    if !crate::executor::markers::contains_word_marker_bytes(word) {
        return word.to_string();
    }
    // Strip CTLESC (\x11) markers — they protect glob metacharacters during
    // expansion and must not reach argv (find -name "*.txt" received \x11*
    // and matched nothing).
    let word = word.replace(crate::executor::markers::CTLESC, "");
    // Decode the quote-data carriers here, at the argv materialization
    // point — GNU's dequote_word (subst.c:4865, reached from
    // expand_word_list_internal at subst.c:13219) runs for every word
    // position, so a `'`/`"`/`$` protected as a carrier (the CTLESC port,
    // parse.y:5694-5706) becomes the literal character before argv. The
    // mut-walker's sentinel (embedded_mutations.rs) leaves \x17 encoded for
    // words that also contain a live `` ` ``; without this decode a
    // pipeline-word like `printf '%s\n' 'a'\''`b`'` leaked \x17 into the
    // builtin argv (rubash#153 n26/n27).
    let word = crate::executor::markers::decode_word_position_carriers(&word);
    decode_command_substitution_payload(&restore_pathname_escape_markers(
        // Decoded `$'...'` blanks lose their split-protection guard
        // here at the argv boundary (rubash#379); the blank itself is
        // ordinary word data. E400-aware: user U+E401 (E400 E401) survives
        // (rubash#735).
        &crate::executor::markers::strip_ansi_c_ifs_guard(
            // E400-aware (rubash#840): the ANSI-C markers are registry-zone
            // sentinels — a typed `$'\uE010'`/`$'\uE011'` arrives as the
            // escaped member of an E400 pair and is user data, so only
            // BARE carriers restore here.
            &crate::executor::markers::restore_bare_sentinels(
                &word,
                &[
                    (crate::executor::markers::PROTECTED_BACKSLASH, "\\"),
                    (crate::executor::markers::DATA_BACKSLASH, "\\"),
                    (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
                    (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
                ],
            ),
        ),
    ))
}

/// Whitelist admission for the bare `(( ... ))` fast dispatch: the command
/// carries nothing beyond the arithmetic expression itself. Everything the
/// generic simple-command path would additionally do (redirect handling,
/// tempenv assignments, background/pipe execution, process-substitution
/// cleanup, `_`-less underscore semantics variants) is excluded here and
/// still handled by falling through to that path. A false negative only
/// costs speed, never semantics (rubash#117 whitelist rule; rubash#156).
pub(in crate::executor) fn arithmetic_command_is_bare(cmd: &CommandNode) -> bool {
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
        // wt44/parse4: the parse-time comsub records are gone (the executor
        // parses comsub bodies itself at execution); every command
        // substitution requires a `$` or backtick byte in some word or
        // assignment value, so their absence proves the empty answer
        // (rubash#117 whitelist admission — a false negative only costs
        // speed).
        && cmd
            .words
            .iter()
            .chain(cmd.assignments.iter().map(|(_, value)| value))
            .all(|text| !text.contains('$') && !text.contains('`'))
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

pub(in crate::executor) fn bare_colon_command_is_fast(cmd: &CommandNode) -> bool {
    cmd.words.len() == 1
        && cmd.words[0] == ":"
        && cmd.assignments.is_empty()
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

#[allow(dead_code)]
/// GNU subst.c::param_expand reaches `bad_substitution:` for a whitespace-led
/// `${ command; }` word and reports the FULL word text under expansion
/// (subst.c:10278 `report_error (_("%s: bad substitution"), string)`), not
/// just the braced span. parameter_errors.rs reports the span only, so
/// whole-word occurrences (`AA${ cmd; }BB`, `--${ }--`) pre-empt it here with
/// the exact GNU text; the expansion failure abandons the current command
/// with status 1 while the script continues. `${| ... }` stays a Rubash
/// current-shell extension and never takes this path.
fn whitespace_led_bad_substitution_word(word: &str) -> Option<String> {
    let word = word
        .strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX)
        .or_else(|| word.strip_prefix(STORAGE_WORD_PREFIX))
        .unwrap_or(word);
    if word.contains("${|") {
        return None;
    }
    let mut rest = word;
    while let Some(start) = rest.find("${") {
        let after_start = &rest[start + 2..];
        let Some(end) = matching_parameter_brace(after_start) else {
            return None;
        };
        if after_start.chars().next().is_some_and(char::is_whitespace) {
            return Some(word.to_string());
        }
        rest = &after_start[end + 1..];
    }
    None
}

impl Executor {
    /// Shared whole-word bad-substitution pre-check; see
    /// whitespace_led_bad_substitution_word for the GNU source mapping.
    /// Dead since the 5.3 funsub flip; kept for the line-number notes.
    #[allow(dead_code)]
    pub(in crate::executor) fn report_whitespace_led_bad_substitution(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        for word in cmd.words.iter().chain(cmd.assignment_values()) {
            let Some(bad_word) = whitespace_led_bad_substitution_word(word) else {
                continue;
            };
            // GNU parse.y stamps each simple command with the line number
            // current when a word token completes (read_token_word,
            // parse.y:5849-5851) and execute_cmd.c reports that value
            // (SET_LINE_NUMBER at execute_cmd.c:936). Because the lexer has
            // crossed into later physical lines while scanning a multi-line
            // word, the reported line advances by the newlines the offending
            // word spans (comsub2.tests:23-24 reports line 24, :25-27 reports
            // line 27). The one exception observed in the suites is a word
            // with an EMBEDDED `${` spanning exactly one newline
            // (`echo blank --${ \n}--`, comsub.tests:84-85), which reports
            // the command's starting line, so the span is not added there.
            let start_line = cmd.line.unwrap_or(1);
            let word_newlines = bad_word.matches('\n').count();
            let embedded_single_newline = !bad_word.starts_with("${") && word_newlines == 1;
            let diag_line = if embedded_single_newline {
                start_line
            } else {
                start_line + word_newlines
            };
            // One write per diagnostic, mirroring GNU bash's report_error
            // (error.c): the message must not be split across write calls or
            // a redirected stderr can interleave other output inside it.
            let mut stderr = Vec::new();
            writeln!(
                &mut stderr,
                "{}{}: bad substitution",
                self.error_prefix_for_line(diag_line),
                bad_word
            )?;
            self.write_default_stderr(&stderr)?;
            self.exit_code = 1;
            return Err(ExecuteError::ExpansionFailure(1));
        }
        Ok(())
    }
}

impl Executor {
    pub(in crate::executor) fn report_command_heredoc_errors(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        if cmd.subshell && command_has_unterminated_heredoc(cmd) {
            self.mark_parse_error();
            self.report_unterminated_subshell_heredoc(cmd);
            self.exit_code = 2;
            return Err(ExecuteError::ExitCode(2));
        }
        if command_has_unterminated_heredoc(cmd) {
            self.report_unterminated_heredoc(cmd);
        } else if command_has_warned_heredoc(cmd) {
            self.report_warned_heredoc(cmd);
        }
        Ok(())
    }

    pub(in crate::executor) fn execute_initial_command_node(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<Result<(), ExecuteError>> {
        if command_is_time_prefixed_compound(cmd) {
            return Some(self.execute_time_prefixed_compound_command(cmd));
        }
        // GNU execute_cmd.c:485 (shell_control_structure) counts cm_arith,
        // and execute_command_internal's dispatch reaches `case cm_arith:`
        // (execute_cmd.c:1125) directly — an arithmetic command never runs
        // the simple-command machinery (word-list expansion, alias scan,
        // materialization). Rubash used to reach execute_arithmetic_command
        // only through the generic simple-command path, paying ~30µs of
        // per-command overhead per `(( ))` evaluation (measured via
        // RUBASH_EXEC_PROFILE: dispatch 7.96s of 8.5s total for 200k
        // evaluations; rubash#156). This fast entry reuses the existing
        // evaluation and keeps every semantic the generic path provided
        // (errexit, nounset exit-127, `_` binding); the whitelist admits
        // only bare arithmetic commands — anything else (redirects,
        // assignments, background, pipes, subshells, process or command
        // substitutions) falls through to the generic path unchanged, so a
        // false negative only costs speed.
        // Bare `:` twin of the arithmetic fast entry below: with exactly
        // one literal word and no redirects/assignments/wrappers, GNU's
        // simple-command machinery expands nothing, runs colon_builtin
        // (builtins/colon.def), binds the last argument and clears
        // this_command_name. The whitelist keeps every shape that could
        // observe the skipped funnel (xtrace, a function or disabled
        // builtin shadow, redirections, tempenv, pipes/background) on the
        // full path; admission failure only costs speed (rubash#117).
        if bare_colon_command_is_fast(cmd)
            && self.shell_state.aliases.is_empty()
            && !self.shell_state.env_vars.shell_option_enabled("xtrace")
            && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, ":")
            && !self.shell_state.functions.contains_key(":")
        {
            return Some(self.execute_bare_colon_command(cmd));
        }
        if cmd.arithmetic_command.is_some() && arithmetic_command_is_bare(cmd) {
            return Some(self.execute_bare_arithmetic_command(cmd));
        }
        if let Some(for_command) = &cmd.for_command {
            return Some(self.execute_for_command_with_redirects(for_command, cmd));
        }
        if let Some(if_command) = &cmd.if_command {
            return Some(self.execute_if_command_with_redirects(cmd, if_command));
        }
        if let Some(loop_command) = &cmd.loop_command {
            return Some(self.execute_loop_command_with_redirects(cmd, loop_command));
        }
        if let Some(subshell_command) = &cmd.subshell_command {
            return Some(self.execute_subshell_command_with_redirects(cmd, subshell_command));
        }
        if let Some(select_command) = &cmd.select_command {
            return Some(self.execute_select_command(cmd, select_command));
        }
        if let Some(case_command) = &cmd.case_command {
            return Some(self.execute_case_command_with_redirects(cmd, case_command));
        }
        if let Some(coproc_cmd) = &cmd.coproc_command {
            return Some(self.execute_coproc_command(cmd, coproc_cmd));
        }
        // GNU execute_cmd.c:854 do_redirections runs for cm_cond like any
        // other command — a `[[ ]]` whose redirects carry `<(`/`>(`
        // process substitutions (parse.y:5494-5524 read_token_word's
        // shellexp arm) must run the materializing path so the
        // substitution is spawned and its `/dev/fd/N` name bound as the
        // redirect target. The fast entry bypasses that machinery and
        // would open the literal `<(…)` text as a file, so it admits only
        // commands with no node-level substitutions; operand
        // substitutions inside the `[[ ]]` expression live in the
        // ConditionalCommand's own arg metadata and keep this path.
        if let Some(conditional_command) = &cmd.conditional_command {
            if cmd.process_substitutions.is_empty() {
                return Some(
                    self.execute_conditional_command_with_redirects(cmd, conditional_command),
                );
            }
        }
        if let Some(function_command) = &cmd.function_command {
            return Some(self.define_function(cmd, function_command));
        }
        None
    }

    fn execute_bare_colon_command(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        self.note_simple_command_dispatch(":");
        self.note_builtin_dispatch(Self::builtin_dispatch_class(":"));
        // Same #815 seam requirement as the test fast entry: this bypasses
        // execute_prepared_command's tentative command frame, so arm it here
        // or a profiled bare `:` leaves no `builtin::` node.
        let _profiler_command = super::profiler::enter_prepared_command(":");
        self.special_builtin_failed.set(false);
        self.exit_code = crate::builtins::colon::colon();
        self.update_underscore_parameter(cmd);
        *self.shell_state.this_command_name.borrow_mut() = None;
        Ok(())
    }

    /// Fast entry for a bare `(( ... ))` command (GNU execute_cmd.c:1125
    /// `case cm_arith:` -> execute_arith_command at execute_cmd.c:3893/1147).
    /// Only reachable when [`arithmetic_command_is_bare`] admitted the
    /// command, so no redirects/assignments/background modifiers exist.
    fn execute_bare_arithmetic_command(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        // rubash#3287: a fatal nested expansion inside the `(( ))`
        // abandons the command (ExpansionFailure DISCARD) — propagate
        // it instead of swallowing it into a status.
        self.exit_code = self.execute_arithmetic_command(cmd)?;
        // The generic path's execute_materialized_command tail behaviors for
        // an arithmetic command: the errexit check (GNU
        // set_pipestatus_from_exit at execute_cmd.c:1217 is the exit_code
        // itself; execute_command_internal applies errexit after the
        // dispatch). `(( ))` is cm_arith, NOT a simple command, so GNU never
        // runs execute_simple_command's bind_lastarg for it — `$_` keeps its
        // previous value across `((v=1))` (probe 2026-09-28: `: one;
        // ((v=1)); echo $_` prints `one`). The nounset FORCE_EOF exit is the
        // `((` dispatch arm's behavior (command_dispatch_late.rs, GNU expr.c
        // FORCE_EOF under `set -u`).
        if self.shell_state.arithmetic_nounset_error.get() {
            self.shell_state.arithmetic_nounset_error.set(false);
            self.shell_state.arithmetic_expansion_error.set(false);
            // GNU expr.c:1208-1216 expr_streval: interactive_shell takes
            // `jump_to_top_level (DISCARD)` — the `(( ))` is abandoned
            // with status 1 and the session keeps reading; the FORCE_EOF
            // branch below is noninteractive only. The status is
            // context-owned (shell.c:1471 remaps it to 127 only at the
            // `-c` top level; a `( ... )` subshell child contains the jump
            // at execute_cmd.c:1811 and exits 1 — niubash#163).
            if self.expansion_error_is_interactive_discard() {
                self.note_unit_expansion_error_discard();
                self.exit_code = 1;
                return Err(ExecuteError::ExpansionFailure(1));
            }
            let code = self.expansion_fatal_status();
            self.exit_code = code;
            return Err(ExecuteError::ExitCode(code));
        }
        if self.errexit_enabled() && self.errexit_is_active() && self.exit_code != 0 {
            // rubash#1171 (same class): a failing bare arithmetic command
            // earns its ERR fire before the ERREXIT conversion, exactly
            // like the assignment-only tail below.
            self.maybe_run_error_trap(cmd)?;
            // DE-06 (design 9.3; PLAN row 12): the errexit
            // decision — park a selected `set -e` filter here,
            // before the exit path runs, as at every other
            // conversion gate.
            self.debugger_note_exception_site(
                crate::debugger::ExceptionKind::Errexit,
                self.exit_code,
                None,
            )?;
            // GAP-1 (Q6 corpus L2-28): this conversion is an
            // errexit raise and must carry the mark — the fast
            // entry bypasses execute_materialized_command's
            // marked tail, and its unmarked ExitCode read as a
            // real exit jump in the run classification
            // (`set -e; (( 0 ))` mislabeled ExitJump on both
            // Session routes).
            return Err(self.errexit_exit(self.exit_code));
        }
        Ok(())
    }

    fn execute_conditional_command_with_redirects(
        &mut self,
        cmd: &CommandNode,
        conditional_command: &ConditionalCommand,
    ) -> Result<(), ExecuteError> {
        // rubash#3454: same `set -u` unbound-target gate as `if` —
        // `[[ ... ]] > $nope` aborts in GNU's compound do_redirections
        // (execute_cmd.c:854) before the fd-var allocation or any
        // expansion side effect below.
        if self.compound_redirect_nounset_fatal(cmd)? {
            return Err(ExecuteError::ExitCode(1));
        }
        // GNU redir.c do_redirections → redir_varassign: `[[ ]] {fd}<f`
        // allocates and assigns the dynamic fd like any other command.
        // This path bypasses the simple-command dispatch, so apply the
        // fd_var redirects here.
        if self.apply_dynamic_fd_var_redirects(cmd, true, true)? {
            self.exit_code = 1;
            return Ok(());
        }
        // rubash#846 (GNU execute_cmd.c:854-883): the `[[ ]]` command's
        // OWN redirect failure — mark it for the `!` flip sites. This is
        // the live path for `[[ ]]` with redirects (the late.rs `"[["`
        // word arm is a fallback); without the mark here,
        // `! [[ -n x ]] > /bad` flips to 0 instead of staying 1.
        if let Err(error) = self.apply_no_output_builtin_redirects(cmd) {
            if matches!(error, ExecuteError::IoError(_)) {
                self.note_compound_redirect_failure();
            }
            return Err(error);
        }
        // GNU execute_cmd.c execute_cond_command -> redir.c
        // do_redirections/undo_redirections: the command's output
        // redirections bind the real descriptors for the duration of the
        // test, then restore. Bind fd 1/2 so `[[ ]]`'s own diagnostics
        // reach `2>f`.
        // rubash#3730 (same hazard as rubash#3706): the save below
        // must be a kernel dup, not a bare Rc clone. `[[ ]]`'s own
        // redirections bind fd 1/2 through open_output/close/dup,
        // which retire the displaced File endpoints
        // (retire_write_arm, rubash#3213) — a cloned entry shares
        // the very descriptor the bind closes, so the restore loops
        // below would re-insert a retired entry and the next spawn's
        // pin pass would dup2 whatever recycled that kernel number
        // (fd 1 lands on the `[[ ]]` redirect's target file). GNU's
        // undo save IS a kernel dup (`fcntl (fd, F_DUPFD,
        // SHELL_FD_BASE)`, redir.c:965/1082/1144, recorded by
        // add_undo_redirect for undo_redirections; the conditional
        // stamps its line only once its redirections have bound,
        // execute_cmd.c:4138). A dup failure fails the command (GNU
        // REDIRECTION_ERROR) via `?` — the saved dup is dropped
        // (closed) on the bind-error path, so nothing leaks.
        let saved_stdout = self.fd_table.saved_entry(1)?;
        let saved_stderr = self.fd_table.saved_entry(2)?;
        // rubash#2131: stash the command's redirection list for the
        // fd-alias sync's own-redirect overlay — `[[ ]]` binds only
        // fds 1/2, so without the list the sync answers its fd-0
        // predicates from the superseded ambient binding. Restored
        // below once the evaluation is done, on every exit path.
        let saved_conditional_redirects = std::mem::replace(
            &mut self.current_conditional_redirects,
            Some(cmd.redirects.clone()),
        );
        // rubash#545 (cells 2+3): the `[[ ]]` command owns any input-procsub
        // fds realized for its operands and any `>(...)` bodies queued
        // during evaluation — close/run them at the command's end, the same
        // lifetime execute_materialized_command gives simple commands.
        let procsub_fd_base = self.command_scoped_procsub_input_fds.len();
        if let Err(error) = self.bind_conditional_stdio_redirects(cmd) {
            self.current_conditional_redirects = saved_conditional_redirects;
            return Err(error);
        }
        // GNU execute_cmd.c:4138 SET_LINE_NUMBER(cond_command->line):
        // the conditional stamps line_number_for_err_trap only once its
        // own redirections have bound — reaching this point means the
        // :1141-frame do_redirections succeeded (rubash#3553).
        if !self.error_trap_running {
            self.err_trap_line.set(cmd.line);
        }
        self.exit_code = self.execute_conditional_command(conditional_command);
        // rubash#1130: a [[ ]] operand hit a FATAL word-expansion error
        // (nounset unbound) — the diagnostic and exit_code are already
        // in place from expand_conditional_word; unwind with the
        // FORCE_EOF class (or the interactive DISCARD class).
        let conditional_fatal = self.conditional_expansion_fatal.replace(false);
        let conditional_fatal_status = self.conditional_fatal_status.replace(None);
        let conditional_error = self.conditional_expansion_error_status.take();
        // rubash#2131: the evaluation is done; drop the stashed list
        // before the unwind paths below run anything else.
        self.current_conditional_redirects = saved_conditional_redirects;
        if conditional_fatal {
            // rubash#1201: execute_conditional_command just overwrote
            // exit_code with the predicate's own status (e.g. -z of the
            // empty failed expansion -> 0); the FORCE_EOF unwind keeps
            // the fatal expansion status expand_conditional_word parked.
            if let Some(status) = conditional_fatal_status {
                self.exit_code = status;
            }
            self.finish_conditional_output_procsubs()?;
            self.close_command_scoped_procsub_input_fds_from(procsub_fd_base);
            for (fd, saved) in [(1u32, saved_stdout), (2, saved_stderr)] {
                match saved {
                    Some(entry) => {
                        self.fd_table.entries.insert(fd, entry);
                    }
                    None => {
                        self.fd_table.entries.remove(&fd);
                    }
                }
            }
            if self.expansion_error_is_interactive_discard() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            return Err(ExecuteError::ExitCode(self.exit_code));
        }
        self.finish_conditional_output_procsubs()?;
        self.close_command_scoped_procsub_input_fds_from(procsub_fd_base);
        for (fd, saved) in [(1u32, saved_stdout), (2, saved_stderr)] {
            match saved {
                Some(entry) => {
                    self.fd_table.entries.insert(fd, entry);
                }
                None => {
                    self.fd_table.entries.remove(&fd);
                }
            }
        }
        // rubash#3382: a fatal arithmetic evalerror latched while
        // expanding this `[[ ]]` command's operands belongs to THIS
        // command — GNU's evalerror jumps DISCARD for the current
        // command only (expr.c evalerror -> eval.c:111 reader_loop).
        // Consume the flags here and abandon the command with the
        // DISCARD class, so the next command starts clean instead of
        // being discarded by `abort_on_expansion_errors`. First-error
        // wins against the #1422 check below: a conditional_error set
        // means later operands were skipped, so no later arith error
        // can be latched; an arith error latched means later operands
        // still ran, so conditional_error may be set later too — the
        // arith DISCARD takes precedence (the command is already
        // abandoned either way, and the arith class must arm the
        // errexit exemption for the list loop).
        if self.take_conditional_arith_evalerror() {
            self.exit_code = 1;
            // rubash#439: an expansion error, not a failed command —
            // no ERR trap for it.
            self.command_expansion_failed.set(true);
            return Err(ExecuteError::ExpansionFailure(1));
        }
        // rubash#1422: a non-fatal expansion error in a [[ ]] operand
        // (recorded by expand_conditional_word) abandons the current
        // command list with the recorded status — DISCARD, so the next
        // list still runs — after the command's redirects are restored.
        if let Some(status) = conditional_error {
            return Err(ExecuteError::ExpansionFailure(status));
        }
        // rubash#1177: a nounset fatal latched while expanding a `=~`
        // operand inside the conditional converts to the FORCE_EOF exit
        // here, after the command's redirects are restored.
        if let Some(result) = self.take_conditional_nounset_fatal() {
            return result;
        }
        Ok(())
    }

    /// rubash#3383: GNU arrayfunc.c:507-517 assign_array_from_string runs
    /// find_or_make_array_variable BEFORE assign_array_var_from_string
    /// expands the elements, so a brand-new compound target is bound as
    /// an empty indexed array even when an element's expansion fails and
    /// the command is abandoned. The nonfatal arm in
    /// execute_empty_words_command already kept this contract; the fatal
    /// arm returned without binding, so `a=($((1/0)) 2)` left `a` unbound
    /// where GNU leaves `declare -a a=()`. A pre-existing target — or a
    /// declared-but-unset one — keeps its prior state (niubash #121).
    fn bind_empty_array_for_failed_compound_assignment(&mut self, name: &str, value: &str) {
        if !value.starts_with(COMPOUND_ASSIGNMENT_MARKER) {
            return;
        }
        let stripped = name.strip_suffix('+').unwrap_or(name);
        let base = stripped.split_once('[').map_or(stripped, |(base, _)| base);
        if self.shell_state.env_vars.contains_key(base)
            || is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, base)
        {
            return;
        }
        self.shell_state.env_vars.insert(
            base.to_string(),
            format_indexed_array_storage(BTreeMap::new()),
        );
        mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, base);
        // Keep the structured cell in lockstep (empty array).
        crate::executor::arrays::sync_typed_indexed_array(
            &mut self.shell_state.variables,
            base,
            &std::collections::BTreeMap::new(),
        );
        self.shell_state.env_vars.clear_array_cells_dirty();
    }

    /// rubash#3994: GNU runs ONE redirect machinery for every simple
    /// command: execute_null_command (execute_cmd.c:4626-4635) calls
    /// do_redirections over the same list a word command applies, and
    /// the process substitutions in the redirect words were already
    /// materialized during word expansion (redirection_expand,
    /// redir.c:298; make_dev_fd_filename, subst.c:6362+). The
    /// word-command funnel honors that by routing through
    /// command_with_process_substitution_files before dispatch; this
    /// null-command path never did, so a recorded `<(...)` / `>(...)`
    /// redirect target reached the apply layer as literal text and was
    /// probed as a filesystem path — `x=1 < <(sleep 1)` reported
    /// `<(sleep 1): No such file or directory` and failed where GNU
    /// silently succeeds. When any redirect on the command carries a
    /// parser-recorded span — the materialization arms' own admission,
    /// redirect_target_span_is_recorded (rubash#1931), so a quoted
    /// `"<(cmd)"` stays a literal filename — materialize through the
    /// SAME function and finish through the SAME
    /// finish_process_substitutions, with the completion convention of
    /// the materialized paths: an inner Err governs (the finish still
    /// runs, best-effort); on inner Ok the finish result governs.
    pub(in crate::executor) fn execute_empty_words_command(
        &mut self,
        cmd: &CommandNode,
        vanished_substitution_status: Option<i32>,
    ) -> Result<(), ExecuteError> {
        let recorded_span = cmd
            .redirects
            .iter()
            .any(|redirect| super::external_setup::redirect_target_span_is_recorded(redirect))
            || [
                &cmd.redirect_in,
                &cmd.redirect_out,
                &cmd.append,
                &cmd.redirect_err,
                &cmd.redirect_err_append,
            ]
            .into_iter()
            .flatten()
            .any(|redirect| super::external_setup::redirect_target_span_is_recorded(redirect));
        if !recorded_span {
            return self.execute_empty_words_command_inner(cmd, vanished_substitution_status);
        }
        let (materialized_cmd, process_substitution_files) =
            self.command_with_process_substitution_files(cmd)?;
        match self
            .execute_empty_words_command_inner(&materialized_cmd, vanished_substitution_status)
        {
            Ok(()) => self.finish_process_substitutions(process_substitution_files),
            Err(error) => {
                let _ = self.finish_process_substitutions(process_substitution_files);
                Err(error)
            }
        }
    }

    pub(in crate::executor) fn execute_empty_words_command_inner(
        &mut self,
        cmd: &CommandNode,
        vanished_substitution_status: Option<i32>,
    ) -> Result<(), ExecuteError> {
        let _t = super::exec_profile::PhaseTimer::new(&super::exec_profile::P_EMPTY);
        if command_has_no_effect(cmd) {
            return Ok(());
        }
        // rubash#2718: the reject gate used to run HERE, before the
        // assignments below are expanded and bound — but GNU binds a
        // null command's assignments during word expansion
        // (execute_simple_command -> expand_words), and only then does
        // execute_null_command run do_redirections over the redirect
        // list (execute_cmd.c:4626-4635 + :4268-4286). The gate's open
        // probes and the redirect-target memo it seeds therefore ran
        // against the PRE-binding values (`a=newname > ${a}.txt`
        // created oldname.txt). The gate now sits below the assignment
        // loop, beside the redirect application it protects.
        if let Some((name, message)) = self.parameter_assignment_error(cmd) {
            // rubash#2369: an empty message is the silent att_noassign
            // class — subst.c:8153's ASSIGN_DISALLOWED branch prints
            // nothing for a noassign target (bind_variable_internal
            // diagnoses only readonly), takes no print-time errexit
            // exit (there is no report_error call) and never takes the
            // POSIX fatal branch (subst.c:8156 requires readonly_p);
            // it goes straight to the plain DISCARD below with the
            // class-2 status.
            let silent = message.is_empty();
            if !silent {
                let line = format!("{}{}: {}\n", self.error_prefix(), name, message);
                self.write_redirected_command_stderr(cmd, line.as_bytes())?;
            }
            // rubash#402: the two arms leave different statuses behind.
            // GNU subst.c:8158-8166: a readonly target under `=`/`:=`
            // leaves last_command_exit_value = EX_BADUSAGE (2) before
            // bash_variable_assignment_error(0) ->
            // exp_jump_to_top_level(DISCARD); the positional/special arm
            // (subst.c:10403-10410, "cannot assign in this way") is
            // set_exit_status(EXECUTION_FAILURE) = 1. Both are
            // expand_wdesc_error -> non-fatal DISCARD via
            // call_expand_word_internal (subst.c:4288-4296): abandon the
            // current command list, keep running the script, and the next
            // line observes the status (GNU probe wt38 run402 k074b/k075:
            // readonly next-line $? is 2; positional next-line $? is 1).
            // ExitCode(1) here would bubble to the top and terminate the
            // whole script.
            // rubash#1542: `$?` before this arm overwrites it — the
            // status GNU's report_error would exit_shell with (below).
            let prev_status = self.exit_code;
            let status = if matches!(message, "readonly variable" | "bad array subscript" | "") {
                2
            } else {
                1
            };
            self.exit_code = status;
            // POSIX-mode notes item 36, parameter-expansion assignment arm:
            // `: ${v:=val}` against a readonly v before the special builtin
            // exits the non-interactive POSIX shell (GNU probe: subshell form
            // exits 1, nothing after runs; default keeps the DISCARD
            // contract — subshell exits with the status, script continues).
            // Only the readonly class is oracle-covered here; the positional
            // arm keeps the historical status-1 discard. The silent
            // noassign class is excluded (subst.c:8156 gates the POSIX
            // branch on readonly_p).
            if status == 2 && !silent && self.posix_assignment_failure_is_fatal() {
                return Err(ExecuteError::ExitCode(1));
            }
            // rubash#1542: the diagnostic above is GNU's report_error
            // call (variables.c err_readonly, printed from inside
            // bind_variable before subst.c writes EX_BADUSAGE;
            // subst.c:10404 report_error for the special class right
            // after its set_exit_status(1)) — with
            // exit_immediately_on_error live, report_error exit_shells
            // at print time with the status current then, never
            // reaching the DISCARD below. The check reads the raw flag:
            // errexit-exempt positions (|| / && elements, `!`, if
            // conditions, function bodies called there) do not clear
            // it in GNU, so they exit too (GNU 5.3.20 probes: the shell
            // exits with the pre-expansion status in every such
            // position, and no ERR trap fires).
            // rubash#1563: the print-time exit reads the DYNAMIC
            // exit_immediately_on_error — inside an eval/source
            // CMD_IGNORE_RETURN frame the diagnostic only prints, and the
            // DISCARD below carries the parse_and_execute catch's folded
            // status (param_assign_discard_status). The silent noassign
            // class prints no diagnostic, so there is no print-time
            // exit to take (rubash#2369).
            if !silent && self.exit_immediately_on_error() {
                let code = self.param_assign_discard_status(status, prev_status);
                self.exit_code = code;
                // rubash#439: expansion error, not a failed command — no ERR trap.
                self.command_expansion_failed.set(true);
                return Err(ExecuteError::ExitCode(code));
            }
            // rubash#439: expansion error, not a failed command — no ERR trap.
            self.command_expansion_failed.set(true);
            // rubash#1318: the DISCARD must survive the group/function
            // boundaries the Err crosses on its way to the reader.
            // rubash#1563: the raw pre-set status travels with the
            // DISCARD — the receiving catch folds it (an intervening
            // `( )` region must still see the 2 it preserves).
            self.raise_assignment_discard(cmd.logical_line.or(cmd.line));
            return Err(ExecuteError::ExpansionFailure(status));
        }
        // Bash 5.3 (parser.h FUNSUB_CHAR) executes whitespace-led
        // `${ command; }` as a foreground current-shell command
        // substitution, so the 5.2-era whole-word `bad substitution`
        // pre-check no longer applies.
        if let Some((name, message, status)) = self.parameter_expansion_error(cmd) {
            let line = format!("{}{}: {}\n", self.error_prefix(), name, message);
            self.write_redirected_command_stderr(cmd, line.as_bytes())?;
            if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                // Interactive shells take the error branch, not the fatal:
                // subst.c:10416-10418 (`interactive_shell ?
                // &expand_wdesc_error : &expand_wdesc_fatal`) -> DISCARD
                // (subst.c:4296) — abandon this command with status 1 and
                // keep reading (eval.c:111-128). Without this the whole
                // interactive session died on `echo ${X?}` — the theme-
                // source session-killer (wt90).
                if self.expansion_error_is_interactive_discard() {
                    self.note_unit_expansion_error_discard();
                    self.exit_code = 1;
                    // rubash#439: expansion error, not a failed command.
                    self.command_expansion_failed.set(true);
                    return Err(ExecuteError::ExpansionFailure(1));
                }
                // subst.c expand_wdesc_fatal → exp_jump_to_top_level
                // (FORCE_EOF): fatal expansion errors end the whole
                // noninteractive script (subshell/pipeline boundaries
                // contain it). shell.c:1471 run_one_command maps FORCE_EOF
                // to 127 under `-c`; script mode exits EXECUTION_FAILURE=1.
                let code = self.expansion_fatal_status();
                self.exit_code = code;
                return Err(ExecuteError::ExitCode(code));
            }
            self.exit_code = status;
            if status == 1 {
                // GNU Bash 5.2: bad substitution and `substring expression
                // < 0` are non-fatal word-expansion errors - they abandon
                // the current command list with status 1, but the next
                // line still runs (probe 2026-09-02: `echo ${#:}; echo
                // after` prints `after`; cf. t25 failglob). ExitCode(1)
                // here made them abort the whole script at top level.
                // rubash#439: expansion error, not a failed command — no
                // ERR trap.
                self.command_expansion_failed.set(true);
                return Err(ExecuteError::ExpansionFailure(status));
            }
            return Err(ExecuteError::ExitCode(status));
        }
        let trace_assignments = self.xtrace_enabled() && cmd.arithmetic_command.is_none();
        let xtrace_prefix = trace_assignments.then(|| self.xtrace_prefix());
        let mut status = 0;
        // rubash#1661: a null command whose words vanished into a
        // command substitution keeps that substitution's status (GNU
        // execute_cmd.c execute_null_command: the command's status is
        // the last command substitution status from its expansion).
        // The caller consumed the value from
        // last_command_substitution_status; the assignment loop below
        // overwrites it per assignment and the redirect arms overwrite
        // it on failure, preserving GNU's ordering.
        // rubash#3021: only the in-shell branch of execute_null_command
        // returns last_command_subst_status (execute_cmd.c:4268-4276).
        // When a redirect forces the fork (execute_cmd.c:4209-4216: an
        // fd-0 redirector or a `{var}` varassign), the parent waits for
        // the child that only runs do_redirections and exits
        // EXECUTION_SUCCESS / EXECUTION_FAILURE (execute_cmd.c:4244-4247,
        // waited at execute_cmd.c:982 wait_for) — the substitution status
        // from the words and the assignment RHSs is discarded:
        // `$(false) <<EOF` and `x=$(false) </dev/null` are status 0.
        let substitution_status_survives = !Self::null_command_redirects_force_fork(cmd);
        if let Some(substitution_status) =
            vanished_substitution_status.filter(|_| substitution_status_survives)
        {
            status = substitution_status;
        }
        // assignment_raws stays index-aligned with assignments when every
        // binding came through insert_assignment_with_raw (the normal
        // parse path); sentinel inserts without raw break alignment, so
        // only pair them when the lengths agree.
        let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
        for (index, (name, value)) in cmd.assignments.iter().enumerate() {
            let raw = raws_aligned
                .then(|| cmd.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            // rubash#353: re-derive the RHS under the line's read-time
            // locale when its `$'...'` backslash-u escapes were decoded
            // under a different (upfront-lex) locale - the same rule the
            // command-words hook applies; pure-assignment commands reach
            // this loop without passing expand_command_words.
            let value_owned;
            let value = match raw.filter(|raw| {
                crate::lexer::raw_has_ansi_u_escape(raw)
                    || crate::lexer::raw_has_dolbrace_ansi_c(raw)
            }) {
                Some(raw) => {
                    let unit_locale = self.unit_lex_locale.borrow().clone();
                    let line_locale = self.ansi_word_line_locale(unit_locale.as_deref(), cmd.line);
                    // rubash#2772: same read-time extquote re-derivation
                    // as the command-words hook.
                    let extquote_off = crate::lexer::raw_has_dolbrace_ansi_c(raw)
                        && self.line_extquote_was_off(cmd.line);
                    if line_locale.is_some() || extquote_off {
                        // Re-derive the FULL `name=raw` word so the
                        // assignment dispatch (quoted-RHS markers and
                        // all) reproduces the lexed value exactly.
                        let full = format!("{name}={raw}");
                        let rederived = self.rederive_word_for_line(
                            &full,
                            line_locale.as_deref(),
                            extquote_off,
                        );
                        let rhs = rederived
                            .split_once('=')
                            .map(|(_, rhs)| rhs.to_string())
                            .unwrap_or_else(|| value.clone());
                        value_owned = rhs;
                        value_owned.as_str()
                    } else {
                        value.as_str()
                    }
                }
                None => value.as_str(),
            };
            // rubash#3605: GNU's expand_words bracket — a bare
            // `x=$(...)` command expands its RHS inside the same
            // expand_words call the CMD_IGNORE_RETURN check wraps
            // (execute_cmd.c:4616), so a comsub in an exempt
            // assignment stamps CMD_IGNORE_RETURN on its body
            // (builtins/evalstring.c:496). Pure-assignment commands
            // reach this loop without expand_command_words, so they
            // need their own bracket.
            if self.suppress_errexit > 0 {
                self.comsub_ignore_return += 1;
            }
            let assignment_result = self.expand_assignment_value_result_with_raw(name, value, raw);
            if self.comsub_ignore_return > 0 {
                self.comsub_ignore_return -= 1;
            }
            // GNU subst.c:10277-10288: a bad substitution raised while
            // expanding the assignment RHS is an expand_word_error. The
            // flag is checked after word expansion in execute_command, but
            // an assignment-only command expands its RHS here — without
            // consuming the flag it leaks into the *next* command's check
            // and discards an innocent command (v=${x-${'u'%'v'}} ate the
            // following `echo`).
            // rubash#1109: DISCARD in every mode (see the word path in
            // command_execute.rs / no_closing_brace_verdict).
            if self.no_closing_brace_failure.replace(false) {
                self.exit_code = 1;
                self.command_expansion_failed.set(true);
                return Err(ExecuteError::ExpansionFailure(1));
            }
            if self.shell_state.parameter_bad_substitution.replace(false) {
                // rubash#3499: consuming the verdict spends the print
                // budget with it (see abort_on_expansion_errors).
                self.shell_state.bad_substitution_reported.set(false);
                // rubash#3969: discard-only class gate, same as
                // abort_on_expansion_errors.
                let discard_only = self
                    .shell_state
                    .bad_substitution_discard_only
                    .replace(false);
                if !discard_only
                    && self.posix_mode_enabled()
                    && !self.invocation_interactive()
                    && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 43
                {
                    // FORCE_EOF status is context-owned: 127 only at the
                    // `-c` top-level catch (shell.c:1471); a `( ... )`
                    // subshell child contains the jump at
                    // execute_cmd.c:1811 and exits 1 (niubash#163).
                    // subst.c:10285-10286: at compat level <= 43 the
                    // bad-substitution return is &expand_wdesc_error even
                    // in POSIX mode, so the fatal arm is level-gated
                    // (audit B4-F08).
                    let code = self.expansion_fatal_status();
                    self.exit_code = code;
                    return Err(ExecuteError::ExitCode(code));
                }
                self.exit_code = 1;
                // rubash#439: expansion error, not a failed command — no
                // ERR trap.
                self.command_expansion_failed.set(true);
                return Err(ExecuteError::ExpansionFailure(1));
            }
            let expanded_value = assignment_result.value;
            let substitution_status = assignment_result.substitution_status;
            if assignment_result.arithmetic_error && !assignment_result.arithmetic_nonfatal_error {
                // A fatal arithmetic expansion error in an assignment word
                // aborts the current command list in Bash. Do not install a
                // partial assignment or let the AST walker skip only the next
                // command as if this were an ordinary word expansion.
                // `set -u` unbound is script-fatal (GNU expr.c expr_streval
                // FORCE_EOF; probe a1: `set -u; x=$((b)); echo after` never
                // prints "after"), matching the plain-parameter nounset path;
                // other fatal categories abandon only the command list
                // (probe a6: `x=$((1/0)); echo after` prints "after").
                // rubash#3383: a compound target is created BEFORE its
                // elements expand (arrayfunc.c:507-517), so bind the empty
                // array here too — before every return below — exactly as
                // the nonfatal arm does.
                self.bind_empty_array_for_failed_compound_assignment(name, value);
                if self.shell_state.arithmetic_nounset_error.replace(false) {
                    // expr.c:1208-1216: interactive_shell DISCARDs — the
                    // assignment is abandoned with status 1, the session
                    // keeps reading; only the noninteractive shell takes
                    // FORCE_EOF. Context-owned FORCE_EOF status: 127 only
                    // at the `-c` top level (shell.c:1471); script mode
                    // exits 1 (eval.c:104-109) and a `( ... )` subshell
                    // contains it to 1 (execute_cmd.c:1811 — niubash#163).
                    if self.expansion_error_is_interactive_discard() {
                        self.note_unit_expansion_error_discard();
                        self.exit_code = 1;
                        return Err(ExecuteError::ExpansionFailure(1));
                    }
                    let code = self.expansion_fatal_status();
                    self.exit_code = code;
                    return Err(ExecuteError::ExitCode(code));
                }
                self.exit_code = 1;
                // rubash#1518: arithmetic evalerror in an assignment
                // word (`b=$((1/0))`) — pure DISCARD under `set -e`
                // too; the reader's promotion skips this class.
                self.evalerror_arith_pending.set(true);
                return Err(ExecuteError::ExpansionFailure(1));
            }
            if assignment_result.arithmetic_error {
                // Nonfatal arithmetic errors (e.g. "attempted assignment to
                // non-variable" inside a ternary branch) report the diagnostic
                // on stderr and continue without aborting the command list
                // (GNU Bash 5.2: `y=$((1 ? 20 : x+=2))` continues).
                self.exit_code = 1;
            }
            if !assignment_result.arithmetic_error && assignment_result.arithmetic_nonfatal_error {
                // GNU subst.c:7502-7516 array_length_reference: the ksh93
                // `[@]`/`[*]` unbound diagnostic (and err_badarraysub,
                // subst.c:7568) returns -1, which parameter_brace_expand maps
                // to &expand_wdesc_error (subst.c:9955-9956). The word
                // expansion fails, so no assignment is installed; set_exit_
                // status(EXECUTION_FAILURE) (subst.c:7504) leaves $? == 1 and
                // exp_jump_to_top_level(DISCARD) abandons the remaining
                // same-line commands while the script continues (probe
                // 2026-09-27: `v=${#b[@]}; echo $?` prints the diagnostic and
                // 1, v stays unset). A compound `a=(${#b[@]})` still binds a
                // brand-new a as an empty indexed array: assign_array_from_
                // string (arrayfunc.c:507-517) runs find_or_make_array_
                // variable BEFORE assign_array_var_from_string expands the
                // elements — same contract as fail_compound_array_assignment
                // (failglob, niubash #121).
                self.exit_code = 1;
                self.bind_empty_array_for_failed_compound_assignment(name, value);
                // rubash#1518: same evalerror class as the word funnel
                // (`v=${#a[1/0]}` discards and continues under `set -e`).
                self.evalerror_arith_pending.set(true);
                return Err(ExecuteError::ExpansionFailure(1));
            }
            if let Some(substitution_status) =
                substitution_status.filter(|_| substitution_status_survives)
            {
                status = substitution_status;
            }
            // GNU subst.c do_assignment_internal: expand once (3565), trace
            // the COMPUTED value (3576 xtrace_print_assignment — one line per
            // assignment: `a=1 b=2` traces `+ a=1` then `+ b=2`), then bind
            // (3620+). Tracing from expanded_value keeps a `v=$(cmd)` RHS
            // from executing a second time just because `set -x` is on.
            if let Some(prefix) = &xtrace_prefix {
                let line =
                    self.xtrace_assignment_line_from_expanded(name, value, &expanded_value, true);
                self.xtrace_write(format!("{prefix}{line}\n").as_bytes());
            }
            self.pending_scalar_assignment =
                expanded_value.starts_with(STORAGE_WORD_PREFIX) && value.contains(['$', '`']);
            if !self.apply_shell_assignment(name, expanded_value, None) {
                // GNU subst.c:8153-8165 + 11169 bash_variable_assignment_error:
                // a failed standalone assignment (readonly violation, invalid
                // nameref value, ...) prints its diagnostic and then
                // exp_jump_to_top_level(DISCARD) in a noninteractive shell —
                // the rest of the current command list is abandoned, the
                // script continues on the next line with status 1.
                // A nounset subscript trap is FORCE_EOF, not DISCARD
                // (rubash#639, shell.c:1471): abandon with the context-owned
                // fatal status instead of the ExpansionFailure(1) below.
                if self.nounset_force_eof.replace(false) {
                    self.shell_state.arithmetic_expansion_error.set(false);
                    self.evalerror_pending.set(false);
                    self.evalerror_line.set(None);
                    let code = self.expansion_fatal_status();
                    self.exit_code = code;
                    return Err(ExecuteError::ExitCode(code));
                }
                // a failed standalone assignment (readonly violation, invalid
                // nameref value, ...) prints its diagnostic and then
                // exp_jump_to_top_level(DISCARD) in a noninteractive shell —
                // the rest of the current command list is abandoned, the
                // script continues on the next line with status 1.
                // ExpansionFailure carries exactly that contract at top level
                // (ast_exec.rs skips the remaining same-line commands).
                // POSIX-mode notes item 35: a non-interactive POSIX shell
                // additionally EXITS (oracle: top-level
                // `ro=2` on a readonly ro ends the GNU posix script where
                // the default mode prints the diagnostic and continues;
                // subshells exit 1 in both modes via the DISCARD path).
                // The fatal arm jumps FORCE_EOF (subst.c:13177-13182
                // is_nullcmd -> posix_variable_assignment_error,
                // subst.c:11181-11196); the status is context-owned —
                // shell.c:1471-1472 run_one_command remaps FORCE_EOF to 127
                // under -c, eval.c:104-109 keeps 1 for scripts, and
                // execute_cmd.c:1811 contains it at 1 inside subshell
                // children — so expansion_fatal_status owns the value.
                self.exit_code = 1;
                if self.posix_assignment_failure_is_fatal() {
                    let code = self.expansion_fatal_status();
                    self.exit_code = code;
                    return Err(ExecuteError::ExitCode(code));
                }
                // rubash#1318: the DISCARD must survive the group/function
                // boundaries the Err crosses on its way to the reader.
                self.raise_assignment_discard(cmd.logical_line.or(cmd.line));
                return Err(ExecuteError::ExpansionFailure(1));
            }
            // GNU variables.c make_variable_value: an integer-attribute
            // assignment that fails arithmetic evaluation (e.g. `i=0#4`
            // with `declare -i i`) reports evalerror and propagates exit
            // status 1. apply_shell_assignment returns true (the assignment
            // was stored as empty) but sets arithmetic_expansion_error, so
            // promote it to status here.
            if self.shell_state.arithmetic_expansion_error.get() {
                self.shell_state.arithmetic_expansion_error.set(false);
                status = 1;
            }
        }
        // A null command with no stdin body, no redirections and no
        // process substitutions has nothing left for the do_redirections
        // machinery below to do: its observable work was exactly the
        // assignment loop above plus this completion status. Skip the
        // ordered-redirect walk and both no-op apply passes. The errexit
        // tail is the same conversion the bottom of this function runs.
        let null_command_is_bare = cmd.redirects.is_empty()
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
            && self.assignment_input_process_substitution_files.is_empty()
            && self.assignment_output_process_substitutions.is_empty();
        if null_command_is_bare {
            self.exit_code = status;
            if self.errexit_enabled() && self.errexit_is_active() && self.exit_code != 0 {
                if self.timed_dispatch_depth.get() == 0 {
                    self.maybe_run_error_trap(cmd)?;
                }
                self.errexit_status_converted.set(true);
                if self.timed_dispatch_depth.get() == 0 {
                    self.debugger_note_exception_site(
                        crate::debugger::ExceptionKind::Errexit,
                        self.exit_code,
                        None,
                    )?;
                }
                return Err(self.errexit_exit(self.exit_code));
            }
            return Ok(());
        }
        // rubash#2761: a wordless command carrying a here-document /
        // here-string never reached the stdin pre-expansion funnel
        // (preexpand_command_stdin, the GNU do_redirections point the
        // word-bearing path runs at command_execute.rs:583) — the
        // empty-words arm returns through this function before word
        // expansion, so the bodies were never expanded at all: no
        // command substitution ran, no `:=` bound. Expand them here, at
        // the same point in the null command's order: after the
        // assignments above are bound (GNU expand_words runs before
        // do_redirections, so a body sees the command's own assignments)
        // and after the adjudicated assignment-error arms (#2369/#1542/
        // #402) have had their chance to discard the command first —
        // the expansion goes THROUGH that error handling, not around
        // it. The funnel itself classifies the context (#2681): an fd-0
        // heredoc forces the fork boundary
        // (null_command_redirects_force_fork), so its effects run but
        // do not persist; a numbered-fd body expands in the shell, so
        // its bindings persist. The redirect application below then
        // consumes the pre-expanded node, exactly as the word-bearing
        // path does. Commands without stdin bodies skip this entirely —
        // their behavior is unchanged.
        let owned;
        let cmd = if cmd.heredoc.is_some()
            || !cmd.heredoc_redirects.is_empty()
            || cmd.here_string.is_some()
        {
            let mut expanded = cmd.clone();
            let heredoc_forked_exit = self.preexpand_command_stdin(&mut expanded);
            // rubash#2763: take the main-shell latch NOW, before
            // abort_on_expansion_errors can return early — otherwise a
            // funsub `exit` latched by a main-shell body would leak into
            // the next command.
            let heredoc_main_shell_exit = self.current_shell_substitution_exit.take();
            self.abort_on_expansion_errors()?;
            if let Some(code) = heredoc_main_shell_exit {
                // A `${ ...; exit N; }` inside a body that expands in
                // the MAIN shell aborts the enclosing shell with N (same
                // arm as the word-bearing path).
                self.exit_code = code;
                return Err(ExecuteError::ExitCode(code));
            }
            if let Some(code) = heredoc_forked_exit {
                // A `${ ...; exit N; }` inside a body that expands in
                // the FORKED child kills the child during
                // do_redirections before the command runs, so the command
                // never runs and N is its status; the script continues
                // (same arm as the word-bearing path).
                self.exit_code = code;
                return Ok(());
            }
            owned = expanded;
            &owned
        } else {
            cmd
        };
        // GNU applies a null command's redirections too (execute_cmd.c
        // execute_null_command -> do_redirections), so `> $nope` under set
        // -u reports the unbound redirect word and ends the script — the
        // same fatal redirect-word class as a commanded target (rubash#535;
        // GNU probe: `set -u; > $nope` exits 1, no next line). The walker
        // has reported the diagnostic and set the status.
        // rubash#2718: this gate runs only now — after the assignment
        // loop above has bound the null command's assignments — so its
        // probes open the targets the post-binding expansion names.
        let settle_superseded_net_outputs =
            self.superseded_net_output_settlement_applies(cmd, false);
        let undoable_walk = self.fd_var_walk_undoable(cmd);
        if let Some(rejection) =
            self.reject_invalid_redirects(cmd, settle_superseded_net_outputs, undoable_walk)?
        {
            if rejection == super::redirection::RedirectRejection::FatalNounset {
                self.finish_heredoc_expansion_error(cmd, Self::FATAL_PARAMETER_EXPANSION_STATUS)?;
            }
            // rubash#4300: the arithmetic-error verdicts convert like
            // the simple command's own gate conversion above.
            if rejection == super::redirection::RedirectRejection::ArithDiscard {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            if rejection == super::redirection::RedirectRejection::ArithFatal {
                return Err(ExecuteError::ExitCode(self.expansion_fatal_status()));
            }
            return Ok(());
        }
        // GNU execute_cmd.c execute_null_command (4203-4278): a wordless
        // command carrying a REDIR_VARASSIGN redirect force-forks — the fd
        // allocation and variable bind happen in the child, so the parent
        // keeps the file side effects but never sees the variable value.
        // Apply the redirects for their side effects, then undo the binds.
        if self.apply_dynamic_fd_var_redirects(cmd, false, false)? {
            status = 1;
        }
        self.undo_child_fd_var_redirects();
        match self.apply_no_output_builtin_redirects_with_status(cmd) {
            Ok(redirect_failed) => {
                if redirect_failed {
                    status = 1;
                }
            }
            Err(ExecuteError::IoError(error)) => {
                let mut stderr = Vec::new();
                let redirect_target = [
                    cmd.redirect_in.as_deref(),
                    cmd.redirect_out.as_deref(),
                    cmd.append.as_deref(),
                    cmd.redirect_err.as_deref(),
                    cmd.redirect_err_append.as_deref(),
                ]
                .into_iter()
                .flatten()
                .map(|redirect| self.expand_redirect_target(redirect))
                .find(|target| {
                    cfg!(windows)
                        && (target.contains('\\')
                            || contains_windows_forbidden_posix_filename_char(target))
                });
                if let Some(target) = redirect_target {
                    writeln!(
                        &mut stderr,
                        "{}{}: No such file or directory",
                        self.error_prefix(),
                        target
                    )?;
                } else {
                    writeln!(
                        &mut stderr,
                        "{}{}",
                        self.error_prefix(),
                        crate::posix_errors::message(&error)
                    )?;
                }
                self.write_default_stderr(&stderr)?;
                status = 1;
            }
            Err(error) => return Err(error),
        }
        // rubash#1523: an assignment-only command owns the output
        // process substitutions its RHSs materialized — finish
        // them here, at this command's own completion (GNU forks
        // them at materialization, subst.c process_substitute).
        // The funnel finish in execute_materialized_command never
        // sees a wordless command, so the bodies previously
        // drained at the NEXT command's finish — attributed to
        // that command's line and polluting its status — or never
        // ran at all when the assignment was the last command.
        let _ = self.finish_assignment_output_process_substitutions_for_command(cmd);
        self.exit_code = status;
        if self.errexit_enabled() && self.errexit_is_active() && self.exit_code != 0 {
            // rubash#1171: GNU fires the ERR trap inside
            // execute_simple_command (run_error_trap, execute_cmd.c:1000)
            // BEFORE the ERREXIT jump in execute_command_internal — an
            // assignment-only command whose substitution failed
            // (`set -e; trap 'echo T' ERR; x=$(false)`) prints T and then
            // exits. Converting straight to ExitCode here bypassed the
            // ast_exec loop's adjudication entirely. The non-errexit path
            // still returns Ok and lets the loop fire, so fire only on
            // this converting branch.
            // rubash#1611/#1661: inside a timed dispatch the fire is
            // deferred to the ast_exec time branch (the single
            // adjudication for the completed timed command), and the
            // conversion mark lets execute_time_ast_command treat this
            // ExitCode as a completion. Without the mark, a timed
            // assignment-only failure (`time x=$(false)`) took the
            // genuine-unwind arm and exited 127 instead of GNU's 1.
            if self.timed_dispatch_depth.get() == 0 {
                self.maybe_run_error_trap(cmd)?;
            }
            self.errexit_status_converted.set(true);
            // DE-06 (design 9.3; PLAN row 12): the errexit
            // decision — park a selected `set -e` filter here,
            // before the exit path (timed deaths park at the
            // time branch's promotion instead).
            if self.timed_dispatch_depth.get() == 0 {
                self.debugger_note_exception_site(
                    crate::debugger::ExceptionKind::Errexit,
                    self.exit_code,
                    None,
                )?;
            }
            return Err(self.errexit_exit(self.exit_code));
        }
        Ok(())
    }

    pub(in crate::executor) fn validate_command_parameter_expansions(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        if let Some((name, message)) = self.parameter_assignment_error(cmd) {
            // rubash#2369: an empty message is the silent att_noassign
            // class — no diagnostic line, no print-time errexit exit,
            // no POSIX fatal branch; plain DISCARD, class-2 status
            // (see the twin arm in execute_empty_words_command).
            let silent = message.is_empty();
            if !silent {
                let line = format!("{}{}: {}\n", self.error_prefix(), name, message);
                self.write_redirected_command_stderr(cmd, line.as_bytes())?;
            }
            // Same GNU DISCARD class and same two-arm status split as
            // execute_empty_words_command above (rubash#402): readonly
            // target -> EX_BADUSAGE 2 (subst.c:8164); positional/special
            // "cannot assign in this way" -> EXECUTION_FAILURE 1
            // (subst.c:10404-10410); the script keeps running either way.
            // rubash#1542: same report_error errexit overlay as the
            // twin arm above — capture the pre-expansion `$?` first.
            let prev_status = self.exit_code;
            let status = if matches!(message, "readonly variable" | "bad array subscript" | "") {
                2
            } else {
                1
            };
            self.exit_code = status;
            // POSIX-mode notes item 36, parameter-expansion assignment arm:
            // `: ${v:=val}` against a readonly v before the special builtin
            // exits the non-interactive POSIX shell (GNU probe: subshell form
            // exits 1, nothing after runs; default keeps the DISCARD
            // contract — subshell exits with the status, script continues).
            // Only the readonly class is oracle-covered here; the positional
            // arm keeps the historical status-1 discard. The silent
            // noassign class is excluded (subst.c:8156 gates the POSIX
            // branch on readonly_p).
            if status == 2 && !silent && self.posix_assignment_failure_is_fatal() {
                return Err(ExecuteError::ExitCode(1));
            }
            // rubash#1563: the print-time exit reads the DYNAMIC
            // exit_immediately_on_error — inside an eval/source
            // CMD_IGNORE_RETURN frame the diagnostic only prints, and the
            // DISCARD below carries the parse_and_execute catch's folded
            // status (param_assign_discard_status). The silent noassign
            // class prints no diagnostic, so there is no print-time
            // exit to take (rubash#2369).
            if !silent && self.exit_immediately_on_error() {
                let code = self.param_assign_discard_status(status, prev_status);
                self.exit_code = code;
                // rubash#439: expansion error, not a failed command — no ERR trap.
                self.command_expansion_failed.set(true);
                return Err(ExecuteError::ExitCode(code));
            }
            // rubash#439: expansion error, not a failed command — no ERR trap.
            self.command_expansion_failed.set(true);
            // rubash#1318: the DISCARD must survive the group/function
            // boundaries the Err crosses on its way to the reader.
            // rubash#1563: the raw pre-set status travels with the
            // DISCARD — the receiving catch folds it (an intervening
            // `( )` region must still see the 2 it preserves).
            self.raise_assignment_discard(cmd.logical_line.or(cmd.line));
            return Err(ExecuteError::ExpansionFailure(status));
        }
        // Bash 5.3 (parser.h FUNSUB_CHAR) executes whitespace-led
        // `${ command; }` as a foreground current-shell command
        // substitution, so the 5.2-era whole-word `bad substitution`
        // pre-check no longer applies.
        if let Some((name, message, status)) = self.parameter_expansion_error(cmd) {
            let line = format!("{}{}: {}\n", self.error_prefix(), name, message);
            self.write_redirected_command_stderr(cmd, line.as_bytes())?;
            if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                // Same subst.c:10416-10418 interactivity branch as
                // execute_empty_words_command above: interactive_shell
                // selects the DISCARD-class error so the session survives.
                if self.expansion_error_is_interactive_discard() {
                    self.note_unit_expansion_error_discard();
                    self.exit_code = 1;
                    // rubash#439: expansion error, not a failed command.
                    self.command_expansion_failed.set(true);
                    return Err(ExecuteError::ExpansionFailure(1));
                }
                // Same FORCE_EOF mapping as execute_empty_words_command
                // above: shell.c:1471 maps it to 127 under `-c`, 1 in
                // script mode. This site hardcoded 1, so `set -u` unbound
                // exits under `bash -uc` lost the 127 (probe 2026-09-27).
                let code = self.expansion_fatal_status();
                self.exit_code = code;
                return Err(ExecuteError::ExitCode(code));
            }
            self.exit_code = status;
            if status == 1 {
                // GNU 5.2 non-fatal word-expansion errors (bad substitution,
                // substring < 0): abandon this command list with status 1;
                // the next line still runs (same semantics as t25 failglob).
                // rubash#439: expansion error, not a failed command — no
                // ERR trap.
                self.command_expansion_failed.set(true);
                return Err(ExecuteError::ExpansionFailure(status));
            }
            return Err(ExecuteError::ExitCode(status));
        }
        Ok(())
    }

    /// GNU execute_cmd.c:4366 fix_arrayref_words: for a command word list
    /// headed by an ARRAYREF_BUILTIN (after leading assignment words and
    /// `command` prefixes are skipped), mark each operand whose
    /// pre-expansion text is a valid_array_reference(.., 0) — the
    /// arithmetic-mode scan on the raw word, quotes included, so `"A[$k]"`
    /// is not a reference while `A[$k]` is. The flag is consumed
    /// post-expansion as VA_ONEWORD|VA_NOEXPAND (see arrayref.rs).
    ///
    /// GNU attaches W_ARRAYREF even when a function shadows the builtin —
    /// the flag is invisible there. rubash carries it in-band, so a
    /// function-bound command must not be marked (the byte would leak into
    /// positional parameters); `command` still runs the real builtin, so
    /// its operands keep their marks.
    fn arrayref_operand_marks(&self, cmd: &CommandNode) -> Vec<bool> {
        let mut marks = vec![false; cmd.words.len()];
        let mut index = 0usize;
        // fix_arrayref_words: "Skip over assignment statements preceding a
        // command name" — W_ASSIGNMENT words, including `name[sub]=value`.
        while index < cmd.words.len()
            && (split_assignment_word(&cmd.words[index]).is_some()
                || cmd
                    .array_element_assignments
                    .iter()
                    .any(|assignment| assignment.word_index == Some(index)))
        {
            index += 1;
        }
        let mut saw_command = false;
        while cmd.words.get(index).map(String::as_str) == Some("command") {
            saw_command = true;
            index += 1;
        }
        let Some(name) = cmd.words.get(index) else {
            return marks;
        };
        if !crate::builtins::arrayref::is_arrayref_builtin(name)
            || (!saw_command && self.shell_state.functions.contains_key(name.as_str()))
        {
            return marks;
        }
        for (operand, mark) in marks.iter_mut().enumerate().skip(index + 1) {
            let raw = cmd
                .word_metadata
                .get(operand)
                .map(|metadata| metadata.raw.as_str())
                .filter(|raw| !raw.is_empty())
                .unwrap_or(cmd.words[operand].as_str());
            // flags = 0: no VA_NOEXPAND — the arithmetic skipsubscript scan
            // on the pre-expansion text (arrayfunc.c:1317 `else` branch).
            *mark = crate::builtins::arrayref::valid_array_reference(raw, false, false, false);
        }
        marks
    }

    /// rubash#353: the read-time locale for a u-bearing word's source line,
    /// when it differs from the locale the word's `$'...'` backslash-u
    /// escapes were decoded under AND the word came from this unit's
    /// upfront lex (a word lexed later — e.g. inside eval — already decoded
    /// under its own read-time locale). `None` = keep the lexed value.
    fn ansi_word_line_locale(
        &self,
        lex_locale: Option<&str>,
        line: Option<usize>,
    ) -> Option<String> {
        let lex_locale = lex_locale?;
        if self.unit_lex_locale.borrow().as_deref() != Some(lex_locale) {
            return None;
        }
        let line = line?;
        let line_locale = self.line_lex_locales.borrow().get(&line).cloned()?;
        (line_locale != lex_locale).then_some(line_locale)
    }

    /// rubash#2772: whether the recorded read-time extquote state for
    /// `line` is OFF (see `line_lex_extquotes`). A line with no record
    /// (a function body line, a word lexed inside eval's own run) keeps
    /// the lexed form, exactly like the #353 locale record.
    fn line_extquote_was_off(&self, line: Option<usize>) -> bool {
        line.and_then(|line| self.line_lex_extquotes.borrow().get(&line).copied()) == Some(false)
    }

    /// Re-derive a raw word under its line's read-time state: the #353
    /// locale pin (when the line's locale differs) and the #2772
    /// extquote pin (when the line was read with extquote off), composed
    /// — GNU applies both verdicts when the reader pulls the list.
    fn rederive_word_for_line(
        &self,
        raw: &str,
        line_locale: Option<&str>,
        extquote_off: bool,
    ) -> String {
        let derive = || match line_locale {
            Some(locale) => self.rederive_word_under_locale(raw, locale),
            None => crate::lexer::word_value_from_raw(raw, self.posix_mode_enabled(), true).0,
        };
        if extquote_off {
            crate::lexer::with_lex_extquote_pin(false, derive)
        } else {
            derive()
        }
    }

    /// rubash#353: re-derive a raw word's value under `line_locale` through
    /// the exact lexer dispatch — only the ANSI-C u-escape locale gate may
    /// answer differently (pinned via locale::with_ansi_lex_locale).
    fn rederive_word_under_locale(&self, raw: &str, line_locale: &str) -> String {
        crate::locale::with_ansi_lex_locale(line_locale, || {
            crate::lexer::word_value_from_raw(raw, self.posix_mode_enabled(), true).0
        })
    }

    /// Whitelist admission for the #607 literal fast path: exactly one
    /// word, drawn from characters with no expansion meaning, with every
    /// structured/redirect/assignment channel empty. GNU's own expansion
    /// leaves such a word untouched (subst.c:13219 expand_word_list_internal
    /// drives per-word stages with nothing to do on trigger-free text),
    /// and execute_cmd.c:4468 runs the stored SIMPLE_COM as-is — so the
    /// output equals the input plus the pipeline's standard post-conditions
    /// (cleared kind vectors, metadata per the shared predicate).
    /// Shared structural gate for the literal fast paths: `true` when the
    /// command carries anything the word-expansion pipeline could act on
    /// (assignments, redirections, substitutions, globs, quotes, compound
    /// forms, heredocs). Both `try_expand_literal_command` (single word)
    /// and the multi-word literal path use this one predicate so the two
    /// admissions can never diverge on structure — a second copy would be
    /// a silent-divergence risk every time the CommandNode grows a field.
    pub(in crate::executor) fn command_has_expandable_structure(cmd: &CommandNode) -> bool {
        !cmd.assignments.is_empty()
            || !cmd.assignment_raws.is_empty()
            || !cmd.compound_assignments.is_empty()
            || !cmd.array_element_assignments.is_empty()
            || !cmd.process_substitutions.is_empty()
            || !cmd.extglob_patterns.is_empty()
            || !cmd.pathname_patterns.is_empty()
            || !cmd.redirects.is_empty()
            || cmd.redirect_in.is_some()
            || cmd.redirect_out.is_some()
            || cmd.append.is_some()
            || cmd.redirect_err.is_some()
            || cmd.redirect_err_append.is_some()
            || cmd.heredoc.is_some()
            || cmd.heredoc_body.is_some()
            || cmd.heredoc_delimiter.is_some()
            || !cmd.heredoc_redirects.is_empty()
            || cmd.here_string.is_some()
            || cmd.here_string_carrier.is_some()
    }

    /// Multi-word extension of [`Self::try_expand_literal_command`]: every
    /// word fast-literal with `raw == word`, no expandable structure, and
    /// no ARRAYREF marks. GNU subst.c:11229 `expand_word_internal` walks
    /// each such word pushing every character unchanged (same argument as
    /// the single-word path, applied per word), and the post-expansion
    /// stages are identity on the result: the `[`/`[[` test branch only
    /// materializes each word (a no-op without marker bytes), the general
    /// branch's glob finds no metacharacters (`NoMatch` renders the same
    /// text), and `take_arrayref_flag` finds no flag prefix (admission
    /// requires all marks clear). The constructed node mirrors the
    /// single-word path field-for-field. No first-word denylist: the
    /// single-word exclusions cover words whose expansion can itself fail
    /// or dispatch verbs with expansion-phase side effects, but a word
    /// that is byte-identical to its raw text and carries no syntax from
    /// the shared whitelist cannot fail or side-effect — the contract test
    /// pins fast == pipeline output for the dispatch-verb shapes
    /// (`[`, `[[`, `command`, `declare`, `export`, `unset`, `eval`, ...).
    pub(in crate::executor) fn try_expand_literal_words_command(
        &self,
        cmd: &CommandNode,
    ) -> Option<CommandNode> {
        if cmd.words.len() < 2 {
            return None;
        }
        for (index, word) in cmd.words.iter().enumerate() {
            if !crate::executor::assignment_helpers::is_expand_fast_literal_word(word) {
                return None;
            }
            let raw_matches = cmd
                .word_metadata
                .get(index)
                .is_some_and(|metadata| metadata.raw == *word);
            if !raw_matches {
                return None;
            }
        }
        if Self::command_has_expandable_structure(cmd) {
            return None;
        }
        // No ARRAYREF marks possible, by the whitelist's own shape (no
        // call needed): `arrayref_operand_marks` can only set a mark via
        // `valid_array_reference` on an operand, which requires a `[`
        // bracket plus an identifier base — but the only admitted words
        // carrying brackets are exactly `[` and `]` (longer bracket words
        // keep the slow path), and neither is a valid reference (`[`
        // has no base, `]` has no bracket). Likewise the leading
        // assignment-word skip needs `split_assignment_word` to hit, and
        // no admitted word splits (longer `=` words are excluded; bare
        // `=` has an empty name). `array_element_assignments` is empty by
        // the structural check above. The debug build re-runs the real
        // function as a tripwire: if the whitelist ever widens to admit a
        // reference-shaped word, this fires in tests instead of shipping
        // a silent divergence (rubash#117).
        debug_assert!(
            self.arrayref_operand_marks(cmd)
                .iter()
                .all(|marked| !*marked),
            "literal words must never carry ARRAYREF marks: {:?}",
            cmd.words
        );
        // Constructed field-for-field like the slow pipeline's
        // `variable_expanded` node (never a private copy of it): words
        // cloned, metadata exactly per the shared predicate, assignments
        // and every expandable list empty by the admission above (so
        // `new()` defaults equal the slow path's empty clones), routing
        // fields carried, and the three compound slots cloned (always
        // `None` here — their syntax needs bytes the whitelist rejects —
        // but cloned rather than assumed, so a future shape that reaches
        // this point with one set still matches). Like the slow path,
        // `logical_line`/`end_line`/kinds stay at their defaults: the
        // line stamps read the pre-expansion node.
        let mut expanded = CommandNode::new();
        expanded.words = cmd.words.clone();
        if Self::preserves_word_metadata(cmd) {
            expanded.word_metadata = cmd.word_metadata.clone();
        }
        // rubash#1520: like the slow path, the frozen `time`-head
        // verdict is carried explicitly — it is a parse-time decision
        // dispatch must still see after expansion.
        expanded.time_head_plain_word = cmd.time_head_plain_word;
        expanded.pipe = cmd.pipe;
        expanded.background = cmd.background;
        expanded.and_or = cmd.and_or;
        expanded.inverted = cmd.inverted;
        expanded.arithmetic_command = cmd.arithmetic_command.clone();
        expanded.conditional_command = cmd.conditional_command.clone();
        expanded.brace_group = cmd.brace_group.clone();
        expanded.line = cmd.line;
        Some(expanded)
    }

    /// Whitelist fast path for `[ $VAR -op operand ]` / `test $VAR -op
    /// operand` integer comparisons with unquoted simple `$NAME` operands
    /// (GNU test.c `arithcomp`, test.c:357, via `valid_number`,
    /// general.c:248-281).
    ///
    /// The multi-word literal fast path necessarily misses any word
    /// containing `$`, so every `[ $i -lt N ]` condition paid the full
    /// per-word expansion pipeline (pre-scans, brace/positional probes,
    /// field-split checks, materialize) even though each operand is a
    /// single scalar read. This resolves such operands directly against
    /// the variable table and emits the already-expanded word list,
    /// skipping the pipeline; the test builtin's own decimal fast path
    /// (`builtins::test::fast_decimal`) then compares without re-parsing.
    ///
    /// Admission is a whitelist (rubash#117 discipline — doubt falls
    /// through to the real pipeline):
    /// - `[` form is exactly 5 words (`[ A -op B ]`), `test` form exactly
    ///   4; the operator is one of the six integer comparisons.
    /// - No expandable structure (same shared predicate as the literal
    ///   paths — assignments, redirects, substitutions, globs, quotes).
    /// - Every word's raw equals its cooked text (no quoting or marker
    ///   transforms anywhere in the command).
    /// - Literal operands satisfy the shared fast-literal predicate, so
    ///   the pipeline provably returns them unchanged.
    /// - `$` operands are exactly `$NAME` with `NAME` a shell name, bound
    ///   to a scalar (arrays, assoc arrays and namerefs keep the slow
    ///   path — `shell_variable_value` would resolve/announce through
    ///   them), and the resolved value is canonical decimal (reuses
    ///   `fast_decimal`, never a second copy: `+12`/`007`/whitespace/
    ///   empty/overflow keep the slow path with exact GNU diagnostics)
    ///   with no byte in the current IFS (so unquoted field splitting is
    ///   provably the identity under any IFS, and pathname expansion sees
    ///   no metacharacters).
    /// The resolution chain mirrors the walker's unquoted `$name` arm
    /// (`dynamic_parameter_value` -> `shell_variable_value` ->
    /// `session_env_var_exact`), minus the identity `shell_safe_value` clone
    /// (provably a no-op on the admitted `[0-9-]` bytes — see below).
    /// Construction mirrors `try_expand_literal_words_command`
    /// field-for-field. A false negative only costs speed, never semantics.
    pub(in crate::executor) fn try_expand_test_var_int_command(
        &self,
        cmd: &CommandNode,
    ) -> Option<CommandNode> {
        let (left, op, right) = match cmd.words.as_slice() {
            [first, left, op, right, last] if first == "[" && last == "]" => (left, op, right),
            [first, left, op, right] if first == "test" => (left, op, right),
            _ => return None,
        };
        if !matches!(op.as_str(), "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge") {
            return None;
        }
        if Self::command_has_expandable_structure(cmd) {
            return None;
        }
        for (index, word) in cmd.words.iter().enumerate() {
            if !cmd
                .word_metadata
                .get(index)
                .is_some_and(|metadata| metadata.raw == *word)
            {
                return None;
            }
        }
        let left = self.resolve_test_var_int_operand(left)?;
        let right = self.resolve_test_var_int_operand(right)?;
        // Both admitted shapes place the operands at indices 1 and 3
        // (`[` carries the trailing `]` at 4, `test` ends at 3).
        let mut words = cmd.words.clone();
        words[1] = left;
        words[3] = right;
        debug_assert!(
            self.arrayref_operand_marks(cmd)
                .iter()
                .all(|marked| !*marked),
            "test var-int words must never carry ARRAYREF marks: {:?}",
            cmd.words
        );
        let mut expanded = CommandNode::new();
        expanded.words = words;
        if Self::preserves_word_metadata(cmd) {
            expanded.word_metadata = cmd.word_metadata.clone();
        }
        expanded.pipe = cmd.pipe;
        expanded.background = cmd.background;
        expanded.and_or = cmd.and_or;
        expanded.inverted = cmd.inverted;
        expanded.arithmetic_command = cmd.arithmetic_command.clone();
        expanded.conditional_command = cmd.conditional_command.clone();
        expanded.brace_group = cmd.brace_group.clone();
        expanded.line = cmd.line;
        Some(expanded)
    }

    /// Resolve one `[ $VAR -op B ]` operand to its expanded word: literals
    /// pass through unchanged (the shared whitelist proves the pipeline is
    /// the identity on them); a simple `$NAME` reads through the same chain
    /// as the walker's unquoted `$name` arm. `None` declines the whole fast
    /// path (empty/unset names vanish or error downstream, non-canonical
    /// values own GNU diagnostics, splittable values must field-split).
    fn resolve_test_var_int_operand(&self, word: &str) -> Option<String> {
        if crate::executor::assignment_helpers::is_expand_fast_literal_word(word) {
            return Some(word.to_string());
        }
        let name = word.strip_prefix('$')?;
        if !is_shell_name(name) {
            return None;
        }
        // Arrays, assoc arrays and namerefs resolve through
        // `shell_variable_value` (element/cell/indirection, plus possible
        // diagnostics) — out of scope for a single scalar read.
        if self.parameter_is_array_variable(name) {
            return None;
        }
        let env_vars = &self.shell_state.env_vars;
        if is_marked_var(env_vars, ASSOC_VARS, name) || is_marked_var(env_vars, NAMEREF_VARS, name)
        {
            return None;
        }
        let value = self
            .dynamic_parameter_value(name)
            .or_else(|| self.shell_variable_value(name))
            .or_else(|| self.session_env_var_exact(name))?;
        // No `shell_safe_value` call: it is currently the identity clone
        // (`parse_helpers.rs` — Windows path conversion happens at
        // filesystem/process boundaries, never here), and the canonical
        // gate below admits only `[0-9-]` bytes, which carry no marker or
        // NUL/C0 payload the walker-tail restores could rewrite. Skipping
        // the duplicate allocation; if `shell_safe_value` ever gains a
        // transform, this gate must route through it again.
        // Canonical decimal only (reuses the test builtin's whitelist):
        // guarantees a single word with no glob/quote bytes and exact
        // agreement with `valid_number` on the result.
        crate::builtins::test::fast_decimal(&value)?;
        // Unquoted field splitting must be the identity under the CURRENT
        // IFS (unset means the default `" \t\n"`): no value byte may be an
        // IFS character.
        let ifs = env_vars.get("IFS").map(String::as_str).unwrap_or(" \t\n");
        if value.bytes().any(|b| ifs.as_bytes().contains(&b)) {
            return None;
        }
        Some(value)
    }
    pub(in crate::executor) fn try_expand_literal_command(
        cmd: &CommandNode,
    ) -> Option<CommandNode> {
        let [word] = cmd.words.as_slice() else {
            return None;
        };
        if word.is_empty()
            || !word.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(
                        b,
                        b'_' | b'.' | b',' | b':' | b'@' | b'%' | b'+' | b'-' | b'/'
                    )
            })
        {
            return None;
        }
        match word.as_str() {
            "[" | "[[" | "command" | "builtin" | "exec" | "eval" | "source" | "." => return None,
            _ => {}
        }
        if Self::command_has_expandable_structure(cmd) {
            return None;
        }
        // Clone and apply the pipeline's own post-conditions: cleared kind
        // vectors, metadata exactly per the shared predicate (never a
        // private copy of it). Construction is deliberately minimal rather
        // than a full clone: a whole-struct clone costs ~0.7us (mostly the
        // metadata/kinds Vec allocs it then drops), dwarfing the win.
        // Every field the real pipeline could leave non-default for this
        // input shape is set below; the contract test pins fast == slow
        // field-for-field, so a future field with expansion semantics
        // fails the test instead of shipping a divergence.
        let mut expanded = CommandNode::new();
        expanded.words = cmd.words.clone();
        if Self::preserves_word_metadata(cmd) {
            expanded.word_metadata = cmd.word_metadata.clone();
        }
        // rubash#1520: carry the frozen `time`-head verdict like the
        // other expansion constructions (see expand_command_words).
        expanded.time_head_plain_word = cmd.time_head_plain_word;
        expanded.line = cmd.line;
        expanded.logical_line = cmd.logical_line;
        expanded.pipe = cmd.pipe;
        expanded.background = cmd.background;
        expanded.and_or = cmd.and_or;
        expanded.inverted = cmd.inverted;
        Some(expanded)
    }

    /// Whether `expand_command_words` keeps raw word metadata on the output node.
    /// GNU execute_cmd.c:4468 works on the stored SIMPLE_COM without rebuilding it;
    /// declaration builtins and ARRAYREF consumers additionally need the raw
    /// tokens downstream (general.c:480, builtins/common.c:1040, read.def:405).
    /// Shared with the #607 literal fast path so the two can never disagree
    /// about which commands keep metadata — a second copy of this predicate
    /// would be a silent-divergence risk every time it grows.
    fn preserves_word_metadata(cmd: &CommandNode) -> bool {
        cmd.conditional_command.is_some()
        || cmd.words.first().is_some_and(|word| word == "[[")
        // Declaration builtins need the raw tokens downstream: GNU's
        // W_ASSIGNMENT (general.c:480 assignment() on the raw word)
        // decides both field-split suppression and declare.def:429's
        // assoc_noexpand — neither can be recovered from the expanded
        // text (a quoted `"a[$x]=v"` looks identical to an assignment
        // word after expansion).
        || cmd.words.first().is_some_and(|word| {
            matches!(
                word.as_str(),
                "declare" | "typeset" | "local" | "export" | "readonly"
            )
        })
        // GNU execute_cmd.c:4366-4401 fix_arrayref_words marks every
        // syntactic array-reference word W_ARRAYREF before execution;
        // unset.def consumes it via builtin_arrayref_flags
        // (builtins/common.c:1040 → VA_ONEWORD|VA_NOEXPAND), so the
        // element subscript binds verbatim. `unset dict["'"]` and
        // `unset 'dict[']'` expand to identical text; only the raw
        // token distinguishes a valid reference from an invalid one.
        || cmd.words.first().is_some_and(|word| word == "unset")
        // `wait -p NAME` shares the same W_ARRAYREF consumption:
        // wait.def:156 SET_VFLAGS reads it from the operand word's raw
        // token to decide VA_NOEXPAND|VA_ONEWORD on the bound element.
        || cmd.words.first().is_some_and(|word| word == "wait")
        // `read NAME`/`printf -v NAME` likewise consume W_ARRAYREF via
        // SET_VFLAGS (read.def:405, printf.def:305): VA_ONEWORD only
        // attaches when array_expand_once is on AND the operand's raw
        // token was a syntactic array reference, which the expanded
        // text cannot recover.
        || cmd.words.first().is_some_and(|word| word == "read" || word == "printf")
        || !cmd.process_substitutions.is_empty()
        || {
            // Whitelist short-circuit for the all-literal shape (same shared
            // predicate as the expand fast paths, never a second copy): a
            // fast-literal raw/value carries none of `<`, `>`, `(`, quotes,
            // `$`, backtick, or non-printable carriers, so it cannot contain
            // `<(`/`>(` and the CTLESC-stripped value cannot either;
            // process-substitution syntax needs exactly those bytes. The
            // per-metadata `process_substitutions` emptiness is still checked
            // (cheap) — any doubt (empty/non-literal raw/value, non-empty
            // procsub list) falls through to the slow scan below with
            // identical semantics.
            use crate::executor::assignment_helpers::is_expand_fast_literal_word;
            let all_literal = cmd.word_metadata.iter().all(|metadata| {
                metadata.process_substitutions.is_empty()
                    && is_expand_fast_literal_word(&metadata.raw)
                    && is_expand_fast_literal_word(&metadata.value)
            });
            if all_literal {
                false
            } else {
                cmd.word_metadata.iter().any(|metadata| {
                    !metadata.process_substitutions.is_empty()
                        || metadata.raw.contains("<(")
                        || metadata.raw.contains(">(")
                        // GNU parse.y: an escaped `\<(...)` word is NOT a process
                        // substitution, but after quote removal the expanded value
                        // looks like one. Preserve the metadata so the executor
                        // can consult the raw form and avoid mis-materializing
                        // the expanded word as a process substitution (func5.sub
                        // line 45 `\<\(:\)` must report "command not found").
                        // The expanded value carries CTLESC markers between the
                        // metacharacters (`<` CTLESC `(`), so compare against the
                        // dequoted form.
                        || metadata
                            .value
                            .replace(crate::executor::markers::CTLESC, "")
                            .contains("<(")
                        || metadata
                            .value
                            .replace(crate::executor::markers::CTLESC, "")
                            .contains(">(")
                })
            }
        }
    }

    pub(in crate::executor) fn expand_command_words(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<CommandNode, ExecuteError> {
        let _t = super::exec_profile::PhaseTimer::new(&super::exec_profile::P_EXPAND);
        // Fast admission (rubash#607): a single literal word with no
        // redirects, assignments, metadata consumers, or structured
        // expansions expands to itself — GNU's expand_words is the identity
        // here, so clone the node and set the expanded words directly
        // instead of running the full pipeline (measured 1.34us/call saved
        // on `:` loops). This mirrors the arithmetic-command clone above
        // and the identity argument of
        // materialize_expanded_command_word's own fast path. Whitelist
        // admission, not a symptom guard: any doubt falls through to the
        // real path below, and downstream code (alias expansion, traps,
        // dispatch) cannot distinguish the result — it is byte-identical
        // to what the pipeline produces for this input shape.
        if let Some(expanded) = Self::try_expand_literal_command(cmd) {
            return Ok(expanded);
        }
        // Multi-word twin of the single-word fast path above (same
        // whitelist discipline, same constructed shape): an all-literal
        // command such as `[ 1 -eq 2 ]` runs the per-word pipeline,
        // per-word materialize, and per-word glob loop for what the
        // pipeline provably returns unchanged. The admission (every word
        // fast-literal with raw == word, no expandable structure, no
        // ARRAYREF marks) is checked up front so the win scales with the
        // word count instead of costing per word.
        if let Some(expanded) = self.try_expand_literal_words_command(cmd) {
            return Ok(expanded);
        }
        // Variable-operand twin for `[ $VAR -op N ]` integer comparisons:
        // the literal path necessarily misses `$` words, so loop conditions
        // paid the full expansion pipeline per iteration for a single
        // scalar read. Same whitelist discipline, same constructed shape.
        if let Some(expanded) = self.try_expand_test_var_int_command(cmd) {
            return Ok(expanded);
        }

        let preserve_word_metadata = Self::preserves_word_metadata(cmd);

        // rubash#353: assignment RHS values get the same read-time locale
        // re-derivation as command words (GNU decodes the RHS's `$'...'`
        // backslash-u escapes when the reader pulls the list). The raws are
        // index-aligned with the assignment values (nodes.rs
        // push_assignment), and an upfront-lexed raw's lex locale is this
        // unit's.
        let assignments = if cmd.assignment_raws.len() == cmd.assignments.len() {
            cmd.assignments
                .iter()
                .zip(cmd.assignment_raws.iter())
                .map(|((name, value), raw)| {
                    if crate::lexer::raw_has_ansi_u_escape(raw)
                        || crate::lexer::raw_has_dolbrace_ansi_c(raw)
                    {
                        let unit_locale = self.unit_lex_locale.borrow().clone();
                        let line_locale =
                            self.ansi_word_line_locale(unit_locale.as_deref(), cmd.line);
                        // rubash#2772: same read-time extquote
                        // re-derivation as the command-words hook.
                        let extquote_off = crate::lexer::raw_has_dolbrace_ansi_c(raw)
                            && self.line_extquote_was_off(cmd.line);
                        if line_locale.is_some() || extquote_off {
                            // Re-derive the FULL `name=raw` word so the
                            // assignment dispatch (quoted-RHS markers and
                            // all) reproduces the lexed pair exactly.
                            let full = format!("{name}={raw}");
                            let rederived = self.rederive_word_for_line(
                                &full,
                                line_locale.as_deref(),
                                extquote_off,
                            );
                            if let Some((_, rhs)) = rederived.split_once('=') {
                                return (name.clone(), rhs.to_string());
                            }
                        }
                    }
                    (name.clone(), value.clone())
                })
                .collect::<Vec<_>>()
        } else {
            cmd.assignments.clone()
        };
        let mut variable_expanded = CommandNode {
            words: Vec::new(),
            word_metadata: if preserve_word_metadata {
                cmd.word_metadata.clone()
            } else {
                Vec::new()
            },
            word_kinds: Vec::new(),
            // rubash#1520: the frozen `time`-head verdict rides on the
            // node — word expansion clears word_kinds, so carry the
            // verdict explicitly or it would be lost before dispatch.
            time_head_plain_word: cmd.time_head_plain_word,
            assignments,
            // Keep the verbatim RHS aligned with the cloned assignments: the
            // assignment-procsub materialization (GNU subst.c:11349-11378
            // extract_process_subst) re-derives the substitution body from
            // this raw text after the lexer de-quoted the token value.
            assignment_raws: cmd.assignment_raws.clone(),
            compound_assignments: cmd.compound_assignments.clone(),
            array_element_assignments: cmd.array_element_assignments.clone(),
            process_substitutions: cmd.process_substitutions.clone(),
            redirects: cmd.redirects.clone(),
            redirect_in: cmd.redirect_in.clone(),
            redirect_out: cmd.redirect_out.clone(),
            append: cmd.append.clone(),
            redirect_err: cmd.redirect_err.clone(),
            redirect_err_append: cmd.redirect_err_append.clone(),
            heredoc: cmd.heredoc.clone(),
            heredoc_body: cmd.heredoc_body.clone(),
            heredoc_delimiter: cmd.heredoc_delimiter.clone(),
            heredoc_redirects: cmd.heredoc_redirects.clone(),
            here_string: cmd.here_string.clone(),
            here_string_carrier: cmd.here_string_carrier.clone(),
            pipe: cmd.pipe,
            background: cmd.background,
            and_or: cmd.and_or,
            inverted: cmd.inverted,
            arithmetic_command: cmd.arithmetic_command.clone(),
            conditional_command: cmd.conditional_command.clone(),
            brace_group: cmd.brace_group.clone(),
            line: cmd.line,
            // rubash#3028: the first-element end line is part of the
            // node's line identity (Simple->line) — carry it like `line`
            // or the rebuilt command loses the continuation-aware stamp.
            first_word_end_line: cmd.first_word_end_line,
            // rubash#3209/#3053: the first-element facts ride with
            // the stamp they belong to.
            first_element_redirect: cmd.first_element_redirect,
            time_prefix_first_element_end_line: cmd.time_prefix_first_element_end_line,
            ..CommandNode::new()
        };
        // GNU execute_cmd.c:4366 fix_arrayref_words (called at
        // execute_cmd.c:4612 immediately before expand_words): operand words
        // of ARRAYREF_BUILTINs (mkbuiltins.c:180 arrayvar_builtins) whose
        // pre-expansion text is a valid_array_reference(.., 0) carry
        // W_ARRAYREF through expansion. SET_VFLAGS (common.h:279) and
        // builtin_arrayref_flags (common.c:1050) then turn it into
        // VA_ONEWORD|VA_NOEXPAND, which is what makes the post-expansion
        // `A[]]` from `read A[$rkey]`/`unset -v A[$rkey]`/`wait -p A[$rkey]`
        // a valid `]`-key reference while literal `A[]]` and quoted
        // `"A[$rkey]"` operands stay invalid. The flag is carried in-band
        // as an ARRAYREF_FLAG prefix so it survives word splitting the way
        // GNU copies word->flags to each output word.
        let arrayref_marks = self.arrayref_operand_marks(cmd);
        // rubash#3500: install the declare-assoc hint for this command's
        // word expansion (see declare_assoc_operand_names); dropped right
        // after the per-word expansion below.
        let _declare_assoc_guard = crate::executor::expand_word::DeclareAssocHintGuard::new(
            declare_assoc_operand_names(cmd),
        );
        let expanded_words = cmd
            .words
            .iter()
            .enumerate()
            .flat_map(|(index, word)| {
                let metadata = cmd.word_metadata.get(index);
                let raw = metadata.map(|metadata| metadata.raw.as_str());
                let suppress_glob = assignment_builtin_receives_assignment_word(cmd, index, word)
                    || word.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
                    || word.starts_with(STORAGE_WORD_PREFIX)
                    || raw_word_suppresses_pathname_expansion(raw, metadata)
                    || compound_assignment_operand_word(cmd, index, word)
                    // GNU general.c:477 assignment(): `name[sub]=value` is an
                    // assignment word (skipsubscript -> `]` -> `=`), marked
                    // W_ASSIGNMENT at parse (parse.y:5785-5791).
                    // subst.c:12476 separate_out_assignments() peels the
                    // leading W_ASSIGNMENT run BEFORE expand_words, so those
                    // words never reach pathname expansion — with a file
                    // `a1=5` present, standalone `a[1]=5` assigns
                    // a=([1]="5") in GNU 5.3.0 while a globbed rewrite would
                    // run the command `a1=5`. The parser records exactly the
                    // leading-run scope (support.rs prior_words_are_array_
                    // assignments), so the marker-based check cannot fire in
                    // argument position (`echo a[1]=5` globs to `a1=5` in
                    // GNU and must keep globbing here). Marker only — the
                    // cooked-shape fallback in command_word_is_array_element_
                    // assignment also matches argument-position words.
                    || cmd
                        .array_element_assignments
                        .iter()
                        .any(|assignment| assignment.word_index == Some(index));
                let arrayref_marked = arrayref_marks.get(index).copied().unwrap_or(false);
                // rubash#353: a word decoded at upfront-lex time under a
                // locale that differs from its source line's read-time
                // locale is re-derived under the read-time locale (GNU
                // decodes $'...' backslash-u escapes when the reader pulls
                // the list — in-script `export LC_ALL=C` on an earlier
                // line therefore applies). No-op unless the word carries
                // such an escape AND the locales differ.
                let word_owned;
                let word = match metadata {
                    Some(metadata)
                        if metadata.lex_locale.is_some()
                            || crate::lexer::raw_has_dolbrace_ansi_c(&metadata.raw) =>
                    {
                        let line_locale =
                            self.ansi_word_line_locale(metadata.lex_locale.as_deref(), cmd.line);
                        // rubash#2772: a `$'...'` span inside a `${...}`
                        // unit is re-derived under the line's read-time
                        // extquote state (GNU parse.y:4053's verdict is
                        // taken when the line is read, not at expansion).
                        let extquote_off = crate::lexer::raw_has_dolbrace_ansi_c(&metadata.raw)
                            && self.line_extquote_was_off(cmd.line);
                        if line_locale.is_some() || extquote_off {
                            word_owned = self.rederive_word_for_line(
                                &metadata.raw,
                                line_locale.as_deref(),
                                extquote_off,
                            );
                            word_owned.as_str()
                        } else {
                            word.as_str()
                        }
                    }
                    _ => word.as_str(),
                };
                // rubash#3019 — GNU subst.c:4288-4296
                // call_expand_word_internal: the FIRST word-expansion
                // error sentinel (bad substitution / no closing brace)
                // unwinds the command via exp_jump_to_top_level(DISCARD)
                // — no later word of the command is expanded, so a second
                // bad substitution can never raise its diagnostic
                // (`${(aO)foo} ${(s/x/)foo}` reports only the first).
                let source_glob_pattern = raw.and_then(source_literal_glob_pattern);
                if self.shell_state.parameter_bad_substitution.get()
                    || self.no_closing_brace_failure.get()
                {
                    Vec::new()
                } else {
                    self.expand_command_word(cmd, index, word, raw)
                }
                .into_iter()
                .map(move |word| {
                    let word = if arrayref_marked {
                        format!("{}{word}", crate::builtins::arrayref::ARRAYREF_FLAG)
                    } else {
                        word
                    };
                    (word, suppress_glob, source_glob_pattern.clone())
                })
            })
            .collect::<Vec<_>>();
        self.pipeline_stage_word_memo.replace(None);
        drop(_declare_assoc_guard);
        // GNU subst.c:9955-9956 + 4288-4296: a bad array subscript in a
        // length expansion (${#arr[bad]}) returns &expand_wdesc_error, which
        // exp_jump_to_top_level(DISCARD) uses to abandon the entire command
        // (echo produces no output at all, not even a newline). The
        // expand_command_word path sets arithmetic_nonfatal_error; check it
        // here and skip the command with ExpansionFailure(1).
        if self.shell_state.arithmetic_nonfatal_error.take() {
            // rubash#439: expansion error, not a failed command — no ERR trap.
            self.command_expansion_failed.set(true);
            // rubash#1518: this funnel's population is arithmetic
            // evalerror (a subscript evaluated by evalexp, e.g.
            // `${#a[1/0]}`) — GNU discards and continues even under
            // `set -e`, so the reader's promotion skips the class.
            self.evalerror_arith_pending.set(true);
            return Err(ExecuteError::ExpansionFailure(1));
        }
        // The pre-glob materialization below feeds ONLY the [[ branch:
        // the general branch re-derives every word inside its own loop (the
        // NoMatch / suppress_glob arms), so the extra per-word String copy
        // is dead weight for every other command in every loop (GNU's
        // expand_word_list_internal materializes once, at the consumption
        // point). Only [[ ]] words are exempt from pathname expansion:
        // GNU expands them as conditional words, not command words. `[` is
        // the test builtin under another spelling (builtins/test.def) — an
        // ordinary simple command whose words take the full expand_words
        // pipeline (execute_cmd.c:4612), pathname expansion included, so it
        // goes through the general branch with `test` (rubash#2237).
        let is_conditional_cmd = cmd.words.first().is_some_and(|w| w == "[[");
        if is_conditional_cmd {
            variable_expanded.words = expanded_words
                .iter()
                .map(|(word, _, _)| materialize_expanded_command_word(word))
                .collect();
        }
        variable_expanded.word_kinds = Vec::new();

        if !is_conditional_cmd {
            let mut words = Vec::new();
            for (word, suppress_glob, source_glob_pattern) in expanded_words {
                // W_ARRAYREF rides as an in-band prefix through expansion;
                // strip it for pathname matching and re-attach to each
                // result the way GNU copies word->flags to every output
                // word of expand_word_list_internal.
                let (arrayref_marked, word_text) =
                    crate::builtins::arrayref::take_arrayref_flag(&word);
                let remark = |word: String| {
                    if arrayref_marked {
                        format!("{}{word}", crate::builtins::arrayref::ARRAYREF_FLAG)
                    } else {
                        word
                    }
                };
                // Same identity argument as materialize_expanded_command_word's
                // own fast path: a word with no carrier-family byte (DATA_SQUOTE
                // among them) and no comsub payload prefix materializes to
                // itself, and the DATA_SQUOTE restore is then a no-op — move
                // the expanded word instead of copying it twice more. Literal
                // words take this on every loop iteration.
                let plain_materializes_to_self = !arrayref_marked
                    && !crate::executor::markers::contains_word_marker_bytes(word_text);
                if suppress_glob {
                    if plain_materializes_to_self {
                        words.push(remark(word));
                        continue;
                    }
                    let materialized = materialize_expanded_command_word(word_text)
                        .replace(crate::executor::markers::DATA_SQUOTE, "'");
                    words.push(remark(materialized));
                } else {
                    let glob_pattern = source_glob_pattern.as_deref().unwrap_or(word_text);
                    match pathname_expand_word(
                        glob_pattern,
                        &self.shell_state.env_vars,
                        &self.shell_state.cwd,
                        &self.open_fds(),
                    ) {
                        PathnameExpansion::Matches(matches) => {
                            words.extend(matches.into_iter().map(|value| {
                                remark(value.replace(crate::executor::markers::DATA_SQUOTE, "'"))
                            }))
                        }
                        PathnameExpansion::NoMatch => {
                            if plain_materializes_to_self {
                                words.push(remark(word));
                                continue;
                            }
                            words.push(remark(
                                materialize_expanded_command_word(word_text)
                                    .replace(crate::executor::markers::DATA_SQUOTE, "'"),
                            ));
                        }
                        PathnameExpansion::Fail(pattern) => {
                            self.report_failglob(&pattern);
                            // GNU failglob is a fatal word-expansion error:
                            // it abandons the rest of the current command
                            // list with status 1 but the next line still runs
                            // (probe 2026-09-02: `echo f[12] nope*; echo x`
                            // skips x, the next line prints). ExitCode(1) made
                            // it abort the whole script at top level
                            // (glob.tests line 67 truncated later output).
                            // rubash#439: expansion error, not a failed
                            // command — no ERR trap.
                            self.command_expansion_failed.set(true);
                            // rubash#753: the discard boundary is the
                            // LOGICAL line wherever the word expanded — the
                            // Err alone only reaches the reader when the
                            // failing command sits directly at reader level.
                            // A compound that swallows the Err (brace group
                            // pipeline, and-or arm, `!`, `time`, if/then,
                            // case, function frame) would otherwise resume
                            // the line (`{ set -- /no/such/*.zzz; }; echo A`
                            // printed A; GNU does not). Arm the reader-level
                            // abandon so every such frame keeps the discard:
                            // the loop-top check skips the commands sharing
                            // the failing line and clears on the line change.
                            self.raise_evalerror_abort();
                            self.evalerror_failglob_pending.set(true);
                            return Err(ExecuteError::ExpansionFailure(1));
                        }
                    }
                }
            }
            variable_expanded.words = words;
        }
        Ok(variable_expanded)
    }

    /// Whole-word quoted `$name` fast path — see the admission comment at
    /// the call site. Mirrors the walker's `$name` arm
    /// (embedded_mutations.rs `Some(first) if is_shell_name_start(first)`):
    /// the same dynamic_parameter_value -> shell_variable_value ->
    /// session_env_var_exact fetch chain, the same shell_safe_value, the same
    /// walker-tail marker restores, and the same strip_ifs_protection_markers
    /// the general tail applies to a non-split word. An unresolved name
    /// pushes nothing in the walker arm, so the word is the empty string.
    fn expand_quoted_single_name_parameter_word(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        word: &str,
        raw: Option<&str>,
    ) -> Option<Vec<String>> {
        let inner = word.strip_suffix(crate::executor::markers::PARAM_NAME_END_MARKER)?;
        let name = inner.strip_prefix('$')?;
        if name.is_empty() || !is_shell_name(name) {
            return None;
        }
        // raw is exactly `"$<name>"` — first and last byte the dquote,
        // the middle the same `$name` text (the equality forces the
        // length).
        let raw = raw?;
        let raw_bytes = raw.as_bytes();
        if raw_bytes.first() != Some(&b'"')
            || raw_bytes.last() != Some(&b'"')
            || raw_bytes.len() != inner.len() + 2
            || &raw[1..raw.len() - 1] != inner
        {
            return None;
        }
        if !cmd.process_substitutions.is_empty()
            || cmd
                .word_metadata
                .get(index)
                .is_none_or(|metadata| !metadata.process_substitutions.is_empty())
        {
            return None;
        }
        // GNU subst.c param_expand's unbraced `$X' nameref branch: when the
        // nameref cell is a valid array reference ending in `[@]', chk_atstar
        // (subst.c:7635-7639) sets quoted_dollar_at under Q_DOUBLE_QUOTES, so
        // `"$ref"` takes the "$@" word boundaries — one word per element
        // (`declare -n ref='arr[@]'; recho "$ref"` is three arguments,
        // nameref18.sub line 80). `[*]' cells never set it (the `*' arm
        // requires quoted == 0) and a braced `"${ref}"` never calls
        // chk_atstar, so both keep the single joined word below.
        if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name) {
            if let Some(cell) = self.shell_state.env_vars.get(name) {
                if let Some(base) = cell.strip_suffix("[@]") {
                    if is_shell_name(base) {
                        return Some(self.indirect_target_values(cell));
                    }
                }
            }
        }
        let value = self
            .dynamic_parameter_value(name)
            .or_else(|| self.shell_variable_value(name))
            .or_else(|| self.session_env_var_exact(name));
        let Some(value) = value else {
            return Some(vec![String::new()]);
        };
        let expanded = shell_safe_value(&value);
        // Walker-tail restore chain (expand_embedded_parameters_mut_inner),
        // in the same order; each link borrows when its marker is absent.
        let restored =
            crate::executor::parameter_ops::restore_protected_replacement_quotes_cow(&expanded);
        let restored = crate::executor::markers::cow_replace(
            &restored,
            crate::executor::markers::DATA_DOLLAR_STR,
            "$",
        );
        let restored = crate::executor::markers::cow_replace(
            &restored,
            crate::executor::markers::DATA_BACKTICK_STR,
            "`",
        );
        let restored = crate::executor::markers::cow_replace(
            &restored,
            crate::executor::markers::DATA_BACKSLASH_STR,
            "\\",
        );
        let restored = crate::executor::markers::cow_replace(
            &restored,
            crate::executor::markers::PARAM_NAME_END_MARKER_STR,
            "",
        );
        // E400-aware (rubash#2882): a typed `$'\uE002'` arrives
        // E400-escaped and is user data — restore only the BARE
        // quoted-null carrier, copying the escaped pair verbatim, like
        // the sibling chains (conditional.rs,
        // field_split_values_with_quoted_nulls). The blind cow_replace
        // ate the pair's char and left a stray E400 introducer.
        let restored = crate::executor::markers::restore_bare_sentinels(
            &restored,
            &[(crate::executor::markers::QUOTED_NULL_MARKER, "")],
        );
        Some(vec![strip_ifs_protection_markers(&restored).into_owned()])
    }

    fn expand_simple_substitution_fragments(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        word: &str,
        raw: &str,
    ) -> Option<Vec<String>> {
        // An array-element assignment word (`m[$(...)]=v`) must keep its
        // name[subscript]=value shape: the subscript is expanded once via
        // expand_subscript_string (subst.c:11063), and the expanded text can
        // itself contain `=`/`]` (m[$(echo a]=b)]=v keys on `a]=b`). The
        // fragment fast path would splice the substitution output into the
        // word and let the executor re-split it at the wrong `=`/`]`.
        if cmd
            .array_element_assignments
            .iter()
            .any(|assignment| assignment.word_index == Some(index))
        {
            return None;
        }
        let raw_fragments = split_raw_word_fragments(raw);
        if raw_fragments.len() < 3
            || !raw_fragments.iter().any(|fragment| fragment.substitution)
            || !raw_fragments
                .iter()
                .any(|fragment| !fragment.substitution && !fragment.text.is_empty())
        {
            return None;
        }
        let substitution_start = raw_fragments
            .iter()
            .position(|fragment| fragment.substitution)?;
        if raw_fragments[..substitution_start]
            .iter()
            .any(|fragment| fragment.text.contains('='))
        {
            return None;
        }
        if raw_fragments
            .iter()
            .any(|fragment| !fragment.substitution && fragment.text.contains(['$', '`', '{', '}']))
        {
            return None;
        }
        let mut expanded_fragments = Vec::new();
        // Quote state crosses literal fragments: the fragment slices cut the
        // raw word at substitution-span boundaries, but GNU's quote state is
        // a property of the WHOLE word (parse.y read_token_word runs one
        // state machine across `$(...)` units, which it reads as units —
        // parse.y:4451 parse_comsub). Dequoting each fragment with
        // remove_shell_quotes from a fresh state made a fragment that starts
        // inside a quote span re-read its first `'`/`"` as an OPENER: in
        // `"a'b$(echo c)e'f"` the tail fragment `e'f"` misparsed as
        // `e` + single-quoted `f"` (rubash#354 fragment-splice class). Track
        // the state and prefix the fragment with its opening quote so the
        // lexer dequoter resumes exactly where the word left off (a leading
        // closer quote in the fragment then closes the synthetic opener,
        // which is the GNU reading).
        let mut quote_state = LiteralFragmentQuoteState::None;
        // rubash#4190: occurrence identity for this path's dispatches —
        // substitution fragments in order are the word's comsub spans
        // (a backquote anywhere in the word declines this path above,
        // so the enumeration matches the word walkers'), and the
        // running newline count over the preceding raw fragments is
        // the header line offset within the word.
        let mut fragment_comsub_ordinal = 0u32;
        let mut fragment_prefix_newlines = 0usize;
        for fragment in raw_fragments {
            if fragment.substitution {
                let context = fragment
                    .context
                    .unwrap_or(SubstitutionQuoteContext::Unquoted);
                let source = fragment.text.strip_prefix("$(")?.strip_suffix(')')?;
                self.comsub_site_mark
                    .set(Some(crate::executor::ComsubSiteMark {
                        ordinal: fragment_comsub_ordinal,
                        line_offset: fragment_prefix_newlines,
                    }));
                fragment_comsub_ordinal += 1;
                let output =
                    self.expand_command_substitution_mut_typed_with_context(source, context);
                expanded_fragments.push(output.into_fragment());
            } else {
                let mut text = fragment.text.clone();
                match quote_state {
                    LiteralFragmentQuoteState::Double => text.insert(0, '"'),
                    LiteralFragmentQuoteState::Single => text.insert(0, '\''),
                    LiteralFragmentQuoteState::None => {}
                }
                let literal = crate::lexer::remove_shell_quotes(&text);
                quote_state =
                    advance_literal_fragment_quote_state(quote_state, fragment.text.as_str());
                if !literal.is_empty() {
                    // GNU expand_word_internal carries characters that were
                    // quoted in the source word through the splice with a
                    // CTLESC prefix (subst.c:11639-11673): pathname
                    // expansion then treats them as literals (glob.c
                    // udequote_pathname, 429-448) and the final dequote
                    // (subst.c:4807 dequote_string) drops the markers at
                    // argv materialization. The fragment splice keeps that
                    // model for every mixed-quote shape — quote segment
                    // before or after the substitution — via the fragment's
                    // ctlesc_markers provenance (rubash#187; the older
                    // quote-initial-only pre-dequote from rubash#179 is
                    // subsumed by the unified materialization).
                    expanded_fragments.push(ExpandedFragment::literal(&literal, false));
                }
            }
            fragment_prefix_newlines += fragment.text.matches('\n').count();
        }
        let policy = if self.splits_unquoted_expanded_word(cmd, index, word) {
            SubstitutionSplitPolicy::Split
        } else {
            SubstitutionSplitPolicy::NoSplit
        };
        Some(split_expanded_fragments(
            &expanded_fragments,
            self.shell_state.env_vars.get("IFS").map(String::as_str),
            policy,
        ))
    }

    pub(in crate::executor) fn expand_command_word(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        word: &str,
        raw: Option<&str>,
    ) -> Vec<String> {
        // rubash#4190: stamp this word's comsub site frame for the
        // duration of its expansion — the element identity (dispatch
        // generation, word slot, the word's physical start line) the
        // heredoc plan keys per-occurrence warnings by. The start line
        // is the parser's token stamp when the node's stamp vector is
        // index-aligned with its words; otherwise the text floor
        // (command line + newlines in the preceding words' texts —
        // exact except for elided continuation gaps, where it degrades
        // to the pre-#4190 seed rather than a wrong line). The saved
        // frame is restored on exit: an enclosing element's expansion
        // (a brace product, a nested dispatch on this executor) keeps
        // its own frame.
        let frame_line = if cmd.word_start_lines.len() == cmd.words.len() {
            cmd.word_start_lines.get(index).copied()
        } else {
            None
        }
        .unwrap_or_else(|| {
            cmd.line.unwrap_or(1)
                + cmd.words[..index.min(cmd.words.len())]
                    .iter()
                    .map(|prior| prior.matches('\n').count())
                    .sum::<usize>()
        });
        let memo_key = (
            index,
            word.to_string(),
            raw.map(std::string::ToString::to_string),
        );
        if let Some(cached) = self
            .pipeline_stage_word_memo
            .borrow()
            .as_ref()
            .and_then(|map| map.get(&memo_key).cloned())
        {
            return cached;
        }
        let saved_memo = self.pipeline_stage_word_memo.take();
        let saved_frame = self
            .comsub_site_frame
            .replace(Some(crate::executor::ComsubSiteFrame {
                generation: self.preopened_generation.get(),
                slot: crate::executor::ComsubElementSlot::CommandWord(index as u32),
                line: frame_line,
            }));
        let expanded = self.expand_command_word_inner(cmd, index, word, raw);
        self.comsub_site_frame.set(saved_frame);
        if let Some(mut map) = saved_memo {
            map.insert(memo_key, expanded.clone());
            self.pipeline_stage_word_memo.replace(Some(map));
        }
        expanded
    }

    fn expand_command_word_inner(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        word: &str,
        raw: Option<&str>,
    ) -> Vec<String> {
        // Provably-trivial literal word (rubash#117 whitelist admission, not
        // a blacklist guard): when the cooked token is byte-identical to its
        // raw source text and every character of both sits in a set that
        // excludes ALL syntax the expansion pipeline reacts to, the word
        // expands to itself. GNU subst.c:11229 expand_word_internal walks
        // such a word pushing every character unchanged (no CTLESC is
        // produced without quoting/expansion introducers), braces.c
        // find_first_valid_brace finds no brace, pathexp.c unquoted_glob_
        // pattern_p finds no metacharacter, and subst.c field splitting
        // never sees an expansion result — so `vec![word]` is byte-for-byte
        // what the full pipeline below produces for this class.
        //
        // The shape class itself lives in
        // assignment_helpers::is_expand_fast_literal_word, shared with the
        // expand_word_mut fast path so the two admissions can never
        // diverge: the single-byte test operators `[`/`]`/`=` are admitted
        // exactly (`[` alone opens no glob class or subscript, `]` alone
        // closes nothing, `=` alone names no assignment), while longer
        // words carrying those bytes (`[a]`, `a=b`) keep the slow path
        // (rubash#117 discipline: doubt falls through). With raw == word
        // the optional-raw arms (`"$((...))"` / `"$(...)"`
        // fast paths, simple-substitution fragments) cannot engage because
        // their admissions all require one of the excluded bytes in `raw`.
        // A false admission is impossible (the class is closed under the
        // exclusions); a word outside the class simply falls through to the
        // full pipeline unchanged.
        if raw == Some(word)
            && cmd.process_substitutions.is_empty()
            && cmd
                .word_metadata
                .get(index)
                .is_none_or(|metadata| metadata.process_substitutions.is_empty())
            && crate::executor::assignment_helpers::is_expand_fast_literal_word(word)
        {
            return vec![word.to_string()];
        }
        let braced_word = word.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(word);
        let _memo_frame = braced_parameter_spans_whole_word(braced_word)
            .then(crate::executor::expand_braced_indices::AepvMemoFrame::new);
        // Whole-word quoted `$name` (envfix3). GNU param_expand
        // (subst.c:10464) switches on the character after `$`; for a name
        // it collects the identifier and resolves the variable in one arm
        // (the default `legal_variable_starter` path). A word that is
        // EXACTLY one double-quoted parameter (raw `"$name"`, cooked
        // `$name` + PARAM_NAME_END_MARKER) therefore expands to that one
        // arm's value with no other pipeline behavior: quote context makes
        // the result unsplit and unglobbed, and the walker-tail marker
        // restores are the only post-fetch transforms. The admission is a
        // whitelist (rubash#117 discipline): any other shape — embedded
        // text, unquoted, escaped `\$`, braced `${...}`, positional
        // `$1`, the scalar specials `$# $? $$ $- $!`, the word-list
        // `$@`/`$*` — falls through to the full pipeline unchanged.
        // Provable-identity guards skipped versus the general path: the
        // `${` pre-scans find no `${`; the `$(`/backtick raw fast paths
        // need a `$(`/backtick in raw; the eval arms need `eval` as word 0
        // plus markers absent here; brace expansion needs an unquoted `{`;
        // IFS marking is suppressed for quote-marked words; the nounset
        // pre-scan runs per-command BEFORE word expansion; and the
        // field-split/unquoted-null tail gates all key on UNquoted words.
        if let Some(values) = self.expand_quoted_single_name_parameter_word(cmd, index, word, raw) {
            return values;
        }
        // One cross-pass subscript-eval memo scope per command word —
        // covers this pre-scan and the real expansion below so one `${}`
        // fragment's subscript side effects run once (GNU param_expand).
        // The word-context id keys the fragment sites for this word.
        let _xpass = crate::executor::expand_braced_indices::SubXpassFrame::new();
        let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new(
            crate::executor::expand_braced_indices::next_word_ctx(),
        );
        // rubash#960 follow-up, completed by rubash#2946: an associative
        // element-assignment word (`m[sub]=value`) must not be expanded by
        // the whole-word pipeline below at all. GNU has no whole-word pass
        // for this shape: general.c:480 assignment() splits the syntactic
        // word and arrayfunc.c:382 assign_array_element_internal expands
        // the subscript once (expand_subscript_string, subst.c:11063) and
        // the value once (assignment RHS). The pipeline used to run the
        // whole-word expansion first — evaluating the subscript's command
        // substitutions — and then prepare_array_element_assignment_word
        // expanded the raw subscript a second time, discarding the first
        // result, so `a[$(f)]=W` ran f twice and stored the SECOND
        // evaluation's key. The #960 pass gated the prepare-first order on
        // the whole-word pass being provably side-effect-free; but
        // whenever preparation resolves a synthetic word the whole-word
        // result is discarded anyway (see the tail of this function), so
        // its only observable effect was the duplicated side effects.
        // Attempt preparation FIRST for every associative element
        // assignment; when it declines (literal subscript, dynamic array
        // name), the word falls through to the whole-word pass unchanged.
        // Placed before the per-word pre-scans below so the skipped pass
        // costs nothing.
        if let Some(assignment) = cmd
            .array_element_assignments
            .iter()
            .find(|assignment| assignment.word_index == Some(index))
        {
            if let Some(prepared) = self.prepare_array_element_assignment_word(assignment) {
                return vec![prepared];
            }
        }
        // Assignment operators inside parameter expansions take effect at
        // the point where their word is expanded. Applying them to every
        // command word up front changes Bash's left-to-right semantics.
        self.apply_parameter_assignment_expansions_in_word(word);
        // GNU subst.c parameter_brace_expand's `+` arm: the
        // self-referential guard `${arr[@]+"${arr[@]}"}` expands to one
        // word per element (the quoted array expansion inside the
        // alternative). Same fast path the for-list expander applies.
        if let Some(values) = self.guarded_quoted_array_guard_values(raw) {
            return values;
        }
        // GNU eval arguments expand as NORMAL words (subst.c evalstring:
        // word_list_expand, no W_ASSIGNMENT re-quoting), then eval joins
        // them and re-reads the string as parser input. An assignment-shaped
        // operand therefore must flatten its compound elements VERBATIM --
        // `eval b2=("${x[@]}")` yields args `b2=("a b` + `c)` in GNU
        // (xtrace), joined to `b2=(a b c)` and re-parsed to (a b c), while
        // the assignment-context synthetic re-quote would reparse as
        // ("a b" "c"). declaration builtins keep the re-quote path
        // (assignment_builtin_receives_assignment_word).
        if cmd.words.first().map(String::as_str) == Some("eval")
            && index > 0
            && word.contains(COMPOUND_ASSIGNMENT_MARKER)
        {
            if let Some((name, value)) = word.split_once('=') {
                let value = value
                    .strip_prefix(COMPOUND_ASSIGNMENT_MARKER)
                    .unwrap_or(value);
                if value.starts_with('(') && value.ends_with(')') {
                    if let Some(flattened) = self.expand_compound_positional_at_assignment_bare(
                        value,
                        self.compound_assignment_is_assoc(name),
                    ) {
                        return vec![format!("{name}={flattened}")];
                    }
                }
            }
        }
        // A fully double-quoted assignment-shaped eval operand —
        // `eval "w=($r)"` / bashdb's `eval "word=($(_Dbg_parse_linespec
        // $linespec))"`. GNU builtins/eval.def evalstring expands
        // arguments as NORMAL words (execute_cmd.c execute_builtin ->
        // expand_words_no_vars): a quoted word keeps W_QUOTED and never
        // gains W_ASSIGNMENT — general.c:480 assignment() is consulted on
        // raw UNQUOTED tokens only — so the `name=(...)` text is DATA.
        // Embedded parameters expand exactly once in the quoted context,
        // quote characters inside an expansion result stay literal, and no
        // compound-array field markers (ARRAY_FIELD_SPLIT_MARKER) or
        // quote-escaping are inserted. eval then joins its argv and
        // re-parses the string, where those quote characters become
        // syntax again — `w=(4 0 "D:/x")` yields w[2]=D:/x, not
        // "D:/x". Without this gate the general path routes the word
        // through expand_assignment_word's compound machinery, which
        // serializes marker-tagged escaped fields into the eval source.
        if cmd.words.first().map(String::as_str) == Some("eval")
            && index > 0
            && !word.contains(COMPOUND_ASSIGNMENT_MARKER)
            && raw.is_some_and(|raw| raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"'))
            && word.split_once('=').is_some_and(|(name, value)| {
                crate::executor::assignment_helpers::split_assignment_word(word)
                    .is_some_and(|(checked, _)| checked == name)
                    && value.starts_with('(')
                    && value.ends_with(')')
            })
        {
            if let Some(raw_str) = raw {
                let inner = &raw_str[1..raw_str.len() - 1];
                return vec![self.expand_embedded_parameters_mut_with_context(
                    inner,
                    SubstitutionQuoteContext::DoubleQuoted,
                )];
            }
        }
        // rubash#239: the same GNU rule covers the MIXED-quoted operand
        // `eval name=("\${!${var}[@]}")` — the raw token is still just an
        // argument word, so it expands as an ordinary mixed-quoted word
        // (quote chars stay text for the reparse; `\$` inside the
        // double-quoted segment is quote removal to a literal $, which
        // eval_source_for_reparse then hands to the re-parse as live
        // input). The fully-quoted shape above keeps its own inner
        // expansion; this arm takes the whole raw text through the
        // quote-aware walker.
        if cmd.words.first().map(String::as_str) == Some("eval")
            && index > 0
            && raw.is_some_and(|raw| {
                raw.split_once('=').is_some_and(|(name, value)| {
                    !name.is_empty()
                        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        && value.starts_with('(')
                        && value.ends_with(')')
                }) && !(raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"'))
            })
        {
            if let Some(raw) = raw {
                return vec![self.expand_embedded_parameters_mut_with_context(
                    raw,
                    SubstitutionQuoteContext::Unquoted,
                )];
            }
        }
        // GNU subst.c materializes a complete quoted arithmetic expansion before
        // word splitting. Keep it out of the legacy `$()` materializer, which
        // otherwise treats the inner `+` as a command word.
        // rubash#376: the `"$((` ... `))"` shape alone does not prove the word
        // is one `$((...))` unit — GNU closes each `$((` at its own first
        // balanced `))` (parse.y:4470 parse_comsub -> parse.y:3877
        // parse_matched_pair) and keeps walking the word (parse.y:5521), so
        // `"$((1+1)):$((2+2))"` declines here and the embedded walker prints
        // `2:4` instead of evaluating the merged `1+1)):4`.
        if let Some(expression) = raw.and_then(|raw| {
            crate::executor::parameter_ops::whole_word_arithmetic_substitution_body(
                raw.strip_prefix('"')?.strip_suffix('"')?,
            )
        }) {
            if let Some(value) = self.eval_arithmetic_expansion_value(expression) {
                return vec![value.to_string()];
            }
            // GNU expr.c:1524-1535 evalerror prints its diagnostic from the
            // expansion site — `echo "$((7<=))"` reports exactly like the
            // unquoted form (probe 2026-09-27: this fast path used to set
            // the error gate without printing, so every quoted whole-word
            // arithmetic failure was silently swallowed). The replace gate
            // keeps one diagnostic per command, like the walker sites.
            if !self.shell_state.arithmetic_expansion_error.replace(true) {
                let message = crate::executor::arithmetic::arithmetic_error_message(
                    expression,
                    true,
                    &self.shell_state.env_vars,
                )
                .unwrap_or_else(|| {
                    format!(
                        "{expression}: arithmetic syntax error in expression (error token is \"{expression}\")"
                    )
                });
                eprintln!("{}{message}", self.error_prefix());
            }
            // GNU expr.c raises evalerror from the actual evaluation;
            // classify from the recorded real-environment category.
            let actual_fatal = self
                .shell_state
                .arithmetic_last_error_category
                .take()
                .is_some();
            if actual_fatal
                || crate::executor::arithmetic::arithmetic_expansion_is_fatal(expression)
            {
                self.shell_state.arithmetic_fatal_error.set(true);
            } else {
                self.shell_state.arithmetic_nonfatal_error.set(true);
            }
            return Vec::new();
        }
        if let Some(source) = raw.and_then(|raw| {
            raw.strip_prefix("\"$(")
                .and_then(|rest| rest.strip_suffix(")\""))
                // GNU subst.c expands each $() span inside the quoted word on
                // its own ("$(a)$(b)" is two substitutions, not one command
                // whose text runs from the first $( to the last )). Strip the
                // fast path only when the quoted content is exactly one
                // $() group; multi-span words fall through to the fragment
                // and embedded-parameter expanders (issue niubash#71).
                .filter(|_| {
                    raw.get(1..raw.len() - 1)
                        .is_some_and(command_substitution_spans_whole_word)
                })
                // rubash#744: a here-string body needs the real parser's
                // word quote removal (`cat <<< 'here'` must yield `here`).
                // This shortcut hands the body to the specialized expander,
                // which keeps the quotes; decline so the body reaches the
                // AST/parser path that embedded_mutations already routes
                // here-string substitutions through.
                .filter(|source| !source.contains("<<<"))
        }) {
            // rubash#4190: the word is exactly this one substitution —
            // occurrence ordinal 0 at offset 0 of the word's site frame.
            self.comsub_site_mark
                .set(Some(crate::executor::ComsubSiteMark {
                    ordinal: 0,
                    line_offset: 0,
                }));
            let output = self.expand_command_substitution_with_context(
                source,
                SubstitutionQuoteContext::DoubleQuoted,
            );
            // rubash#485: the &self wrapper leaves this substitution's
            // reaped status in last_command_substitution_status; publish it
            // to the executor's $? before the following words expand (GNU
            // subst.c command_substitute sets last_command_exit_value when
            // the parent reaps the substitution child, so the issue repro
            // echo "$(cd nope && pwd)" $? prints 1, not 0).
            let status = self.last_command_substitution_status.get().unwrap_or(0);
            self.exit_code = status;
            return vec![output];
        }
        // GNU subst.c param_expand (unbraced `$X`) nameref branch (the
        // find_variable_last_nameref + valid_array_reference cell case):
        // a nameref whose cell ends in `[@]' runs chk_atstar
        // (subst.c:7635-7639), which sets quoted_dollar_at under double
        // quotes — the expansion takes the "$@" word boundaries: one word
        // per element even inside double quotes (`declare -n
        // ref='arr[@]'; recho "$ref"` is three arguments, nameref18.sub
        // line 80). The braced `"${ref}"` never calls chk_atstar and stays
        // joined, `[*]' cells never set quoted_dollar_at (the `*' arm
        // requires quoted == 0), and a declaration-builtin assignment
        // operand joins instead (PF_ASSIGNRHS). Checked BEFORE the
        // simple-substitution fragment fast path, which would otherwise
        // splice the joined cell into one word.
        // rubash#4324 C1: a whole word that is exactly one unbraced
        // `$name` resolves its nameref chain ONCE here; both
        // unbraced-nameref admission points below derive their verdict
        // from this resolution, and the positional-at segmenter gate
        // reuses it too. Every arm between the two admission points
        // either returns or declines without committing state
        // (declined probes truncate their arithmetic events,
        // rubash#3296), so a second resolution could only repeat the
        // verdict. (The declaration-builtin gate keeps the word-list
        // claim off assignment operands; the resolution itself is a
        // pure read either way.)
        let word_nameref_target = whole_word_unbraced_parameter_name(word)
            .and_then(|name| self.nameref_target_name(name));
        let unbraced_nameref_at_values =
            if assignment_builtin_receives_assignment_word(cmd, index, word) {
                None
            } else {
                word_nameref_target
                    .as_deref()
                    .and_then(|target| self.unbraced_nameref_at_values_for_target(target))
            };
        if let Some(values) = &unbraced_nameref_at_values {
            return values.clone();
        }
        if let Some(raw) = raw {
            // Whitelist admission (rubash#117 discipline): the fragment
            // splitter only yields a substitution fragment when
            // `scan_substitution_spans` finds a span, which needs `$(` or
            // a backtick in the raw text. Without either byte the call
            // provably returns None (single non-substitution fragment),
            // so skip its Vec + String allocations on plain `$name`
            // words. A present byte runs the full splitter unchanged.
            if raw.contains("$(") || raw.contains('`') {
                if let Some(values) =
                    self.expand_simple_substitution_fragments(cmd, index, word, raw)
                {
                    return values;
                }
            }
        }
        if let Some(raw_substitution) = raw
            .filter(|raw| raw.starts_with("$(") && raw.ends_with(')'))
            .filter(|raw| {
                raw[2..raw.len() - 1]
                    .split_whitespace()
                    .next()
                    .is_some_and(|name| self.shell_state.functions.contains_key(name))
            })
        {
            let context = scan_substitution_spans(raw_substitution)
                .first()
                .map(|span| span.context)
                .unwrap_or(SubstitutionQuoteContext::Unquoted);
            let expanded =
                self.expand_embedded_parameters_mut_with_context(raw_substitution, context);
            if self.splits_unquoted_expanded_word(cmd, index, &expanded) {
                return field_split_escaped_ifs(
                    &expanded,
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                );
            }
            return vec![expanded];
        }
        if cmd
            .process_substitutions
            .iter()
            .any(|process| process.word_index == Some(index) && process.target == word)
        {
            return vec![word.to_string()];
        }
        // A fully single-quoted raw word has already had its outer quotes
        // removed by the lexer. Any double quotes left in its value are
        // literal data, including inside parameter alternate words. The
        // leading \x1b quoted-tilde marker (word.rs) has already served its
        // purpose here: tilde expansion never runs on this literal path and
        // the caller read it for suppress_glob, so it must not leak into
        // builtin arguments (dstack2/tilde `printf %q '~'`).
        if raw_word_is_fully_single_quoted(raw) {
            let word = word
                .strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX)
                .unwrap_or(word);
            // The \x1c quoted-assignment-value marker (word.rs) is placed
            // after the first '=' to suppress tilde expansion on the RHS.
            // It must be stripped here so it does not leak into builtin
            // arguments (issue: `printf 'foo=abc\n' | grep ^foo=`).
            let word = if let Some((name, value)) = word.split_once('=') {
                if let Some(stripped) = value.strip_prefix(crate::executor::markers::IFS_GLUE) {
                    format!("{name}={stripped}")
                } else {
                    word.to_string()
                }
            } else {
                word.to_string()
            };
            return vec![word.replace(DATA_DOLLAR, "$")];
        }
        // GNU parse.y read_token_word / general.c:480 assignment(): an
        // assignment-shaped `name=value` operand of a declaration builtin
        // (declare/typeset/local/export/readonly) carries W_ASSIGNMENT into
        // word expansion, and subst.c expand_word_internal answers it with
        // assignment-RHS semantics (expand_string_assignment, subst.c:4357 —
        // PF_ASSIGNRHS joins `$@` with spaces, subst.c:3006
        // string_list_dollar_at; `${a[@]}` joins likewise): NO field
        // splitting, so `typeset t=$@` with `set -- a b` binds t="a b"
        // while `echo x=$@` (a plain word) yields the two words `x=a` `b`.
        // The word-list fan-outs below (braced alternates, `[@]` arrays,
        // quoted-positional-at segments) model the plain-word boundary
        // semantics and must not claim a declaration operand; the tail of
        // this function returns the single joined word via
        // assignment_builtin_receives_assignment_word.
        let declare_assignment_word = assignment_builtin_receives_assignment_word(cmd, index, word);
        if !declare_assignment_word {
            if !word.starts_with(STORAGE_WORD_PREFIX) {
                if let Some(values) = self.braced_alternate_word_values(word, raw) {
                    // rubash#3649: commit deferred substring-offset writes.
                    self.apply_pending_subscript_writes();
                    return values;
                }
            }
            if let Some(values) = self.array_at_word_values(word) {
                // Same cooked-vs-raw quoting gap as the positional arms
                // below: `''"${a[@]}"` cooks down to `${a[@]}`, which
                // looks unquoted, but GNU never field-splits the quoted
                // expansion — `''"${a[@]}"` with `a=''` is one empty
                // argument (had_quoted_null, subst.c:12026-12035), not
                // zero fields.
                if !raw_word_is_quoted(raw) && word_is_unquoted_array_list_expansion(word) {
                    // rubash#3649: commit deferred substring-offset writes.
                    self.apply_pending_subscript_writes();
                    return field_split_array_values_with_ifs(
                        values,
                        self.shell_state.env_vars.get("IFS").map(String::as_str),
                    );
                }
                // rubash#3649: commit deferred substring-offset writes.
                self.apply_pending_subscript_writes();
                return values;
            }
        }
        // Unquoted `$@` expands to one word per positional parameter
        // (quoted `"$@"` is handled by quoted_positional_at_word_values_with_raw).
        if word == "$@" && !raw_word_is_quoted(raw) {
            return field_split_positional_values_with_ifs(
                self.shell_state.positional_window_cloned(),
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            );
        }
        // Unquoted `$*` with a set-empty IFS: Posix interp 888 dispatches
        // to the dollar_at word list (subst.c string_list_pos_params:3047-
        // 3048). The W_SPLITSPACE join at subst.c:10664-10668 runs over
        // list_quote_escapes-protected elements, so each element's internal
        // spaces survive the re-split: the net result is one word per
        // positional parameter, preserved verbatim (exp10.sub `${*}` with
        // `set -- ' A ' ' B '`).
        if word == "${*}"
            && !raw_word_is_quoted(raw)
            && self
                .shell_state
                .env_vars
                .get("IFS")
                .is_some_and(|ifs| ifs.is_empty())
        {
            // rubash#1993: the dollar_at word list this dispatches to
            // drops entirely-empty parameters (the null-IFS branch of
            // field_split_positional_values_with_ifs, measured on GNU
            // 5.3.20) — returning the window verbatim kept an empty
            // parameter as an empty word.
            return self
                .shell_state
                .positional_window_cloned()
                .into_iter()
                .filter(|value| !value.is_empty())
                .collect();
        }
        if word == "$*"
            && !raw_word_is_quoted(raw)
            && self
                .shell_state
                .env_vars
                .get("IFS")
                .is_some_and(|ifs| ifs.is_empty())
        {
            // rubash#1993: same empty-parameter drop as the `${*}` arm.
            return self
                .shell_state
                .positional_window_cloned()
                .into_iter()
                .filter(|value| !value.is_empty())
                .collect();
        }
        if !declare_assignment_word {
            // GNU param_expand's UNBRACED `$X` nameref branch (subst.c
            // ~10976-10994): a nameref whose cell is a valid array
            // reference ending in `[@]' runs chk_atstar (subst.c:7635-7639),
            // which sets quoted_dollar_at under Q_DOUBLE_QUOTES — the
            // expansion takes the "$@" word boundaries: one word per
            // element even inside double quotes (`declare -n
            // ref='arr[@]'; recho "$ref"` is three arguments, nameref18.sub
            // line 80). The braced `"${ref}"` does NOT split (its path
            // never calls chk_atstar), `[*]' cells never set
            // quoted_dollar_at (the `*' arm requires quoted == 0), and a
            // declaration-builtin assignment operand joins instead
            // (PF_ASSIGNRHS, the declare_assignment_word gate above).
            if let Some(values) = &unbraced_nameref_at_values {
                return values.clone();
            }
        }
        if let Some(values) = if declare_assignment_word {
            None
        } else if whole_word_unbraced_parameter_name(word).is_some()
            && !word_nameref_target.as_deref().is_some_and(|target| {
                target
                    .strip_suffix("[@]")
                    .or_else(|| target.strip_suffix("[*]"))
                    .is_some_and(is_shell_name)
            })
        {
            // rubash#4324 C1: for a whole word that is exactly one
            // unbraced `$name`, the positional-at segmenter's only
            // possible claim is its nameref-array arm, keyed on the
            // chained resolution already computed above — an `[@]`
            // target claimed there and returned, and a `[*]` target
            // (the one shape left to the segmenter) is excluded here.
            // Its remaining arms all require quotes, braces, or a
            // literal `@`/`*` token, and its cooked-word fallback
            // claims braced bodies only, so for this word shape the
            // call provably returns None.
            None
        } else {
            self.quoted_positional_at_word_values_with_raw(word, raw, cmd.word_kinds.get(index))
        } {
            // GNU subst.c:12026-12052 expand_word_internal tail for a
            // quoted-$@ word whose expansion came back empty: one empty
            // field survives iff
            //   had_quoted_null || (quoted_dollar_at == 0 && PARTIALLY_QUOTED)
            // — `"$@"''` is one empty argument (the '' flags a quoted
            // null), `"$(true)""$@"` survives on the "$(true)" span's
            // quoted null, while `"$(true)$@"` / `"$xxx$@"` / `$xxx"$@"`
            // drop: the quoted $@ list is empty, quoted_dollar_at is set,
            // and the span's other empty pieces are swallowed with it.
            if values.is_empty() && raw.is_some_and(|raw| raw_empty_word_keeps_field(raw, self)) {
                // rubash#3649: commit deferred substring-offset writes.
                self.apply_pending_subscript_writes();
                return vec![String::new()];
            }
            // The cooked word loses stripped quoting (`''"${@/*}"`
            // cooks down to `${@/*}`), so the raw word is the quoting
            // oracle: GNU field-splits the expansion's elements only
            // when the `${...}` itself is unquoted
            // (expand_word_internal, subst.c:11229 — the quoted path
            // sets Q_DOUBLE_QUOTES and never splits). `''"${@/*}"`
            // with one `X` positional is one empty argument, not
            // zero words.
            if !raw_word_is_quoted(raw)
                && (self.word_is_unquoted_positional_modified_list_expansion(word)
                    || self.word_is_unquoted_positional_list_expansion(word))
            {
                // rubash#3649: commit deferred substring-offset writes.
                self.apply_pending_subscript_writes();
                return field_split_positional_values_with_ifs(
                    values,
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                );
            }
            // rubash#3649: commit deferred substring-offset writes.
            self.apply_pending_subscript_writes();
            return values;
        }
        // A fully double-quoted `${op...}` word whose alternate embeds `$@`
        // (e.g. `"${1+  $@  }"`) is skipped by braced_alternate_word_values
        // above (its \x1d marker), but GNU still expands the alternate with
        // the quoted-$@ word-boundary semantics: affixes attach to the
        // first/last positional word, one word per parameter (subst.c
        // param_expand carries `quoted` into the alternate word).
        if word.starts_with(STORAGE_WORD_PREFIX) {
            if let Some(values) = self.quoted_braced_alternate_positional_at_values(word) {
                // rubash#3649: commit deferred substring-offset writes.
                self.apply_pending_subscript_writes();
                return values;
            }
            // A fully double-quoted "${a[@]:-y}" still expands to the
            // element list when the array is set (array22.sub).
            if let Some(values) = self.braced_alternate_word_values(word, raw) {
                // rubash#3649: commit deferred substring-offset writes.
                self.apply_pending_subscript_writes();
                return values;
            }
            // A whole-word ${op...} the lexer marked wholly quoted but whose
            // raw word carries no outer quotes expands its alternate as an
            // unquoted word: quoted-empty spans survive as empty fields
            // through the quoted-null carrier (quote2.sub ${x:+"$e" "$e"} is
            // two empty args; subst.c list_string:3181-3186).
            if !raw_word_is_quoted(raw) {
                if let Some(values) = self.unquoted_outer_braced_alternate_values(word) {
                    // rubash#3649: commit deferred substring-offset writes.
                    self.apply_pending_subscript_writes();
                    return values;
                }
            }
        }
        // GNU bash runs brace expansion once, on the original word, before
        // any other expansion, and never re-expands expansion results. raw
        // is None only for already-expanded fragments (the brace-result loop
        // below), so their literal braces must not expand again here.
        // A leading '\x1d' marks a fully double-quoted word (word.rs), and a
        // fully quoted word never brace-expands in GNU. The raw-based
        // expander below rebuilds its results from raw, which never carries
        // the marker, so letting it run here drops the marker and the
        // recursive call (raw = None) re-expands the parameter as unquoted:
        // the quotes inside a double-quoted alternate become real single
        // quotes and $key stops expanding (posixexp2 cases 24/38).
        // A double-quoted $@ or $* is excluded: those reach the per-positional
        // split through the raw-based path, and skipping it here collapsed
        // "${1+  $@  }" to one word (exp suite).
        let quoted_whole_word =
            word.starts_with(STORAGE_WORD_PREFIX) && !word.contains("$@") && !word.contains("$*");
        // GNU brace expansion runs on the raw word text before quote removal.
        // A fully double-quoted word (marked with \x1d) normally has no
        // unquoted braces, but nested inner quotes can create unquoted
        // regions: `"${letters["{2..6}"]}"` has `{2..6}` between inner quotes
        // that are unquoted in the raw text, so GNU brace-expands it to
        // `"${letters["2"]}" … "${letters["6"]}"`. Check the raw form for
        // unquoted brace expansion even when the word is quote-marked.
        // `find_first_valid_brace` (braces.c) requires a `{` in the text;
        // without one, expand_braces returns the single-word vec, so the
        // `.contains('{')` admission is equivalence-preserving and keeps the
        // Vec+String allocation off words that can never brace-expand.
        let raw_has_braces = raw
            .is_some_and(|r| r.contains('{') && crate::expand::braces::expand_braces(r).len() > 1);
        // GNU subst.c:12727-12732 brace_expand_word_list: a W_COMPASSIGN|W_ASSIGNARG
        // word (`declare e=({1..3})`) must NOT undergo outer brace expansion at
        // command-word time; its element list is brace-expanded inside
        // expand_compound_array_assignment -> expand_words_no_vars (rubash#3970).
        if !compound_assignment_operand_word(cmd, index, word)
            && (!quoted_whole_word || raw_has_braces)
            && raw.is_some()
            && self.is_brace_expand_enabled()
        // GNU runs brace expansion before parameter expansion, so a
        // dollar-brace in the word does not suppress it: the dollar-brace
        // body is skipped by the brace scanner (foo{bar,${var.} splits).
        // Quoted raws are safe too: the brace scanner is quote-aware, so
        // "{a,b}" stays literal while {a,b}'q' still splits.
        {
            let braced = expand_braces_with_optional_raw_tagged(word, raw);
            if braced.len() > 1 || (braced.len() == 1 && braced[0].text != word) {
                let mut values = Vec::new();
                for product in braced {
                    // rubash#3969: GNU expands every brace product as a
                    // fresh word (subst.c:13062 shell_expand_word_list);
                    // a raw backquote with no closing backquote is the
                    // expand_word_error `bad substitution: no closing
                    // "`" in …` (subst.c:11587), abandoning the rest of
                    // the word list — later products never expand.
                    if let Some(tail) = &product.unclosed_backquote_tail {
                        self.report_brace_product_backquote_failure(tail);
                        break;
                    }
                    if product.text.is_empty() {
                        // GNU braces.c brace_expand emits every member as
                        // a word, and expand_word_list_internal
                        // (subst.c:12026-12035) discards only an UNQUOTED
                        // null result, the same way it discards an unset
                        // variable's — `set -- {a,}` binds one positional
                        // (rubash#337). Decide HERE, at the brace-result
                        // assembly, so the comsub word paths that share
                        // expand_command_word see the same fields (the
                        // broad word-kind admission cost the braces suite
                        // its command-substitution lines). Which empty
                        // products are quoted nulls is a fact of their
                        // origin, tagged by the brace layer
                        // (BraceExpansionWord::quoted_null): a quoted
                        // member (`{'',x}` keeps both words) and a
                        // character sequence's backslash element
                        // (braces.tests {a..A} keeps 33 args) keep their
                        // field; only plain ALTERNATIVE members drop.
                        if product.quoted_null {
                            values.push(String::new());
                        }
                        continue;
                    }
                    if let Some(raw_product) = product.raw.as_deref() {
                        values.extend(crate::executor::expand_word::with_pending_diagnostic_raw(
                            raw_product,
                            false,
                            || self.expand_command_word(cmd, index, &product.text, None),
                        ));
                    } else {
                        values.extend(self.expand_command_word(cmd, index, &product.text, None));
                    }
                    if self.shell_state.parameter_bad_substitution.get()
                        || self.no_closing_brace_failure.get()
                    {
                        break;
                    }
                }
                return values;
            }
        }
        if raw_word_is_quoted(raw) {
            if let Some(output) = self.expand_backtick_substitution_typed(word, true) {
                let expanded = output.text_lossy();
                if expanded.is_empty() && self.removes_unquoted_null_word(cmd, index) {
                    return Vec::new();
                }
                return vec![expanded];
            }
        }
        // scan_substitution_spans only sees $()/backtick spans, so a plain
        // double-quoted "${...}" word reports Unquoted. Restore the lexer's
        // \x1d quote marker for the whole-word braced form so the operator
        // expander can tell "${v:-~}" (no tilde) from ${v:-~} (tilde).
        let word = if raw.is_some_and(|raw| raw.starts_with('"') && raw.ends_with('"'))
            && !word.starts_with(STORAGE_WORD_PREFIX)
            && word.starts_with("${")
            && word.ends_with('}')
        {
            format!("{STORAGE_WORD_PREFIX}{word}")
        } else {
            word.to_string()
        };
        let word = word.as_str();
        // scan_substitution_spans only sees $()/backtick spans, so a
        // plain double-quoted braced word reports Unquoted. The \x1d marker
        // is authoritative instead: a fully double-quoted word keeps
        // inner quotes literal, which is what makes ${IFS+'$key'}
        // expanded inside double quotes, yield 'value' rather than
        // the literal $key (posixexp2 cases 24/38).
        let context = if word.starts_with(STORAGE_WORD_PREFIX) {
            SubstitutionQuoteContext::DoubleQuoted
        } else {
            raw.map(scan_substitution_spans)
                .filter(|spans| spans.len() == 1)
                .and_then(|spans| spans.first().map(|span| span.context))
                .unwrap_or(SubstitutionQuoteContext::Unquoted)
        };
        // GNU subst.c:9978-10007 parameter_brace_expand: "${!PREFIX@}"
        // expands to the sorted matching variable names as one field per
        // name (string_list_dollar_at -> W_DOLLARAT); an empty match list
        // yields zero fields, like "$@". "${!PREFIX*}" is the IFS[0]-joined
        // scalar and stays on the String path below.
        if matches!(context, SubstitutionQuoteContext::DoubleQuoted) {
            if let Some(body) = word
                .strip_prefix(STORAGE_WORD_PREFIX)
                .filter(|w| {
                    w.starts_with("${!") && w.ends_with('}') && braced_parameter_spans_whole_word(w)
                })
                .map(|w| &w[3..w.len() - 1])
            {
                if let Some(prefix) = body.strip_suffix('@') {
                    if !prefix.is_empty() && is_shell_name(prefix) {
                        let mut names: Vec<String> = self
                            .shell_state
                            .env_vars
                            .keys()
                            .filter(|name| is_shell_name(name) && name.starts_with(prefix))
                            .cloned()
                            .collect();
                        // all_variables_matching_prefix -> vapply ->
                        // sort_variables: strcmp order (variables.c:4250).
                        names.sort_unstable();
                        return names;
                    }
                }
            }
        }
        // GNU marks literal word characters with CTLESC during expansion
        // (subst.c expand_word_internal), so only expansion results are
        // eligible for IFS splitting. Rubash's expansion does not carry
        // CTLESC, so we mark literal non-whitespace IFS characters in the
        // word with \x1c before expansion. The sentinel passes through the
        // expansion walker unchanged and the field splitter consumes it.
        // rubash#743: quote state is per-character (subst.c:11639-11673
        // CTLESC-protects quoted source chars; subst.c:3119 list_string
        // skips them). A mixed word like `"a b"$w` must split the unquoted
        // `$w` result but not the quoted space, so quoted segments' IFS
        // chars (including whitespace) are marked too. Applied when the
        // word has unquoted expansions (parameter or command substitution);
        // fully-quoted words skip splitting downstream regardless.
        let needs_ifs_marking = !word.starts_with(STORAGE_WORD_PREFIX)
            && !word.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
            && raw.is_some_and(|raw| {
                raw_word_has_unquoted_parameter_expansion(raw)
                    || word_has_unquoted_command_substitution(raw)
            });
        let marked_word;
        let word_to_expand: &str = if needs_ifs_marking {
            let ifs = self
                .shell_state
                .env_vars
                .get("IFS")
                .map(String::as_str)
                .unwrap_or("");
            // IFS-marking skip (whitelist admission, rubash#117 discipline:
            // any doubt runs the full passes below). Two independent
            // identities, each proven by the pass's own code:
            // - mark_literal_ifs_chars inserts IFS_GLUE only for
            //   non-blank IFS chars (`ifs.contains(ch)` minus
            //   ' '/\t/\n); every other arm copies through. When IFS
            //   carries no non-blank byte (default ' \t\n') the insert
            //   condition is unsatisfiable, so the pass is the identity.
            // - mark_quoted_ifs_from_raw records positions only inside
            //   quote/backslash spans (`'...'`/`"..."`/`\`/`$'...'` arms);
            //   with none of `'`, `"`, `\` in raw no recording arm can
            //   fire, the position set stays empty, and both return
            //   branches hand the input back unchanged. GNU subst.c has
            //   no shortcut here either (subst.c:11639-11673 always
            //   CTLESC-protects); this skip only removes passes whose
            //   output is byte-identical to their input, so downstream
            //   code (walker, field splitter) cannot distinguish it.
            //   Saves ~6 allocations per trivial `$name` word
            //   (`export BK_V$i=x` / `unset BK_V$i`: unquoted, default
            //   IFS, no IFS bytes).
            let literal_marks_possible = ifs_literal_marks_possible(ifs);
            let raw_has_quote_bytes = raw.is_some_and(|raw| raw_has_ifs_quote_bytes(raw));
            if !literal_marks_possible && !raw_has_quote_bytes {
                word
            } else {
                // rubash#743: protect IFS chars inside quoted segments. The
                // cooked word lost quote positions, so parse the raw word to
                // find quoted IFS chars, then map them to cooked positions by
                // simulating quote removal.
                let mut marked = if literal_marks_possible {
                    mark_literal_ifs_chars(word, ifs)
                } else {
                    word.to_owned()
                };
                if raw_has_quote_bytes {
                    if let Some(raw) = raw {
                        marked =
                            mark_quoted_ifs_from_raw(raw, &marked, ifs, self.posix_mode_enabled());
                    }
                }
                marked_word = marked;
                &marked_word
            }
        } else {
            word
        };
        // GNU expand_word_list_internal marks a declaration-builtin
        // operand whose raw token is assignment-shaped with W_ASSIGNMENT
        // (general.c:480 assignment()); such operands expand with
        // PF_ASSIGNRHS — the same flag an `x=...` statement RHS carries —
        // which both disables field splitting (command_words.rs keeps
        // these operands unsplit already) and switches the "$@"/"${@}"
        // element separator to ' ' (string_list_dollar_at tests
        // PF_ASSIGNRHS first, subst.c:2975-3000). The matching word in an
        // `export`/`readonly`/`declare`/`typeset`/`local` operand list
        // must therefore see inside_assignment_rhs set during expansion:
        // `typeset t="x$@y"` binds `xa,x b yy` under IFS=,, never
        // `xa,x,b yy` (dollar-at-star8 a1/a2 family).
        let decl_assignment_operand = matches!(
            cmd.words.first().map(String::as_str),
            Some("export" | "readonly" | "declare" | "typeset" | "local")
        ) && cmd
            .word_metadata
            .get(index)
            .is_some_and(|metadata| Self::raw_word_is_assignment(&metadata.raw));
        let saved_assignment_rhs = self.inside_assignment_rhs.get();
        if decl_assignment_operand {
            self.inside_assignment_rhs.set(true);
        }
        let saved_nonfatal = self.shell_state.arithmetic_nonfatal_error.replace(false);
        let expanded =
            if !word_to_expand.contains(crate::executor::markers::COMPOUND_ASSIGNMENT_MARKER) {
                if let Some(raw) = raw {
                    crate::executor::expand_word::with_pending_diagnostic_raw(raw, false, || {
                        self.expand_word_mut_with_context(word_to_expand, context)
                    })
                } else {
                    self.expand_word_mut_with_context(word_to_expand, context)
                }
            } else {
                self.expand_word_mut_with_context(word_to_expand, context)
            };
        if decl_assignment_operand {
            self.inside_assignment_rhs.set(saved_assignment_rhs);
        }
        // GNU subst.c:9955-9956: when parameter_brace_expand_length returns
        // a negative number (bad array subscript), the word expansion returns
        // &expand_wdesc_error and the word is dropped entirely (echo produces
        // no output, not even an empty line). We signal this via
        // arithmetic_nonfatal_error; the caller (expand_command_words)
        // checks the flag and returns ExpansionFailure to skip the command.
        if self.shell_state.arithmetic_nonfatal_error.get() {
            // Keep the flag set so expand_command_words can detect it and
            // return ExpansionFailure(1) to skip the entire command.
            return Vec::new();
        }
        self.shell_state
            .arithmetic_nonfatal_error
            .set(saved_nonfatal);
        // Apply side-effect writes from arithmetic evaluation in array
        // subscripts (e.g. `count++` in `${arr[$((count++))]}`).
        self.apply_pending_subscript_writes();
        // GNU does not apply quote removal to parameter-expansion results:
        // quotes in an expanded value are literal data, not syntax. Calling
        // remove_shell_quotes here dropped a trailing quote such as the x'
        // produced by a braced pattern substitution (foo%*'a'* with foo=x'a'y)
        // under set -o posix. Only the original lexer tokens get quote removal.
        if cmd
            .array_element_assignments
            .iter()
            .any(|assignment| assignment.word_index == Some(index))
        {
            let raw_quoted_value = raw
                .and_then(|raw| raw.split_once('=').map(|(_, value)| value))
                .and_then(|value| {
                    value
                        .strip_prefix('\"')
                        .and_then(|value| value.strip_suffix('\"'))
                })
                .is_some();
            if raw_quoted_value {
                // The value must be the cooked token text: the lexer tags
                // data quotes inside `"..."` with \x17/\x18, while the raw
                // text would feed live quote syntax to the embedded
                // parameter walker — `a[k]="a'b"` stored `ab`
                // (expand_embedded_parameters dequotes `'` as syntax).
                let assignment = cmd
                    .array_element_assignments
                    .iter()
                    .find(|assignment| assignment.word_index == Some(index));
                if let Some(assignment) = assignment {
                    // The LHS comes from the recorded subscript, not the
                    // expanded word: a quoted `]` inside the subscript
                    // (`a["a]a"]="v"`) survives expansion as data and would
                    // re-split the word at the wrong `]`/`=` (GNU
                    // expand_subscript_string, subst.c:11063 — the subscript
                    // is expanded once, verbatim).
                    let name = assignment.name.as_str();
                    let raw_subscript = assignment.subscript_metadata.raw.as_str();
                    let associative = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name)
                        || self.is_assoc_parameter_array(name);
                    if associative {
                        // Assignment entry: decoded `$'...'` backslashes are
                        // CTLESC-quoted data in GNU and survive the pass
                        // (expand_assignment_subscript_string; issue #734).
                        let key = self.expand_assignment_subscript_string(raw_subscript);
                        let value = self.expand_quoted_parameter_word(assignment.value.as_str());
                        return vec![format!(
                            "{name}[{}]{}{value}",
                            crate::executor::arithmetic::encode_arithmetic_assoc_key(&key),
                            assignment.operator
                        )];
                    }
                }
                if let Some((left, _)) = expanded.split_once('=') {
                    let cooked = assignment
                        .map(|assignment| assignment.value.as_str())
                        .unwrap_or_default();
                    return vec![format!(
                        "{left}={}",
                        self.expand_quoted_parameter_word(cooked)
                    )];
                }
            }
            // An array-element assignment word is never field-split. GNU
            // parse.y marks `name[subscript]=value` as an assignment word
            // (general.c:480), expands the subscript with
            // expand_subscript_string and the value as an assignment RHS —
            // neither pass performs field splitting. The expanded word is
            // already a single string, so return it verbatim. Without this a
            // subscript value carrying IFS whitespace (`k='a b'; A[$k]=1`, or a
            // literal `$()` key after the single-quote fix) is split into
            // several fields and the assignment is lost to a bogus command
            // lookup (quotearray.tests `a[$key]=42`).
            if let Some(prepared) = cmd
                .array_element_assignments
                .iter()
                .find(|assignment| assignment.word_index == Some(index))
                .and_then(|assignment| self.prepare_array_element_assignment_word(assignment))
            {
                return vec![prepared];
            }
            return vec![strip_ifs_protection_markers(&expanded).into_owned()];
        }
        if assignment_builtin_receives_assignment_word(cmd, index, word) {
            return vec![strip_ifs_protection_markers(&expanded).into_owned()];
        }
        // An unquoted ${arr[@]@K}/${arr[@]@Q} word needs no special path:
        // the generic `expanded` text already carries the transform result
        // and splits through field_split_values_with_ifs below, matching
        // GNU's quote_escapes+field-split pipeline (subst.c:8705).
        // GNU subst.c:12026-12048 (expand_word_internal end-of-word): a
        // word whose whole expansion is null survives as one empty field
        // only under had_quoted_null or PARTIALLY_QUOTED state — an
        // UNQUOTED word (or quoted_dollar_at) discards. Quoting bytes
        // inside the word's own `${...}`/`$(...)` are inner syntax, so a
        // QUOTED_NULL_MARKER produced by `${v=''}` does not anchor the
        // OUTER field: strip bare markers before the empty/split verdicts
        // when the word itself is unquoted (`[[` operands skip field
        // semantics entirely — the `[[` guard in removes_unquoted_null_word
        // keeps its own rule).
        let word_is_unquoted = !cmd.words.first().is_some_and(|word| word == "[[")
            && !raw_word_is_partially_quoted(raw);
        let expanded = if word_is_unquoted {
            crate::executor::markers::restore_bare_sentinel_cow(
                &expanded,
                crate::executor::markers::QUOTED_NULL_MARKER,
                "",
            )
        } else {
            std::borrow::Cow::Borrowed(expanded.as_str())
        };
        let expanded = expanded.as_ref();
        if expanded.is_empty() {
            // GNU subst.c:11497-11510 (expand_word_internal, case '~'):
            // a tilde prefix that resolves (even to "") jumps to
            // add_quoted_string -> quote_string("") -> CTLNUL (subst.c:4780),
            // so `~` with a set-but-empty $HOME produces one empty field (`""`),
            // never zero fields (`HOME=; cd ~` -> `cd: null directory`,
            // `HOME=; pushd ~` -> `pushd: null directory`, `HOME=; pushd -n ~`
            // pushes `""`).
            let tilde_expanded_to_empty = !word_to_expand.starts_with(STORAGE_WORD_PREFIX)
                && !word_to_expand.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
                && crate::expand::tilde::tilde::expand_word_prefix(
                    word_to_expand,
                    &self.shell_state.env_vars,
                )
                .is_some_and(|value| value.is_empty());
            if cmd.words.first().is_some_and(|word| word == "[[")
                || tilde_expanded_to_empty
                || (!word_is_unquoted && self.empty_expanded_word_keeps_field(cmd, index, raw))
            {
                vec![String::new()]
            } else {
                Vec::new()
            }
        } else if raw_word_contains_process_substitution(raw)
            && expanded_word_has_process_substitution(&expanded)
        {
            vec![strip_ifs_protection_markers(&expanded).into_owned()]
        } else if let Some(values) = self.field_split_word_with_quoted_empty_suffix(raw, &expanded)
        {
            values
        } else if self.splits_unquoted_expanded_word(
            cmd,
            index,
            &decode_command_substitution_payload_cow(&expanded),
        ) {
            // Command-substitution output arrives payload-protected (control
            // bytes such as \n ride U+E319<hex>; sentinel payloads, rubash#840).
            // Field splitting must see the real IFS bytes — GNU subst.c splits the
            // expanded word before any of this protection is undone — so
            // decode here for the split decision and the split itself. The
            // no-split path keeps the protected form and decodes later.
            // Borrowed when the word carries no payload (the common
            // loop-operand case): the owned decode below only runs for
            // real substitution output.
            let decoded = decode_command_substitution_payload_cow(&expanded);
            // GNU field-splits the expanded value without interpreting its
            // backslashes: a value like a\ b keeps the backslash in the
            // field and still splits on the space (a\ + b), whereas
            // field_split_escaped_ifs read it as an escaped separator and
            // stripped the backslash (a + b). Escaping belongs to the lexer,
            // not to parameter-expansion results. ANSI_C_IFS_GUARD marks
            // decoded `$'...'` blanks — convert to IFS_GLUE so the splitter
            // treats them as literal field data (rubash#379).
            // E400-aware: user U+E401 (E400 E401) is data, not a guard
            // (rubash#735).
            let decoded = crate::executor::markers::ansi_c_ifs_guard_to_ifs_glue(&decoded);
            field_split_values_with_ifs(
                &decoded,
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            )
        } else {
            vec![strip_ifs_protection_markers(&expanded).into_owned()]
        }
    }

    /// expand_command_word tail for a word whose expansion came back
    /// EMPTY — the GNU subst.c:12026-12052 keep/discard decision, decided
    /// on the raw word text by raw_empty_word_keeps_field (quoted_dollar_at
    /// / had_quoted_null / PARTIALLY_QUOTED). Synthetic words without raw
    /// metadata fall back to the cooked-word null-removal rule.
    fn empty_expanded_word_keeps_field(
        &self,
        cmd: &CommandNode,
        index: usize,
        raw: Option<&str>,
    ) -> bool {
        let raw = raw.or_else(|| {
            cmd.word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str())
        });
        match raw {
            Some(raw) => raw_empty_word_keeps_field(raw, self),
            None => !self.removes_unquoted_null_word(cmd, index),
        }
    }

    fn field_split_word_with_quoted_empty_suffix(
        &self,
        raw: Option<&str>,
        expanded: &str,
    ) -> Option<Vec<String>> {
        let raw = raw?;
        if !raw_has_quoted_empty_suffix(raw) || !expanded_ends_with_ifs_separator(expanded, self) {
            return None;
        }

        let mut values = self.field_split_values(expanded);
        values.push(String::new());
        Some(values)
    }

    /// GNU parameter_brace_expand operand resolution for `name[@]`/`name[*]`
    /// and the positional `@`/`*`: the element list plus whether it is the
    /// per-element (`@`) form. Assoc arrays iterate in hash-slot order like
    /// join_array_parameter_values.
    pub(in crate::executor) fn braced_operator_list_values(
        &self,
        var_name: &str,
    ) -> Option<(Vec<String>, bool)> {
        if var_name == "@" {
            return Some((self.shell_state.positional_window_cloned(), true));
        }
        if var_name == "*" {
            return Some((self.shell_state.positional_window_cloned(), false));
        }
        let (base, is_at) = var_name
            .strip_suffix("[@]")
            .map(|base| (base, true))
            .or_else(|| var_name.strip_suffix("[*]").map(|base| (base, false)))?;
        let storage = self.parameter_array_storage(base)?;
        let values = if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base) {
            assoc_hash_ordered_values(&storage, assoc_nbuckets(&self.shell_state.env_vars, base))
        } else if self.parameter_is_array_variable(base) {
            array_values(&storage)
        } else {
            // Scalar base: one element, the whole string (rubash#755).
            vec![shell_safe_value(&storage)]
        };
        Some((
            values
                .into_iter()
                .map(normalize_array_expanded_value)
                .collect(),
            is_at,
        ))
    }

    pub(in crate::executor) fn braced_alternate_word_values(
        &mut self,
        word: &str,
        raw: Option<&str>,
    ) -> Option<Vec<String>> {
        let was_quoted = word.starts_with(STORAGE_WORD_PREFIX);
        let word = word.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(word);
        let Some(rest) = word.strip_prefix("${") else {
            return None;
        };
        // GNU parse.y's dolbrace state machine (POSIX mode, Austin Group
        // Interp 221) treats a single quote inside a double-quoted ${...}
        // as literal text, so the first `}` closes the expansion:
        // "${IFS+'}'z}" is the word `'` plus trailing text `'z}`. The
        // unconditional strip_suffix('}') below would pair the LAST `}` and
        // misread the alternate as `'}'z` (posixexp2). In that context the
        // brace must be matched with the quoting-aware scanner, and a word
        // whose match is not the final character is not a whole-word
        // ${op...} at all.
        let posix_dq = was_quoted && self.posix_mode_enabled();
        let name = if posix_dq {
            let end = matching_parameter_brace_in_context(rest, true, true)?;
            if end + 1 != rest.len() {
                return None;
            }
            &rest[..end]
        } else {
            if !braced_parameter_spans_whole_word(word) {
                return None;
            }
            rest.strip_suffix('}')?
        };

        // GNU subst.c:9777-9917 — same dispatch-order repair as
        // `quoted_braced_alternate_positional_at_values` (rubash#3022):
        // a body whose name head is immediately followed by `/` is a
        // pattern substitution, never an operator alternate. The splits
        // below would re-read the pattern/replacement text as a
        // parameter name and `parameter_operator_value` would evaluate
        // it (`${foo/[/]-$@}`: the `-` in `]-` splits off `foo/[/]`).
        if parse_parameter_replacement(name).is_some() {
            return None;
        }

        // `+`/`:+` use the word when the parameter is set (non-empty for
        // `:+`); `-`/`:-` use the word when it is unset (or empty for `:-`).
        // `$@`/`$*` inside the word must expand to their own field boundaries
        // (subst.c param_expand), which the String-based path cannot express,
        // so only those fragments are routed through the re-expansion path.
        // GNU subst.c:780 string_extract(SX_VARNAME) terminates the name at
        // the first operator character OUTSIDE a `[...]` subscript —
        // skipsubscript (subst.c:816 -> skip_matched_pair subst.c:2086)
        // consumes the whole bracketed span first, so an operator character
        // inside a subscript (`${map["a-b c"]}`) is part of the key, never a
        // `:-`/`-` operator. The naive split_once below split at the first
        // `-` of a quoted subscript key and turned the lookup into
        // `${map[a]-b c]}` (unset-default on a truncated key).
        let (var_name, alternate, use_when_set, require_non_empty, narrow) =
            if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(name, ":+")
            {
                (var_name, alternate, true, true, false)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(name, '+')
            {
                (var_name, alternate, true, false, false)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(name, ":-")
            {
                (var_name, alternate, false, true, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(name, '-')
            {
                (var_name, alternate, false, false, true)
            } else {
                return None;
            };

        // GNU parameter_brace_expand (subst.c:9850-9960): for a list-valued
        // operand — a[@], a[*], @, * — the "value used when set" of `-`/`:-`
        // is the element list itself: [@]/@ yields one word per element
        // (array22.sub: all-empty elements stay <><> instead of collapsing
        // into " "), while [*]/* yields the single IFS[0]-joined word whose
        // emptiness `:-` then tests. The scalar path joins [@] with spaces
        // and cannot express the multi-word result, so list operands
        // intercept here before the narrow gate.
        let mut list_is_null_or_unset = false;
        if !use_when_set {
            if let Some((values, is_at)) = self.braced_operator_list_values(var_name) {
                // GNU subst.c:9990-9993 + 10132: the `:-` null test applies
                // to the operand's string form — string_list_dollar_at joins
                // [@]/@ with " " while string_list_dollar_star joins [*]/*
                // with IFS[0] — so `a[1]=` alone makes ${a[@]:-y} yield `y`
                // while `a[0]= a[1]=` expands to two empty words, and under
                // IFS='' `${A[*]:-X}` of A=('' '') yields `X` (array22.sub).
                // `-` only tests whether the list is non-empty.
                let separator = if is_at {
                    " ".to_string()
                } else {
                    self.ifs_first_char_separator()
                };
                let joined = values.join(&separator);
                let null = joined.is_empty();
                // rubash#1598: these values are the FINAL fields of the
                // word, so an UNQUOTED site still owes them GNU's
                // post-expansion field splitting (subst.c
                // expand_word_internal -> list_string / field splitting
                // of the unquoted result): each [@] element re-splits on
                // IFS and empty results vanish, and the [*] joined
                // string splits as one string. The plain `${a[@]}`
                // path (array_at_word_values) already applies
                // field_split_array_values_with_ifs for exactly this;
                // the operator path skipped it and froze the element
                // boundaries. A quoted site keeps the elements verbatim.
                let split_if_unquoted = |values: Vec<String>| {
                    if was_quoted {
                        values
                    } else {
                        field_split_array_values_with_ifs(
                            values,
                            self.shell_state.env_vars.get("IFS").map(String::as_str),
                        )
                    }
                };
                if is_at {
                    if !values.is_empty() && !(require_non_empty && null) {
                        return Some(split_if_unquoted(values));
                    }
                } else if !null || (!require_non_empty && !values.is_empty()) {
                    return Some(split_if_unquoted(vec![joined]));
                }
                // unset, or empty under `:-`: the alternate word is used.
                // The scalar parameter_operator_value below cannot see a
                // null-but-set list (${A[*]:-X} under IFS='' joins to ""),
                // so force the alternate branch here.
                list_is_null_or_unset = true;
            }
        }

        let whole_array_alternate = alternate
            .strip_prefix("${")
            .and_then(|a| a.strip_suffix('}'))
            .is_some_and(|inner| inner.ends_with("[*]") || inner.ends_with("[@]"));
        if narrow
            && !whole_array_alternate
            && !alternate.contains("$@")
            && !alternate.contains("$*")
            && !alternate.contains("${*")
            && !alternate.contains("${@")
            && !alternate.contains('"')
            && !alternate.contains('\'')
            && !parameter_word_has_escaped_whitespace(alternate)
        {
            return None;
        }

        let value = self.parameter_operator_value(var_name);
        let word_used = if use_when_set {
            value.is_some() && (!require_non_empty || !value.unwrap_or_default().is_empty())
        } else {
            list_is_null_or_unset
                || value.is_none()
                || (require_non_empty && value.unwrap_or_default().is_empty())
        };
        if !word_used {
            return None;
        }

        // A double-quoted outer word quotes its alternate text: GNU expands
        // `${1+  $@  }` with the surrounding double-quote context intact
        // (subst.c param_expand passes `quoted` down to the alternate word),
        // so the affix spaces are quote-protected and the $@ still produces
        // one word per parameter. Re-lex the fragment inside synthetic double
        // quotes so the raw-level quoted-$@ path can split it. Fragments that
        // already carry their own quotes keep today's path.
        let outer_double_quoted = raw
            .filter(|raw| raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"'))
            .is_some();
        let fragment_quoted = alternate.starts_with('"') && alternate.ends_with('"');
        if outer_double_quoted
            && !fragment_quoted
            && (alternate.contains("$@")
                || alternate.contains("${@")
                // rubash#1993: `$*` in the alternate of a double-quoted
                // ${param+word} carries the same quoted context — GNU
                // joins it with IFS[0] into the ONE field the affixes
                // glue to (`"${1+  $*  }"` is `  a b  c  ` for
                // `set -- "a b" '' c` with IFS unset), it does not
                // field-split into one word per parameter. The prefix
                // (not the exact `${*}`) admits modified forms too:
                // `"${var-${*:1}}"` / `"${var-${*#}}"` are `$*`-family
                // words whose quoted result joins on IFS[0]
                // (param_expand passes `quoted` into the alternate,
                // subst.c:7840-7860; star9 L45).
                || alternate.contains("$*")
                || alternate.contains("${*"))
        {
            // GNU subst.c:12026-12035 (expand_word_internal): the enclosing
            // double-quoted ${...} retains one empty field when the used
            // alternate expands to zero words (`"${foo-$@}"` with no
            // positional parameters yields `argv[1] = <>`, not zero args).
            // The fragment expands with outer_double_quoted=true: whitespace
            // stays literal, list elements stay protected, and literal
            // non-whitespace IFS bytes still delimit (subst.c:11950-11980) —
            // no synthetic `"..."` wrap, which would wrongly protect the
            // affixes' IFS chars as quoted text.
            let values = self.expand_alternate_word_fragment(alternate, true);
            return Some(if values.is_empty() {
                vec![String::new()]
            } else {
                values
            });
        }

        // Posix interp 888 (subst.c string_list_pos_params:3047-3072): the
        // word of ${param-OPword} expands $@/$* in assignment-RHS style.
        // An unquoted $* with a set-empty IFS joins with a space and splits
        // on the join spaces (W_SPLITSPACE, subst.c:10202-10207) — the
        // dollar_star path below concatenates the positionals instead
        // (posixexp3 `${var-$*}` IFS=). An unquoted $@ with a non-null IFS
        // joins with spaces (string_list_dollar_at:2951-2955; param_expand
        // sets PF_ASSIGNRHS for special parameters, subst.c:7840-7860) and
        // the joined value then field-splits per the ambient IFS, so
        // ${var-$@} under IFS=: stays one word (posixexp4's "inconsistent"
        // line). A null IFS leaves $@ on the per-parameter path below,
        // which already matches GNU.
        if !outer_double_quoted && matches!(alternate, "$@" | "${@}" | "$*" | "${*}") {
            if self.shell_state.positional_window().is_empty() {
                return Some(Vec::new());
            }
            match self.shell_state.env_vars.get("IFS").map(String::as_str) {
                Some("") => {
                    if alternate == "$*" || alternate == "${*}" {
                        // subst.c param_expand routes the operator word
                        // through expand_string_for_rhs -> W_SPLITSPACE over
                        // escaped elements: one preserved word per positional
                        // (exp9.sub `${var-$*}` with `set -- abc 'def ghi' jkl`).
                        // rubash#1993: the split runs on the JOIN spaces, so
                        // an entirely-empty positional contributes no word
                        // (measured GNU 5.3.20: `${var-$*}` with
                        // `set -- "a b" '' c` and IFS= yields [a b][c], not
                        // [a b][][c]) — the verbatim window kept it.
                        return Some(
                            self.shell_state
                                .positional_window_cloned()
                                .into_iter()
                                .filter(|value| !value.is_empty())
                                .collect(),
                        );
                    }
                }
                Some(ifs) => {
                    if alternate == "$@" || alternate == "${@}" {
                        let joined = self.shell_state.positional_window().join(" ");
                        return Some(field_split_values_with_ifs(&joined, Some(ifs)));
                    }
                }
                None => {}
            }
        }
        // GNU subst.c param_expand: the alternate word of ${param-OPword}
        // expands $@/$* with PF_ASSIGNRHS. For modified forms like ${@/} or
        // ${*,,}, a non-null IFS joins the positionals first (space for $@,
        // IFS[0] for $*), applies the modification to the joined string, then
        // field-splits per the ambient IFS (string_list_dollar_at /
        // string_list_dollar_star with PF_ASSIGNRHS, subst.c:7840-7860). A
        // null IFS leaves $@ on the per-parameter path (the re-parse path
        // below), which already matches GNU.
        if !outer_double_quoted
            && !self.shell_state.positional_window().is_empty()
            && (alternate.starts_with("${@") || alternate.starts_with("${*"))
            && alternate.ends_with('}')
        {
            if let Some(ifs) = self.shell_state.env_vars.get("IFS").map(String::as_str) {
                if !ifs.is_empty() {
                    let inner = &alternate[2..alternate.len() - 1];
                    let separator = if inner.starts_with('*') {
                        self.ifs_first_char_separator()
                    } else {
                        " ".to_string()
                    };
                    let joined = self.shell_state.positional_window().join(&separator);
                    // Temporarily collapse the window to the single joined
                    // word for the recursive expansion, then restore the
                    // full backing storage AND offset (disjoint field
                    // borrows so the outstanding `ifs` env borrow stays
                    // live, as before).
                    let saved = std::mem::take(&mut self.shell_state.positional_params);
                    let saved_offset =
                        std::mem::replace(&mut self.shell_state.positional_offset, 0);
                    self.shell_state.positional_params = vec![joined];
                    let values = self.quoted_positional_at_word_values(alternate, None);
                    self.shell_state.positional_params = saved;
                    self.shell_state.positional_offset = saved_offset;
                    if let Some(values) = values {
                        let result: Vec<String> = values
                            .into_iter()
                            .flat_map(|value| field_split_values_with_ifs(&value, Some(ifs)))
                            .collect();
                        return Some(result);
                    }
                }
            }
        }
        // GNU param_expand routes the operator word through
        // expand_string_for_rhs with PF_ASSIGNRHS: an array alternate
        // `${name[*]}`/`${name[@]}` joins via string_list_dollar_star /
        // string_list_dollar_at (IFS[0] for [*], space for [@]) and then
        // field-splits per the ambient IFS; a set-empty IFS leaves the
        // element list per-word (array24.sub: ${var-${A[*]}} under
        // IFS='' yields abc / def ghi / jkl, not the concatenated
        // "abcdef ghijkl").
        if !outer_double_quoted && whole_array_alternate {
            let inner = &alternate[2..alternate.len() - 1];
            let base = &inner[..inner.len() - 3];
            if let Some(storage) = self.parameter_array_storage(base) {
                let values: Vec<String> =
                    if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base) {
                        assoc_hash_ordered_values(
                            &storage,
                            assoc_nbuckets(&self.shell_state.env_vars, base),
                        )
                    } else {
                        array_values(&storage)
                    }
                    .into_iter()
                    .map(normalize_array_expanded_value)
                    .collect();
                if values.is_empty() {
                    return Some(Vec::new());
                }
                match self.shell_state.env_vars.get("IFS").map(String::as_str) {
                    Some("") => return Some(values),
                    ifs => {
                        let separator = if inner.ends_with("[*]") {
                            self.ifs_first_char_separator()
                        } else {
                            " ".to_string()
                        };
                        return Some(field_split_values_with_ifs(&values.join(&separator), ifs));
                    }
                }
            }
        }
        let positional_at = alternate.contains("$@")
            || alternate.contains("${@")
            || alternate.contains("$*")
            || alternate.contains("${*")
            // A braced `[@]` list reference in the alternate (`"${a[@]}"`,
            // `pre"${a[@]}"post`, `${x+"${a[@]}"}`) is a multi-word rhs in
            // BOTH outer contexts: GNU parameter_brace_expand_rhs
            // (subst.c:8023-8027) sets *qdollaratp when the rhs expansion
            // returns a word list, so even a fully-quoted
            // `"${a[@]+"${a[@]}"}"` keeps one field per array member and the
            // unquoted guard re-splits the same boundaries (rubash#147,
            // bash_completion's set -u array-guard idiom). The String path
            // joins the members with a space and quote-protects it, which
            // collapses the list to one word. Route the class to the
            // re-parse path, which expands `"${name[@]}"` through the real
            // per-element word machinery (array_at_word_values); a literal
            // `[@]` that is not a reference only costs the re-parse.
            || alternate_contains_braced_at_list_reference(alternate);
        let posix_literal_quotes = self.posix_mode_enabled()
            && alternate.starts_with("\"")
            && alternate.ends_with("\"")
            && alternate.len() >= 2;
        // Fragments without $@/$* do not need the re-parse path, and the
        // lexer strips quotes while building word tokens, so a re-parsed
        // fragment loses the quoted/unquoted whitespace distinction
        // (posixexp2 29: the IFS alternate must yield fields `abx{ {{`
        // and `{}b`). The String path decodes quotes first and marks
        // quoted whitespace, keeping the boundary intact. It is
        // restricted to whitespace IFS: the whitespace sentinel only
        // protects space/tab/newline, and a non-whitespace IFS character
        // inside a quoted region must not split (GNU keeps a quoted
        // `a:b` whole under IFS=:), so those fragments stay on the
        // quote-aware re-parse path.
        let ifs_all_whitespace = self
            .shell_state
            .env_vars
            .get("IFS")
            .map(|ifs| ifs.chars().all(|ch| matches!(ch, ' ' | '\t' | '\n')))
            .unwrap_or(true);
        if !positional_at && !posix_literal_quotes && ifs_all_whitespace {
            // GNU param_expand passes the enclosing `quoted` down to the
            // alternate word (subst.c:7840-7860): inside "${var-word}" the
            // alternate expands in double-quote context — `"` toggles
            // quoting and `'` is literal data ("${dbg-'"'hey}" -> ''hey,
            // array6.sub:26). The unquoted path would treat `'` as an sq
            // opener instead.
            let expanded = if outer_double_quoted {
                // rubash#3088: the walk must NOT restore expansion-result
                // backslashes before the operator-result unescape below —
                // it would fold them as source escapes (subst.c:4773
                // quote_string CTLESC-protects expansion results; subst.c:4807
                // dequote_string strips only CTLESC). The walk defers both
                // carriers; restore them after the pass.
                crate::executor::parameter_words::restore_deferred_operator_backslashes(
                    &crate::executor::parameter_words::unescape_parameter_operator_result(
                        &self.expand_embedded_parameters_mut_with_context_no_restore(
                            &crate::executor::parameter_words::decode_double_quotes_in_quoted_parameter_word(
                                alternate,
                                self.posix_mode_enabled(),
                                false,
                            ),
                            SubstitutionQuoteContext::DoubleQuoted,
                        ),
                        SubstitutionQuoteContext::DoubleQuoted,
                        self.shell_state.env_vars.get("IFS").map(String::as_str),
                    ),
                )
            } else {
                self.expand_alternate_parameter_word(alternate)
            };
            // Quoted-empty spans in the alternate carry the quoted-null
            // marker: the splitter keeps each marker-only field as an empty
            // argument (quote2.sub: ${x:+"$e" "$e"} -> two empty args,
            // subst.c list_string:3181-3186 QUOTED_NULL branch). Bare
            // carriers only: a typed `$'\uE002'` is E400-escaped user data
            // and takes the ordinary split path (rubash#2882).
            if crate::executor::markers::contains_bare_sentinel(
                &expanded,
                crate::executor::embedded_mutations::QUOTED_NULL_MARKER,
            ) {
                return Some(field_split_values_with_quoted_nulls(
                    &expanded,
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                ));
            }
            // A fully quoted empty alternate (foo:-quote-quote) or a tilde
            // alternate that expands to "" (HOME=; ${v:-~}) is a quoted null:
            // GNU yields one empty field, not zero (subst.c W_HASQUOTEDNULL /
            // subst.c:11509 add_quoted_string -> quote_string("") -> CTLNUL).
            if expanded.is_empty()
                && (alternate.contains(['"', '\''])
                    || (!outer_double_quoted
                        && crate::expand::tilde::tilde::expand_word_prefix(
                            alternate,
                            &self.shell_state.env_vars,
                        )
                        .is_some_and(|value| value.is_empty())))
            {
                return Some(vec![String::new()]);
            }
            return Some(self.field_split_values(&expanded));
        }
        // Same quoted-null retention as the `$@` branch above: a fully
        // double-quoted `${...}` keeps one empty field when the used
        // alternate expands to zero words (`"${foo-"$@"}"`, `"${foo:-${@}}"`,
        // `"${foo-$@$@}"` with no positional parameters).
        let values = self.expand_alternate_word_fragment(alternate, outer_double_quoted);
        if outer_double_quoted && values.is_empty() {
            return Some(vec![String::new()]);
        }
        Some(values)
    }

    // Fully double-quoted `${op...$@...}` words (e.g. `"${1+  $@  }"`) carry
    // the \x1d marker, so braced_alternate_word_values skips them, but GNU
    // still expands their alternate with quoted-$@ word-boundary semantics
    // (subst.c param_expand keeps `quoted` set for the alternate word). The
    // alternate is expanded here as the body of a double-quoted span: affix
    // text attaches to the first/last positional word, one word per
    // parameter. Returning None leaves every other form on its existing path.
    pub(in crate::executor) fn quoted_braced_alternate_positional_at_values(
        &mut self,
        word: &str,
    ) -> Option<Vec<String>> {
        let braced = word.strip_prefix(STORAGE_WORD_PREFIX)?;
        if !braced.starts_with("${") || !braced.ends_with('}') {
            return None;
        }
        if !braced_parameter_spans_whole_word(braced) {
            return None;
        }
        let inner = &braced[2..braced.len() - 1];
        // GNU subst.c:9777-9917 — a body whose name head is immediately
        // followed by `/` is a pattern substitution, never an operator
        // alternate: the operator splits below would re-read the
        // pattern/replacement text as a parameter name (`${foo/[/]-}`
        // splits at the `-` in `]-` and evaluates the `/` subscript
        // arithmetically; `"${foo/bar-$@}"` whole-word returns the
        // positional list instead of the patsub result — rubash#3022).
        // Return None so the word falls through to the normal quoted
        // expansion path, which claims the replacement arm first.
        if parse_parameter_replacement(inner).is_some() {
            return None;
        }
        // GNU param_expand reads the operator only at the top level of the
        // `${}` body: `+`/`-`/`:` inside `[...]` belong to the array
        // subscript (`${a[i++]:-x}` has no `-` operator). A naive split_once
        // cuts the subscript in half (`a[$((i`) and then evaluates the
        // malformed expression.
        let (var_name, alternate, use_when_set, require_non_empty) =
            if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(inner, ":+")
            {
                (var_name, alternate, true, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(inner, '+')
            {
                (var_name, alternate, true, false)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(inner, ":-")
            {
                (var_name, alternate, false, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(inner, '-')
            {
                (var_name, alternate, false, false)
            } else {
                return None;
            };

        let value = self.parameter_operator_value(var_name);
        self.apply_pending_subscript_writes();
        let word_used = if use_when_set {
            value.is_some() && (!require_non_empty || !value.unwrap_or_default().is_empty())
        } else {
            value.is_none() || (require_non_empty && value.unwrap_or_default().is_empty())
        };

        // GNU subst.c param_expand: when the parameter itself is $@ or $*
        // and it is set, the `-`/`:-` operator just uses the parameter's
        // value (TEMP), which carries W_DOLLARAT for $@. In double quotes
        // that means one field per positional parameter (like `"$@"`),
        // and $* joins with IFS[0] into one field (like `"$*"`). The
        // String-based operator path collapses these to a single joined
        // field, so intercept here and return the per-parameter fields.
        if !word_used && var_name == "@" {
            return Some(self.shell_state.positional_window_cloned());
        }
        if !word_used && var_name == "*" {
            return Some(vec![self
                .shell_state
                .positional_window()
                .join(&self.ifs_first_char_separator())]);
        }

        if !word_used {
            // A `[@]`-subscripted list operand that is unset or empty leaves
            // temp NULL (arrayfunc.c:1517-1533 array_value_internal returns
            // NULL for an unset variable and for an empty element list)
            // while chk_atstar — called before the operator switch
            // (subst.c:10119-10128) — has already set quoted_dollar_at for
            // the `[@]` reference under double quotes (subst.c:7635-7639).
            // The `+` arm's not-used branch then leaves the word NULL
            // (subst.c:10386-10420), and an empty expansion in a
            // quoted_dollar_at word is discarded whole (subst.c:12036-12048):
            // ZERO words, exactly like `"$@"` with no positional parameters.
            // A scalar cell is NOT empty — GNU reads value_cell as a
            // one-element list (arrayfunc.c:1535-1539), so `"${s[@]:+y}"`
            // with s=abc keeps using the alternate — and all-empty elements
            // (a=("" "")) are not empty either: their string_list_dollar_at
            // value is non-null and `:+` uses the alternate (array22.sub).
            // `[*]` never sets quoted_dollar_at under double quotes
            // (subst.c:7641-7646 requires quoted == 0), so it keeps the
            // one-empty-word quoted-null result of the existing paths.
            if let Some(base) = var_name.strip_suffix("[@]") {
                if is_shell_name(base) {
                    let empty_list = match self.braced_operator_list_values(var_name) {
                        Some((values, _)) => values.is_empty(),
                        None => {
                            // No array storage: unset, or a scalar/dynamic
                            // cell that answers by name. Only a variable
                            // with neither storage nor cell is truly unset.
                            self.shell_variable_value(base).is_none()
                                && self
                                    .dynamic_stack_array_values(base)
                                    .map_or(true, |values| values.is_empty())
                        }
                    };
                    if empty_list {
                        return Some(Vec::new());
                    }
                }
            }
            // Alternate unused: quoted-empty/quoted-null handling belongs to
            // the existing paths, which already match GNU for those forms.
            return None;
        }

        // The alternate is used. Only the alternate words that contain
        // $@/$* need the per-parameter re-expansion path; others fall back
        // to the String-based operator path.
        if !inner.contains("$@")
            && !inner.contains("${@")
            && !inner.contains("$*")
            && !inner.contains("${*")
        {
            return None;
        }

        // GNU string_list_pos_params (subst.c:3035-3040): a quoted `$*` joins
        // the positionals with IFS[0] into ONE word (concatenation when IFS
        // is set empty). The outer double quotes carry into the operator
        // word, so `"${var-$*}"` never field-splits (exp9.sub `${var-$*}`
        // under IFS=':' stays `abc:def ghi:jkl`).
        if alternate == "$*" || alternate == "${*}" {
            return Some(vec![self
                .shell_state
                .positional_window()
                .join(&self.ifs_first_char_separator())]);
        }

        // The outer `"${...}"` quoting carries into the alternate word
        // (GNU param_expand passes `quoted` through). An alternate whose
        // own text produces a list expansion (an unquoted `$@`/`$*` /
        // `${name[@]}`, or a double-quoted piece holding one — the
        // *qdollaratp flag of parameter_brace_expand_rhs, subst.c:8023-
        // 8027) expands through the shared fragment emitter: its literal
        // IFS bytes still delimit on non-whitespace IFS while whitespace
        // stays literal and list elements stay protected
        // (subst.c:11950-11980, :12098-12160).
        if alternate_raw_has_list_expansion(alternate, true) {
            let values = self.expand_alternate_word_fragment(alternate, true);
            return Some(if values.is_empty() {
                vec![String::new()]
            } else {
                values
            });
        }
        // A list-less alternate that already carries its own quotes
        // (`"$@"` is still possible as literal text inside single quotes)
        // expands as the body of a double-quoted span: affix text attaches
        // to the first/last positional word, one word per parameter.
        let synthetic_raw = if alternate.starts_with('"') && alternate.ends_with('"') {
            alternate.to_string()
        } else {
            format!("\"{alternate}\"")
        };
        let values =
            self.quoted_positional_at_word_values_with_raw(alternate, Some(&synthetic_raw), None)?;
        // GNU subst.c:12026-12035: this word is \x1d-marked (fully
        // double-quoted), so a zero-field alternate still yields one empty
        // field (`"${foo-$@}"` with no positional parameters -> `argv[1] = <>`).
        if values.is_empty() {
            return Some(vec![String::new()]);
        }
        Some(values)
    }

    pub(in crate::executor) fn expand_alternate_word_fragment(
        &mut self,
        fragment: &str,
        outer_double_quoted: bool,
    ) -> Vec<String> {
        // In POSIX mode, quotes inside a double-quoted parameter expansion
        // word are literal for quote-state purposes. Preserve that context
        // when expanding an alternate fragment instead of reparsing it as an
        // independent command (which incorrectly suppresses $name in '...').
        // A fragment carrying a `$@`/`$*`-class list is exempt: its fields
        // are positional boundaries, not scalar text, so it must go through
        // the reparse path in every mode — the scalar shortcut joins the
        // list into one field (and leaks the whitespace-protection glue),
        // while GNU keeps one field per element for `${param+"$@"}` under
        // `set -o posix` exactly as in default mode (rubash#4441). The list
        // test is hierarchy-aware (`quoted_alternate_body_has_list`): a
        // `$@` nested inside a command substitution in the fragment
        // belongs to that sub-expansion, not to the fragment itself, so
        // `"${u-"$(printf '%s' "$@")"}"` stays on the shortcut and yields
        // the single field `AB` (GNU 5.3.20, both modes).
        if self.posix_mode_enabled()
            && fragment.starts_with('\"')
            && fragment.ends_with('\"')
            && fragment.len() >= 2
            && !quoted_alternate_body_has_list(&fragment[1..fragment.len() - 1])
            && !alternate_contains_braced_at_list_reference(fragment)
        {
            let inner = &fragment[1..fragment.len() - 1];
            return vec![self.expand_embedded_parameters_mut_with_context(
                inner,
                SubstitutionQuoteContext::DoubleQuoted,
            )];
        }
        let source = format!("__rubash_parameter_alternate__ {fragment}");
        let tokens = crate::lexer::tokenize(&source);
        let ast = crate::parser::parse(&tokens);
        let Some(cmd) = ast.commands.first() else {
            return Vec::new();
        };

        // GNU carries the whole alternate as ONE word: `${0+  "$@"  }` is a
        // single WORD_DESC whose rhs text is `  "$@"  `, so the whitespace
        // before/after/between the fragment's words is affix text that glues
        // to the boundary fields (subst.c:7840-7860 param_expand feeds the
        // rhs through the ordinary word machinery; expand_word_list_internal
        // then splits only unquoted-IFS-whitespace runs). Re-lexing the
        // fragment as a command drops exactly those separators: `  "$@"  `
        // tokenizes to a bare `"$@"`. Recover each separator as the source
        // gap between consecutive word raws, expand every word, then merge
        // fields across word boundaries — a separator character is a field
        // delimiter only when it is ambient-IFS whitespace (inside a
        // double-quoted outer word nothing splits).
        let mut raws: Vec<String> = Vec::new();
        for index in 1..cmd.words.len() {
            let raw = cmd
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str());
            raws.push(raw.unwrap_or_default().to_string());
        }

        let mut separators: Vec<String> = Vec::with_capacity(raws.len() + 1);
        let mut cursor = 0usize;
        let mut located = true;
        for raw in &raws {
            match fragment[cursor..].find(raw.as_str()) {
                Some(offset) => {
                    separators.push(fragment[cursor..cursor + offset].to_string());
                    cursor += offset + raw.len();
                }
                None => {
                    located = false;
                    break;
                }
            }
        }
        if !located {
            // Defensive fallback: a raw that does not appear verbatim in the
            // fragment keeps the pre-existing flat concatenation.
            return (1..cmd.words.len())
                .flat_map(|index| {
                    let raw = cmd.word_metadata.get(index).map(|m| m.raw.as_str());
                    self.expand_command_word(cmd, index, &cmd.words[index], raw)
                })
                .collect();
        }
        separators.push(fragment[cursor..].to_string());
        let ifs_owned = self.shell_state.env_vars.get("IFS").cloned();
        let ifs = ifs_owned.as_deref();
        // GNU expand_string_for_rhs expands the alternate under
        // W_EXPANDRHS|W_NOSPLIT2 (subst.c:4462-4501): literal IFS bytes
        // stay raw through expansion — add_ifs_character CTLESC-protects
        // an IFS char only outside the rhs modes (subst.c:11950-11980) —
        // so a literal `:` inside `x:"$@"` splits on IFS=: just like an
        // unquoted separator does. The per-word fields from
        // expand_command_word arrive dequoted with every protection
        // carrier stripped, so a field-level merge cannot see which bytes
        // may split. Re-segment each raw at its top-level quote toggles
        // instead: unquoted pieces split on every ambient IFS char,
        // quoted pieces stay whole, and unquoted list expansions follow
        // the string_list_pos_params PF_ASSIGNRHS join rules
        // (subst.c:7840-7860, :3020-3072). A fully double-quoted outer
        // word suppresses splitting unless the alternate produced a
        // dollar-at list (*qdollaratp, parameter_brace_expand_rhs
        // subst.c:8023-8027).
        // The deferred non-whitespace-IFS split of expand_word_internal
        // fires only when the word's expansion produced a `$@`-class list
        // (has_dollar_at; subst.c:12098-12160). Under an unquoted outer
        // word ordinary field splitting always applies, so literal IFS
        // chars delimit unconditionally; under a quoted outer without a
        // dollar_at the whole rhs is one field and the chars are literal
        // — including `'`s, which are ordinary characters inside the
        // enclosing `"${...}"` rather than quote openers.
        let emit_delims = !outer_double_quoted
            || raws
                .iter()
                .any(|raw| alternate_raw_has_dollar_at(raw, true));
        let ifs_chars = ifs.unwrap_or(" \t\n");
        // Word-level W_NOSPLIT2 rejoin (subst.c:12123-12148): under an
        // unquoted outer word, a set IFS that neither is empty nor starts
        // with ' ', an expansion producing an unquoted `$@`-class list
        // (has_dollar_at without quoted_dollar_at) makes the WHOLE word
        // split on the IFS chars and rejoin with ' ' — one field. A
        // `"$@"` (quoted_dollar_at) or a `$*`/`[*]`-only rhs take the
        // ordinary deferred split instead, and a ` ` or empty IFS head
        // falls through to the caller's regular split.
        if !outer_double_quoted && !ifs_chars.is_empty() && !ifs_chars.starts_with(' ') {
            let has_quoted_at = raws.iter().any(|raw| {
                segment_alternate_raw(raw, false)
                    .iter()
                    .any(|piece| match piece {
                        AlternatePiece::Quoted(text) => {
                            text.starts_with('"')
                                && text.len() >= 2
                                && unquoted_alternate_text_has_dollar_at(
                                    &text[1..text.len() - 1],
                                    true,
                                )
                        }
                        _ => false,
                    })
            });
            let has_unquoted_at = raws.iter().any(|raw| {
                segment_alternate_raw(raw, false)
                    .iter()
                    .any(|piece| match piece {
                        AlternatePiece::Unquoted(text) => {
                            unquoted_alternate_text_has_dollar_at(text, false)
                        }
                        _ => false,
                    })
            });
            if has_unquoted_at && !has_quoted_at {
                return vec![self.fuse_alternate_word_fields(&raws, &separators, ifs_chars)];
            }
        }
        let mut emits = Vec::new();
        Self::emit_alternate_separator(
            &separators[0],
            ifs_chars,
            outer_double_quoted,
            emit_delims,
            &mut emits,
        );
        for (index, raw) in raws.iter().enumerate() {
            self.emit_alternate_fragment_word(
                raw,
                ifs,
                outer_double_quoted,
                emit_delims,
                &mut emits,
            );
            Self::emit_alternate_separator(
                &separators[index + 1],
                ifs_chars,
                outer_double_quoted,
                emit_delims,
                &mut emits,
            );
        }
        merge_alternate_emits(emits)
    }

    /// Field values of an embedded `"pre${name OP rhs}post"` alternate
    /// whose rhs carries a `$@`-class list source (GNU
    /// parameter_brace_expand_rhs, subst.c:7960-8070): when the operator's
    /// condition selects the rhs word, its expansion fields splice into the
    /// enclosing quoted word with affixes on the first/last field;
    /// otherwise the operand contributes the parameter's value (or empty)
    /// as one field.
    pub(in crate::executor) fn embedded_braced_alternate_fields(
        &mut self,
        inner: &str,
    ) -> Option<Vec<String>> {
        let (name, rhs, use_when_set, require_non_empty) = embedded_braced_alternate_parts(inner)?;
        let resolved = self.resolved_variable_name(name)?;
        let value = self.shell_state.env_vars.get(&resolved);
        let use_rhs = if use_when_set {
            value.is_some_and(|v| !require_non_empty || !v.is_empty())
        } else {
            value.map_or(true, |v| require_non_empty && v.is_empty())
        };
        if use_rhs {
            let fields = self.expand_alternate_word_fragment(rhs, true);
            // The enclosing `"${...}"` is a quoted word: when the rhs
            // expansion produces nothing (an empty `$@` list, an empty
            // command substitution) the word still contributes one
            // empty field — GNU's had_quoted_null (subst.c:12026-12035).
            Some(if fields.is_empty() {
                vec![String::new()]
            } else {
                fields
            })
        } else {
            Some(vec![value.cloned().unwrap_or_default()])
        }
    }

    /// Expand one unquoted run. Under a double-quoted outer word the run
    /// is interior text of the enclosing `"${...}"`: whitespace is
    /// literal, `'` is an ordinary character, `\` only escapes the
    /// dquote set, and expansions do not split — so expand it as the
    /// body of a double-quoted span (subst.c:11950-11980).
    fn expand_alternate_run(&mut self, piece: &str, quoted_outer: bool) -> Vec<String> {
        if !quoted_outer {
            return self.expand_alternate_piece(piece);
        }
        self.expand_alternate_piece(&format!("\"{piece}\""))
    }

    /// Re-lex one alternate-fragment piece (`x:`, `"$@"`, `'a:b'`, a run of
    /// unquoted text between IFS delimiters) as a single command word and
    /// expand it through the ordinary word machinery.
    fn expand_alternate_piece(&mut self, piece: &str) -> Vec<String> {
        let source = format!("__rubash_parameter_alternate__ {piece}");
        let tokens = crate::lexer::tokenize(&source);
        let ast = crate::parser::parse(&tokens);
        let Some(pcmd) = ast.commands.first() else {
            return vec![piece.to_string()];
        };
        if pcmd.words.len() < 2 {
            return vec![piece.to_string()];
        }
        let raw = pcmd.word_metadata.get(1).map(|m| m.raw.as_str());
        self.expand_command_word(pcmd, 1, &pcmd.words[1], raw)
    }

    /// Emit one fragment word's expansion into the merge stream.
    /// `emit_delims` is the word-level decision whether literal
    /// non-whitespace IFS chars delimit at all (always under an unquoted
    /// outer; under a quoted outer only when a `$@`-class expansion set
    /// has_dollar_at, subst.c:12098-12160).
    fn emit_alternate_fragment_word(
        &mut self,
        raw: &str,
        ifs: Option<&str>,
        outer_double_quoted: bool,
        emit_delims: bool,
        emits: &mut Vec<AlternateEmit>,
    ) {
        let ifs_chars = ifs.unwrap_or(" \t\n");
        // GNU expand_word_internal (subst.c:12098-12160): under a set
        // non-empty IFS whose first char is not ' ', an unquoted
        // dollar-at in the rhs joins the whole word back into ONE field
        // (list_string on the IFS chars, rejoined with ' '), while a
        // set IFS starting with ' ' keeps the string for the outer
        // splitter where the elements stay escaped. A double-quoted
        // outer word propagates `quoted` (param_expand subst.c:7840-
        // 7860) so its unquoted $@ yields one protected field per
        // positional instead of the unquoted rejoin.
        // Elements stay protected only for genuinely quoted contexts —
        // the enclosing `"${...}"` propagates `quoted` (param_expand
        // subst.c:7840-7860), and a `"..."` interior piece is processed
        // with protected_lists=true by its own call below. Under an
        // unquoted outer word every expansion byte is unprotected, so a
        // ` `-first IFS still splits element internals (subst.c:12153).
        let protected_lists = outer_double_quoted;
        for piece in segment_alternate_raw(raw, outer_double_quoted) {
            match piece {
                AlternatePiece::Quoted(text) => {
                    // A double-quoted piece carrying a list expansion is a
                    // qdollarat word: GNU still splits its literal IFS
                    // bytes ("x:$@" inside "${u- "x:$@" }" splits at ':'),
                    // while the elements stay protected. Process the inner
                    // text like an unquoted segment in protected mode.
                    // (`'` can only head a Quoted piece under an unquoted
                    // outer — inside `"${...}"` it is an ordinary
                    // character and never reaches this branch.)
                    let inner = if text.len() >= 2 {
                        &text[1..text.len() - 1]
                    } else {
                        ""
                    };
                    if outer_double_quoted
                        && text.starts_with('"')
                        && unquoted_alternate_text_has_list(inner, true)
                    {
                        self.emit_unquoted_alternate_segment(
                            inner,
                            ifs_chars,
                            true,
                            outer_double_quoted,
                            emit_delims,
                            emits,
                        );
                    } else {
                        for (index, field) in
                            self.expand_alternate_piece(&text).into_iter().enumerate()
                        {
                            if index > 0 {
                                emits.push(AlternateEmit::WordBoundary);
                            }
                            emits.push(AlternateEmit::Text(field));
                        }
                    }
                }
                AlternatePiece::Unquoted(text) => {
                    self.emit_unquoted_alternate_segment(
                        &text,
                        ifs_chars,
                        protected_lists,
                        outer_double_quoted,
                        emit_delims,
                        emits,
                    );
                }
            }
        }
    }

    /// Scan an unquoted fragment piece: literal runs expand through the
    /// word machinery, ambient-IFS whitespace runs collapse to one
    /// boundary, non-whitespace IFS chars each delimit (empty fields
    /// between adjacent delimiters, like `a::b`), and unquoted list
    /// expansions emit per-element fields. `quoted_outer` suppresses
    /// whitespace splitting entirely and expands runs under an IFS
    /// narrowed to its non-whitespace members — the enclosing double
    /// quotes keep every whitespace byte literal while the rhs literal
    /// IFS chars still delimit (subst.c:11950-11980, :12098-12160).
    fn emit_unquoted_alternate_segment(
        &mut self,
        text: &str,
        ifs_chars: &str,
        protected_lists: bool,
        quoted_outer: bool,
        emit_delims: bool,
        emits: &mut Vec<AlternateEmit>,
    ) {
        let chars: Vec<char> = text.chars().collect();
        let mut run = String::new();
        let mut index = 0usize;
        macro_rules! flush_run {
            () => {
                if !run.is_empty() {
                    let piece = std::mem::take(&mut run);
                    let fields = self.expand_alternate_run(&piece, quoted_outer);
                    if quoted_outer {
                        for (i, field) in fields.into_iter().enumerate() {
                            if i > 0 {
                                emits.push(AlternateEmit::WordBoundary);
                            }
                            emits.push(AlternateEmit::Text(field));
                        }
                    } else {
                        emit_unquoted_alternate_fields(fields, ifs_chars, emits);
                    }
                }
            };
        }
        while index < chars.len() {
            match chars[index] {
                '\\' => {
                    run.push('\\');
                    if index + 1 < chars.len() {
                        run.push(chars[index + 1]);
                    }
                    index += 2;
                }
                '\'' if quoted_outer => {
                    // Inside the enclosing `"${...}"` a `'` is an
                    // ordinary byte, not a quote: emit it literally so
                    // the run's re-lexed expansion cannot consume it as
                    // a quote opener (`x:'a:b'` keeps its apostrophes).
                    flush_run!();
                    emits.push(AlternateEmit::Text("'".to_string()));
                    index += 1;
                }
                ch if ch.is_whitespace() && ifs_chars.contains(ch) => {
                    if quoted_outer {
                        run.push(ch);
                    } else {
                        flush_run!();
                        emits.push(AlternateEmit::WordBoundary);
                    }
                    index += 1;
                }
                ch if !ch.is_whitespace() && ifs_chars.contains(ch) => {
                    if emit_delims {
                        flush_run!();
                        emits.push(AlternateEmit::DelimBoundary);
                    } else {
                        // No dollar_at: the deferred split never fires and
                        // the char stays literal (subst.c:12098-12160).
                        run.push(ch);
                    }
                    index += 1;
                }
                ch => {
                    if let Some(end) = unquoted_list_token_end(&chars, index) {
                        flush_run!();
                        // Same beyond-the-buffer sentinel the skip helpers
                        // return for unclosed spans (see the #743/#875 clamps
                        // in mark_literal_ifs_chars): an unclosed `${...`
                        // token's end lands one past the buffer.
                        let end = end.min(chars.len());
                        let token: String = chars[index..end].iter().collect();
                        if protected_lists {
                            for (i, field) in self
                                .alternate_list_fields(&token, ifs_chars, true)
                                .into_iter()
                                .enumerate()
                            {
                                if i > 0 {
                                    emits.push(AlternateEmit::WordBoundary);
                                }
                                emits.push(AlternateEmit::Text(field));
                            }
                        } else if !quoted_outer {
                            let mut fields = self.alternate_list_fields(&token, ifs_chars, false);
                            if fields.is_empty() {
                                fields = self.expand_alternate_piece(&token);
                            }
                            emit_unquoted_alternate_fields(fields, ifs_chars, emits);
                        } else {
                            for (i, field) in
                                self.expand_alternate_piece(&token).into_iter().enumerate()
                            {
                                if i > 0 {
                                    emits.push(AlternateEmit::WordBoundary);
                                }
                                emits.push(AlternateEmit::Text(field));
                            }
                        }
                        index = end;
                    } else {
                        let end = if ch == '$'
                            && index + 1 < chars.len()
                            && matches!(chars[index + 1], '(' | '{' | '`')
                        {
                            balanced_alternate_span_end(&chars, index)
                        } else if ch == '`' {
                            balanced_alternate_span_end(&chars, index)
                        } else {
                            index + 1
                        };
                        for ch in &chars[index..end.min(chars.len())] {
                            run.push(*ch);
                        }
                        index = end;
                    }
                }
            }
        }
        flush_run!();
    }

    /// The element list an unquoted rhs list-expansion token contributes.
    fn alternate_list_fields(&mut self, token: &str, ifs_chars: &str, quoted: bool) -> Vec<String> {
        let ifs_first = ifs_chars.chars().next().unwrap_or(' ').to_string();
        match token {
            "$@" | "${@}" => self.shell_state.positional_window_cloned(),
            "$*" | "${*}" => {
                if quoted {
                    // Quoted `"$*"` joins with $IFS's first char; a
                    // set-but-null IFS concatenates (ifs_is_null,
                    // subst.c:3031-3040 list_string joiner), an unset
                    // IFS falls back to ' ' (ifs_chars is " \t\n" here).
                    let joiner = if ifs_chars.is_empty() {
                        String::new()
                    } else {
                        ifs_first.clone()
                    };
                    vec![self.shell_state.positional_window().join(&joiner)]
                } else if ifs_chars.is_empty() {
                    // Unquoted `$*` under a set-but-null IFS carries
                    // W_SPLITSPACE (subst.c:10207; accumulated at
                    // :11535, whole-word split on ' ' at :12103-12107):
                    // element text is protected so each positional is
                    // its own field — observably the $@ element list.
                    self.shell_state.positional_window_cloned()
                } else {
                    vec![self.shell_state.positional_window().join(&ifs_first)]
                }
            }
            _ => {
                if let Some(base) = token
                    .strip_prefix("${")
                    .and_then(|inner| inner.strip_suffix('}'))
                    .and_then(|inner| {
                        inner
                            .strip_suffix("[@]")
                            .or_else(|| inner.strip_suffix("[*]"))
                    })
                {
                    let star = token.ends_with("[*]}");
                    if let Some(storage) = self.parameter_array_storage(base) {
                        let values: Vec<String> =
                            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base) {
                                assoc_hash_ordered_values(
                                    &storage,
                                    assoc_nbuckets(&self.shell_state.env_vars, base),
                                )
                            } else {
                                array_values(&storage)
                            }
                            .into_iter()
                            .map(normalize_array_expanded_value)
                            .collect();
                        return if star {
                            if quoted {
                                // Quoted `"${name[*]}"` joins with
                                // $IFS's first char; a set-but-null IFS
                                // concatenates (ifs_is_null,
                                // subst.c:3031-3040).
                                let joiner = if ifs_chars.is_empty() {
                                    String::new()
                                } else {
                                    ifs_first.clone()
                                };
                                vec![values.join(&joiner)]
                            } else if ifs_chars.is_empty() {
                                // Same W_SPLITSPACE as unquoted `$*`
                                // (subst.c:10207): per-element fields.
                                values
                            } else {
                                vec![values.join(&ifs_first)]
                            }
                        } else {
                            values
                        };
                    }
                    return Vec::new();
                }
                // A `${name[@]<op>}` token with slice / pattern /
                // case-modifier suffixes is not a bare list reference:
                // expand it through the ordinary word machinery in the
                // context it was scanned from. A token inside a `"..."`
                // piece — or unquoted text under a `"${...}"` outer,
                // where param_expand's `quoted` propagates
                // (subst.c:7840-7860) — expands like `"${name[@]<op>}"`,
                // keeping empty elements and per-element fields; an
                // unquoted token expands bare. A token carrying its own
                // `"` cannot be re-wrapped and keeps the bare expansion.
                if quoted && !token.contains('"') {
                    self.expand_alternate_piece(&format!("\"{token}\""))
                } else {
                    self.expand_alternate_piece(token)
                }
            }
        }
    }

    /// The subst.c:12123-12148 rejoin for a whole unquoted alternate rhs
    /// carrying an unquoted `$@`-class list under a set IFS that neither
    /// is empty nor starts with ' ': assemble the entire word's
    /// expansion text — quote-produced bytes IFS-protected like GNU's
    /// CTLESC so a `"a:b"` keeps its `:` — then split once on the IFS
    /// chars and rejoin with ' ', yielding one field.
    fn fuse_alternate_word_fields(
        &mut self,
        raws: &[String],
        separators: &[String],
        ifs_chars: &str,
    ) -> String {
        let ifs_first = ifs_chars.chars().next().unwrap_or(' ').to_string();
        let mut assembled = String::new();
        assembled.push_str(&separators[0]);
        for (index, raw) in raws.iter().enumerate() {
            for piece in segment_alternate_raw(raw, false) {
                match piece {
                    AlternatePiece::Quoted(text) => {
                        for field in self.expand_alternate_piece(&text) {
                            assembled.push_str(&protect_ifs_field_chars(&field, Some(ifs_chars)));
                        }
                    }
                    AlternatePiece::Unquoted(text) => {
                        self.fuse_alternate_unquoted_text(
                            &text,
                            &ifs_first,
                            ifs_chars,
                            &mut assembled,
                        );
                    }
                }
            }
            assembled.push_str(&separators[index + 1]);
        }
        let fields = field_split_values_with_ifs(&assembled, Some(ifs_chars));
        decode_protected_ifs_chars(&fields.join(" "))
    }

    /// Append one unquoted piece's expansion text to the rejoin buffer:
    /// `\<char>` stays protected (CTLESC), expansions land raw with
    /// element fields rejoined on the IFS first char like GNU's
    /// string_list_dollar_at PF_ASSIGNRHS join (subst.c:3020-3072).
    fn fuse_alternate_unquoted_text(
        &mut self,
        text: &str,
        ifs_first: &str,
        ifs_chars: &str,
        assembled: &mut String,
    ) {
        let chars: Vec<char> = text.chars().collect();
        let mut run = String::new();
        let mut index = 0usize;
        macro_rules! flush_run {
            () => {
                if !run.is_empty() {
                    let piece = std::mem::take(&mut run);
                    assembled.push_str(&self.expand_alternate_run(&piece, false).join(ifs_first));
                }
            };
        }
        while index < chars.len() {
            let ch = chars[index];
            if ch == '\\' {
                flush_run!();
                assembled.push(crate::executor::markers::IFS_GLUE);
                if index + 1 < chars.len() {
                    assembled.push(chars[index + 1]);
                }
                index += 2;
            } else if let Some(end) = unquoted_list_token_end(&chars, index) {
                flush_run!();
                let token: String = chars[index..end.min(chars.len())].iter().collect();
                let mut fields = self.alternate_list_fields(&token, ifs_chars, false);
                if fields.is_empty() {
                    fields = self.expand_alternate_piece(&token);
                }
                assembled.push_str(&fields.join(ifs_first));
                index = end;
            } else if ch == '$'
                && index + 1 < chars.len()
                && matches!(chars[index + 1], '(' | '{' | '`')
                || ch == '`'
            {
                flush_run!();
                let end = balanced_alternate_span_end(&chars, index);
                let token: String = chars[index..end.min(chars.len())].iter().collect();
                assembled.push_str(&self.expand_alternate_piece(&token).join(ifs_first));
                index = end;
            } else {
                run.push(ch);
                index += 1;
            }
        }
        flush_run!();
    }

    /// Separator text between fragment words follows the same rules as
    /// unquoted piece text (subst.c:11950-11980): an ambient-IFS
    /// whitespace char collapses to a boundary, a non-whitespace IFS
    /// char delimits, everything else is literal. Inside a double-quoted
    /// outer word every whitespace byte is literal, and non-whitespace
    /// IFS chars delimit only when emit_delims (a dollar_at fired the
    /// deferred split).
    fn emit_alternate_separator(
        separator: &str,
        ifs_chars: &str,
        quoted_outer: bool,
        emit_delims: bool,
        emits: &mut Vec<AlternateEmit>,
    ) {
        for ch in separator.chars() {
            if ch.is_whitespace() && ifs_chars.contains(ch) && !quoted_outer {
                emits.push(AlternateEmit::WordBoundary);
            } else if !ch.is_whitespace() && ifs_chars.contains(ch) && emit_delims {
                emits.push(AlternateEmit::DelimBoundary);
            } else {
                emits.push(AlternateEmit::Text(ch.to_string()));
            }
        }
    }

    // Whole-word x1d-marked braced alternates whose raw word has no outer
    // quotes: the alternate expands like an unquoted word (GNU param_expand
    // carries quoted == 0 into the rhs when the braced form itself is
    // unquoted). The quoted-null carrier keeps quoted-empty spans as empty
    // fields (quote2.sub).
    fn unquoted_outer_braced_alternate_values(&mut self, word: &str) -> Option<Vec<String>> {
        let braced = word.strip_prefix(STORAGE_WORD_PREFIX)?;
        if !braced.starts_with("${") || !braced.ends_with('}') {
            return None;
        }
        if !braced_parameter_spans_whole_word(braced) {
            return None;
        }
        if !braced.contains(['"', '\'']) {
            return None;
        }
        let inner = &braced[2..braced.len() - 1];
        // Quoted-at alternates keep their dedicated word-boundary paths.
        if inner.contains("$@")
            || inner.contains("${@")
            || inner.contains("$*")
            || inner.contains("${*")
        {
            return None;
        }
        // Operator characters inside `[...]` belong to the array subscript;
        // a naive split_once would cut `${a[i++]-x}` at the subscript's `-`.
        let (var_name, alternate, use_when_set, require_non_empty) =
            if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(inner, ":+")
            {
                (var_name, alternate, true, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(inner, '+')
            {
                (var_name, alternate, true, false)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(inner, ":-")
            {
                (var_name, alternate, false, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(inner, '-')
            {
                (var_name, alternate, false, false)
            } else {
                return None;
            };
        if !is_parameter_error_name(var_name) {
            return None;
        }
        let value = self.parameter_operator_value(var_name);
        let word_used = if use_when_set {
            value.is_some() && (!require_non_empty || !value.unwrap_or_default().is_empty())
        } else {
            value.is_none() || (require_non_empty && value.unwrap_or_default().is_empty())
        };
        if !word_used {
            // Fall through: the minus forms with the parameter set must
            // yield the parameter value, and the plus forms with it unset
            // are dropped by the caller's null-word rule on the existing
            // path.
            return None;
        }
        let expanded = self.expand_alternate_parameter_word(alternate);
        // Bare quoted-null carriers only: a typed `$'\uE002'` is
        // E400-escaped user data and takes the ordinary split path
        // (rubash#2882).
        if crate::executor::markers::contains_bare_sentinel(
            &expanded,
            crate::executor::embedded_mutations::QUOTED_NULL_MARKER,
        ) {
            return Some(field_split_values_with_quoted_nulls(
                &expanded,
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            ));
        }
        if expanded.is_empty() {
            // The alternate is quoted text that expands empty: a quoted
            // null, one empty field (subst.c W_HASQUOTEDNULL).
            return Some(vec![String::new()]);
        }
        Some(self.field_split_values(&expanded))
    }

    pub(in crate::executor) fn apply_alias_expansion_after_word_expansion(
        &mut self,
        mut variable_expanded: CommandNode,
        original_raws: &[Option<&str>],
    ) -> CommandNode {
        if self.shell_state.aliases.is_empty() {
            return variable_expanded;
        }

        // Honour quote state: `'hi'` / `"hi"` never expand as aliases.
        // expand_command_words drops word metadata, so quote state must come
        // from the original command's raw words (they line up 1:1 because
        // expansion does not reorder leading words).
        variable_expanded.words =
            self.expand_aliases_with_raw(&variable_expanded.words, original_raws);
        // rubash#2410: alias VALUE text is re-lexed by GNU at parse time
        // (parse.y push_string input stream), so a process substitution
        // spelled by an alias value IS source syntax — but it reaches
        // execution with no parse record, because expansion dropped the
        // word metadata and the alias text was never parsed as a word.
        // Record provenance for the alias-introduced leading words that
        // carry a substitution, exactly as WordMetadata::new records a
        // parsed word, so materialization serves them through the
        // recorded-substitution arm instead of the text re-scan arm
        // (which is now gated on parse provenance in
        // command_with_process_substitution_files).
        let introduced = self.alias_introduced_words.get();
        for index in 0..introduced.min(variable_expanded.words.len()) {
            let word = variable_expanded.words[index].clone();
            let metadata = crate::parser::WordMetadata::new(index, word.clone(), word);
            if metadata.process_substitutions.is_empty() {
                continue;
            }
            variable_expanded
                .word_metadata
                .retain(|existing| existing.word_index != index);
            variable_expanded
                .process_substitutions
                .extend(metadata.process_substitutions.iter().cloned());
            variable_expanded.word_metadata.push(metadata);
        }
        variable_expanded
    }

    pub(in crate::executor) fn execute_function_command_invocation(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<Result<(), ExecuteError>> {
        // GNU execute_cmd.c:4657-4676 (execute_simple_command): Posix.2 says
        // special builtins are found before functions. In posix mode a special
        // builtin precludes function lookup entirely (find_function is never
        // called); in default mode functions shadow all builtins (func5.sub
        // testfunc: posix 'break' runs the builtin, default runs the function).
        if self.posix_mode_enabled()
            && cmd
                .words
                .first()
                .is_some_and(|word| is_posix_special_builtin(word))
        {
            return None;
        }
        let function_name = cmd
            .words
            .first()
            .and_then(|word| self.function_name_for_command_word(word))
            // Bash posix-mode notes (item 19): in POSIX mode a function whose
            // name contains a slash is never executed — the word falls
            // through to the PATH search (`a/b` -> command not found, 127)
            // even though the definition stays accepted. Default mode keeps
            // the function-first lookup.
            .filter(|name| !(self.posix_mode_enabled() && name.contains('/')))?;
        let (materialized_cmd, process_substitution_files) =
            match self.command_with_process_substitution_files(cmd) {
                Ok(materialized) => materialized,
                Err(error) => return Some(Err(error)),
            };
        // GNU applies one do_redirections list for every simple command
        // (redir.c:246) — builtin, external or function alike — so the
        // dup/file validation gate must run on the function fast path too.
        // `f <&"${X[0]}"` with an anchored empty expansion reported the
        // apply-layer fallback (`&<0x1d>: Invalid argument`) instead of the
        // gate's `"${X[0]}": Bad file descriptor` (issue #518). Placement
        // mirrors execute_materialized_command (rubash#4036): the gate's
        // diagnostics belong AFTER the xtrace head line
        // (execute_cmd.c:4648-4649 xtrace_print_word_list precedes every
        // do_redirections call), while its redirect-word expansion must
        // still see the pre-tempenv bindings (redir.c:298
        // redirection_expand, variables.c:1978) — secured for a command
        // carrying prefix assignments by snapshotting the gate-reachable
        // expansions into redirect_target_memo before
        // apply_temporary_assignments binds, so the gate's own
        // expand_redirect_target calls hit the memo. With no prefix
        // assignments the pre-pass is a no-op and the gate expands at the
        // GNU do_redirections position.
        let settle_superseded_net_outputs =
            self.superseded_net_output_settlement_applies(&materialized_cmd, false);
        self.preexpand_redirect_targets(&materialized_cmd);
        let assignment_raws = (materialized_cmd.assignment_raws.len()
            == materialized_cmd.assignments.len())
        .then(|| materialized_cmd.assignment_raws.as_slice());
        let (temporary_assignments, assignments_failed) = self.apply_temporary_assignments(
            &materialized_cmd.assignments,
            assignment_raws,
            &materialized_cmd.words,
        );
        // POSIX-mode notes item 36 (GNU 5.3 cell matrix): a failed readonly
        // tempenv assignment before a FUNCTION skips the function and
        // abandons the rest of the command list with status 1 (subshell
        // forms exit the subshell with 1, the parent continues) — same
        // skip-and-abandon contract as the execute_materialized_command
        // path; only a SPECIAL builtin command word would exit the shell.
        if assignments_failed && self.posix_assignment_failure_is_fatal() {
            self.exit_code = 1;
            // Restore the partial tempenv binds before unwinding — the
            // skip-and-abandon contract keeps the shell (or the enclosing
            // subshell boundary) alive, and an unbalanced tempenv mark would
            // corrupt every later restore. The process-substitution carriers
            // are finished best-effort, same as the rejection arm below.
            self.restore_temporary_assignments(temporary_assignments);
            let _ = self.finish_process_substitutions(process_substitution_files);
            let _ =
                self.finish_assignment_output_process_substitutions_for_command(&materialized_cmd);
            // A DISCARD-class expansion error (evalerror pending) is
            // expand_wdesc_fatal under posixly_correct — FORCE_EOF, not the
            // skip-and-abandon (subst.c:10881-10888, rubash#1226).
            if self.evalerror_pending.get() {
                let code = self.expansion_fatal_status();
                self.exit_code = code;
                return Some(Err(ExecuteError::ExitCode(code)));
            }
            return Some(Err(ExecuteError::ExpansionFailure(1)));
        }
        // rubash#1226: a DISCARD-class expansion error raised inside the
        // prefix expansion armed the reader-level abort — GNU's jump fires
        // inside expand_words, so the function is SKIPPED in every mode and
        // the rest of the list is abandoned.
        if assignments_failed && self.evalerror_pending.get() {
            self.exit_code = 1;
            self.restore_temporary_assignments(temporary_assignments);
            let _ = self.finish_process_substitutions(process_substitution_files);
            let _ =
                self.finish_assignment_output_process_substitutions_for_command(&materialized_cmd);
            return Some(Err(ExecuteError::ExpansionFailure(1)));
        }
        // GNU execute_cmd.c:4648-4649: the simple-command xtrace head line
        // (`xtrace_print_word_list (words, 1)`) prints BEFORE builtin/function
        // lookup (func found at execute_cmd.c:4675) and before
        // execute_builtin_or_function (execute_cmd.c:4856-4858) applies the
        // call's redirections around the body through do_redirections
        // (execute_cmd.c:5606) — so a function invocation traces its
        // head (`+ f one 'two three'`) to the pre-redirect stderr, and the
        // body's own commands trace afterwards at the same level. This fast
        // path runs instead of execute_materialized_command, whose xtrace
        // block it must mirror (issue #247; recursion nests one head line per
        // call, `f | cat` stages already trace via pipeline_exec).
        if self.xtrace_enabled() && materialized_cmd.arithmetic_command.is_none() {
            let prefix = self.xtrace_prefix();
            let mut xtrace_output = Vec::new();
            for line in self.xtrace_command_lines(&materialized_cmd) {
                writeln!(xtrace_output, "{prefix}{line}").ok();
            }
            if let Some(redirect) = &materialized_cmd.redirect_err_append {
                let target = self.expand_redirect_target(redirect);
                if self.has_output_fd_target(&target) {
                    let _ = self.write_output_fd_redirect(&target, &xtrace_output);
                } else {
                    self.xtrace_write(&xtrace_output);
                }
            } else {
                self.xtrace_write(&xtrace_output);
            }
        }
        // rubash#4043: share the command's RX_UNDOABLE verdict with the
        // gate so a saturated undo-save slot reports GNU's
        // `redirection error: cannot duplicate fd: Too many open files`
        // (redir.c:1310 sys_error on the failed save dup).
        let undoable_walk = self.fd_var_walk_undoable(&materialized_cmd);
        let redirect_rejection = match self.reject_invalid_redirects(
            &materialized_cmd,
            settle_superseded_net_outputs,
            undoable_walk,
        ) {
            Ok(rejection) => rejection,
            Err(error) => return Some(Err(error)),
        };
        if let Some(rejection) = redirect_rejection {
            // Only the FatalNounset class routes through the expansion-error
            // classifier (rubash#535): an unbound variable in a function
            // call's redirect word is a fatal expansion error, and the
            // classifier's Err (interactive DISCARD or main-shell FORCE_EOF)
            // must reach the driver, not be dropped. Other rejections (bad
            // dup fd, ambiguous redirect) keep the plain skip path —
            // running the classifier for them would kill the script where
            // GNU continues (issue518 dup_empty_quoted_word regression).
            // rubash#4300: the arithmetic-error verdicts convert here
            // with the same cleanup the FatalNounset arm runs below —
            // the redirect error is the CALLER's expansion error, so a
            // DISCARD abandons the caller's list and a fatal verdict
            // ends the non-interactive shell, exactly like the simple
            // command's own gate conversion.
            if matches!(
                rejection,
                super::redirection::RedirectRejection::ArithDiscard
                    | super::redirection::RedirectRejection::ArithFatal
            ) {
                let arith_error = if rejection == super::redirection::RedirectRejection::ArithFatal
                {
                    ExecuteError::ExitCode(self.expansion_fatal_status())
                } else {
                    ExecuteError::ExpansionFailure(1)
                };
                self.restore_temporary_assignments(temporary_assignments);
                let _ = self.finish_process_substitutions(process_substitution_files);
                let _ = self
                    .finish_assignment_output_process_substitutions_for_command(&materialized_cmd);
                return Some(Err(arith_error));
            }
            let heredoc_result = if rejection == super::redirection::RedirectRejection::FatalNounset
            {
                Some(self.finish_heredoc_expansion_error(
                    &materialized_cmd,
                    Self::FATAL_PARAMETER_EXPANSION_STATUS,
                ))
            } else {
                None
            };
            self.restore_temporary_assignments(temporary_assignments);
            if let Some(Err(error)) = heredoc_result {
                let _ = self.finish_process_substitutions(process_substitution_files);
                let _ = self
                    .finish_assignment_output_process_substitutions_for_command(&materialized_cmd);
                return Some(Err(error));
            }
            let finish_result = self.finish_process_substitutions(process_substitution_files);
            let assignment_finish_result =
                self.finish_assignment_output_process_substitutions_for_command(&materialized_cmd);
            return Some(finish_result.and(assignment_finish_result));
        }
        // rubash#2126: every skip path above (redirect rejection,
        // failed tempenv) returns before this point, so reaching here is
        // the function dispatch itself — execute_cmd.c:4813 assigns
        // this_shell_builtin = (SHELL_VAR *)NULL for a function
        // dispatch, disarming the evalstring tracker bit.
        self.shell_state.last_dispatch_was_eval_or_source = false;
        // GNU variables.c push_context: the function-call tempenv becomes the
        // function's variable context — recorded so a posix special builtin's
        // merged tempenv inside the function (att_propagate,
        // variables.c:4485 push_posix_temp_var) can tell a context binding
        // from an ordinary command tempenv binding.
        self.function_tempenv_names.push(
            materialized_cmd
                .assignments
                .iter()
                .map(|(name, _)| assignment_name_and_append(name).0.to_string())
                .collect(),
        );
        // rubash#2280: this fast path bypasses
        // execute_materialized_command, so the call's recorded
        // {var} closes are this hook's charge (the funnel hook's
        // twin). rubash#2281: they are DEFERRED, not performed here —
        // execute_function installs the call's own redirect binds
        // inside its wraps, and a close recorded after a bind of
        // the same descriptor (`f 3<f {v}<&-`) must land on that
        // bind, which does not exist yet at this point. The records
        // move to fd_var_deferred_closes; execute_function drains
        // them at entry, performs them inside the wraps, and
        // replays their snapshots before the wraps unwind.
        self.defer_fd_var_closes_for_function_call();
        // rubash#2397: execute_cmd.c:4810-4813 — a function dispatch
        // rolls this/last with this = NULL (the `Other` projection).
        self.note_builtin_dispatch(crate::shell::BuiltinDispatchClass::Other);
        let result = self.execute_function(
            &function_name,
            &materialized_cmd.words[1..],
            &materialized_cmd,
        );
        // GNU execute_cmd.c:4746/4943 — the CALL's expanded last word is
        // bound to `$_` at return_result AFTER execute_function returns, so a
        // body command's own `$_` write is overwritten by the call's last
        // argument (`f arg1 arg2` leaves `$_`=arg2 even though the body ran
        // `: inner`). execute_function_command_invocation bypasses
        // execute_materialized_command, so the bind must happen here.
        self.update_underscore_parameter(&materialized_cmd);
        let finish_result = self.finish_process_substitutions(process_substitution_files);
        let assignment_finish_result =
            self.finish_assignment_output_process_substitutions_for_command(&materialized_cmd);
        // GNU execute_cmd.c/variables.c (push_context/pop_context): the
        // function-call tempenv IS the function's variable context —
        // in-function writes (assignment, export, unset) hit the context
        // binding and die with the frame in POSIX mode too, so the plain
        // restore applies unconditionally (varenv12.sub: `var=func f` where f
        // runs `export var` still restores var=outside). Names that gained
        // att_propagate inside are skipped by the restore itself.
        self.restore_temporary_assignments(temporary_assignments);
        self.function_tempenv_names.pop();
        // A propagated binding that escaped every remaining function
        // tempenv is a plain caller-context binding now — restore normally.
        let frames = &self.function_tempenv_names;
        self.tempenv_propagated_names
            .retain(|(name, _)| frames.iter().any(|frame| frame.iter().any(|n| n == name)));
        Some(result.and(finish_result).and(assignment_finish_result))
    }

    pub(in crate::executor) fn command_is_assignment_only_statement(
        &self,
        cmd: &CommandNode,
    ) -> bool {
        mixed_arm_admission(cmd)
            || (!cmd.words.is_empty()
                && (0..cmd.words.len())
                    .all(|index| command_word_is_array_element_assignment(cmd, index)))
    }

    pub(in crate::executor) fn execute_assignment_or_comment_command(
        &mut self,
        cmd: &CommandNode,
        original_words_had_command_substitution: bool,
    ) -> Result<bool, ExecuteError> {
        let handled = if self.execute_integer_assignment_suffix(cmd)
            || self.execute_assignment_words(cmd)
            || self.execute_mixed_assignment_statement(cmd)
        {
            true
        } else if self.execute_array_element_assignment(cmd) {
            // GNU variables.c:5820/6257-6266 sv_strict_posix: an
            // element bind of POSIXLY_CORRECT re-derives the mode
            // (rubash#3661).
            self.sync_posix_mode_if_assignment_operands(&cmd.words);
            true
        } else {
            false
        };
        if !handled {
            return Ok(false);
        }
        // GNU execute_cmd.c:4625-4640 execute_simple_command: assignment
        // words are peeled by separate_out_assignments, leaving WORDS==0,
        // and the null command path binds `$_` to the NULL string
        // (4638 bind_lastarg((char *)NULL)) — `v=5; echo $_` prints an
        // empty `$_`.
        self.bind_underscore("");
        // rubash#1523: the word-form standalone assignment owns
        // its RHS output process substitutions — finish them
        // at this command (see execute_empty_words_command).
        let _ = self.finish_assignment_output_process_substitutions_for_command(cmd);
        // GNU execute_cmd.c execute_simple_command: a failed standalone
        // assignment jumps to top level (DISCARD) — the rest of the
        // command list is discarded (`a[]=v; echo after` prints nothing),
        // before execute_null_command is ever reached.
        if self.exit_code != 0 {
            self.raise_evalerror_abort();
            return Ok(true);
        }
        // GNU execute_cmd.c:4628-4641 execute_simple_command: once all
        // assignment words are bound and WORDS==0, execute_null_command
        // runs any redirections on the command (and preserves any
        // command-substitution status when the redirects do not force a
        // fork).
        if command_has_redirect(cmd)
            || cmd.heredoc.is_some()
            || !cmd.heredoc_redirects.is_empty()
            || cmd.here_string.is_some()
        {
            let command_had_substitution = original_words_had_command_substitution
                || cmd
                    .assignment_raws
                    .iter()
                    .any(|raw| raw.contains("$(") || raw.contains('`'))
                || cmd
                    .assignments
                    .iter()
                    .any(|(_, value)| value.contains("$(") || value.contains('`'));
            let vanished_status = if command_had_substitution {
                self.last_command_substitution_status.take()
            } else {
                None
            };
            let mut null_cmd = cmd.clone();
            null_cmd.words.clear();
            null_cmd.word_metadata.clear();
            null_cmd.assignments.clear();
            null_cmd.assignment_raws.clear();
            null_cmd.array_element_assignments.clear();
            null_cmd.compound_assignments.clear();
            self.execute_empty_words_command(&null_cmd, vanished_status)?;
        }
        Ok(true)
    }

    /// rubash#1568: execute a mixed assignment STATEMENT — a command
    /// whose words are ALL assignment words (plain `name=value` and
    /// array-element `name[sub]=value` mixed). GNU assignment()
    /// (general.c:480) classifies every one of them as an assignment
    /// word, so with no command word the node takes
    /// execute_simple_command's WORDS==0 arm and every word binds
    /// PERMANENTLY, in textual order, with no invalidid diagnostic
    /// (the diagnostic exists only on the tempenv path,
    /// assign_in_env). Rubash's parser peels only the leading plain
    /// run into cmd.assignments — its run stops at the first element
    /// word — so a mixed statement strands its plain words in
    /// cmd.words, where dispatch used to read the first as a command
    /// name (`a[0]=5 b=2` reported `b=2: command not found`).
    pub(in crate::executor) fn execute_mixed_assignment_statement(
        &mut self,
        cmd: &CommandNode,
    ) -> bool {
        if !mixed_arm_admission(cmd) {
            return false;
        }
        // Textual order: the peeled leading plain run (cmd.assignments)
        // precedes every word left in cmd.words.
        let raws = (cmd.assignment_raws.len() == cmd.assignments.len())
            .then(|| cmd.assignment_raws.as_slice());
        if !cmd.assignments.is_empty() && !self.apply_permanent_assignments(&cmd.assignments, raws)
        {
            return true;
        }
        for index in 0..cmd.words.len() {
            if command_word_is_array_element_assignment(cmd, index) {
                // Mirror execute_array_element_assignment's own
                // multi-word arm: one single-word clone per element
                // word, its parser records filtered by word text and
                // reindexed to 0.
                let mut single = cmd.clone();
                single.words = vec![cmd.words[index].clone()];
                single.assignments = Vec::new();
                single.assignment_raws = Vec::new();
                single.array_element_assignments = cmd
                    .array_element_assignments
                    .iter()
                    .filter(|assignment| {
                        assignment
                            .word_index
                            .and_then(|word_index| cmd.words.get(word_index))
                            .is_some_and(|word| word == &cmd.words[index])
                    })
                    .cloned()
                    .map(|mut assignment| {
                        assignment.word_index = Some(0);
                        assignment
                    })
                    .collect();
                if !self.execute_array_element_assignment(&single) {
                    // Admission already classified the word; a refusal
                    // here means the clone's records were lost — treat
                    // the statement as handled rather than dispatching
                    // an assignment word as a command name.
                    return true;
                }
                if self.exit_code != 0 {
                    return true;
                }
                // GNU variables.c:5820/6257-6266 sv_strict_posix: an
                // element bind of POSIXLY_CORRECT inside a mixed
                // assignment statement re-derives the mode
                // (rubash#3661).
                self.sync_posix_mode_if_assignment_operands(&single.words);
            } else if let Some((name, value)) = split_assignment_word(&cmd.words[index]) {
                let assignment = vec![(name.to_string(), value.to_string())];
                if !self.apply_permanent_assignments(&assignment, None) {
                    return true;
                }
            }
        }
        self.exit_code = 0;
        true
    }

    pub(in crate::executor) fn report_failglob(&mut self, pattern: &str) {
        // The #809 background direct-spawn gate expands the async command's
        // words in the PARENT as an eligibility probe; GNU expands the
        // forked child's words inside the child, so the parent never sees a
        // failglob verdict. A probe hit stays silent — the wrapper fallback
        // re-expands in the child and reports exactly once (753.11: the
        // doubled `no match` on the `&` line).
        if self.expansion_probe_active.get() || super::pipeline_exec::speculative_expansion_active()
        {
            return;
        }
        // GNU's failglob report (subst.c expand_word_list_internal ->
        // error.c report_error family) goes to fd 2 AS BOUND by enclosing
        // redirections: `( echo *.zzz ) 2>err` lands in err and the
        // `2>&1` comsub capture sees it. The raw process-stderr write
        // bypassed every binding (rubash#1469; same routing as the
        // assignment-diagnostic fix, rubash#1317).
        let line = format!("{}no match: {pattern}\n", self.diagnostic_prefix());
        if !self.fd_table.is_closed(2) && self.fd_table.output_endpoint(2).is_none() {
            let _ = std::io::Write::write_all(&mut std::io::stderr(), line.as_bytes());
        } else {
            self.write_diagnostic_fd2(line.as_bytes());
        }
        self.exit_code = 1;
    }
}

/// Word-shape classification for the rubash#1568 mixed assignment
/// statement, from one walk over cmd.words: every word is an
/// assignment word (plain via split_assignment_word, or an
/// array-element word via the parser's records / cooked-text rule),
/// and whether the words include an element word and a plain word.
/// A node with any non-assignment word is a command, not a statement.
struct MixedStatementShape {
    all_assignment_words: bool,
    has_element: bool,
    has_plain: bool,
}

fn mixed_statement_shape(cmd: &CommandNode) -> MixedStatementShape {
    let mut shape = MixedStatementShape {
        all_assignment_words: !cmd.words.is_empty(),
        has_element: false,
        has_plain: false,
    };
    for index in 0..cmd.words.len() {
        if command_word_is_array_element_assignment(cmd, index) {
            shape.has_element = true;
        } else if split_assignment_word(&cmd.words[index]).is_some() {
            shape.has_plain = true;
        } else {
            shape.all_assignment_words = false;
            return shape;
        }
    }
    shape
}

/// rubash#1568 admission for the mixed assignment statement: every
/// word is an assignment word and at least one word is an element
/// word. Plain-only statements are peeled into cmd.assignments by the
/// parser and never reach here. This is the PIPELINE-stage admission
/// (pipeline_exec.rs): an all-assignment stage — element-only
/// included — is a statement in the element's subshell (GNU
/// execute_simple_command's WORDS==0 arm in the forked child), so it
/// takes the compound route for isolation.
pub(in crate::executor) fn mixed_assignment_statement_admission(cmd: &CommandNode) -> bool {
    let shape = mixed_statement_shape(cmd);
    shape.all_assignment_words && shape.has_element
}

/// Top-level admission for execute_mixed_assignment_statement: the
/// mixed arm exists for nodes the pre-existing dispatch cannot
/// execute — an element word followed by a plain assignment word
/// (stranded in cmd.words by the parser's plain-run peel), or a
/// peeled plain run (cmd.assignments) in front of element words.
/// An element-only node with no peeled run is the plain
/// assignment-only statement execute_array_element_assignment has
/// always owned (single- and multi-word alike — the mixed arm only
/// delegated each word to it through a full CommandNode clone), so
/// the mixed arm declines it and the native arm runs without the
/// per-statement clone. (Perf round 2026-10-28: the clone admission
/// cost +26–31% on element-write loops — assoc_fill_100k,
/// array_fill_30000, array_fill_4000 — against the 2026-10-25
/// baseline; classification and bind order for every node the mixed
/// arm still takes are unchanged.)
fn mixed_arm_admission(cmd: &CommandNode) -> bool {
    let shape = mixed_statement_shape(cmd);
    shape.all_assignment_words
        && shape.has_element
        && (shape.has_plain || !cmd.assignments.is_empty())
}

fn assignment_builtin_receives_assignment_word(
    cmd: &CommandNode,
    index: usize,
    word: &str,
) -> bool {
    if index == 0 || split_assignment_word(word).is_none() {
        return false;
    }
    matches!(
        cmd.words.first().map(String::as_str),
        Some("export" | "readonly" | "declare" | "typeset" | "local")
    )
}

/// Operand names this command is about to declare as associative arrays
/// (rubash#3500): a `declare -A` / `typeset -A` / `local -A` operand's
/// compound value expands during command word expansion — before the
/// builtin runs and marks ASSOC_VARS — so the expansion-time assoc check
/// would otherwise see a fresh name as indexed. `expand_command_words`
/// installs the returned names as the declare-assoc hint for the
/// command's word expansion. Only the ordered flag scan is modelled
/// (flags before the first operand; `-A` after an operand is not picked
/// up — GNU declare.def's getopt order — and `-f`/`-F`/`-p` end the scan
/// since their operands are not assignments). `command`/`builtin`
/// wrappers around a declaration builtin are recognised; anything else
/// yields no names.
fn declare_assoc_operand_names(cmd: &CommandNode) -> Vec<String> {
    let words = &cmd.words;
    let mut index = match words.first().map(String::as_str) {
        Some("declare" | "typeset" | "local") => 1,
        Some("command" | "builtin")
            if matches!(
                words.get(1).map(String::as_str),
                Some("declare" | "typeset" | "local")
            ) =>
        {
            2
        }
        _ => return Vec::new(),
    };
    let mut assoc = false;
    let mut flags_done = false;
    let mut names = Vec::new();
    while index < words.len() {
        let word = &words[index];
        index += 1;
        if !flags_done {
            if word == "--" {
                flags_done = true;
                continue;
            }
            if word.len() > 1 && (word.starts_with('-') || word.starts_with('+')) {
                let negated = word.starts_with('+');
                let mut stop = false;
                for flag in word[1..].chars() {
                    match flag {
                        'A' => assoc = !negated,
                        'a' => assoc = false,
                        'f' | 'F' | 'p' => {
                            stop = true;
                            break;
                        }
                        _ => {}
                    }
                }
                if stop {
                    break;
                }
                continue;
            }
            flags_done = true;
        }
        if assoc {
            if let Some((name, _)) = split_assignment_word(word) {
                let base = name.strip_suffix('+').unwrap_or(name);
                let base = base.split('[').next().unwrap_or(base);
                if is_shell_name(base) {
                    names.push(base.to_string());
                }
            }
        }
    }
    names
}

/// Quote state carried across the literal fragments of
/// `expand_simple_substitution_fragments` (rubash#354 fragment-splice
/// class). `None` is unquoted word text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LiteralFragmentQuoteState {
    None,
    Single,
    Double,
}

/// Advance the literal-fragment quote state over a fragment's RAW text.
/// The fragment admission (expand_simple_substitution_fragments) already
/// rejected every `$`, backtick and brace, so only `'`/`"`/`\` carry quote
/// meaning here — the same per-character rules as GNU read_token_word
/// (parse.y:5366-5398): `\` outside single quotes escapes the next
/// character, `'` toggles single when not double-quoted, `"` toggles double
/// when not single-quoted.
fn advance_literal_fragment_quote_state(
    state: LiteralFragmentQuoteState,
    text: &str,
) -> LiteralFragmentQuoteState {
    let mut state = state;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match (state, ch) {
            (LiteralFragmentQuoteState::Single, '\'') => state = LiteralFragmentQuoteState::None,
            (LiteralFragmentQuoteState::Single, _) => {}
            (_, '\\') => {
                let _ = chars.next();
            }
            (LiteralFragmentQuoteState::Double, '"') => state = LiteralFragmentQuoteState::None,
            (LiteralFragmentQuoteState::Double, _) => {}
            (LiteralFragmentQuoteState::None, '\'') => state = LiteralFragmentQuoteState::Single,
            (LiteralFragmentQuoteState::None, '"') => state = LiteralFragmentQuoteState::Double,
            (LiteralFragmentQuoteState::None, _) => {}
        }
    }
    state
}

/// GNU parse.y marks a `name=(...)` / `name[sub]=(...)` operand to a
/// declaration builtin W_COMPASSIGN: expand_word_internal hands the list to
/// expand_compound_array_assignment (arrayfunc.c:557), which pathname-expands
/// each ELEMENT word, instead of globbing the whole operand. Without this
/// `declare -a e[10]=(zzz-*)` under failglob would report
/// `no match: e[10]=(zzz-*)` — the operand text — instead of the failing
/// element pattern `no match: zzz-*` (niubash #121).
fn compound_assignment_operand_word(cmd: &CommandNode, index: usize, word: &str) -> bool {
    if index == 0 || !word.contains(COMPOUND_ASSIGNMENT_MARKER) {
        return false;
    }
    matches!(
        cmd.words.first().map(String::as_str),
        Some("export" | "readonly" | "declare" | "typeset" | "local")
    )
}

fn raw_word_contains_process_substitution(raw: Option<&str>) -> bool {
    // Sole implementation: the parser's quote-aware DFA (subst.c:11349-
    // 11378 `expand_word_internal` cases '<' and '>'). This Option adapter
    // and the external_setup call sites used to carry verbatim copies of
    // the same scan; all of them now delegate to the one implementation so
    // the answers can never drift apart.
    raw.is_some_and(crate::parser::raw_word_has_unquoted_process_substitution)
}

fn expanded_word_has_process_substitution(word: &str) -> bool {
    !WordMetadata::new(0, word.to_string(), word.to_string())
        .process_substitutions
        .is_empty()
}

/// One brace-expansion product for command-word assembly: its text
/// (after the quote-removal strip expand_braces_with_optional_raw
/// applies) plus whether an empty text is nevertheless a real word.
pub(in crate::executor) struct BraceExpansionWord {
    pub text: String,
    pub raw: Option<String>,
    /// True when `text` is empty but the word exists: quote removal
    /// reduced a non-empty product to nothing (a quoted member such as
    /// `''`), or the brace layer flagged the product as a character
    /// sequence's backslash element (BraceProduct::sequence_null).
    /// GNU keeps such quoted nulls as fields; only bare alternative
    /// nulls (`{a,}`) are discarded as unquoted null results
    /// (rubash#337).
    pub quoted_null: bool,
    /// rubash#3969: the expansion-layer failure GNU's re-scan of this
    /// product reaches — expand_word_internal's `` ` `` case
    /// (subst.c:11568-11593) string_extracts a raw backquote to its
    /// closing backquote and reports
    /// `bad substitution: no closing "`" in …` when none exists,
    /// abandoning the whole word list (subst.c:13093-13110
    /// exp_jump_to_top_level(DISCARD)). The value is the diagnostic
    /// tail — the product's RAW text from the backquote byte to the
    /// end of the word (string+t_index), quotes and escapes intact —
    /// so it is computed before the quote-removal strip; a backquote
    /// that closes (`{a..A}`cmd``) or that is the word's last
    /// character (the lone `` ` `` product, kept literal by
    /// subst.c:11574-11576) yields no verdict. See
    /// crate::expand::braces::unclosed_backquote_index.
    pub unclosed_backquote_tail: Option<String>,
}

/// rubash#3969: for a `name=(` ... `)` / `name+=(` ... `)` word (the
/// declare-family compound-assignment shape) GNU never hands the parens
/// to brace_expand — the parser strips them as compound delimiters and
/// expand_words_no_vars expands the BODY words (arrayfunc.c:581-605), so
/// expand_word_internal's `` ` `` diagnostic (subst.c:11587
/// `string+t_index`) stops at the end of the body product, not the glued
/// `)`: `declare -a i=(p{a..A}q)` reports `` `q ``, not `` `q) ``. When
/// the product is not `name=(` … `)` whole — `h=(a)y`, or `x=h=(` —
/// the parens are word text and the tail runs to the real end
/// (`declare -a h=({a..A}x)y` reports `` `x)y ``). Only the diagnostic
/// text changes; the verdict is identical either way.
fn compound_paren_diagnostic_tail<'a>(text: &'a str, index: usize) -> &'a str {
    let bytes = text.as_bytes();
    let Some(open) = bytes.iter().position(|&b| b == b'(') else {
        return &text[index..];
    };
    if open == 0 || bytes[open - 1] != b'=' || index <= open || !text.ends_with(')') {
        return &text[index..];
    }
    // A compound `(` follows `name=` or `name+=`; the text before `=`
    // must be a shell identifier (optionally `+`-suffixed). `x=h=(`
    // leaves the `(` as ordinary word text.
    let name = text[..open - 1]
        .strip_suffix('+')
        .unwrap_or(&text[..open - 1]);
    let is_name = !name.is_empty()
        && !name.as_bytes()[0].is_ascii_digit()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !is_name {
        return &text[index..];
    }
    &text[index..text.len() - 1]
}

fn tag_brace_products(
    products: Vec<crate::expand::braces::BraceProduct>,
    strip: bool,
) -> Vec<BraceExpansionWord> {
    products
        .into_iter()
        .map(|product| {
            // Judge the verdict on the product's raw text: GNU scans
            // the pre-dequote word, so `'x'`/`"`/`\) bytes are still
            // present (a quote inside the extraction is ordinary data;
            // `\' is an escaped char that cannot close). Quote removal
            // below would erase exactly the structure the scan reads.
            let unclosed_backquote_tail =
                crate::expand::braces::unclosed_backquote_index(&product.text)
                    .map(|index| compound_paren_diagnostic_tail(&product.text, index).to_string());
            let text = if strip {
                crate::lexer::remove_shell_quotes(&product.text)
            } else {
                product.text.clone()
            };
            let quoted_null =
                text.is_empty() && (!product.text.is_empty() || product.sequence_null);
            let raw = strip.then_some(product.text);
            BraceExpansionWord {
                text,
                raw,
                quoted_null,
                unclosed_backquote_tail,
            }
        })
        .collect()
}

fn untagged_brace_word(text: String) -> BraceExpansionWord {
    BraceExpansionWord {
        text,
        raw: None,
        quoted_null: false,
        unclosed_backquote_tail: None,
    }
}

pub(in crate::executor) fn expand_braces_with_optional_raw(
    word: &str,
    raw: Option<&str>,
) -> Vec<String> {
    expand_braces_with_optional_raw_tagged(word, raw)
        .into_iter()
        .map(|product| product.text)
        .collect()
}

pub(in crate::executor) fn expand_braces_with_optional_raw_tagged(
    word: &str,
    raw: Option<&str>,
) -> Vec<BraceExpansionWord> {
    if let Some(raw) = raw {
        if raw != word {
            let braced = crate::expand::braces::expand_braces_tagged(raw);
            // GNU braces.c brace_expand is a textual rewrite of the word;
            // when it returns the raw word byte-identical there IS no
            // expansion product, so the pass must be transparent: the word
            // continues into expand_word_internal (subst.c:11229) in its
            // original cooked form, quotes and parser markers intact.
            // Quote removal (subst.c:4807 dequote_string) is a late step
            // of that pass, never a pre-pass — flattening the raw text
            // here destroys the W_QUOTED structure that
            // expand_compound_array_assignment (arrayfunc.c:557) reads
            // from the raw body, so `a=('{}' "a $v")` field-split the
            // quoted element (rubash#1504). A quoted or invalid brace
            // group (`'{}'`, `{y}`) makes brace expansion a no-op exactly
            // like an escaped one; only real expansion products (len > 1,
            // or a rewritten single word) take the strip below.
            if braced.len() == 1 && braced[0].text == raw {
                return vec![untagged_brace_word(word.to_string())];
            }
            if braced.len() > 1 || word_contains_brace_group(raw) {
                // The raw-based expansion kept backslash escapes that the
                // lexer would otherwise strip. Strip them so escaped chars
                // render literally, matching GNU bash, while real brace
                // expansion still yields multiple words.
                return tag_brace_products(braced, true);
            }
            // When raw has escaped braces that prevent expansion,
            // but word has lost the escapes and would expand, preserve the
            // raw result to avoid incorrect brace expansion.
            if crate::expand::braces::expand_braces(word).len() > 1 {
                return vec![untagged_brace_word(word.to_string())];
            }
        }
    }

    let braced = crate::expand::braces::expand_braces_tagged(word);
    // GNU bash runs brace expansion on the raw word (backslash escapes
    // intact) and applies quote removal to each result word afterwards
    // (subst.c brace expansion runs before the quote-removal pass on the
    // expanded word list). BraceExpand tokens skip lexer-level quote
    // removal, so strip the escapes here: {a,b\,c} must yield b,c and
    // \{a,b} must yield {a,b} once no expansion is possible.
    if braced.len() > 1 {
        tag_brace_products(braced, true)
    } else if word_contains_brace_group(word) {
        // A brace group can be syntactically present without producing
        // multiple words; quote removal still applies to its escaped text.
        tag_brace_products(braced, true)
    } else {
        tag_brace_products(braced, false)
    }
}

fn word_contains_brace_group(word: &str) -> bool {
    // GNU braces.c brace_expand: braces inside a `${...}`/`$(...)` body are
    // expansion syntax, not brace-expansion candidates -- `a${u-{x,y}}z`
    // renders literally and `declare a=("${x[@]}" "y")` must not be dequoted
    // by the raw re-expansion path. Skip each `$`-opened body through its
    // matching close, tracking nested opens.
    //
    // Braces inside quotes are literal text, never a brace group:
    // brace_gobbler (braces.c) walks the word with quoting state and
    // find_first_valid_brace only accepts an UNQUOTED `{`. A quote-blind
    // scan made `a=('{}' "a $v")` look brace-bearing, so the raw
    // re-expansion path quote-removed the whole operand before parameter
    // expansion and the quoted element field-split (rubash#1504; same
    // false-positive class as the DATA_DOLLAR body case, rubash#416).
    // Single-quoted spans are fully literal; inside double quotes braces
    // are literal too, while `$`-opened bodies stay skipped as above.
    //
    // Fast reject (rubash#437): a brace group needs a literal `{`; without
    // one there is nothing to find and the Vec<char> collection is wasted.
    // (DATA_DOLLAR is multi-byte UTF-8, its bytes >= 0x80, so the byte test
    // cannot produce a false negative for it either.)
    if !word.as_bytes().contains(&b'{') {
        return false;
    }
    let chars: Vec<char> = word.chars().collect();
    let mut escaped = false;
    let mut in_single = false;
    let mut in_double = false;
    let mut open = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
        } else if ch == '\'' && !in_double {
            in_single = true;
        } else if ch == '"' {
            in_double = !in_double;
        } else if (ch == '$' || ch == crate::executor::markers::DATA_DOLLAR)
            && matches!(chars.get(index + 1), Some(&next) if next == '{' || next == '(')
        {
            let open_ch = chars[index + 1];
            let close_ch = if open_ch == '{' { '}' } else { ')' };
            let mut depth = 1usize;
            let mut inner = index + 2;
            let mut inner_escaped = false;
            while inner < chars.len() && depth > 0 {
                let inner_ch = chars[inner];
                if inner_escaped {
                    inner_escaped = false;
                } else if inner_ch == '\\' {
                    inner_escaped = true;
                } else if inner_ch == open_ch {
                    depth += 1;
                } else if inner_ch == close_ch {
                    depth -= 1;
                }
                inner += 1;
            }
            index = inner;
            continue;
        } else if !in_double && ch == '{' {
            open = true;
        } else if !in_double && ch == '}' && open {
            return true;
        }
        index += 1;
    }
    false
}
pub(in crate::executor) fn restore_pathname_escape_markers(word: &str) -> String {
    let word = crate::expand::tilde::tilde::strip_assignment_quote_marker(word);
    let word = word
        .split_once('=')
        .and_then(|(name, value)| {
            value
                .strip_prefix(crate::expand::tilde::tilde::QUOTED_ASSIGNMENT_VALUE)
                .map(|value| format!("{name}={value}"))
        })
        .unwrap_or_else(|| word.to_string());
    word.replace(crate::executor::markers::CTLESC, "")
}

pub(in crate::executor) fn raw_word_suppresses_pathname_expansion(
    raw: Option<&str>,
    metadata: Option<&WordMetadata>,
) -> bool {
    // GNU quoting suppresses pathname expansion per CHARACTER, not per
    // word: a word that mixes unquoted pattern syntax with quoted literal
    // text still expands its unquoted parts. An UNQUOTED extglob opener
    // (`@(`, `!(`, `+(`, `*(`, `?(` — read_token_word's PATTERN_CHAR arm,
    // parse.y:5466-5489, consumes the group as pattern text) keeps the
    // whole word a live pattern even when the group's characters are
    // quoted: `@('a b')` matches the file `a b` with the quoted space
    // literal (rubash#350; glob.c udequote_pathname strips the quoting
    // inside the group). The recorded-patterns half stays as the
    // suppression for words whose glob characters were all quoted away.
    raw_word_is_quoted(raw)
        && !raw.is_some_and(|raw| raw_has_unquoted_extglob_operator(raw))
        && !raw
            .is_some_and(|raw| raw_has_unquoted_expansion(raw) && !raw_has_quoted_glob_chars(raw))
        && metadata
            .map(|metadata| metadata.pathname_patterns.is_empty())
            .unwrap_or(true)
}

/// Whether `raw` contains an expansion unit — `$name`, `${...}`, `$(...)`,
/// `$((...))`, or a backtick substitution — OUTSIDE every quoted span.
/// Bytes produced by such a unit are glob-active in GNU: subst.c
/// expand_word_internal CTLESC-protects only characters that were quoted,
/// so an unquoted expansion's result merges into the word unprotected and
/// its metacharacters pathname-expand even when another segment of the
/// word is quoted. A word carrying one must therefore not take the
/// whole-word suppression above (rubash#4444: modernish's countfiles does
/// `set -- "${_Msh_cF_dir}"/${_Msh_cF_pat}` — quoted dir, pattern from a
/// variable — and the literal pattern came back unexpanded, so the count
/// stayed 0 and builtin.t 029 reported 'wrong number' against the correct
/// `command set --` result). Expansions inside `"..."` are quoted and do
/// not count; `$'...'` is a literal span, not an expansion; `\$` is a
/// literal dollar.
fn raw_has_unquoted_expansion(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            // Outside single quotes a backslash escapes the next byte, so
            // `\$` is a literal dollar, never an expansion introducer.
            // (Inside double quotes the same skip covers the CBSDQUOTE
            // set; before any other byte the backslash is literal, and
            // skipping its follower cannot hide a `$` or backtick.)
            index += 2;
            continue;
        }
        if in_double {
            // Quoted expansions do not count, but their bodies must be
            // skipped whole so a quote byte inside one cannot desync the
            // span tracking.
            match ch {
                '"' => in_double = false,
                '$' if chars.get(index + 1) == Some(&'{') => {
                    index = skip_raw_braced_parameter(&chars, index + 2);
                    continue;
                }
                '$' if chars.get(index + 1) == Some(&'(') => {
                    index = skip_raw_command_substitution(&chars, index + 2);
                    continue;
                }
                '`' => {
                    index = skip_raw_backtick(&chars, index + 1);
                    continue;
                }
                _ => {}
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '`' => return true,
            '$' => match chars.get(index + 1) {
                Some('\'') => {
                    index = skip_raw_ansi_c_span(&chars, index + 2);
                    continue;
                }
                Some('"') => {
                    // $"..." locale string: a quoted span.
                    in_double = true;
                    index += 2;
                    continue;
                }
                Some(&next) if is_unquoted_expansion_start(next) => return true,
                _ => {}
            },
            _ => {}
        }
        index += 1;
    }
    false
}

/// Whether any quoted span of `raw` carries a glob metacharacter
/// (`*`, `?`, `[`) in its raw text. Spans counted: single-quoted,
/// double-quoted and ANSI-C spans, plus quoted spans nested inside a
/// `${...}` body — quotes there are expansion-word syntax, so
/// `${x:-'*.mm'}` produces a literal `*.mm` in GNU. Spans inside
/// `$(...)` and backticks are the inner command's own syntax and are
/// skipped whole (their results are unquoted data), as are `$(...)`
/// bodies inside double quotes.
///
/// This bounds the carve-out in raw_word_suppresses_pathname_
/// expansion: expansion results are glob-active, but characters that
/// were quoted are protected in GNU by CTLESC, and rubash's
/// expansion does not CTLESC-protect every quoted producer (single-
/// quoted segments adjacent to an expansion, quoted defaults inside
/// `${...}`) — the glob stage would treat their metacharacters as
/// live. When a quoted span carries a metacharacter the whole-word
/// suppression therefore stays, exactly as on master; the residual
/// divergence (an unquoted expansion pattern in the SAME word as a
/// quoted metacharacter stays literal too) is pre-existing and
/// narrower than the mispredicted glob. Words whose quoted spans
/// carry no metacharacters — the modernish shape, quoted directory
/// plus expansion pattern — are unaffected.
fn raw_has_quoted_glob_chars(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else if matches!(ch, '*' | '?' | '[') {
                return true;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            index += 2;
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '*' | '?' | '[' => return true,
                '$' if chars.get(index + 1) == Some(&'{') => {
                    // A ${...} inside double quotes is still quoted
                    // text: scan the body bytes for metacharacters
                    // without letting quote bytes inside it desync
                    // the span.
                    let end = skip_raw_braced_parameter(&chars, index + 2).min(chars.len());
                    if chars[index + 2..end]
                        .iter()
                        .any(|c| matches!(c, '*' | '?' | '['))
                    {
                        return true;
                    }
                    index = end;
                    continue;
                }
                '$' if chars.get(index + 1) == Some(&'(') => {
                    index = skip_raw_command_substitution(&chars, index + 2);
                    continue;
                }
                '`' => {
                    index = skip_raw_backtick(&chars, index + 1);
                    continue;
                }
                _ => {}
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            '$' => match chars.get(index + 1) {
                Some('\'') => {
                    let end = skip_raw_ansi_c_span(&chars, index + 2);
                    if chars[index + 2..end]
                        .iter()
                        .any(|c| matches!(c, '*' | '?' | '['))
                    {
                        return true;
                    }
                    index = end;
                    continue;
                }
                Some('"') => {
                    in_double = true;
                    index += 2;
                    continue;
                }
                // Step INTO a ${...} body rather than skipping it:
                // quoted spans inside are expansion-word syntax and
                // their metacharacters count (see the doc above).
                // A $(...) body is an inner command: skip it whole.
                Some('{') => {
                    index += 2;
                    continue;
                }
                Some('(') => {
                    index = skip_raw_command_substitution(&chars, index + 2);
                    continue;
                }
                _ => {}
            },
            _ => {}
        }
        index += 1;
    }
    false
}

/// Bytes that can follow an unquoted `$` to open an expansion: a name
/// start, a digit or special parameter, or a `${`/`$(`/`$((` introducer.
/// Anything else (notably end-of-word and whitespace) leaves `$` literal.
fn is_unquoted_expansion_start(ch: char) -> bool {
    matches!(
        ch,
        'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '{' | '(' | '@' | '*' | '#' | '?' | '-' | '$'
            | '!'
    )
}

/// Whether the raw word text contains an extglob operator group introducer
/// (`@(`, `!(`, `+(`, `*(`, `?(`) outside any quoting span. Mirrors the
/// lexer's PATTERN_CHAR check (parse.y:5466: the operator must be unquoted
/// for read_token_word to consume `(` as pattern-group text).
fn raw_has_unquoted_extglob_operator(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if !single {
            if let Some(next) =
                crate::parser::pathname_pattern::skip_nested_expansion(&chars, index)
            {
                index = next;
                continue;
            }
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        if !single
            && !double
            && matches!(ch, '@' | '!' | '+' | '*' | '?')
            && chars.get(index + 1) == Some(&'(')
        {
            return true;
        }
        index += 1;
    }
    false
}

pub(in crate::executor) fn raw_word_is_fully_single_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    // Quote-aware tiling: the raw word is fully single quoted only when
    // single-quoted spans cover every character. A naive starts/ends check
    // misread ''"$@"'' and ''$v'' (single spans around unquoted content) as
    // literal data, so the word reached argv unexpanded (quote4.sub).
    // Whitelist admission: tiling from position 0 needs the first byte to
    // be `'`, so skip the Vec<char> collect on every unquoted word (the
    // loop-body common case). A leading `'` runs the full tiler unchanged.
    if !raw.as_bytes().starts_with(b"'") {
        return false;
    }
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() < 2 || chars[0] != '\'' {
        return false;
    }
    let mut in_single = false;
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\'' => {
                in_single = !in_single;
                index += 1;
            }
            // A backslash escape outside quotes is lexer-resolved literal
            // data (e.g. the '\'' splice inside eval bodies): it must not
            // demote the word to the expansion path, or the eval reparse
            // sees mangled text (bashdb_compat eval_reparse case).
            '\\' if !in_single => {
                if index + 1 >= chars.len() {
                    return false;
                }
                index += 2;
            }
            _ if in_single => {
                index += 1;
            }
            _ => return false,
        }
    }
    !in_single
}

/// Does the raw word contain a quoted-null contributor: an empty
/// `''`/`""`/`$''` span, or a quoted pure reference that expands empty?
/// GNU retains an all-empty expansion as one empty argument whenever the
/// word saw one: expand_word_internal's discard branch is
/// `had_quoted_null || (quoted_dollar_at == 0 && PARTIALLY_QUOTED)`
/// (subst.c:12026-12035; the ''/"" cases add CTLNUL and set
/// had_quoted_null at 11841-11847 / 11940-11944). Reaching this check
/// already means the word carried a positional-`@`-list source whose
/// expansion came back empty, so no @-recognition is needed here:
/// `''"${a[@]}"`, `""${@/*}"` and `"$x""${@#p}"` (x unset) all retain
/// `<>` — quote4.sub `n "$@"''` with no positional parameters is 1,
/// not 0.
pub(in crate::executor) fn raw_quoted_at_word_has_quoted_null(
    raw: &str,
    executor: &Executor,
) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut saw_quoted_null = false;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '\'' => {
                let start = index;
                index += 1;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index < chars.len() && index == start + 1 {
                    saw_quoted_null = true;
                }
                index += 1;
            }
            '"' => {
                index += 1;
                let mut content = String::new();
                while index < chars.len() && chars[index] != '"' {
                    if chars[index] == '\\' && index + 1 < chars.len() {
                        content.push(chars[index + 1]);
                        index += 2;
                        continue;
                    }
                    content.push(chars[index]);
                    index += 1;
                }
                if index < chars.len() {
                    index += 1;
                    if content.is_empty() || quoted_pure_reference_expands_empty(&content, executor)
                    {
                        saw_quoted_null = true;
                    }
                }
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                // ANSI-C span: $'' is an empty quoted string; any other
                // $'...' has content.
                index += 2;
                let start = index;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index == start {
                    saw_quoted_null = true;
                }
                index += 1;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                // The braced body keeps its quotes: scan it verbatim so a
                // ${x+"$@"''} alternate still exposes its quoted-null spans.
                index += 2;
            }
            '`' => {
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    saw_quoted_null
}

/// GNU subst.c:12026-12052 expand_word_internal tail for a word whose
/// expansion came back EMPTY: one empty field survives iff
///
///     had_quoted_null || (quoted_dollar_at == 0 && PARTIALLY_QUOTED)
///
/// and the word is discarded for UNQUOTED, for quoted_dollar_at, and for
/// WHOLLY_QUOTED without a quoted null (both else arms drop the word).
///
/// quoted_dollar_at (raw-level): a double-quoted span containing a
/// positional/array @-list (`$@`, `${@}`, `${...[@]}`) — its pieces merge
/// into the list, and an empty list swallows them WITHOUT flagging a
/// quoted null: `"$xxx$@"` is 0 fields while `"$xxx""$@"` is 1.
///
/// had_quoted_null (raw-level): a word-level ''/""/$'' literal-empty
/// span, or — reaching this check means the whole word expanded to
/// nothing — a "..." span carrying an expansion but no @-list (it must
/// have produced empty output itself: "$(true)" in `"$(true)""$@"`).
/// Quoting inside a ${...} body or a substitution does not count: those
/// are operands of that expansion, not the word's own quoting
/// (`recho ${v= ''}` on empty output is ZERO fields — UNQUOTED).
pub(in crate::executor) fn raw_empty_word_keeps_field(raw: &str, executor: &Executor) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut saw_quote = false;
    let mut quoted_dollar_at = false;
    let mut had_quoted_null = false;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            // Quotes inside a ${...} body or a command/arithmetic
            // substitution are operands of that expansion — not the word's
            // own quoting (quoted_state keys on word-level quote state):
            // `${v= ''}` is UNQUOTED, and GNU discards its empty result.
            '$' if chars.get(index + 1) == Some(&'{') => {
                let rest: String = chars[index + 2..].iter().collect();
                match matching_parameter_brace(&rest) {
                    Some(end) => {
                        index += 2 + rest[..end].chars().count() + 1;
                    }
                    None => index += 2,
                }
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                    .unwrap_or(chars.len());
            }
            '`' => {
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            '\'' => {
                saw_quote = true;
                let start = index;
                index += 1;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index == start + 1 {
                    had_quoted_null = true;
                }
                index += 1;
            }
            '"' => {
                saw_quote = true;
                index += 1;
                let start = index;
                while index < chars.len() && chars[index] != '"' {
                    if chars[index] == '\\' && index + 1 < chars.len() {
                        index += 2;
                        continue;
                    }
                    // A `${...}`/`$(...)` inside the span nests its own
                    // quoting (parse.y:3877 parse_matched_pair /
                    // parse_comsub): a `"` there does not close this span.
                    if chars[index] == '$' && chars.get(index + 1) == Some(&'{') {
                        let rest: String = chars[index + 2..].iter().collect();
                        match matching_parameter_brace(&rest) {
                            Some(end) => {
                                index += 2 + rest[..end].chars().count() + 1;
                                continue;
                            }
                            None => break,
                        }
                    }
                    if chars[index] == '$' && chars.get(index + 1) == Some(&'(') {
                        index = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                            .unwrap_or(chars.len());
                        continue;
                    }
                    index += 1;
                }
                let content: String = chars[start..index].iter().collect();
                index += 1;
                match quoted_span_at_list(&content, executor) {
                    // An @-list with ZERO elements: chk_atstar set
                    // quoted_dollar_at and the empty list swallowed the
                    // span's other empty pieces — no quoted null
                    // ("$xxx$@" is 0 fields).
                    Some(true) => quoted_dollar_at = true,
                    // An @-list with elements — all necessarily empty (the
                    // word expanded to nothing): each is a quoted null
                    // element, like "${arr[@]:+x}" on arr=('') — keep.
                    Some(false) => had_quoted_null = true,
                    // "" is a literal quoted null; a nonempty span at this
                    // gate expanded empty — a quoted null too
                    // (subst.c:11841-11847).
                    None => had_quoted_null = true,
                }
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                saw_quote = true;
                index += 2;
                let span_start = index;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
                if index == span_start {
                    had_quoted_null = true;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    if had_quoted_null {
        return true;
    }
    if quoted_dollar_at {
        return false;
    }
    // PARTIALLY_QUOTED: the raw word has quoting but is not wholly quoted
    // (raw_word_is_quoted). At this point the expansion produced nothing,
    // so the quoted section produced an empty result and GNU keeps one
    // empty field (subst.c:12031).
    saw_quote && !raw_word_is_quoted(Some(raw))
}

/// Whether a double-quoted span's content carries an @-list at depth 0,
/// and whether that list is EMPTY:
///   Some(true)  — a `$@`, `${@...}`, or `${...[@]...}` whose expansion
///                 took the @-LIST path and produced zero elements
///                 (chk_atstar's quoted_dollar_at case, subst.c:7635-7639:
///                 the empty list swallows the span's pieces — `"$xxx$@"`
///                 and `"${@:+x}"` on an empty $@ are 0 fields).
///   Some(false) — the span produced a quoted-null scalar or a list of
///                 empty elements, keeping one empty field:
///                 `"${arr[@]:+x}"` on arr=(''), `"${arr2[@]:+x}"` with
///                 arr2 unset (the `+` set-check never expands a list),
///                 `"${@:-}"` (the alternate produces a scalar).
///   None        — no top-level @-list in the span.
/// A `$@` nested inside a `${...}` operand (`"${foo=$@}"`) is NOT at word
/// level — its list merges into the braced result, not the word's
/// pieces — so it does not count.
fn quoted_span_at_list(content: &str, executor: &Executor) -> Option<bool> {
    let chars: Vec<char> = content.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '$' if chars.get(index + 1) == Some(&'@') => {
                return Some(executor.shell_state.positional_window().is_empty());
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                let rest: String = chars[index + 2..].iter().collect();
                let Some(end) = matching_parameter_brace(&rest) else {
                    index += 2;
                    continue;
                };
                let inner: String = rest[..end].chars().collect();
                if inner.starts_with('@') {
                    let positional = executor.shell_state.positional_window();
                    return Some(match at_operator_kind(&inner[1..]) {
                        // `${@:-x}`-family: the operator yields a scalar
                        // word, not the positional list.
                        AtOperator::Scalar => false,
                        // List ops and the `+` set-check both expand the
                        // @-list — empty positionals mean an empty list.
                        _ => positional.is_empty(),
                    });
                }
                let name_end = inner
                    .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                    .unwrap_or(inner.len());
                if inner[name_end..].starts_with("[@]") {
                    let name = &inner[..name_end];
                    let elements = executor.array_subscript_range_values(name, 0, None);
                    return Some(match at_operator_kind(&inner[name_end + 3..]) {
                        // `${arr[@]:-x}`-family: scalar result.
                        AtOperator::Scalar => false,
                        // `+` only expands the list when the array is SET:
                        // unset -> scalar '' (quoted null, keep).
                        AtOperator::SetCheck => elements.is_some_and(|v| v.is_empty()),
                        // The list itself expands: unset OR zero-element
                        // arrays are empty lists (quoted_dollar_at).
                        AtOperator::List => elements.is_none_or(|v| v.is_empty()),
                    });
                }
                index += 2 + inner.chars().count() + 1;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                    .unwrap_or(chars.len());
            }
            '`' => {
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

/// The operator family following `@` or `[@]` inside `${...}`:
///   List     — bare/slice/pattern/substitution/transform ops that expand
///              the @-list itself (`${@}`, `${@:0:2}`, `${@#p}`, `${@Q}`).
///   SetCheck — `+` (with or without `:`): GNU expands the parameter's
///              list for the set test, so chk_atstar still runs
///              (`"${@:+x}"` on an empty $@ is 0 fields).
///   Scalar   — `-`/`=`/`?` (with or without `:`): the operator produces
///              a scalar word — no @-list expansion, so an empty result
///              is a quoted null (`"${@:-}"` on an empty $@ is `argv[1] = <>`).
#[derive(Clone, Copy)]
enum AtOperator {
    List,
    SetCheck,
    Scalar,
}

fn at_operator_kind(rest: &str) -> AtOperator {
    let first = rest.chars().next();
    if first == Some(':') {
        let op = rest[1..].chars().next();
        return match op {
            Some('+') => AtOperator::SetCheck,
            Some('-' | '=' | '?') => AtOperator::Scalar,
            // `${@:0}` / `${@: -1}` — subscript slice keeps the list.
            _ => AtOperator::List,
        };
    }
    match first {
        Some('+') => AtOperator::SetCheck,
        Some('-' | '=' | '?') => AtOperator::Scalar,
        _ => AtOperator::List, // bare, slices handled above, transforms
    }
}

/// "$e" / "${e}" with a currently empty (or unset) value is a quoted null
/// for the retention rule above. Only pure name references qualify;
/// command/arithmetic substitutions stay out (they must not run twice).
fn quoted_pure_reference_expands_empty(content: &str, executor: &Executor) -> bool {
    let Some(name) = content
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
        .or_else(|| content.strip_prefix('$'))
    else {
        return false;
    };
    if !(is_shell_name(name)
        || name.chars().all(|ch| ch.is_ascii_digit()) && !name.is_empty()
        || matches!(name, "?" | "!" | "#" | "-" | "$"))
    {
        return false;
    }
    if name.chars().all(|ch| ch.is_ascii_digit()) {
        let position: usize = name.parse().unwrap_or(usize::MAX);
        if position == 0 {
            return executor.script_name_value().is_empty();
        }
        return executor
            .shell_state
            .positional_window()
            .get(position - 1)
            .is_none_or(|value| value.is_empty());
    }
    executor
        .dynamic_parameter_value(name)
        .or_else(|| executor.shell_variable_value(name))
        .or_else(|| executor.session_env_var_exact(name))
        .is_none_or(|value| value.is_empty())
}

/// A braced `[@]` list reference inside an alternate word, in the plain
/// form (`"${a[@]}"`) or an operator/slice form (`"${a[@]:0:2}"`,
/// `"${a[@]#p}"`, `${a[@]/x/y}`): every one of these expansions returns
/// a word list (one word per element). GNU parameter_brace_expand_rhs
/// routes the alternate through expand_string_for_rhs (subst.c:7993)
/// and a multi-word result (`l->next`, subst.c:8023-8027) sets
/// *qdollaratp, so the alternate keeps one field per element —
/// `${b[@]+"${b[@]:0:2}"}` with b=("" x) yields TWO fields, the first an
/// empty quoted field (rubash#315). The `-`/`+`/`=`/`?` operators on
/// `[@]` produce a single word and stay out of this class.
fn alternate_contains_braced_at_list_reference(alternate: &str) -> bool {
    let mut search_from = 0usize;
    while let Some(found) = alternate[search_from..].find("[@]") {
        let after = search_from + found + "[@]".len();
        match alternate[after..].chars().next() {
            Some('}' | ':' | '#' | '%' | '/' | '^' | ',') => return true,
            _ => {}
        }
        search_from += found + 1;
    }
    false
}

/// Field split an alternate expansion that carries QUOTED_NULL_MARKER
/// (empty quoted spans). The marker rides inside fields like ordinary
/// data; after the split the markers are stripped, and a field that
/// consisted only of quoted-null markers is kept as an empty argument
/// (subst.c list_string:3181-3186 QUOTED_NULL branch + remove_quoted_nulls).
fn field_split_values_with_quoted_nulls(value: &str, ifs: Option<&str>) -> Vec<String> {
    field_split_values_with_ifs(value, ifs)
        .into_iter()
        .map(|field| {
            // BARE carriers only: a typed `$'\uE002'` arrives E400-escaped
            // and is user data — the escaped member neither marks an empty
            // field nor strips here (rubash#840).
            let had_quoted_null = crate::executor::markers::contains_bare_sentinel(
                &field,
                crate::executor::embedded_mutations::QUOTED_NULL_MARKER,
            );
            let stripped = crate::executor::markers::restore_bare_sentinels(
                &field,
                &[(crate::executor::embedded_mutations::QUOTED_NULL_MARKER, "")],
            );
            match stripped.is_empty() {
                true if had_quoted_null => String::new(),
                _ => stripped,
            }
        })
        .collect()
}

pub(in crate::executor) fn raw_word_is_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    // Fast reject (rubash#437): the answer can only be true when the word
    // contains a quote byte or a `$`/backtick that could introduce a quoted
    // span. Loop bodies are dominated by plain `$i`/`$((...))`/`[` words
    // that hold none of those bytes, so a byte scan avoids collecting the
    // whole word into a `Vec<char>` on every expansion. Multi-byte UTF-8
    // bytes are all >= 0x80 and never equal an ASCII delimiter, so this is
    // exact for any input.
    if !raw.bytes().any(|b| matches!(b, b'\'' | b'"' | b'$' | b'`')) {
        return false;
    }
    let chars = raw.chars().collect::<Vec<_>>();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\'' | '"' => return true,
            // A `$'...'` span is a QUOTED SEGMENT, not outer quoting of the
            // whole word: GNU sets W_QUOTED per quoted segment, and the
            // decoded bytes leave the lexer already data-protected (E010/
            // E011 quote carriers, ANSI_C_IFS_GUARD blanks, CTLESC'd glob
            // metachars — the add_quoted_string model of parse.y:5560-5575),
            // so the REST of the word keeps its unquoted split/glob
            // semantics (`$c$'\n'g` field-splits $c's result at IFS
            // whitespace, rubash#379). Skip the span like ${...}/$(...) —
            // only quotes OUTSIDE any span quote the word.
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index = skip_raw_ansi_c_span(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'"') => {
                return true;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                // Quotes inside a braced parameter expansion (e.g. the
                // double quote in a default/alternate word) are word syntax,
                // not outer quoting: bash only treats the whole word as quoted
                // when the braced expansion itself is quoted. Skip the braced
                // body so an unquoted word still word-splits its result.
                index = skip_raw_braced_parameter(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
                continue;
            }
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    false
}

fn raw_has_quoted_empty_suffix(raw: &str) -> bool {
    raw.ends_with("''") || raw.ends_with("\"\"")
}

/// GNU expand_word_internal's `quoted_state != UNQUOTED` at the word's top
/// level: any `'...'`/`"..."` span, a `$'...'`/`$"..."` construct, or a
/// backslash escape makes the word PARTIALLY_QUOTED — which keeps one
/// empty field when the whole expansion is null (subst.c:12026-12048).
/// Quoting bytes inside `${...}`/`$(...)`/`` `...` `` belong to the inner
/// construct and do not count (`${v=''}` is an UNQUOTED word).
fn raw_word_is_partially_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    if !raw
        .bytes()
        .any(|b| matches!(b, b'\'' | b'"' | b'\\' | b'$' | b'`'))
    {
        return false;
    }
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\'' | '"' | '\\' => return true,
            '$' if chars.get(index + 1) == Some(&'\'') => return true,
            '$' if chars.get(index + 1) == Some(&'"') => return true,
            '$' if chars.get(index + 1) == Some(&'{') => {
                index = skip_raw_braced_parameter(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
                continue;
            }
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// Whitelist predicates for the IFS-marking skip in `expand_command_word`
/// (rubash#117 discipline: doubt falls through to the full passes).
/// `ifs_literal_marks_possible` is false exactly when `mark_literal_ifs_chars`
/// cannot insert a mark (its only mutation needs a non-blank IFS char);
/// `raw_has_ifs_quote_bytes` is false exactly when `mark_quoted_ifs_from_raw`
/// cannot record a position (every recording arm needs `'`, `"`, or `\`).
fn ifs_literal_marks_possible(ifs: &str) -> bool {
    ifs.bytes().any(|b| !matches!(b, b' ' | b'\t' | b'\n'))
}

fn raw_has_ifs_quote_bytes(raw: &str) -> bool {
    raw.bytes().any(|b| matches!(b, b'\'' | b'"' | b'\\'))
}

/// Mark literal IFS characters in the word with \x1c so the field splitter
/// keeps them as field data. GNU marks literal word characters with CTLESC
/// during expansion (subst.c expand_word_internal), so only characters that
/// come from variable/command expansion (without CTLESC) are eligible for
/// IFS splitting. Rubash's expansion does not carry CTLESC, so we mark
/// literal IFS characters here before expansion; the \x1c sentinel passes
/// through the expansion walker unchanged and the field splitter consumes
/// it (arrays.rs split_ifs_whitespace / split_mixed_ifs / the
/// non-whitespace IFS path).
///
/// Only non-whitespace IFS characters are marked: whitespace IFS characters
/// (space, tab, newline) are already consumed as word boundaries by the
/// lexer, so literal whitespace never reaches field splitting. Quoted-segment
/// whitespace protection is handled separately by mark_quoted_ifs_from_raw
/// (rubash#743), which uses the raw word's quote positions.
pub(in crate::executor) fn mark_literal_ifs_chars(word: &str, ifs: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut output = String::with_capacity(word.len());
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '$' {
            if let Some(&next) = chars.get(index + 1) {
                if next == '\'' || next == '"' {
                    // $'...' / $"..." — copy through, skip the span. The
                    // ANSI-C content is already lexer-decoded (with its own
                    // IFS guards); the locale span's quotes are operators,
                    // not outer quoting of the word.
                    output.push(ch);
                    output.push(next);
                    index += 2;
                    while index < chars.len() && chars[index] != next {
                        if chars[index] == '\\' && index + 1 < chars.len() {
                            output.push(chars[index]);
                            index += 1;
                        }
                        output.push(chars[index]);
                        index += 1;
                    }
                    if index < chars.len() {
                        output.push(chars[index]);
                        index += 1;
                    }
                    continue;
                }
                if is_shell_name_start(next) {
                    // $name — copy through, skip the name characters
                    output.push(ch);
                    index += 1;
                    while index < chars.len() && is_shell_name_char(chars[index]) {
                        output.push(chars[index]);
                        index += 1;
                    }
                    continue;
                }
                if next == '{' {
                    // ${...} — copy through, skip the braced parameter body
                    output.push(ch);
                    index += 1;
                    // rubash#743 followup: the raw-skip helpers return
                    // beyond-the-buffer sentinels for UNCLOSED quotes or
                    // sub-scans ("scan to EOF"), and a sentineled end above
                    // the buffer length panicked the copy loop below with an
                    // index-out-of-bounds (`${v/\'/x}` in a word, probe
                    // 2026-10-18). Clamp to the buffer: an unclosed body is
                    // copied verbatim, which is exactly what GNU's word
                    // contains at this stage.
                    let end = skip_raw_braced_parameter(&chars, index + 1).min(chars.len());
                    while index < end {
                        output.push(chars[index]);
                        index += 1;
                    }
                    continue;
                }
                if next == '(' {
                    // $(...) or $((...))
                    output.push(ch);
                    index += 1;
                    if chars.get(index + 1) == Some(&'(') {
                        // $((...)) — copy through, skip until matching ))
                        output.push(chars[index]);
                        index += 1;
                        output.push(chars[index]);
                        index += 1;
                        let mut depth = 1usize;
                        while index < chars.len() {
                            if chars[index] == '(' {
                                depth += 1;
                            } else if chars[index] == ')' {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    output.push(chars[index]);
                                    index += 1;
                                    if index < chars.len() && chars[index] == ')' {
                                        output.push(chars[index]);
                                        index += 1;
                                    }
                                    break;
                                }
                            }
                            output.push(chars[index]);
                            index += 1;
                        }
                    } else {
                        // $(...) — copy through, skip until matching )
                        // rubash#875: the same beyond-the-buffer sentinel the
                        // braced branch clamps above — an unclosed $( whose
                        // quoted span ends in a trailing backslash (the word
                        // is $("a\ ) makes skip_raw_command_substitution
                        // return len+1 through skip_raw_quote's `index += 2`,
                        // and an unclamped copy loop then indexes chars[len]
                        // and panics the whole shell (release-journey P7
                        // panic, command_prepare.rs:3919, run 39233051251).
                        // Clamp to the buffer: an unclosed body is copied
                        // verbatim, which is exactly what the word contains
                        // at this stage.
                        let end = skip_raw_command_substitution(&chars, index + 1).min(chars.len());
                        while index < end {
                            output.push(chars[index]);
                            index += 1;
                        }
                    }
                    continue;
                }
                if matches!(next, '?' | '$' | '!' | '@' | '*' | '#' | '-' | '0'..='9') {
                    // $special — copy through, skip one character
                    output.push(ch);
                    index += 1;
                    output.push(chars[index]);
                    index += 1;
                    continue;
                }
                // $ followed by something else — literal $
                output.push(ch);
                index += 1;
                continue;
            }
            // $ at end of word — literal $
            output.push(ch);
            index += 1;
            continue;
        }
        if ch == '`' {
            // Backtick — copy through, skip the body
            // rubash#875: same sentinel clamp as the $() branch above — a
            // trailing backslash inside an unclosed backtick span (the word
            // is `a\ ) sends skip_raw_backtick past the buffer (the
            // `index += 2` escape hop), and the copy loop below would index
            // chars[len] and panic the shell.
            output.push(ch);
            index += 1;
            let end = skip_raw_backtick(&chars, index).min(chars.len());
            while index < end {
                output.push(chars[index]);
                index += 1;
            }
            continue;
        }
        if ch == '\\' {
            // Escape sequence — copy through
            output.push(ch);
            index += 1;
            if index < chars.len() {
                output.push(chars[index]);
                index += 1;
            }
            continue;
        }
        // Protected markers from the lexer — copy through
        if matches!(
            ch,
            DATA_DOLLAR
                | crate::executor::markers::DATA_BACKTICK
                | crate::executor::markers::DATA_SQUOTE
                | crate::executor::markers::DATA_DQUOTE
                | crate::executor::markers::DATA_BACKSLASH
                | crate::executor::markers::PARAM_NAME_END_MARKER
        ) {
            output.push(ch);
            index += 1;
            continue;
        }
        // CTLESC (\x11) — protects the next character, copy both through
        if ch == crate::executor::markers::CTLESC {
            output.push(ch);
            index += 1;
            if index < chars.len() {
                output.push(chars[index]);
                index += 1;
            }
            continue;
        }
        // Existing \x1c markers — copy through with the protected char. The
        // byte is dual-role (markers.rs QUOTED_WORD_VALUE_PREFIX): when the
        // lexer's mark_quoted_assignment_value placed it after the `=` of a
        // quoted assignment-shaped word (`t3=\x1c${q%%:*}`, the quoted-RHS
        // signal), the next character is the RHS's first character and may
        // open an expansion unit. Swallowing it here as "the protected
        // char" desyncs the scanner past the `$`/backtick introducer, the
        // `${...}` body then falls to the literal arm, and every IFS char
        // inside the pattern text gets spuriously guarded — with IFS=:,
        // `${q%%:*}` reached the pattern matcher as `\x1c:*` and matched
        // nothing (rubash#175 PATH probes). Only take a payload character
        // that cannot start a unit; let the unit arms below own `$`,
        // backtick, and their carrier forms.
        if ch == crate::executor::markers::IFS_GLUE {
            output.push(ch);
            index += 1;
            let opens_unit = chars.get(index).is_some_and(|next| {
                matches!(
                    *next,
                    '$' | '`' | DATA_DOLLAR | crate::executor::markers::DATA_BACKTICK
                )
            });
            if !opens_unit && index < chars.len() {
                output.push(chars[index]);
                index += 1;
            }
            continue;
        }
        // Literal character — mark non-whitespace IFS chars with \x1c.
        // (Quoted-segment IFS protection is handled by
        // mark_quoted_ifs_from_raw using the raw word; the cooked word here
        // has no quote positions left to track.)
        if ifs.contains(ch) && !matches!(ch, ' ' | '\t' | '\n') {
            output.push(crate::executor::markers::IFS_GLUE);
        }
        output.push(ch);
        index += 1;
    }
    output
}

/// rubash#743: protect IFS chars that appear inside `'...'`/`"..."` segments
/// of the raw word. The cooked word has already lost quote positions, so we
/// re-parse the raw word, simulate quote removal, and verify the result
/// matches the cooked word before applying \x1c marks. If the simulation
/// diverges (complex lexer transformations), we bail out without marking
/// rather than misaligning.
///
/// rubash#868: the simulator is carrier-aware. The lexer cook
/// (lexer/quotes.rs `remove_shell_quotes` and its cursor walk) replaces
/// quote-source bytes with the markers.rs carrier protocol on its way out,
/// and a raw word whose cook produces or keeps carriers used to compare
/// unequal to the simulation on every char — the mark pass silently
/// degraded to the coarse split-everything-or-nothing fallback exactly for
/// the words that most need the per-char rule. The simulator now replays
/// the walk's carrier arms per the markers.rs registry:
///
/// - backslash escapes (in and out of quote spans) cook to DATA_DOLLAR /
///   DATA_BACKTICK / DATA_SQUOTE / DATA_BACKSLASH / DATA_DQUOTE; escaped
///   IFS blanks cook to the ANSI_C_IFS_GUARD pair (self-guarded — split
///   sites convert the guard to IFS_GLUE, so no extra mark is recorded);
///   escaped pattern-significant chars cook to CTLESC pairs;
/// - `'...'` spans cook `$`/`` ` ``/`"` to their DATA_* carriers;
/// - `"..."` spans additionally cook `'` to DATA_SQUOTE and the glob set
///   `* ? [ @ + !` to CTLESC pairs, and a `$` that starts no expansion to
///   DATA_DOLLAR (GNU parse.y skip_double_quoted);
/// - `$'...'` decodes through the authoritative ANSI-C pipeline
///   (`decode_ansi_c_quoted` + `escape_decoded_ansi_c_quotes`), whose
///   output carries the same E010/E011/E401/CTLESC quoting the lexer emits;
/// - `$"..."` enters the double-quote rules with the `$` dropped;
/// - an unbraced `$name` keeps the walk's pending_name protocol: the next
///   `$`/`'`/`"`/`\` trigger first emits PARAM_NAME_END_MARKER.
///
/// Quoted-segment IFS chars (including escaped and ANSI-C-decoded ones) are
/// recorded and marked. A char that an IFS_GLUE in cooked_with_marks
/// already protects is not marked a second time: the splitter consumes a
/// glue as "protect the next char", so a doubled glue would spend the first
/// on the second and release the IFS char itself (the #868 battery: with
/// IFS=:, `"a:b"$w` used to split its quoted colon through exactly that
/// double mark).
///
/// GNU subst.c:11639-11673 CTLESC-protects quoted source characters during
/// expansion; the field splitter (subst.c:3119 list_string) skips them.
/// This is the rubash port for the mixed-quote case: `"a b"$w` must protect
/// the quoted space while the unquoted `$w` result still splits.
/// Verbatim `"..."` span copy for the IFS-marking simulator (arm-for-arm
/// with lexer/quotes.rs copy_double_quoted_raw): `\` pairs through, an
/// unquoted `"` closes, and a nested `$(...)` recurses into
/// copy_comsub_body_verbatim_for_ifs_marking so a `"` inside it cannot close
/// the outer span (rubash#880). `*index` enters just past the opening `"`.
fn copy_dquote_span_verbatim_for_ifs_marking(
    simulated: &mut String,
    raw_chars: &[char],
    index: &mut usize,
) {
    while *index < raw_chars.len() {
        let ch = raw_chars[*index];
        simulated.push(ch);
        *index += 1;
        match ch {
            '"' => break,
            '\\' => {
                if let Some(escaped) = raw_chars.get(*index).copied() {
                    simulated.push(escaped);
                    *index += 1;
                }
            }
            '$' if raw_chars.get(*index).copied() == Some('(') => {
                simulated.push('(');
                *index += 1;
                copy_comsub_body_verbatim_for_ifs_marking(simulated, raw_chars, index);
            }
            _ => {}
        }
    }
}

/// Verbatim `$(...)` body copy for the IFS-marking simulator, case-aware
/// (arm-for-arm with lexer/quotes.rs copy_dollar_paren_body_raw; GNU
/// parse.y:4451 parse_comsub + parse.y:3465-3468 special_case_tokens via
/// lexer::skip::update_command_substitution_case_depth). `*index` enters
/// just past the opening `$(`.
///
/// Every byte is pushed verbatim — inner quotes are syntax, so no IFS marks
/// are recorded inside — and the loop only determines the true span end: a
/// pattern `)` while `case_depth > 0` never touches the paren depth, and
/// quote/comment spans are skipped opaquely so a `)` inside them cannot
/// close early either (rubash#880). On an unclosed body the loop runs to the
/// end; the equality guard below then bails exactly as before (safe
/// direction).
fn copy_comsub_body_verbatim_for_ifs_marking(
    simulated: &mut String,
    raw_chars: &[char],
    index: &mut usize,
) {
    use crate::lexer::{esac_prev_token_char, update_command_substitution_case_depth};

    let mut depth = 1usize;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    // `case WORD in' chain tracker (GNU special_case_tokens,
    // parse.y:3369-3386 + 3433-3441); see skip.rs (rubash#284).
    let mut case_in_stage = 0u8;
    let mut case_pattern_region = false;
    // rubash#380: previous significant char fed to the case word machine
    // (the `esac` previous-token witness, parse.y:3181/3183).
    let mut prev_sig: Option<char> = None;
    // GNU read_token (parse.y:3630-3643): `#` opens a comment only at a
    // token boundary (issue #513). The verbatim copy carries its bytes.
    let mut token_boundary = true;
    // rubash#3605: paren depth of a `$(` nested inside the case context
    // (`$(case $(w) in e) ...`) — arm-for-arm with the parser extractor
    // (nested_case_subst).
    let mut nested_case_subst = 0usize;
    while *index < raw_chars.len() {
        let ch = raw_chars[*index];
        simulated.push(ch);
        *index += 1;
        if ch == '\\' {
            // A backslash-quoted character is word text, never a reserved
            // word (`c\ase` is not `case`); push the same placeholder the
            // authoritative copy feeds the tracker.
            if let Some(escaped) = raw_chars.get(*index).copied() {
                simulated.push(escaped);
                *index += 1;
                word.push('\u{1}');
            }
            token_boundary = false;
            continue;
        }
        if ch == '#' && token_boundary {
            while *index < raw_chars.len() {
                let comment = raw_chars[*index];
                simulated.push(comment);
                *index += 1;
                if comment == '\n' {
                    break;
                }
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            continue;
        }
        // The machine only needs the char after `ch` (the `;;`/`;&`
        // pattern-list re-arm of parse.y:3710/3759).
        let next = raw_chars.get(*index).copied();
        update_command_substitution_case_depth(
            ch,
            false,
            false,
            &mut word,
            &mut case_depth,
            &mut word_boundary,
            &mut current_word_boundary,
            next,
            &mut case_in_stage,
            &mut case_pattern_region,
            prev_sig,
        );
        if esac_prev_token_char(ch) {
            prev_sig = Some(ch);
        }
        match ch {
            '$' if next == Some('{')
                && raw_chars
                    .get(*index + 1)
                    .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|')) =>
            {
                if let Some(end) = crate::lexer::skip_funsub_body(raw_chars, *index) {
                    for &c in &raw_chars[*index..end] {
                        simulated.push(c);
                    }
                    *index = end;
                    word.push('\u{1}');
                    word_boundary = false;
                    token_boundary = false;
                    continue;
                }
            }
            '$' if next == Some('\'') => {
                simulated.push('\'');
                *index += 1;
                // ANSI-C span: `\` pairs through, an unescaped `'` closes
                // (copy_ansi_c_single_quoted_raw).
                let mut escaped = false;
                while *index < raw_chars.len() {
                    let c = raw_chars[*index];
                    simulated.push(c);
                    *index += 1;
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '\'' {
                        break;
                    }
                }
                word.clear();
                word_boundary = false;
            }
            '$' if next == Some('(') => {
                // GNU parse.y:4173: a nested `$(` hands its whole span to
                // parse_comsub — its `)` owns the inner substitution, never
                // the enclosing case machinery. Skip the body opaquely via
                // the same verbatim copy; the flat `depth += 1` here fed the
                // span's interior to the case word machine, so `$(case
                // $(ls) in *) ... ;; esac)` read `ls` as the subject word,
                // then `ls`'s `)` never decremented the paren depth and the
                // copy overran the substitution end. The `\u{1}` placeholder
                // marks the skipped span as one word unit (the `\\` arm's
                // convention), letting a `$(...)` case subject still
                // complete `case WORD` for the `in` arm.
                simulated.push('(');
                *index += 1;
                depth += 1;
                if case_depth > 0 {
                    nested_case_subst += 1;
                }
                // rubash#3605: feed the skipped `(` to the case word
                // machine — `(` ends a token, so `case` right after `$(`
                // is a command-position keyword; otherwise `$(case` never
                // armed the tracker and the pattern `)` closed the body
                // one `)` early.
                update_command_substitution_case_depth(
                    '(',
                    false,
                    false,
                    &mut word,
                    &mut case_depth,
                    &mut word_boundary,
                    &mut current_word_boundary,
                    raw_chars.get(*index).copied(),
                    &mut case_in_stage,
                    &mut case_pattern_region,
                    prev_sig,
                );
                if esac_prev_token_char('(') {
                    prev_sig = Some('(');
                }
            }
            '\'' => {
                // Single-quoted span: through the closing `'` with no
                // backslash processing (copy_single_quoted_raw).
                while *index < raw_chars.len() {
                    let c = raw_chars[*index];
                    simulated.push(c);
                    *index += 1;
                    if c == '\'' {
                        break;
                    }
                }
                word.clear();
                word_boundary = false;
            }
            '"' => {
                copy_dquote_span_verbatim_for_ifs_marking(simulated, raw_chars, index);
                word.clear();
                word_boundary = false;
            }
            '`' => {
                // Backtick span: verbatim except `\<newline>` / `\<CRLF>`
                // elision (copy_backtick_raw — the non-dq behavior; inside a
                // comsub body PST_NOEXPAND keeps the backslash, so no `"`
                // fold unlike a directly dquote-wrapped backtick, rubash#880).
                while *index < raw_chars.len() {
                    let c = raw_chars[*index];
                    if c == '`' {
                        simulated.push(c);
                        *index += 1;
                        break;
                    }
                    if c == '\\' {
                        match raw_chars.get(*index + 1).copied() {
                            Some('\n') => {
                                *index += 2;
                                continue;
                            }
                            Some('\r') if raw_chars.get(*index + 2).copied() == Some('\n') => {
                                *index += 3;
                                continue;
                            }
                            // Any other escaped char travels as a verbatim
                            // pair (copy_backtick_body_preserving_syntax /
                            // copy_backtick_body_cursor): consumed together
                            // so an escaped `` ` `` cannot close the span
                            // early and an escaped `\\` cannot re-arm as a
                            // new escape (rubash#880 review: single-stepping
                            // here let `\`` early-close the backtick and the
                            // tail then early-closed the `$()`).
                            Some(escaped) => {
                                simulated.push(c);
                                simulated.push(escaped);
                                *index += 2;
                                continue;
                            }
                            None => {
                                simulated.push(c);
                                *index += 1;
                                continue;
                            }
                        }
                    }
                    simulated.push(c);
                    *index += 1;
                }
                word.clear();
                word_boundary = false;
            }
            '(' if case_depth == 0 || nested_case_subst > 0 => {
                depth += 1;
                if nested_case_subst > 0 {
                    nested_case_subst += 1;
                }
            }
            ')' if case_depth == 0 || nested_case_subst > 0 => {
                depth = depth.saturating_sub(1);
                if nested_case_subst > 0 {
                    nested_case_subst -= 1;
                }
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
    }
}
pub(in crate::executor) fn mark_quoted_ifs_from_raw(
    raw: &str,
    cooked_with_marks: &str,
    ifs: &str,
    posix: bool,
) -> String {
    mark_quoted_ifs_from_raw_checked(raw, cooked_with_marks, ifs, posix).0
}

/// Same as [`mark_quoted_ifs_from_raw`], returning `(marked, simulation_ok)`
/// where `simulation_ok` is `true` iff the raw-to-cooked quote-removal
/// simulation matched `cooked` and quoted IFS/expansion-site marks were
/// applied (rubash#3263: callers must not infer simulation success from the
/// mere presence of `IFS_GLUE`, because `mark_literal_ifs_chars` places
/// `IFS_GLUE` on literal non-whitespace IFS chars even when the quoted-IFS
/// simulation bails out).
pub(in crate::executor) fn mark_quoted_ifs_from_raw_checked(
    raw: &str,
    cooked_with_marks: &str,
    ifs: &str,
    posix: bool,
) -> (String, bool) {
    use crate::executor::markers::{
        ANSI_C_IFS_GUARD, CTLESC, DATA_BACKSLASH, DATA_BACKTICK, DATA_DOLLAR, DATA_DQUOTE,
        DATA_SQUOTE, IFS_GLUE, PARAM_NAME_END_MARKER, QUOTED_EXPANSION_SITE,
    };

    const fn is_name_start(c: char) -> bool {
        c == '_' || c.is_ascii_alphabetic()
    }
    const fn is_name_byte(c: char) -> bool {
        c.is_ascii_alphanumeric() || c == '_'
    }

    // Strip existing \x1c marks to get the base cooked word for comparison.
    let cooked: String = cooked_with_marks.replace(IFS_GLUE, "");

    let raw_chars: Vec<char> = raw.chars().collect();
    let mut simulated = String::with_capacity(raw.len());
    // Positions in `simulated` that were inside quotes and are IFS chars.
    let mut quoted_ifs_positions = Vec::new();
    // rubash#2706: byte positions in `simulated` of expansion
    // introducers (`$`, backtick) whose site is inside a quoted span.
    // GNU's walk tracks each site's quoting itself and adds a quoted
    // site's result through add_quoted_string (subst.c:11862); the
    // cooked word has lost the quote characters, so the site verdict
    // is carried in-band as QUOTED_EXPANSION_SITE and the expansion
    // walkers IFS-protect that one result span. `$@`/`$*` sites are
    // NOT recorded: their results are assembled by the positional
    // junction machinery, not spliced as one string.
    let mut quoted_expansion_sites = Vec::new();
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    // The walk's pending_name: the emitted tail is an unbraced `$name`, so
    // the next trigger arm emits PARAM_NAME_END_MARKER first (outer `$` /
    // `'` / `"` / `\` arms, and the closing `"` of a double-quote span).
    let mut pending_name = false;

    // Push one quoted-span char, recording its position when it is an IFS
    // char. The position is the BYTE offset in `simulated` (which the
    // equality guard below pins to `cooked`), and the apply loop counts in
    // the same byte units (`ch.len_utf8()`) — a char-count basis desyncs the
    // moment a multi-byte char precedes the IFS char (rubash#876: with
    // IFS=' :', `"é a"$w` recorded the space at byte 2 but applied at char
    // 1, so the quoted space split). `recorded=false` covers the one shape
    // that protects itself and must never take a second glue: the
    // ANSI_C_IFS_GUARD blank pair — split sites convert the guard to
    // IFS_GLUE, and a doubled glue would spend the first glue on the second
    // and re-release the blank.
    fn push_quoted_char(
        simulated: &mut String,
        quoted_ifs_positions: &mut Vec<usize>,
        ch: char,
        ifs: &str,
        recorded: bool,
    ) {
        if recorded && ifs.contains(ch) {
            quoted_ifs_positions.push(simulated.len());
        }
        simulated.push(ch);
    }

    while index < raw_chars.len() {
        let ch = raw_chars[index];
        if ch == '\\' {
            // Backslash: quote-state dispatch, arm-for-arm with the lexer
            // walk (lexer/quotes.rs remove_shell_quotes `\` arm and
            // remove_double_quoted_into_cursor `\` arm).
            if pending_name && !in_single && !in_double {
                simulated.push(PARAM_NAME_END_MARKER);
                pending_name = false;
            }
            let next = raw_chars.get(index + 1).copied();
            if in_single {
                // Single-quote span: a backslash is ordinary span data.
                // GNU calls string_extract_single_quoted with allowesc=0
                // (subst.c:1088, subst.c:11887), so the backslash neither
                // escapes nor consumes the following byte; the extracted
                // span is then quoted byte-by-byte by quote_string
                // (subst.c:4773). Consume only the backslash here and let
                // the next byte take its normal single-quoted arm, so an
                // IFS byte after `\` is recorded as quoted and a closing
                // quote still closes the span.
                push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true);
                index += 1;
                continue;
            }
            if in_double {
                // The walk's dquote `\` arm clears a pending name silently
                // (no PARAM_NAME_END_MARKER inside the span).
                pending_name = false;
                match next {
                    Some('\\') => simulated.push(DATA_BACKSLASH),
                    Some('"') => simulated.push(DATA_DQUOTE),
                    Some('$') => simulated.push(DATA_DOLLAR),
                    Some('`') => simulated.push(DATA_BACKTICK),
                    // \<newline> line continuation: both bytes drop.
                    Some('\n') => {
                        index += 2;
                        continue;
                    }
                    // Any other escaped char keeps the backslash; the
                    // payload is processed by the default arm on the next
                    // iteration (walk dquote `\` else arm).
                    _ => {
                        simulated.push(ch);
                        index += 1;
                        continue;
                    }
                }
                index += 2;
                continue;
            }
            // Outside quotes (walk outer `\` arm).
            match next {
                // The five expansion-trigger bytes cook to their carriers and
                // consume BOTH bytes — leaving the escaped char to the next
                // iteration would let a data `\'` toggle the quote state and
                // desync every later arm (probe 2026-10-19:
                // `\'${x//"'"/...}}\'` bailed its quoted trailing space).
                Some(c @ ('$' | '`' | '\'' | '"' | '\\')) => {
                    simulated.push(match c {
                        '$' => DATA_DOLLAR,
                        '`' => DATA_BACKTICK,
                        '\'' => DATA_SQUOTE,
                        '"' => DATA_DQUOTE,
                        _ => DATA_BACKSLASH,
                    });
                    index += 2;
                    continue;
                }
                // Escaped IFS whitespace is quoted data: it travels as the
                // ANSI_C_IFS_GUARD pair and is self-guarded at split time
                // (rubash#742) — no extra mark recorded.
                Some(b @ (' ' | '\t' | '\n')) => {
                    simulated.push(ANSI_C_IFS_GUARD);
                    simulated.push(b);
                    index += 2;
                    continue;
                }
                // GNU parse.y:5694-5706 got_escaped_character marks
                // pattern-significant escaped chars with CTLESC.
                Some(
                    b @ ('*' | '?' | '[' | ']' | '@' | '+' | '!' | '(' | ')' | '|' | '/' | '-'
                    | '^' | '.' | '=' | ':'),
                ) => {
                    simulated.push(CTLESC);
                    push_quoted_char(&mut simulated, &mut quoted_ifs_positions, b, ifs, true);
                    index += 2;
                    continue;
                }
                // Any other escaped char is quoted data (push the char, drop
                // the backslash).
                Some(b) => {
                    push_quoted_char(&mut simulated, &mut quoted_ifs_positions, b, ifs, true);
                    index += 2;
                    continue;
                }
                // Trailing backslash: the walk pushes it verbatim.
                None => simulated.push(ch),
            }
            index += 1;
            continue;
        }
        if ch == '$' {
            if in_single {
                // Single-quote span: `$` is span data cooked to DATA_DOLLAR.
                simulated.push(DATA_DOLLAR);
                index += 1;
                continue;
            }
            // Outer walk `$` arm: a pending unbraced name ends here.
            if !in_double && pending_name {
                simulated.push(PARAM_NAME_END_MARKER);
            }
            pending_name = false;
            match raw_chars.get(index + 1) {
                Some('{') => {
                    if in_double {
                        quoted_expansion_sites.push(simulated.len());
                    }
                    // ${...} — verbatim copy through the cook's own span
                    // boundary. The walk routes `${` to
                    // copy_braced_parameter_unquoted (outer) /
                    // copy_braced_parameter_after_dollar (inside "..."):
                    // the same cursor functions own the end here (GNU
                    // parse.y:3877 parse_matched_pair P_FIRSTCLOSE|
                    // P_DOLBRACE — '...'/"..."/`...`/$'...' spans, $(...)/
                    // <(...)/>(...) units and nested ${...} are skipped
                    // opaquely, and a bare `{` never nests). The previous
                    // naive `{`/`}` depth scan counted a `}` inside those
                    // opaque regions, closed the span early, re-walked the
                    // tail as outer text, desynced `simulated` from
                    // `cooked` and bailed the whole mark pass — the quoted
                    // IFS char then split ("a b"${x:-'}'}$w → <a> <bVp>
                    // <q>, rubash#977).
                    let byte_index = raw_chars[..index]
                        .iter()
                        .map(|c| c.len_utf8())
                        .sum::<usize>();
                    let rest = if in_double {
                        crate::lexer::quotes::copy_braced_parameter_after_dollar_cursor(
                            &mut simulated,
                            &raw[byte_index..],
                            posix,
                        )
                    } else {
                        crate::lexer::quotes::copy_braced_parameter_unquoted_cursor(
                            &mut simulated,
                            &raw[byte_index..],
                        )
                    };
                    index += raw[byte_index..raw.len() - rest.len()].chars().count();
                    continue;
                }
                Some('(') => {
                    if in_double {
                        quoted_expansion_sites.push(simulated.len());
                    }
                    // $(...) — verbatim span copy, case-aware (arm-for-arm
                    // with lexer/quotes.rs copy_dollar_paren_body_raw; GNU
                    // parse.y:4451 parse_comsub + parse.y:3465-3468
                    // special_case_tokens via update_command_substitution_case_depth).
                    // The naive depth count closed early on pattern parens in
                    // `$(case x in ...)` (rubash#880): the tail was re-walked
                    // as outer text, so a `\`/`"`/`'` there desynced the cook
                    // and the equality guard bailed, splitting quoted IFS.
                    simulated.push(ch);
                    simulated.push('(');
                    index += 2;
                    copy_comsub_body_verbatim_for_ifs_marking(
                        &mut simulated,
                        &raw_chars,
                        &mut index,
                    );
                    continue;
                }
                // $'...' — the cook decodes the span through the ANSI-C
                // pipeline and quotes every decoded byte
                // (escape_decoded_ansi_c_quotes): decoded quote/dollar/
                // backtick chars arrive as their carriers, decoded blanks as
                // ANSI_C_IFS_GUARD pairs (self-guarded), decoded glob chars
                // as CTLESC pairs. Span extraction keeps `\`+char pairs for
                // the decoder (decode_ansi_c_span_cursor).
                Some('\'') if !in_double => {
                    let mut body = String::new();
                    index += 2;
                    let mut escaped = false;
                    while index < raw_chars.len() {
                        let c = raw_chars[index];
                        if escaped {
                            escaped = false;
                            body.push('\\');
                            body.push(c);
                            index += 1;
                            continue;
                        }
                        if c == '\\' {
                            escaped = true;
                            index += 1;
                            continue;
                        }
                        if c == '\'' {
                            index += 1;
                            break;
                        }
                        body.push(c);
                        index += 1;
                    }
                    if escaped {
                        body.push('\\');
                    }
                    let decoded = crate::lexer::quotes::escape_decoded_ansi_c_quotes(
                        &crate::lexer::ansi::decode_ansi_c_quoted(&body),
                    );
                    let mut guarded = false;
                    for c in decoded.chars() {
                        // A char right behind ANSI_C_IFS_GUARD is already
                        // protected; a second mark would double-guard it.
                        push_quoted_char(
                            &mut simulated,
                            &mut quoted_ifs_positions,
                            c,
                            ifs,
                            !guarded,
                        );
                        guarded = c == ANSI_C_IFS_GUARD;
                    }
                    continue;
                }
                // $"..." — locale quoting: the `$` drops and the span cooks
                // with the double-quote rules (walk dispatches into
                // remove_double_quoted_into_cursor).
                Some('"') if !in_double => {
                    index += 2;
                    in_double = true;
                    continue;
                }
                _ => {}
            }
            if in_double {
                // Double-quote span `$` rules (walk dquote `$` arm).
                match raw_chars.get(index + 1) {
                    // Special parameters travel as the raw pair.
                    Some(c @ ('?' | '$' | '!' | '#' | '-' | '@' | '*' | '0'..='9')) => {
                        // rubash#2706: record the quoted site (except
                        // $@/$* — positional junction machinery, see
                        // the quoted_expansion_sites declaration).
                        if !matches!(c, '@' | '*') {
                            quoted_expansion_sites.push(simulated.len());
                        }
                        simulated.push(ch);
                        simulated.push(*c);
                        index += 2;
                    }
                    Some(c) if is_name_start(*c) => {
                        quoted_expansion_sites.push(simulated.len());
                        simulated.push(ch);
                        pending_name = true;
                        index += 1;
                    }
                    // A `$` that starts no expansion is literal data
                    // (GNU parse.y skip_double_quoted) — DATA_DOLLAR.
                    _ => {
                        simulated.push(DATA_DOLLAR);
                        index += 1;
                    }
                }
                continue;
            }
            // Outside quotes: `$` copies raw; a name-start follower arms
            // pending_name so the next trigger emits PARAM_NAME_END_MARKER
            // (walk outer `$` arm; the name bytes themselves flow through
            // the default arm).
            simulated.push(ch);
            pending_name = raw_chars.get(index + 1).is_some_and(|c| is_name_start(*c));
            index += 1;
            continue;
        }
        if ch == '`' && !in_single {
            // Backtick span — the walker routes both the outer `` ` `` arm
            // and the dquote preserve_backticks arm through
            // copy_backtick_body_cursor(dq=in_double): `\<newline>` and
            // `\<CRLF>` elide under either flag, and `\"` folds to a bare
            // `"` only in the dquote arm (GNU subst.c:921-931
            // string_extract_double_quoted stripdq; rubash#880). Simulate
            // the same rewrites so the equality guard below sees the cooked
            // bytes the walker produced (no PARAM_NAME_END_MARKER emission).
            if in_double {
                quoted_expansion_sites.push(simulated.len());
            }
            pending_name = false;
            simulated.push(ch);
            index += 1;
            while index < raw_chars.len() && raw_chars[index] != '`' {
                if raw_chars[index] == '\\' {
                    match raw_chars.get(index + 1).copied() {
                        // dq fold: \" → " (the dquote scan already consumed
                        // the escape; the cooked body holds a bare 0x22, not
                        // a DATA_DQUOTE carrier — the fold produced real
                        // data, so the simulator must push the same byte).
                        Some('"') if in_double => {
                            simulated.push('"');
                            index += 2;
                            continue;
                        }
                        // \<newline> / \<CRLF> elision
                        // (copy_backtick_body_cursor swallows the bytes
                        // under either dq flag).
                        Some('\n') => {
                            index += 2;
                            continue;
                        }
                        Some('\r') if raw_chars.get(index + 2) == Some(&'\n') => {
                            index += 3;
                            continue;
                        }
                        // Any other escaped char travels as a verbatim
                        // pair — consumed together so an escaped `` ` ``
                        // cannot close the span early.
                        Some(escaped) => {
                            simulated.push(raw_chars[index]);
                            simulated.push(escaped);
                            index += 2;
                            continue;
                        }
                        // Trailing backslash: pushed verbatim.
                        None => {
                            simulated.push(raw_chars[index]);
                            index += 1;
                            continue;
                        }
                    }
                }
                simulated.push(raw_chars[index]);
                index += 1;
            }
            if index < raw_chars.len() {
                simulated.push(raw_chars[index]);
                index += 1;
            }
            continue;
        }
        if ch == '\'' && !in_double {
            if pending_name {
                simulated.push(PARAM_NAME_END_MARKER);
            }
            pending_name = false;
            in_single = !in_single;
            index += 1; // drop the quote
            continue;
        }
        if ch == '"' && !in_single {
            if in_double {
                // Closing `"` of a double-quote span (walk dquote `"` arm).
                if pending_name {
                    simulated.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                in_double = false;
            } else {
                // Opening `"` (walk outer `"` arm).
                if pending_name {
                    simulated.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                in_double = true;
            }
            index += 1; // drop the quote
            continue;
        }
        // Regular char, by span context.
        if in_single {
            // Single-quote span: only the three expansion-trigger bytes cook
            // to carriers (walk `'` span loop); everything else is quoted
            // data.
            match ch {
                '`' => simulated.push(DATA_BACKTICK),
                '"' => simulated.push(DATA_DQUOTE),
                _ => push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true),
            }
            index += 1;
            continue;
        }
        if in_double {
            // Double-quote span: `'` cooks to DATA_SQUOTE and the glob set
            // to CTLESC pairs (walk dquote arms); everything else is quoted
            // data. pending_name continues only through name bytes.
            match ch {
                '\'' => {
                    pending_name = false;
                    simulated.push(DATA_SQUOTE);
                }
                '*' | '?' | '[' | '@' | '+' | '!' => {
                    pending_name = false;
                    simulated.push(CTLESC);
                    push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true);
                }
                _ => push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true),
            }
            if !matches!(ch, '*' | '?' | '[' | '@' | '+' | '!' | '\'') {
                pending_name = pending_name && is_name_byte(ch);
            }
            index += 1;
            continue;
        }
        // Outside quotes: literal character (mark_literal_ifs_chars owns
        // the literal IFS marks; nothing recorded here). pending_name
        // continues only through name bytes (walk span arm's name-run
        // logic).
        pending_name = pending_name && is_name_byte(ch);
        simulated.push(ch);
        index += 1;
    }
    // Only apply if our simulation matches the actual cooked word.
    if simulated != cooked {
        return (cooked_with_marks.to_string(), false);
    }
    // Apply \x1c marks at the recorded positions. The cooked_with_marks may
    // already have marks from mark_literal_ifs_chars; we need to account for
    // them when mapping positions — and a char those marks already protect
    // must NOT be marked again: the splitter consumes each glue as "protect
    // the next char", so a doubled glue spends the first glue on the second
    // and releases the IFS char itself (rubash#868 battery: IFS=:,
    // `"a:b"$w` split its quoted colon through exactly that double mark).
    // Positions are byte offsets in `cooked` (== `simulated`, rubash#876):
    // IFS_GLUE is skipped without advancing the counter, every other char
    // advances it by its UTF-8 length, so the counter always names the byte
    // offset of the current char.
    let mut result = String::with_capacity(cooked_with_marks.len() + quoted_ifs_positions.len());
    let mut cooked_pos = 0usize;
    let mut prev_glued = false;
    let quoted_set: std::collections::HashSet<usize> = quoted_ifs_positions.into_iter().collect();
    let site_set: std::collections::HashSet<usize> = quoted_expansion_sites.into_iter().collect();
    for ch in cooked_with_marks.chars() {
        if ch == IFS_GLUE {
            result.push(ch);
            // Next char is the protected one; don't advance cooked_pos yet.
            prev_glued = true;
            continue;
        }
        // rubash#2706: the site marker goes immediately before the
        // expansion introducer so the walkers' one-shot flag attaches
        // to exactly that expansion.
        if site_set.contains(&cooked_pos) {
            result.push(QUOTED_EXPANSION_SITE);
        }
        if quoted_set.contains(&cooked_pos) && !prev_glued {
            result.push(IFS_GLUE);
        }
        result.push(ch);
        prev_glued = false;
        cooked_pos += ch.len_utf8();
    }
    (result, true)
}

/// Strip \x1c IFS-protection markers from a string. Used for non-field-split
/// return paths where the markers served their purpose (or were never
/// needed) and must not leak into command arguments or assignment values.
/// The ANSI-C_IFS_GUARD pairs (decoded `$'...'` blanks, rubash#379) drop
/// their guard the same way, keeping the blank itself.
fn strip_ifs_protection_markers(value: &str) -> std::borrow::Cow<'_, str> {
    // Borrowing form (same contract as markers::cow_replace): a word
    // carrying neither IFS_GLUE nor an ANSI_C_IFS_GUARD pair is returned
    // borrowed, sparing the hot tail (every expanded operand) two
    // allocations + two scans. A marked word keeps the exact old
    // pipeline (glue removal, then guard strip).
    if !value.contains(crate::executor::markers::IFS_GLUE)
        && !value.contains(crate::executor::markers::ANSI_C_IFS_GUARD)
        && !crate::executor::markers::contains_split_on_spaces_sentinel(value)
    {
        return std::borrow::Cow::Borrowed(value);
    }
    std::borrow::Cow::Owned(crate::executor::markers::strip_ansi_c_ifs_guard(
        &crate::executor::markers::strip_split_on_spaces_sentinel(
            &value.replace(crate::executor::markers::IFS_GLUE, ""),
        ),
    ))
}

fn field_split_escaped_ifs(value: &str, ifs: Option<&str>) -> Vec<String> {
    const PROTECTED_IFS: char = crate::executor::markers::ESCAPED_IFS_GUARD;
    let ifs = ifs.unwrap_or(" \t\n");
    let mut protected = String::with_capacity(value.len());
    let chars = value.chars().collect::<Vec<_>>();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '\\' && chars.get(index + 1).is_some_and(|next| ifs.contains(*next)) {
            protected.push(PROTECTED_IFS);
            protected.push(chars[index + 1]);
            index += 2;
        } else {
            protected.push(chars[index]);
            index += 1;
        }
    }

    field_split_values_with_ifs(&protected, Some(ifs))
        .into_iter()
        .map(|field| field.replace(PROTECTED_IFS, "").chars().collect::<String>())
        .collect()
}

fn expanded_ends_with_ifs_separator(expanded: &str, executor: &Executor) -> bool {
    let chars: Vec<char> = expanded.chars().collect();
    let Some(last) = chars.last().copied() else {
        return false;
    };
    // A \x1c-protected literal IFS char (or an ANSI-C_IFS_GUARD-decoded
    // blank) at the end is data, not a separator.
    if chars.len() >= 2
        && (chars[chars.len() - 2] == crate::executor::markers::IFS_GLUE
            || chars[chars.len() - 2] == crate::executor::markers::ANSI_C_IFS_GUARD)
    {
        return false;
    }
    executor
        .shell_state
        .env_vars
        .get("IFS")
        .map(String::as_str)
        .unwrap_or(" \t\n")
        .contains(last)
}

fn skip_raw_command_substitution(chars: &[char], mut index: usize) -> usize {
    let mut depth = 1usize;
    while index < chars.len() {
        match chars[index] {
            '\'' => {
                index = skip_raw_quote(chars, index + 1, '\'');
                continue;
            }
            '"' => {
                index = skip_raw_quote(chars, index + 1, '"');
                continue;
            }
            '`' => {
                index = skip_raw_backtick(chars, index + 1);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index = skip_raw_ansi_c_span(chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                depth += 1;
                index += 2;
                continue;
            }
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    index
}

fn skip_raw_braced_parameter(chars: &[char], mut index: usize) -> usize {
    let mut depth = 1usize;
    while index < chars.len() {
        match chars[index] {
            // The skip_* helpers return one past the closing quote;
            // that position is the next UNEXAMINED character (often
            // the closing `}` itself), so these arms must not fall
            // through to the trailing `index += 1` — doing so jumped
            // over the brace, desynced the span, and let the returned
            // endpoint overshoot the word end (rubash#4452).
            '\'' => {
                index = skip_raw_quote(chars, index + 1, '\'');
                continue;
            }
            '"' => {
                index = skip_raw_quote(chars, index + 1, '"');
                continue;
            }
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                depth += 1;
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index = skip_raw_ansi_c_span(chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'"') => {
                index = skip_raw_quote(chars, index + 2, '"');
                continue;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    index
}

fn skip_raw_quote(chars: &[char], mut index: usize, quote: char) -> usize {
    while index < chars.len() {
        if chars[index] == '\\' && quote != '\'' {
            index += 2;
            continue;
        }
        if chars[index] == quote {
            return index + 1;
        }
        index += 1;
    }
    index
}

fn skip_raw_backtick(chars: &[char], mut index: usize) -> usize {
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == '`' {
            return index + 1;
        }
        index += 1;
    }
    index
}

/// Skip a raw `$'...'` span (index just past the opening `$'`): GNU
/// parse.y:5546-5558 hands the span to parse_matched_pair with P_ALLOWESC,
/// so a backslash escapes the next character (`\'` does not close) and the
/// closing `'` ends the span. Quotes inside the span are decoded DATA, not
/// outer word quoting.
fn skip_raw_ansi_c_span(chars: &[char], mut index: usize) -> usize {
    while index < chars.len() {
        if chars[index] == '\\' {
            index = (index + 2).min(chars.len());
            continue;
        }
        if chars[index] == '\'' {
            return index + 1;
        }
        index += 1;
    }
    index
}

/// One emission in the `${param OP word}` alternate merge stream.
enum AlternateEmit {
    /// Literal source text or an expanded field: glues to the open field
    /// or opens a new one.
    Text(String),
    /// A collapsed boundary (an ambient-IFS whitespace run, or an internal
    /// field edge inside a piece): closes the open field without
    /// producing an empty one.
    WordBoundary,
    /// A non-whitespace IFS delimiter: closes the current slot and
    /// materializes it — GNU keeps the empty field a delimiter pair
    /// bounds (`x::y` -> x, "", y) and even a leading one (`:x` -> "", x;
    /// measured GNU 5.3.20).
    DelimBoundary,
}

enum AlternatePiece {
    /// Source text outside every quote: expands, then splits on every
    /// ambient IFS char — expand_string_for_rhs runs the alternate under
    /// W_NOSPLIT2, so add_ifs_character leaves literal IFS bytes raw
    /// (subst.c:4462-4501, :11950-11980).
    Unquoted(String),
    /// A `'...'`, `"..."`, `$'...'` or `$"..."` span including its
    /// delimiters: its expanded fields stay whole.
    Quoted(String),
}

/// Split an alternate raw word at its top-level quote toggles. `$()`,
/// `${}` and backtick bodies are opaque (a quote char inside an expansion
/// does not toggle the word's quote state). `squotes_literal` is the
/// `"${...}"`-outer case where `'` is an ordinary character (it never
/// opens a quote inside double quotes), so only `"`-spans become Quoted
/// pieces.
fn segment_alternate_raw(raw: &str, squotes_literal: bool) -> Vec<AlternatePiece> {
    let chars: Vec<char> = raw.chars().collect();
    let mut pieces = Vec::new();
    let mut current = String::new();
    let mut index = 0usize;
    macro_rules! flush {
        () => {
            if !current.is_empty() {
                pieces.push(AlternatePiece::Unquoted(std::mem::take(&mut current)));
            }
        };
    }
    while index < chars.len() {
        let ch = chars[index];
        let dollar_quoted =
            ch == '$' && index + 1 < chars.len() && matches!(chars[index + 1], '\'' | '"');
        if ch == '"' || (ch == '\'' && !squotes_literal) || dollar_quoted {
            flush!();
            let start = index;
            let quote = if dollar_quoted {
                index += 1;
                chars[index]
            } else {
                ch
            };
            index += 1;
            while index < chars.len() {
                if chars[index] == '\\' && (quote != '\'' || dollar_quoted) {
                    index += 2;
                    continue;
                }
                // Inside a double-quoted span, `$(...)`, `${...}` and
                // backtick bodies are opaque exactly as in the Unquoted
                // scan below: a quote byte inside one does not close this
                // span. Without the skip, the inner `\"` of
                // `"$(printf '%s' "$@")"` closes the span early and the
                // `$@` falls into an Unquoted piece, where it is
                // list-expanded in the open (GNU: one field `AB`).
                if quote == '"'
                    && (chars[index] == '`'
                        || (chars[index] == '$'
                            && matches!(chars.get(index + 1), Some('(') | Some('{'))))
                {
                    index = balanced_alternate_span_end(&chars, index);
                    continue;
                }
                if chars[index] == quote {
                    index += 1;
                    break;
                }
                index += 1;
            }
            pieces.push(AlternatePiece::Quoted(
                chars[start..index.min(chars.len())].iter().collect(),
            ));
        } else if ch == '\\' {
            current.push(ch);
            if index + 1 < chars.len() {
                current.push(chars[index + 1]);
            }
            index += 2;
        } else if ch == '`' || (ch == '$' && matches!(chars.get(index + 1), Some('(') | Some('{')))
        {
            let end = balanced_alternate_span_end(&chars, index);
            for ch in &chars[index..end.min(chars.len())] {
                current.push(*ch);
            }
            index = end;
        } else {
            current.push(ch);
            index += 1;
        }
    }
    flush!();
    pieces
}

/// End offset of a `$(...)`, `${...}` or backtick span starting at index.
fn balanced_alternate_span_end(chars: &[char], index: usize) -> usize {
    match chars[index] {
        '`' => skip_raw_backtick(&chars, index + 1),
        '$' if chars.get(index + 1) == Some(&'(') => {
            skip_raw_command_substitution(&chars, index + 2)
        }
        '$' if chars.get(index + 1) == Some(&'{') => skip_raw_braced_parameter(&chars, index + 2),
        _ => index + 1,
    }
}

/// End offset of an unquoted list-expansion token starting at index
/// (`$@`, `$*`, `${@...}`, `${*...}`, `${name[@]}`, `${name[*]}`), or
/// None when the char does not start one.
fn unquoted_list_token_end(chars: &[char], index: usize) -> Option<usize> {
    if chars[index] != '$' {
        return None;
    }
    match chars.get(index + 1) {
        Some('@') | Some('*') => Some(index + 2),
        Some('{') => {
            let end = skip_raw_braced_parameter(&chars, index + 2);
            if end <= index + 2 {
                return None;
            }
            let inner: String = chars[index + 2..end - 1].iter().collect();
            if inner.starts_with('@') || inner.starts_with('*') {
                return Some(end);
            }
            for marker in ["[@]", "[*]"] {
                if let Some(pos) = inner.find(marker) {
                    if crate::executor::support_names::is_shell_name(&inner[..pos]) {
                        return Some(end);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// Whether unquoted source text carries a list expansion (`$@`, `$*`,
/// `${name[@]}` ...) at its top level.
fn unquoted_alternate_text_has_list(text: &str, squotes_literal: bool) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '\'' => {
                if squotes_literal {
                    index += 1;
                } else {
                    index = skip_raw_quote(&chars, index + 1, '\'');
                }
            }
            '"' => index = skip_raw_quote(&chars, index + 1, '"'),
            '`' => index = skip_raw_backtick(&chars, index + 1),
            '$' if matches!(chars.get(index + 1), Some('\'') | Some('"')) => {
                index += 2;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
            }
            '$' => {
                if unquoted_list_token_end(&chars, index).is_some() {
                    return true;
                } else if chars.get(index + 1) == Some(&'{') {
                    index = skip_raw_braced_parameter(&chars, index + 2);
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    false
}

/// Whether the body of a `"`-wrapped alternate fragment (the text
/// between the outer quotes) carries a `$@`/`$*`-class list reference at
/// its own top level. The body is double-quoted context: `'` is an
/// ordinary character and a nested `"` span's content scans with this
/// same rule, but `$(...)` and backtick bodies are opaque — a list token
/// inside a command substitution belongs to that sub-expansion and
/// expands correctly through the posix scalar shortcut. A `${...}` span
/// is checked for the list forms at its opener (`${@...}`,
/// `${name[@]}`) and its inner text is then scanned with the same rule,
/// so an alternate nested inside it still counts (`"${w-$@}"` is a list
/// alternate). Mirrors the span machinery of
/// `unquoted_alternate_text_has_list`.
fn quoted_alternate_body_has_list(body: &str) -> bool {
    let chars: Vec<char> = body.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '`' => index = skip_raw_backtick(&chars, index + 1),
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
            }
            '$' => {
                if unquoted_list_token_end(&chars, index).is_some() {
                    return true;
                } else if chars.get(index + 1) == Some(&'{') {
                    let end = skip_raw_braced_parameter(&chars, index + 2);
                    if end > index + 2 {
                        let inner: String = chars[index + 2..end - 1].iter().collect();
                        if quoted_alternate_body_has_list(&inner) {
                            return true;
                        }
                    }
                    index = end;
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    false
}

/// Whether a fragment raw produces a list expansion GNU would flag
/// *qdollaratp — an unquoted list token, or one inside a double-quoted
/// piece (parameter_brace_expand_rhs, subst.c:8023-8027). Single-quoted
/// pieces stay literal — except under `squotes_literal` (the rhs sits
/// inside the enclosing `"${...}"`, where a `'` is an ordinary character
/// and `$` inside still expands: `"${u- x:'$@' }"` -> `x 'p:q' 'r s'` on
/// GNU 5.3.20), where their inner text scans like unquoted text.
fn alternate_raw_has_list_expansion(raw: &str, squotes_literal: bool) -> bool {
    segment_alternate_raw(raw, squotes_literal)
        .iter()
        .any(|piece| match piece {
            AlternatePiece::Unquoted(text) => {
                unquoted_alternate_text_has_list(text, squotes_literal)
            }
            AlternatePiece::Quoted(text) => {
                text.starts_with('"')
                    && text.len() >= 2
                    && unquoted_alternate_text_has_list(&text[1..text.len() - 1], true)
            }
        })
}

/// Whether a token `unquoted_list_token_end` accepted is of the `$@`
/// class (`$@`, `${@...}`, `${name[@]}`) — the only forms that set GNU's
/// has_dollar_at and fire the deferred non-whitespace-IFS split under a
/// quoted outer word (subst.c:12098-12160). `$*`/`${name[*]}` join into
/// one field and do not split the literal affixes (measured GNU 5.3.20:
/// `"${u- x:'$*' }"` -> one field `x:'p:q:r s'`).
fn alternate_list_token_is_at(chars: &[char], index: usize, end: usize) -> bool {
    match chars.get(index + 1) {
        Some('@') => true,
        Some('*') => false,
        Some('{') => {
            let inner: String = chars[index + 2..end - 1].iter().collect();
            if inner.starts_with('@') {
                return true;
            }
            if inner.starts_with('*') {
                return false;
            }
            match inner.find("[@]") {
                Some(pos) => crate::executor::support_names::is_shell_name(&inner[..pos]),
                None => false,
            }
        }
        _ => false,
    }
}

/// Whether unquoted source text carries a `$@`-class list expansion at
/// its top level.
fn unquoted_alternate_text_has_dollar_at(text: &str, squotes_literal: bool) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '\'' => {
                if squotes_literal {
                    index += 1;
                } else {
                    index = skip_raw_quote(&chars, index + 1, '\'');
                }
            }
            '"' => index = skip_raw_quote(&chars, index + 1, '"'),
            '`' => index = skip_raw_backtick(&chars, index + 1),
            '$' if matches!(chars.get(index + 1), Some('\'') | Some('"')) => {
                index += 2;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
            }
            '$' => {
                if let Some(end) = unquoted_list_token_end(&chars, index) {
                    if alternate_list_token_is_at(&chars, index, end) {
                        return true;
                    }
                    index = end;
                } else if chars.get(index + 1) == Some(&'{') {
                    index = skip_raw_braced_parameter(&chars, index + 2);
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    false
}

/// Whether a fragment raw contains a `$@`-class expansion — unquoted,
/// inside `"..."`, or inside `'...'` when `squotes_literal` (see
/// `alternate_raw_has_list_expansion`).
pub(in crate::executor) fn alternate_raw_has_dollar_at(raw: &str, squotes_literal: bool) -> bool {
    segment_alternate_raw(raw, squotes_literal)
        .iter()
        .any(|piece| match piece {
            AlternatePiece::Unquoted(text) => {
                unquoted_alternate_text_has_dollar_at(text, squotes_literal)
            }
            AlternatePiece::Quoted(text) => {
                text.starts_with('"')
                    && text.len() >= 2
                    && unquoted_alternate_text_has_dollar_at(&text[1..text.len() - 1], true)
            }
        })
}

/// Parse a `${name OP rhs}` inner body for the `-`/`+` alternate family
/// whose rhs carries a `$@`-class list source (GNU
/// parameter_brace_expand_rhs, subst.c:7960-8070 -> expand_string_for_rhs
/// subst.c:4462-4501): only that shape splices rhs fields into the
/// enclosing word. Returns (name, rhs, use_when_set, require_non_empty).
pub(in crate::executor) fn embedded_braced_alternate_parts(
    inner: &str,
) -> Option<(&str, &str, bool, bool)> {
    for op in [":-", "-", ":+", "+"] {
        if let Some((name, rhs)) =
            super::expand_braced_ops::split_once_outside_subscript_str(inner, op)
        {
            if is_shell_name(name) && !rhs.is_empty() && alternate_raw_has_dollar_at(rhs, true) {
                return Some((name, rhs, op.contains('+'), op.starts_with(':')));
            }
        }
    }
    None
}

/// Merge the emission stream into result fields (slot model: a
/// non-whitespace IFS delimiter closes and pushes the pending slot even
/// when empty, an IFS-whitespace boundary closes it only when it holds
/// text, a trailing empty slot is dropped — measured GNU 5.3.20).
fn merge_alternate_emits(emits: Vec<AlternateEmit>) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    for emit in emits {
        match emit {
            AlternateEmit::Text(text) => {
                current.get_or_insert_with(String::new).push_str(&text);
            }
            AlternateEmit::WordBoundary => {
                if let Some(slot) = current.take() {
                    result.push(slot);
                }
            }
            AlternateEmit::DelimBoundary => {
                result.push(current.take().unwrap_or_default());
            }
        }
    }
    if let Some(slot) = current {
        result.push(slot);
    }
    result
}

/// Scan expansion-produced text of an unquoted alternate piece for
/// ambient-IFS chars: whitespace IFS chars collapse to a boundary,
/// non-whitespace ones delimit — the rhs expands under W_NOSPLIT2 so
/// add_ifs_character leaves expansion-produced bytes raw in the istring
/// for the caller's split (subst.c:4462-4501, :11950-11980,
/// :12098-12160). In-band carriers keep themselves plus their payload
/// byte opaque so an escaped or protected character cannot delimit.
fn emit_alternate_scanned_text(text: &str, ifs_chars: &str, emits: &mut Vec<AlternateEmit>) {
    let Some(raw_byte_sentinel) =
        char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
    else {
        if !text.is_empty() {
            emits.push(AlternateEmit::Text(text.to_string()));
        }
        return;
    };
    let mut chunk = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ('\u{1}'..='\u{1f}').contains(&ch) || ch == raw_byte_sentinel {
            // Carrier byte: keep the marker and its payload opaque.
            chunk.push(ch);
            if let Some(payload) = chars.next() {
                chunk.push(payload);
            }
        } else if (raw_byte_sentinel..='\u{F8FF}').contains(&ch) {
            // Registry-zone marker without a payload byte.
            chunk.push(ch);
        } else if ifs_chars.contains(ch) {
            if !chunk.is_empty() {
                emits.push(AlternateEmit::Text(std::mem::take(&mut chunk)));
            }
            emits.push(if ch.is_whitespace() {
                AlternateEmit::WordBoundary
            } else {
                AlternateEmit::DelimBoundary
            });
        } else {
            chunk.push(ch);
        }
    }
    if !chunk.is_empty() {
        emits.push(AlternateEmit::Text(chunk));
    }
}

/// Emit the expansion fields an unquoted alternate piece produced.
/// Under a set IFS the fields rejoin on the IFS first char like GNU's
/// string_list_dollar_at PF_ASSIGNRHS join (subst.c:3020-3072) — the
/// raw join bytes then split again with the same rules — and every
/// unprotected IFS char in the joined text delimits. Under an empty IFS
/// nothing splits, but the `$@`/`${a[@]}` element boundaries GNU marked
/// with CTLNUL remain hard delimiters (subst.c:12153-12160).
fn emit_unquoted_alternate_fields(
    fields: Vec<String>,
    ifs_chars: &str,
    emits: &mut Vec<AlternateEmit>,
) {
    if ifs_chars.is_empty() {
        for (index, field) in fields.into_iter().enumerate() {
            if index > 0 {
                emits.push(AlternateEmit::DelimBoundary);
            }
            emits.push(AlternateEmit::Text(field));
        }
        return;
    }
    let Some(ifs_first_ch) = ifs_chars.chars().next() else {
        return;
    };
    let ifs_first = ifs_first_ch.to_string();
    emit_alternate_scanned_text(&fields.join(&ifs_first), ifs_chars, emits);
}

#[cfg(test)]
mod command_word_materialization_tests {
    use super::mark_literal_ifs_chars;
    use super::materialize_expanded_command_word;
    use super::segment_alternate_raw;
    use super::AlternatePiece;
    use super::{ifs_literal_marks_possible, mark_quoted_ifs_from_raw, raw_has_ifs_quote_bytes};

    #[test]
    fn materializes_payload_at_single_boundary() {
        // The payload introducer is the registry-zone sentinel U+E319
        // (rubash#840): <sentinel><hex><hex>`;` decodes to the byte.
        assert_eq!(
            materialize_expanded_command_word(&format!(
                "prefix{}41;suffix",
                crate::executor::markers::COMSUB_PAYLOAD_SENTINEL
            )),
            "prefixAsuffix"
        );
    }

    /// rubash#840 divergence 2: the retired ASCII `__RUBASH_CSB1_<hex>;`
    /// form is plain typeable text — a typed lookalike is user data and
    /// passes this boundary verbatim where GNU prints it literally.
    #[test]
    fn typed_ascii_lookalike_passes_verbatim() {
        assert_eq!(
            materialize_expanded_command_word("prefix__RUBASH_CSB1_41;suffix"),
            "prefix__RUBASH_CSB1_41;suffix"
        );
    }

    #[test]
    fn leaves_ordinary_command_word_bytes_unchanged() {
        assert_eq!(
            materialize_expanded_command_word(&format!(
                "{}{}{}",
                "plain",
                crate::executor::markers::PROTECTED_BACKSLASH_STR,
                "word"
            )),
            "plain\\word"
        );
    }

    #[test]
    fn materializes_pathname_marker_before_payload_decode() {
        assert_eq!(
            materialize_expanded_command_word(&format!(
                "{}{}{}{}",
                "prefix",
                crate::executor::markers::PROTECTED_BACKSLASH_STR,
                crate::executor::markers::COMSUB_PAYLOAD_SENTINEL,
                "41;suffix"
            )),
            "prefix\\Asuffix"
        );
    }

    /// rubash#416/#417: the DATA_DOLLAR carrier (U+001F) in a COOKED word is
    /// the transport of a quoted `$`; the brace-group detector must skip the
    /// body it opens exactly like a literal `${...}` (GNU braces.c:679-680
    /// brace_gobbler "treat ${...} like an escaped brace"). A false positive
    /// made expand_braces_with_optional_raw run remove_shell_quotes over
    /// cooked DATA and eat backslashes: the cooked form of the single-quoted
    /// word `a\nb${VAR}c` lost its backslash and reached sed as `anb...`.
    #[test]
    fn word_contains_brace_group_skips_data_dollar_carrier_bodies() {
        use super::word_contains_brace_group;
        use crate::executor::markers::DATA_DOLLAR;
        // Cooked single-quoted `a\nb${VAR}c`: the carrier-opened body is
        // parameter text, so the word carries NO brace group.
        let cooked = format!("a\\nb{DATA_DOLLAR}{{VAR}}c");
        assert!(!word_contains_brace_group(&cooked));
        // ...and the real brace group in the same word is still detected.
        assert!(word_contains_brace_group(&format!("{cooked}{{a,b}}")));
        // Literal `${` keeps its skip; a plain `{a,b}` is a real group.
        assert!(!word_contains_brace_group("${VAR}"));
        assert!(word_contains_brace_group("{a,b}"));
    }

    /// rubash#607 literal fast-path contract: for every admitted shape the
    /// fast output must equal the real pipeline output field-for-field
    /// (compared via Debug rendering — deliberately sensitive), and every
    /// excluded shape must fall through. This is the anti-rot pin: any
    /// future pipeline special-casing, new struct field with expansion
    /// semantics, or admission bug fails here instead of shipping a silent
    /// divergence. (Behavioral equivalence across the whole suite is also
    /// covered by the serial failure-set gate.)
    #[test]
    fn literal_fast_path_matches_pipeline() {
        use super::Executor;
        let mut executor = Executor::new();
        // Admitted: plain builtins, externals, paths, punctuation words.
        for word in [
            ":",
            "true",
            "false",
            "pwd",
            "ls",
            "x",
            "a-b_c.d,e:f@g%h+i/j",
            "-",
            "--",
            "declare",
            "unset",
            "export",
        ] {
            let node = single_word_node(word).expect("one command");
            let fast = Executor::try_expand_literal_command(&node)
                .unwrap_or_else(|| panic!("{word:?} should admit"));
            let slow = executor
                .expand_command_words(&node)
                .unwrap_or_else(|_| panic!("{word:?} pipeline failed"));
            assert_eq!(
                format!("{fast:?}"),
                format!("{slow:?}"),
                "fast/slow divergence on {word:?}"
            );
        }
        // Excluded: expansion-error shapes, dispatch verbs, non-literals.
        for word in ["[", "[[", "command", "eval", "*", "$x", "a b"] {
            let node = single_word_node(word).expect("one command");
            assert!(
                Executor::try_expand_literal_command(&node).is_none(),
                "{word:?} should fall through"
            );
        }
        assert!(single_word_node("").is_none());
        // Structured nodes never admit, however literal the word looks.
        for src in [": >out", "x=1", "echo hi", "a[0]=v"] {
            let tokens = crate::lexer::tokenize(src);
            let ast = crate::parser::parse(&tokens);
            let node = &ast.commands[0];
            assert!(
                Executor::try_expand_literal_command(node).is_none(),
                "{src:?} should fall through"
            );
        }
    }

    /// Literal-word fast-path admission contract (fix/literal-word-expand):
    /// every admitted shape must expand to itself through both entries
    /// (expand_word_mut in both quote contexts, and the full
    /// expand_command_words pipeline on `[ 1 -eq 2 ]`-shaped commands),
    /// and every excluded shape must fall through. Anti-rot pin:
    /// widening the whitelist without updating this test ships a silent
    /// divergence (behavioral equivalence across the suite is also covered
    /// by the serial failure-set gate).
    #[test]
    fn literal_word_fast_path_admission() {
        use crate::executor::assignment_helpers::is_expand_fast_literal_word;
        // Admitted: the single-byte test operators plus the pre-existing
        // alnum/punctuation class.
        for word in [
            "[",
            "]",
            "=",
            "1",
            "2",
            "-eq",
            "-n",
            "--",
            "true",
            ":",
            "a-b_c.d,e:f@g%h+i/j",
        ] {
            assert!(is_expand_fast_literal_word(word), "{word:?} should admit");
        }
        // Excluded: empty, and any byte with expansion meaning. Longer
        // words carrying `[`/`]`/`=` keep the slow path (glob, subscript,
        // and assignment arms own those shapes).
        for word in [
            "", "$x", "$@", "${x}", "`x`", "$(x)", "$((1+1))", "'a'", "\"a\"", "a\\b", "a b",
            "a=b", "[a]", "a]", "~", "~/x", "*", "?", "{a,b}", "a(b)", "a<b", "a|b", "a;b", "a&b",
            "a#b", "a!b", "\u{00e9}",
        ] {
            assert!(
                !is_expand_fast_literal_word(word),
                "{word:?} should fall through"
            );
        }
    }

    #[test]
    fn literal_word_fast_path_expands_to_itself() {
        use super::Executor;
        use crate::executor::substitution_metadata::SubstitutionQuoteContext;
        let mut executor = Executor::new();
        for word in ["[", "]", "=", "1", "-eq", "2", "-n", "--", "true"] {
            assert_eq!(executor.expand_word_mut(word), word);
            assert_eq!(
                executor.expand_word_mut_with_context(word, SubstitutionQuoteContext::Unquoted),
                word,
                "{word:?} unquoted"
            );
            assert_eq!(
                executor.expand_word_mut_with_context(word, SubstitutionQuoteContext::DoubleQuoted),
                word,
                "{word:?} double-quoted"
            );
        }
        // The `[ ... ]` hot shape goes through the full per-word pipeline
        // and comes out byte-identical.
        for src in ["[ 1 -eq 2 ]", "[ x = y ]", "[ -n foo ]", "[ 1 = 1 ]"] {
            let tokens = crate::lexer::tokenize(src);
            let ast = crate::parser::parse(&tokens);
            let expanded = executor
                .expand_command_words(&ast.commands[0])
                .expect("pipeline failed");
            let expected: Vec<String> = src.split_whitespace().map(str::to_string).collect();
            assert_eq!(expanded.words, expected, "pipeline changed {src:?}");
        }
    }

    /// The `[ 1 -eq 2 ]` hot shape must actually REACH the per-word fast
    /// path: admission needs raw == word, no quotes, and no process
    /// substitutions alongside the predicate. A future lexer/parser change
    /// that decorates these tokens would silently reroute them to the slow
    /// path with no behavioral test failing — pin the routing here.
    #[test]
    fn test_hot_shape_takes_literal_fast_path() {
        use crate::executor::assignment_helpers::is_expand_fast_literal_word;
        let src = "[ 1 -eq 2 ]";
        let tokens = crate::lexer::tokenize(src);
        let ast = crate::parser::parse(&tokens);
        let cmd = &ast.commands[0];
        assert_eq!(cmd.words, vec!["[", "1", "-eq", "2", "]"]);
        assert!(cmd.process_substitutions.is_empty());
        for (index, word) in cmd.words.iter().enumerate() {
            let raw = cmd
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str());
            assert_eq!(raw, Some(word.as_str()), "word {word:?} raw changed");
            assert!(
                is_expand_fast_literal_word(word),
                "hot-shape word {word:?} no longer admitted"
            );
        }
    }

    /// `[ $VAR -op N ]` variable-operand fast path: admission (shape,
    /// operator, raw == word, scalar canonical binding) and construction
    /// identical to the slow pipeline. Every doubt shape declines —
    /// quoting, braces, positionals, unset/non-canonical/splittable
    /// values, arrays, namerefs, string operators, wrong arity — so GNU
    /// diagnostics (`integer expected`, `too many arguments`, `unary
    /// operator expected`) keep coming from the real pipeline.
    #[test]
    fn test_var_int_fast_path_admits_and_constructs() {
        use super::Executor;
        let mut executor = Executor::new();
        executor
            .shell_state
            .env_vars
            .insert("TVI_I".into(), "5".into());
        executor
            .shell_state
            .env_vars
            .insert("TVI_N".into(), "-3".into());
        executor
            .shell_state
            .env_vars
            .insert("TVI_PLUS".into(), "+12".into());
        executor
            .shell_state
            .env_vars
            .insert("TVI_PAD".into(), "007".into());
        executor
            .shell_state
            .env_vars
            .insert("TVI_SP".into(), "1 2".into());
        executor
            .shell_state
            .env_vars
            .insert("TVI_EMPTY".into(), String::new());
        executor
            .shell_state
            .env_vars
            .insert("TVI_A".into(), "5".into());
        crate::executor::mark_env_name(
            &mut executor.shell_state.env_vars,
            crate::executor::types::ARRAY_VARS,
            "TVI_A",
        );
        executor
            .shell_state
            .env_vars
            .insert("TVI_REF".into(), "TVI_I".into());
        crate::executor::mark_env_name(
            &mut executor.shell_state.env_vars,
            crate::executor::types::NAMEREF_VARS,
            "TVI_REF",
        );
        // (source, expected expanded words)
        for (src, expected) in [
            ("[ $TVI_I -lt 15000 ]", vec!["[", "5", "-lt", "15000", "]"]),
            ("[ 1 -lt $TVI_I ]", vec!["[", "1", "-lt", "5", "]"]),
            ("[ $TVI_I -eq $TVI_N ]", vec!["[", "5", "-eq", "-3", "]"]),
            ("test $TVI_I -ge 5", vec!["test", "5", "-ge", "5"]),
            ("[ $TVI_I -ne 6 ]", vec!["[", "5", "-ne", "6", "]"]),
            ("[ $TVI_I -le 5 ]", vec!["[", "5", "-le", "5", "]"]),
            ("[ $TVI_I -gt 4 ]", vec!["[", "5", "-gt", "4", "]"]),
        ] {
            let tokens = crate::lexer::tokenize(src);
            let ast = crate::parser::parse(&tokens);
            assert_eq!(ast.commands.len(), 1, "{src:?} parses to one command");
            let cmd = &ast.commands[0];
            let Some(expanded) = executor.try_expand_test_var_int_command(cmd) else {
                panic!("{src:?} declined (words={:?})", cmd.words);
            };
            let expected: Vec<String> = expected.into_iter().map(str::to_string).collect();
            assert_eq!(expanded.words, expected, "{src:?} words changed");
            // The live pipeline must agree field-for-field — a future
            // CommandNode field with expansion semantics fails here
            // instead of shipping a divergence.
            let piped = executor.expand_command_words(cmd).expect("pipeline failed");
            assert_eq!(
                format!("{expanded:?}"),
                format!("{piped:?}"),
                "{src:?} fast != pipeline node"
            );
        }
        // Declined shapes keep the slow path (admission unchanged).
        for src in [
            "[ \"$TVI_I\" -lt 15000 ]",
            "[ ${TVI_I} -lt 15000 ]",
            "[ $1 -lt 15000 ]",
            "[ $@ -lt 15000 ]",
            "[ $TVI_UNSET -lt 15000 ]",
            "[ $TVI_PLUS -lt 15000 ]",
            "[ $TVI_PAD -lt 15000 ]",
            "[ $TVI_SP -lt 15000 ]",
            "[ $TVI_EMPTY -lt 15000 ]",
            "[ $TVI_A -lt 15000 ]",
            "[ $TVI_REF -lt 15000 ]",
            "[ $TVI_I = 5 ]",
            "[ $TVI_I -lt ]",
            "[ $TVI_I -lt 1 2 ]",
            "[[ $TVI_I -lt 15000 ]]",
            "[ $TVI_I -lt 15000",
        ] {
            let tokens = crate::lexer::tokenize(src);
            let ast = crate::parser::parse(&tokens);
            if ast.commands.len() != 1 {
                continue;
            }
            let cmd = &ast.commands[0];
            assert!(
                executor.try_expand_test_var_int_command(cmd).is_none(),
                "{src:?} admitted (words={:?})",
                cmd.words
            );
        }
    }

    /// Proof pin for the ARRAYREF-marks argument in
    /// `try_expand_literal_words_command`: no word the shared whitelist
    /// admits can ever satisfy `split_assignment_word` (leading-word skip)
    /// or `valid_array_reference` (operand marks). Exhaustive over every
    /// 1- and 2-byte string drawn from the whitelist's own byte set plus
    /// the bracket/equals bytes, so a future whitelist widening that
    /// admits a reference-shaped word fails here instead of silently
    /// breaking the fast path's no-marks premise.
    #[test]
    fn literal_words_carry_no_arrayref_marks() {
        use crate::executor::assignment_helpers::is_expand_fast_literal_word;
        use crate::executor::assignment_helpers::split_assignment_word;
        let mut bytes: Vec<u8> = Vec::new();
        bytes.extend(b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789");
        bytes.extend(b"_.,:@%+-/[]=");
        let check = |word: &str| {
            if is_expand_fast_literal_word(word) {
                assert!(
                    split_assignment_word(word).is_none(),
                    "{word:?} splits as assignment"
                );
                assert!(
                    !crate::builtins::arrayref::valid_array_reference(word, false, false, false),
                    "{word:?} is a valid array reference"
                );
                assert!(
                    !crate::builtins::arrayref::valid_array_reference(word, true, false, false),
                    "{word:?} is a valid array reference (noexpand)"
                );
            }
        };
        for &b in &bytes {
            check(std::str::from_utf8(&[b]).unwrap());
        }
        for &a in &bytes {
            for &b in &bytes {
                check(std::str::from_utf8(&[a, b]).unwrap());
            }
        }
        // Documented singletons and near-miss shapes.
        for word in [
            "[", "]", "=", "==", "[a]", "a]", "a=b", "a[", "[", "]]", "a[0]",
        ] {
            if is_expand_fast_literal_word(word) {
                check(word);
            }
        }
    }

    fn single_word_node(word: &str) -> Option<crate::parser::CommandNode> {
        let tokens = crate::lexer::tokenize(word);
        let ast = crate::parser::parse(&tokens);
        if ast.commands.len() != 1 {
            return None;
        }
        ast.commands.into_iter().next()
    }

    /// Multi-word twin of `test_hot_shape_takes_literal_fast_path`: the
    /// command-level fast path must admit exactly the all-literal shapes
    /// and construct the same node the slow pipeline would. Admission is
    /// pinned per word (raw == word, shared whitelist); construction is
    /// pinned field-for-field (words clone, metadata only per the shared
    /// predicate, routing fields carried). Dispatch-verb shapes are
    /// covered on purpose: a literal `[`, `[[`, `command`, `declare`,
    /// `export`, `unset`, `eval` widens nothing — the whitelist admits
    /// only syntax-free words, so the pipeline provably returns them
    /// unchanged and any future divergence fails here first.
    #[test]
    fn multiword_literal_fast_path_admits_and_constructs() {
        use super::Executor;
        let mut executor = Executor::new();
        // (source, expect_admitted)
        let shapes = [
            ("[ 1 -eq 2 ]", true),
            ("[ x = y ]", true),
            ("[ -n foo ]", true),
            ("test 1 -eq 2", true),
            // `[[`/`]]` are not in the shared whitelist (longer bracket
            // words keep the slow path by design) — `[[ ... ]]` stays slow.
            ("[[ -n foo ]]", false),
            ("true 1 2 3", true),
            ("command true", true),
            ("declare -a foo", true),
            ("export foo", true),
            ("unset foo", true),
            ("eval true", true),
            ("echo a b c", true),
            ("[ $x -eq 2 ]", false),
            ("[ \"a\" = b ]", false),
            ("echo a > out", false),
            ("A=1 true", false),
            ("echo a$b", false),
            ("unset 'a[1]'", false),
        ];
        for (src, admitted) in shapes {
            let tokens = crate::lexer::tokenize(src);
            let ast = crate::parser::parse(&tokens);
            assert_eq!(ast.commands.len(), 1, "{src:?} parses to one command");
            let cmd = &ast.commands[0];
            let fast = executor.try_expand_literal_words_command(cmd);
            assert_eq!(
                fast.is_some(),
                admitted,
                "{src:?} admission changed (words={:?})",
                cmd.words
            );
            if let Some(expanded) = fast {
                let expected: Vec<String> = src.split_whitespace().map(str::to_string).collect();
                assert_eq!(
                    expanded.words, expected,
                    "{src:?} words changed: {:?}",
                    expanded.words
                );
                let keep_metadata = Executor::preserves_word_metadata(cmd);
                assert_eq!(
                    expanded.word_metadata.is_empty(),
                    !keep_metadata,
                    "{src:?} metadata handling changed"
                );
                assert_eq!(expanded.line, cmd.line, "{src:?} line dropped");
                // The live pipeline must agree field-for-field (words,
                // metadata, routing, compound slots, line info) — a
                // future CommandNode field with expansion semantics fails
                // here instead of shipping a divergence.
                let piped = executor.expand_command_words(cmd).expect("pipeline failed");
                assert_eq!(
                    format!("{expanded:?}"),
                    format!("{piped:?}"),
                    "{src:?} fast != pipeline node"
                );
            }
        }
    }

    // rubash#875: the raw-skip helpers return beyond-the-buffer sentinels for
    // unclosed spans whose trailing escape hop (`index += 2`) lands one past
    // the end. The `$()` and backtick copy loops in mark_literal_ifs_chars
    // must clamp to the buffer (the braced branch has clamped since the #743
    // followup); before the clamp each of these words panicked the shell at
    // chars[len] (release-journey P7 panic, run 39233051251: a theme script
    // sets IFS, and an unquoted `$(...` expansion word reaches the marker).
    #[test]
    fn unclosed_command_substitution_with_quoted_trailing_backslash_does_not_panic() {
        // The word is $("a\ : the double quote opens a quoted span whose
        // trailing backslash sends skip_raw_quote to len+1; the copy loop
        // must stop at the buffer edge instead of indexing chars[len].
        let _ = mark_literal_ifs_chars(r#"$("a\"#, " \t\n");
    }

    #[test]
    fn unclosed_backtick_with_trailing_backslash_does_not_panic() {
        // The word is `a\ : the escape hop inside the unclosed backtick span
        // lands one past the buffer; the copy loop must stop at the edge.
        let _ = mark_literal_ifs_chars(r#"`a\"#, " \t\n");
    }

    #[test]
    fn alternate_raw_unclosed_command_substitution_does_not_panic() {
        // The `${a+'$('\'}` alternate word (braces.tests:59): inside the
        // enclosing `"${...}"` the `'` is literal, so `$(` opens a raw
        // command-substitution scan whose quoted tail runs off the buffer —
        // skip_raw_command_substitution returns len+1 and the piece copy
        // must clamp to the buffer instead of slicing past it.
        let pieces = segment_alternate_raw("'$('\\'", true);
        assert_eq!(pieces.len(), 1);
        match &pieces[0] {
            AlternatePiece::Unquoted(text) => assert_eq!(text, "'$('\\'"),
            AlternatePiece::Quoted(text) => panic!("unexpected quoted piece {text:?}"),
        }
    }

    #[test]
    fn clamped_marker_keeps_ordinary_words_intact() {
        // The clamp only bounds the copy loop; ordinary words must come out
        // byte-identical, closed substitution bodies included.
        assert_eq!(mark_literal_ifs_chars("plain", " "), "plain");
        assert_eq!(mark_literal_ifs_chars("$(echo a b)", " "), "$(echo a b)");
    }

    #[test]
    fn ifs_marking_skip_admission_matches_identity() {
        // Whitelist unit pins for the expand_command_word skip: default and
        // blank IFS never insert literal marks; quote-free raws never record
        // quoted positions — and the skipped passes agree (identity).
        assert!(!ifs_literal_marks_possible(" \t\n"));
        assert!(!ifs_literal_marks_possible(""));
        assert!(!ifs_literal_marks_possible(" \t\n "));
        assert!(ifs_literal_marks_possible(":"));
        assert!(ifs_literal_marks_possible(" :"));
        assert!(!raw_has_ifs_quote_bytes("BK_V$i=x"));
        assert!(!raw_has_ifs_quote_bytes("export"));
        assert!(raw_has_ifs_quote_bytes("\"a b\"$w"));
        assert!(raw_has_ifs_quote_bytes("a\\b"));
        assert!(raw_has_ifs_quote_bytes("$'a b'"));
        assert_eq!(mark_literal_ifs_chars("BK_V$i=x", " \t\n"), "BK_V$i=x");
        assert_eq!(
            mark_quoted_ifs_from_raw("BK_V$i=x", "BK_V$i=x", " \t\n", false),
            "BK_V$i=x"
        );
    }

    #[test]
    fn mark_quoted_ifs_from_raw_checked_reports_simulation_bail() {
        // rubash#3263: when mark_literal_ifs_chars places IFS_GLUE on `,` in
        // the same word, a simulation bail in mark_quoted_ifs_from_raw_checked
        // must still report `false` so callers do not falsely trust
        // unprotected quoted IFS whitespace.
        let ifs = " ,";
        let raw = r#"" a $[1+2]",$v"#;
        let cooked = " a $[1+2],$v";
        let lit_marked = mark_literal_ifs_chars(cooked, ifs);
        assert!(lit_marked.contains(crate::executor::markers::IFS_GLUE));
        let (out, ok) = super::mark_quoted_ifs_from_raw_checked(raw, &lit_marked, ifs, false);
        assert!(!ok, "divergent simulation must report false");
        assert_eq!(out, lit_marked);

        // Matching simulation reports `true` and marks the quoted space too.
        let raw_ok = r#"" a b",$v"#;
        let cooked_ok = " a b,$v";
        let lit_ok = mark_literal_ifs_chars(cooked_ok, ifs);
        let (out_ok, ok2) = super::mark_quoted_ifs_from_raw_checked(raw_ok, &lit_ok, ifs, false);
        assert!(ok2, "matching simulation must report true");
        assert_ne!(out_ok, lit_ok);
    }

    #[test]
    fn skip_raw_command_substitution_does_not_skip_closer_after_quote_or_backtick() {
        // rubash#4489: skip_raw_quote / skip_raw_backtick already return the
        // index right after the closing delimiter; falling through to
        // `index += 1` skipped a `)` immediately following the quote/backtick
        // and desynced the enclosing span scan.
        for (raw, expected_end) in [
            ("$(printf '')tail", 12usize),
            ("$(printf \"\")tail", 12usize),
            ("$(echo `true`)tail", 14usize),
        ] {
            let chars: Vec<char> = raw.chars().collect();
            assert_eq!(
                super::skip_raw_command_substitution(&chars, 2),
                expected_end,
                "raw={raw}"
            );
        }
        assert!(super::raw_word_is_partially_quoted(Some(
            "$(printf '')\"\""
        )));
        assert!(super::raw_word_is_partially_quoted(Some(
            "$(printf \"\")\"\""
        )));
        assert!(super::raw_word_is_partially_quoted(Some(
            "$(echo `true`)\"\""
        )));
    }
}
