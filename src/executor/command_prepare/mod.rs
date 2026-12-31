mod ifs_marks;
mod inert_word;
mod plain_concat;
mod plain_word;
mod word_shape;
pub(in crate::executor) use word_shape::is_unquoted_declaration_builtin;

use ifs_marks::*;
pub(in crate::executor) use ifs_marks::{
    alternate_raw_has_dollar_at, embedded_braced_alternate_parts,
    embedded_braced_list_default_parts, mark_literal_ifs_chars, mark_quoted_ifs_from_raw,
    mark_quoted_ifs_from_raw_checked,
};
pub(in crate::executor) use word_shape::field_split_values_with_quoted_nulls;
use word_shape::*;
pub(in crate::executor) use word_shape::{
    expand_braces_with_optional_raw, expand_braces_with_optional_raw_tagged,
    midword_backslash_fallback_builtin_word, midword_backslash_fallback_no_function_word,
    midword_backslash_fallback_word, mixed_assignment_statement_admission,
    raw_empty_word_keeps_field, raw_quoted_at_word_has_quoted_null,
    raw_word_is_fully_single_quoted, raw_word_is_quoted, raw_word_suppresses_pathname_expansion,
    restore_pathname_escape_markers, strip_unquoted_command_word_escape,
};

use super::glob::{pathname_expand_word, source_literal_glob_pattern, PathnameExpansion};
use super::*;
use crate::executor::command_substitution_values::{
    decode_protected_ifs_chars, protect_ifs_field_chars,
};
use crate::executor::markers::{DATA_DOLLAR, STORAGE_WORD_PREFIX};

/// A copy without the delimiter and name metadata, which only the parser
/// reads; a full clone costs four extra boxes of text on every element write.
fn element_assignment_for_execution(
    assignment: &crate::parser::ArrayElementAssignment,
) -> crate::parser::ArrayElementAssignment {
    let unread = || {
        Box::new(crate::parser::WordMetadata::new(
            0,
            String::new(),
            String::new(),
        ))
    };
    crate::parser::ArrayElementAssignment {
        name: assignment.name.clone(),
        name_metadata: unread(),
        open_delimiter: String::new(),
        open_delimiter_metadata: unread(),
        subscript: assignment.subscript.clone(),
        subscript_metadata: assignment.subscript_metadata.clone(),
        close_delimiter: String::new(),
        close_delimiter_metadata: unread(),
        value: assignment.value.clone(),
        raw_value: assignment.raw_value.clone(),
        operator: assignment.operator.clone(),
        operator_metadata: unread(),
        append: assignment.append,
        word_index: assignment.word_index,
        word_quotes: assignment.word_quotes.clone(),
    }
}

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
    cmd.and_or.is_none() && arithmetic_command_dispatches_directly(cmd)
}

/// The same whitelist for dispatch alone, which also admits an `&&`/`||`
/// operand: the list executor owns the connector, errexit suppression and the
/// ERR exemption. Loop-shape analysis must keep using the stricter form.
fn arithmetic_command_dispatches_directly(cmd: &CommandNode) -> bool {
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
        let end = matching_parameter_brace(after_start)?;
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
            && self.aliases_inactive()
            && !self.shell_state.env_vars.shell_option_enabled("xtrace")
            && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, ":")
            && !self.shell_state.functions.contains_key(":")
        {
            return Some(self.execute_bare_colon_command(cmd));
        }
        if cmd.arithmetic_command.is_some() && arithmetic_command_dispatches_directly(cmd) {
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

    // The conditional path normally skips stdin body expansion. Only
    // size documents whose expansion is passive: running a substitution
    // just to discover a small body would introduce new side effects.
    #[cfg(target_os = "linux")]
    fn conditional_document_file(&mut self, cmd: &CommandNode) -> Option<std::fs::File> {
        use crate::parser::RedirectKind;
        let redirect = super::shell_options::fd0_stdin_redirect_winner_redirect(cmd)?;
        let source = match redirect.kind {
            RedirectKind::HereString => &redirect.target_metadata.raw,
            RedirectKind::HereDoc => cmd
                .heredoc_redirects
                .iter()
                .rev()
                .find(|doc| !doc.here_string && doc.fd_var.is_none() && doc.fd.unwrap_or(0) == 0)?
                .body
                .as_ref()?,
            _ => return None,
        };
        if !self.passive_document_word(source) {
            return None;
        }
        let input = self.stdin_string_for_command_mut(cmd)?;
        Self::large_document_file(&input)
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
        // execute_cmd.c:854 applies the command's own redirections before
        // expanding the conditional operands, including their $(...) children.
        #[cfg(target_os = "linux")]
        let saved_input = self
            .conditional_document_file(cmd)
            .map(|file| self.bind_document_file(file))
            .transpose()?;
        // rubash#2131: stash the command's redirection list for the
        // fd-alias sync's own-redirect overlay — `[[ ]]` binds only
        // fds 1/2, so without the list the sync answers its fd-0
        // predicates from the superseded ambient binding. Restored
        // below once the evaluation is done, on every exit path.
        let saved_conditional_redirects = self
            .current_conditional_redirects
            .replace(cmd.redirects.clone());
        // rubash#545 (cells 2+3): the `[[ ]]` command owns any input-procsub
        // fds realized for its operands and any `>(...)` bodies queued
        // during evaluation — close/run them at the command's end, the same
        // lifetime execute_materialized_command gives simple commands.
        let procsub_fd_base = self.command_scoped_procsub_input_fds.len();
        if let Err(error) = self.bind_conditional_stdio_redirects(cmd) {
            #[cfg(target_os = "linux")]
            if let Some(guard) = saved_input {
                self.restore_command_fd0_input(guard);
            }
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
        #[cfg(target_os = "linux")]
        if let Some(guard) = saved_input {
            self.restore_command_fd0_input(guard);
        }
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
            .any(super::external_setup::redirect_target_span_is_recorded)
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

    /// Zero-allocation fast path for bare plain-scalar assignment commands
    /// (`x=hello`, `y=$x`, `y="$x"`): avoids parameter pre-scan, `String`
    /// allocation on read, and post-assignment hook overhead when every binding
    /// is a plain scalar without special side-effect names.
    pub(in crate::executor) fn try_execute_fast_plain_scalar_assignments(
        &mut self,
        cmd: &CommandNode,
    ) -> bool {
        use crate::executor::assignment_expansion::{
            classify_fast_plain_scalar_rhs, holds_ifs_carrier, FastPlainRhs,
        };
        for ((name, value), raw) in cmd.assignments.iter().zip(cmd.assignment_raws.iter()) {
            if name.ends_with('+')
                || name.contains('[')
                || matches!(
                    name.as_str(),
                    "OPTIND"
                        | "PIPESTATUS"
                        | "BASH_COMPAT"
                        | "PATH"
                        | "POSIXLY_CORRECT"
                        | "BASH_XTRACEFD"
                        | "BASH_ARGV0"
                        | "GLOBIGNORE"
                )
            {
                return false;
            }
            if crate::lexer::raw_has_ansi_u_escape(raw)
                || crate::lexer::raw_has_dolbrace_ansi_c(raw)
            {
                return false;
            }
            match classify_fast_plain_scalar_rhs(value, Some(raw.as_str())) {
                Some(FastPlainRhs::Literal(lit)) => {
                    if self.bind_marks_free_scalar(name, lit) != Some(true) {
                        return false;
                    }
                }
                Some(FastPlainRhs::Var(src_name)) => {
                    let Some(resolved) = self.plain_scalar_value_ref(src_name) else {
                        return false;
                    };
                    match resolved {
                        None => {
                            if self.bind_marks_free_scalar(name, "") != Some(true) {
                                return false;
                            }
                        }
                        Some(s) => {
                            if holds_ifs_carrier(s) {
                                return false;
                            }
                            if s.len() <= 128 {
                                let mut buf = [0u8; 128];
                                let len = s.len();
                                buf[..len].copy_from_slice(s.as_bytes());
                                // SAFETY: `s` is valid UTF-8 and we copied all `len` bytes.
                                let copied = unsafe { std::str::from_utf8_unchecked(&buf[..len]) };
                                if self.bind_marks_free_scalar(name, copied) != Some(true) {
                                    return false;
                                }
                            } else {
                                let owned = s.to_string();
                                if self.bind_marks_free_scalar(name, &owned) != Some(true) {
                                    return false;
                                }
                            }
                        }
                    }
                }
                Some(FastPlainRhs::Indirect(src_name)) => {
                    let copied = {
                        let src_attrs = self.shell_state.env_vars.attr_of(src_name);
                        if src_attrs.nameref || src_attrs.array || src_attrs.assoc {
                            return false;
                        }
                        let Some(target) = self.shell_state.env_vars.get(src_name) else {
                            return false;
                        };
                        if is_array_storage(target) {
                            return false;
                        }
                        let Some(resolved) = self.fast_plain_indirect_target_ref(target) else {
                            return false;
                        };
                        let Some(copied) = Self::copy_fast_plain_scalar_ref(resolved) else {
                            return false;
                        };
                        copied
                    };
                    if self.bind_marks_free_scalar(name, copied.as_str()) != Some(true) {
                        return false;
                    }
                }
                Some(FastPlainRhs::IndirectIndexed(base, index)) => {
                    let copied = {
                        let Some(target) = self.fast_typed_indexed_element_ref(base, index) else {
                            return false;
                        };
                        let Some(target) = target else {
                            return false;
                        };
                        let Some(resolved) = self.fast_plain_indirect_target_ref(target) else {
                            return false;
                        };
                        let Some(copied) = Self::copy_fast_plain_scalar_ref(resolved) else {
                            return false;
                        };
                        copied
                    };
                    if self.bind_marks_free_scalar(name, copied.as_str()) != Some(true) {
                        return false;
                    }
                }

                // Alone only: a later word falling back would re-run this
                // binding, and a subscript may depend on what it changed.
                Some(FastPlainRhs::Array(read)) if cmd.assignments.len() == 1 => {
                    let Some(value) = self.plain_array_read(read) else {
                        return false;
                    };
                    let value = value.into_owned();
                    if self.bind_marks_free_scalar(name, &value) != Some(true) {
                        return false;
                    }
                }
                // Alone only, like the array read: `a="x$a"` must not rebind
                // when a later word falls back to the general route.
                None if cmd.assignments.len() == 1 => {
                    let Some(value) = self
                        .typed_rhs(value, raw)
                        .or_else(|| self.expand_plain_quoted_concat(value, raw))
                    else {
                        return false;
                    };
                    if self.bind_marks_free_scalar(name, &value) != Some(true) {
                        return false;
                    }
                }
                Some(FastPlainRhs::Array(_)) | None => return false,
            }
        }
        true
    }

    fn fast_typed_indexed_element_ref(&self, base: &str, index: i64) -> Option<Option<&str>> {
        if matches!(
            base,
            "FUNCNAME"
                | "BASH_SOURCE"
                | "BASH_LINENO"
                | "PIPESTATUS"
                | "GROUPS"
                | "DIRSTACK"
                | "BASH_REMATCH"
                | "BASH_ARGV"
                | "BASH_ARGC"
                | "COMP_WORDS"
        ) {
            return None;
        }
        let attrs = self.shell_state.env_vars.attr_of(base);
        if attrs.nameref || attrs.assoc || !attrs.array {
            return None;
        }
        if self.shell_state.env_vars.array_cells_dirty()
            && !self.shell_state.env_vars.cell_is_fresh(base)
        {
            return None;
        }
        match &self.shell_state.variables.get(base)?.value {
            crate::shell::ShellValue::IndexedArray(values) => {
                Some(values.get(&index).map(String::as_str))
            }
            _ => None,
        }
    }

    fn fast_plain_indirect_target_ref<'a>(&'a self, target: &str) -> Option<Option<&'a str>> {
        if target.is_empty() {
            return None;
        }
        if is_shell_name(target) {
            return self.plain_scalar_value_ref(target);
        }
        let (base, rest) = target.split_once('[')?;
        let sub = rest.strip_suffix(']')?;
        if sub.is_empty()
            || sub == "@"
            || sub == "*"
            || sub.contains('[')
            || sub.contains(']')
            || !is_shell_name(base)
        {
            return None;
        }
        let attrs = self.shell_state.env_vars.attr_of(base);
        if attrs.nameref {
            return None;
        }
        if attrs.assoc {
            if sub
                .bytes()
                .any(|b| matches!(b, b'$' | b'`' | b'\\' | b'"' | b'\''))
            {
                return None;
            }
            if self.shell_state.env_vars.array_cells_dirty()
                && !self.shell_state.env_vars.cell_is_fresh(base)
            {
                return None;
            }
            return match &self.shell_state.variables.get(base)?.value {
                crate::shell::ShellValue::AssociativeArray(values) => {
                    Some(values.get(sub).map(String::as_str))
                }
                _ => None,
            };
        }
        let sub_bytes = sub.as_bytes();
        if (sub_bytes.len() > 1 && sub_bytes[0] == b'0')
            || !sub_bytes.iter().all(u8::is_ascii_digit)
        {
            return None;
        }
        let index = sub.parse::<i64>().ok()?;
        self.fast_typed_indexed_element_ref(base, index)
    }

    fn copy_fast_plain_scalar_ref(resolved: Option<&str>) -> Option<FastPlainScalarCopy> {
        match resolved {
            None => Some(FastPlainScalarCopy::Empty),
            Some(s) => {
                if crate::executor::assignment_expansion::holds_ifs_carrier(s) {
                    return None;
                }
                if s.len() <= 128 {
                    let mut buf = [0u8; 128];
                    let len = s.len();
                    buf[..len].copy_from_slice(s.as_bytes());
                    Some(FastPlainScalarCopy::Inline(buf, len))
                } else {
                    Some(FastPlainScalarCopy::Owned(s.to_string()))
                }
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
        if vanished_substitution_status.is_none()
            && cmd.assignments.len() == 1
            && cmd.assignment_raws.len() == 1
            && cmd.words.is_empty()
            && cmd.arithmetic_command.is_none()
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
            && self.assignment_input_process_substitution_files.is_empty()
            && self.assignment_output_process_substitutions.is_empty()
            && !self.xtrace_enabled()
            && !self.shell_state.env_vars.shell_option_enabled("nounset")
            && self.try_execute_fast_plain_scalar_assignments(cmd)
        {
            self.exit_code = 0;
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
            // GNU subst.c:3524 do_assignment_internal expands the RHS before
            // binding it. A parameter error inside arithmetic jumps DISCARD
            // (call_expand_word_internal, 4296) and remains subject to -e.
            if assignment_result.arithmetic_nonfatal_error
                && self.shell_state.arithmetic_nonfatal_errexit.take()
            {
                self.bind_empty_array_for_failed_compound_assignment(name, value);
                self.exit_code = 1;
                self.command_expansion_failed.set(true);
                return Err(ExecuteError::ExpansionFailure(1));
            }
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
        while cmd.words.get(index).map(|w| {
            if index == 0 {
                strip_unquoted_command_word_escape(
                    w.as_str(),
                    cmd.word_metadata.get(index).map(|m| m.raw.as_str()),
                )
            } else {
                w.as_str()
            }
        }) == Some("command")
        {
            saw_command = true;
            index += 1;
        }
        let Some(name_word) = cmd.words.get(index) else {
            return marks;
        };
        let name = if index == 0 {
            strip_unquoted_command_word_escape(
                name_word.as_str(),
                cmd.word_metadata.get(index).map(|m| m.raw.as_str()),
            )
        } else {
            name_word.as_str()
        };
        if !crate::builtins::arrayref::is_arrayref_builtin(name)
            || (!saw_command && self.shell_state.functions.contains_key(name))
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
        Self::has_word_structure(cmd) || Self::has_redirect_structure(cmd)
    }

    fn has_word_structure(cmd: &CommandNode) -> bool {
        !cmd.assignments.is_empty()
            || !cmd.assignment_raws.is_empty()
            || !cmd.compound_assignments.is_empty()
            || !cmd.array_element_assignments.is_empty()
            || !cmd.process_substitutions.is_empty()
            || !cmd.extglob_patterns.is_empty()
            || !cmd.pathname_patterns.is_empty()
    }

    fn has_redirect_structure(cmd: &CommandNode) -> bool {
        !cmd.redirects.is_empty()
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
        // expw hotspot H10: `[[` keeps quoting-sensitive operands (a
        // quoted right-hand side matches literally); it never takes the
        // quoted-literal admission below.
        let conditional =
            cmd.conditional_command.is_some() || cmd.words.first().is_some_and(|word| word == "[[");
        for (index, word) in cmd.words.iter().enumerate() {
            let metadata = cmd.word_metadata.get(index)?;
            let admitted = if metadata.raw == *word {
                crate::executor::assignment_helpers::is_expand_fast_literal_word(word)
            } else {
                // expw hotspot H10: a word whose raw text is inert
                // characters plus quote delimiters, and whose cooked
                // text is exactly that raw with the delimiters removed,
                // expands to its cooked text as one field (GNU
                // expand_word_internal: quoted characters are pushed
                // CTLESC-protected, there is no expansion result to
                // split, and dequote_string removes only the CTLESCs).
                !conditional && is_quoted_literal_word(&metadata.raw, word)
            };
            if !admitted {
                return None;
            }
        }
        // GNU subst.c:11229 expand_word_internal handles argv independently
        // of redir.c:348 heredoc_expand. A stdin body cannot change the
        // literal words above. Carry the original redirects to the usual
        // preexpansion step, including their raw text and source stamps.
        if Self::has_word_structure(cmd) {
            return None;
        }
        if Self::has_redirect_structure(cmd) {
            if cmd.here_string.is_none() && cmd.heredoc.is_none() {
                return None;
            }
            self.pipeline_stage_word_memo.replace(None);
            let mut expanded = Self::expansion_node(cmd, Vec::new(), false);
            expanded.words = cmd.words.clone();
            return Some(expanded);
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
    ///   The resolution chain mirrors the walker's unquoted `$name` arm
    ///   (`dynamic_parameter_value` -> `shell_variable_value` ->
    ///   `session_env_var_exact`), minus the identity `shell_safe_value` clone
    ///   (provably a no-op on the admitted `[0-9-]` bytes — see below).
    ///   Construction mirrors `try_expand_literal_words_command`
    ///   field-for-field. A false negative only costs speed, never semantics.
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

    /// Whitelist fast path for a simple command whose operands are fast
    /// literals plus whole-word unquoted `$(( ... ))` expansions over a
    /// side-effect-free integer grammar (`f $(( $1 - 1 ))`).
    ///
    /// The generic per-word pipeline (substitution-span scans, brace and
    /// positional probes, IFS marking, field-split and glob stages) costs
    /// more than the arithmetic itself for this shape. Admission is a
    /// whitelist (rubash#117 discipline - doubt falls through, and a
    /// failed evaluation falls through to the real pipeline so every
    /// diagnostic and status flag comes from the one true site):
    /// - first word is a fast literal outside the dispatch/declaration
    ///   verbs, no expandable structure, every raw equals its cooked word;
    /// - the body holds only digits, blanks, the operators
    ///   `+ - * / % < > ! ~ & | ^ ? :` (no `=`, no `++`/`--`, no parens,
    ///   quotes or backslashes) and `$1`..`$9` positional operands (named
    ///   variables stay on the pipeline: dynamic ones such as RANDOM must
    ///   be read exactly once);
    /// - each operand resolves to a canonical non-negative decimal
    ///   (the textual splice GNU's expand_arith_string performs is then
    ///   the identity on spacing and cannot inject syntax or assignments),
    ///   so the evaluation is pure and re-running it on fall-through is
    ///   unobservable;
    /// - IFS holds no digit or `-`, so the numeric result cannot split,
    ///   and the result carries no glob/quote byte.
    pub(in crate::executor) fn try_expand_arith_arg_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<CommandNode> {
        if cmd.words.len() < 2 || !cmd.words.iter().skip(1).any(|word| word.starts_with("$((")) {
            return None;
        }
        let first = cmd.words.first()?;
        if !crate::executor::assignment_helpers::is_expand_fast_literal_word(first)
            || matches!(
                first.as_str(),
                "[" | "]"
                    | "="
                    | "[["
                    | "command"
                    | "builtin"
                    | "exec"
                    | "eval"
                    | "source"
                    | "."
                    | "declare"
                    | "typeset"
                    | "local"
                    | "export"
                    | "readonly"
                    | "let"
                    | "time"
            )
        {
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
        let ifs = self
            .shell_state
            .env_vars
            .get("IFS")
            .map(String::as_str)
            .unwrap_or(" \t\n");
        if ifs.bytes().any(|b| b.is_ascii_digit() || b == b'-') {
            return None;
        }
        // Resolve every operand first (pure reads), then evaluate in
        // word order.
        let mut sources: Vec<Option<String>> = Vec::with_capacity(cmd.words.len());
        for (index, word) in cmd.words.iter().enumerate() {
            if index == 0 {
                sources.push(None);
            } else if word.starts_with("$((") {
                sources.push(Some(self.splice_arith_arg_operands(word)?));
            } else if crate::executor::assignment_helpers::is_expand_fast_literal_word(word) {
                sources.push(None);
            } else {
                return None;
            }
        }
        let mut words = Vec::with_capacity(cmd.words.len());
        for (word, source) in cmd.words.iter().zip(sources) {
            match source {
                None => words.push(word.clone()),
                Some(expression) => {
                    let value = self.eval_arithmetic_expansion_value(&expression)?;
                    words.push(value.to_string());
                }
            }
        }
        debug_assert!(
            self.arrayref_operand_marks(cmd)
                .iter()
                .all(|marked| !*marked),
            "arith-arg words must never carry ARRAYREF marks: {:?}",
            cmd.words
        );
        let mut expanded = CommandNode::new();
        expanded.words = words;
        if Self::preserves_word_metadata(cmd) {
            expanded.word_metadata = cmd.word_metadata.clone();
        }
        expanded.time_head_plain_word = cmd.time_head_plain_word;
        expanded.pipe = cmd.pipe;
        expanded.background = cmd.background;
        expanded.and_or = cmd.and_or;
        expanded.inverted = cmd.inverted;
        expanded.arithmetic_command = cmd.arithmetic_command.clone();
        expanded.conditional_command = cmd.conditional_command.clone();
        expanded.brace_group = cmd.brace_group.clone();
        expanded.line = cmd.line;
        expanded.first_word_end_line = cmd.first_word_end_line;
        expanded.first_element_redirect = cmd.first_element_redirect;
        expanded.time_prefix_first_element_end_line = cmd.time_prefix_first_element_end_line;
        Some(expanded)
    }

    /// Admit one raw `$(( body ))` word for [`Self::try_expand_arith_arg_command`]
    /// and return its body with every `$1`..`$9` operand replaced by
    /// the canonical non-negative decimal it names. `None` declines.
    fn splice_arith_arg_operands(&self, word: &str) -> Option<String> {
        let body = word.strip_prefix("$((")?.strip_suffix("))")?;
        if body.trim().is_empty() || body.contains("++") || body.contains("--") {
            return None;
        }
        let mut out = String::with_capacity(body.len() + 8);
        let mut chars = body.chars();
        while let Some(ch) = chars.next() {
            match ch {
                ' '
                | '0'..='9'
                | '+'
                | '-'
                | '*'
                | '/'
                | '%'
                | '<'
                | '>'
                | '!'
                | '~'
                | '&'
                | '|'
                | '^'
                | '?'
                | ':' => out.push(ch),
                '$' => {
                    let position = chars.next()?.to_digit(10)?.checked_sub(1)?;
                    let value = self
                        .shell_state
                        .positional_window()
                        .get(position as usize)?;
                    // Canonical non-negative decimal only: no sign to fuse
                    // with a neighbouring operator, no octal/padding forms.
                    if value.starts_with('-')
                        || crate::builtins::test::fast_decimal(value).is_none()
                    {
                        return None;
                    }
                    out.push_str(value);
                }
                _ => return None,
            }
        }
        Some(out)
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
        || is_unquoted_declaration_builtin(cmd)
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
        // Prefix dispatch can promote an operand to the command word.
        // Preserve the source of lexical escapes even for nested prefixes.
        || cmd.word_metadata.iter().skip(1).any(|m| m.raw.contains('\\'))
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
                        || ctlesc_transparent_procsub_opener(&metadata.value)
                })
            }
        }
    }

    fn expansion_node(
        cmd: &CommandNode,
        assignments: Vec<(String, String)>,
        track_sources: bool,
    ) -> CommandNode {
        let preserve_word_metadata = Self::preserves_word_metadata(cmd);
        CommandNode {
            words: Vec::new(),
            word_metadata: if track_sources {
                Vec::with_capacity(cmd.words.len())
            } else if preserve_word_metadata {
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
            array_element_assignments: cmd
                .array_element_assignments
                .iter()
                .map(element_assignment_for_execution)
                .collect(),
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
        }
    }

    pub(in crate::executor) fn expand_command_words(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<CommandNode, ExecuteError> {
        let mut expanded = self.expand_command_words_unflagged(cmd)?;
        carry_non_assignment_raws(cmd, &mut expanded);
        Ok(expanded)
    }

    fn expand_command_words_unflagged(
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
        // Whole-word `$(( ... ))` argument twin (function-call recursion
        // shape `f $(( $1 - 1 ))`): the per-word pipeline's pre-scans cost
        // more than the pure integer evaluation they wrap.
        if let Some(expanded) = self.try_expand_arith_arg_command(cmd) {
            return Ok(expanded);
        }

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
        let preserve_word_metadata = Self::preserves_word_metadata(cmd);
        // GNU subst.c:13062 shell_expand_word_list splits each source word
        // independently. An operand promoted by command/builtin must keep
        // its own lexical escapes even if another word vanishes or splits.
        let track_sources = preserve_word_metadata
            && !cmd.words.first().is_some_and(|word| word == "[[")
            && cmd.word_metadata.len() == cmd.words.len()
            && cmd
                .word_metadata
                .iter()
                .skip(1)
                .any(|m| m.raw.contains('\\'));
        let mut variable_expanded = Self::expansion_node(cmd, assignments, track_sources);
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
                // Same whitelist as expand_command_word_inner's literal arm;
                // its bytes hold no glob, so the shape scans below are moot.
                let literal = raw == Some(word.as_str())
                    && crate::executor::assignment_helpers::is_expand_fast_literal_word(word);
                let arrayref_marked = arrayref_marks.get(index).copied().unwrap_or(false);
                let spliced = if literal || arrayref_marked {
                    None
                } else {
                    self.plain_parameter_word(cmd, index, word, raw)
                };
                let suppress_glob = literal
                    || spliced.is_some()
                    || assignment_builtin_receives_assignment_word(cmd, index, word)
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
                        if !literal
                            && (metadata.lex_locale.is_some()
                                || crate::lexer::raw_has_dolbrace_ansi_c(&metadata.raw)) =>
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
                let word = if index == 0 {
                    strip_unquoted_command_word_escape(word, raw)
                } else {
                    word
                };
                let source_glob_pattern = raw
                    .filter(|_| !literal && spliced.is_none())
                    .and_then(source_literal_glob_pattern);
                if self.shell_state.parameter_bad_substitution.get()
                    || self.no_closing_brace_failure.get()
                {
                    Vec::new()
                } else if let Some(spliced) = spliced {
                    vec![spliced]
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
                    (index, word, suppress_glob, source_glob_pattern.clone())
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
            let allow_errexit = self.shell_state.arithmetic_nonfatal_errexit.replace(false);
            // rubash#439: expansion error, not a failed command — no ERR trap.
            self.command_expansion_failed.set(true);
            // rubash#1518: this funnel's population is arithmetic
            // evalerror (a subscript evaluated by evalexp, e.g.
            // `${#a[1/0]}`) — GNU discards and continues even under
            // `set -e`, so the reader's promotion skips the class.
            // rubash#4689: non-fatal parameter-expansion errors such as
            // `${#UNDEF[@]}` under `set -u` remain eligible for `set -e`.
            if !allow_errexit {
                self.evalerror_arith_pending.set(true);
            }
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
                .map(|(_, word, _, _)| materialize_expanded_command_word(word))
                .collect();
        }
        variable_expanded.word_kinds = Vec::new();

        if !is_conditional_cmd {
            let mut words = Vec::new();
            let mut open_fds_cache: Option<Vec<u32>> = None;
            for (index, word, suppress_glob, source_glob_pattern) in expanded_words {
                if track_sources {
                    let mut source = cmd.word_metadata[index].clone();
                    source.word_index = words.len();
                    variable_expanded.word_metadata.push(source);
                }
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
                    // expw hotspot H4: `open_fds()` walks the fd table and
                    // allocates a Vec; it used to run for every unsuppressed
                    // word even though pathname_expand_word rejects a
                    // metacharacter-free word before reading it. Ask the
                    // exact pre-admission first and build the fd list at
                    // most once per command.
                    let outcome = if crate::executor::glob::pathname_word_may_glob(glob_pattern) {
                        let open_fds = open_fds_cache.get_or_insert_with(|| self.open_fds());
                        pathname_expand_word(
                            glob_pattern,
                            &self.shell_state.env_vars,
                            &self.shell_state.cwd,
                            open_fds,
                        )
                    } else {
                        PathnameExpansion::NoMatch
                    };
                    match outcome {
                        PathnameExpansion::Matches(matches) => {
                            if track_sources {
                                // Matched filenames are data, never lexical escapes.
                                variable_expanded.word_metadata.pop();
                                for value in &matches {
                                    let metadata = &mut variable_expanded.word_metadata;
                                    metadata.push(crate::parser::WordMetadata::literal(
                                        metadata.len(),
                                        value.clone(),
                                        String::new(),
                                    ));
                                }
                            }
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

    /// A command word made of literal text and typed references, quoted as a
    /// whole or not at all.
    fn expand_typed_command_word(
        &self,
        cmd: &CommandNode,
        index: usize,
        word: &str,
        raw: Option<&str>,
    ) -> Option<String> {
        let raw = raw?;
        if cmd.conditional_command.is_some()
            || cmd.words.first().is_some_and(|first| first == "[[")
            || !cmd.process_substitutions.is_empty()
            || cmd
                .word_metadata
                .get(index)
                .is_some_and(|metadata| !metadata.process_substitutions.is_empty())
        {
            return None;
        }
        match raw.strip_prefix('"') {
            None if raw == word => self.expand_typed_unquoted_word(word),
            None => None,
            Some(rest) => {
                let body = rest.strip_suffix('"')?;
                crate::executor::assignment_expansion::cooked_is_source_text(word, body)
                    .then(|| self.expand_typed_quoted_body(body))?
            }
        }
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
        self.expand_command_word_pass(cmd, index, word, raw, true)
    }

    fn expand_command_word_pass(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        word: &str,
        raw: Option<&str>,
        expand_braces: bool,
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
        // expw hotspot H1: the memo is only live inside a pipeline-stage
        // expansion (`pipeline_stage_word_memo` is `None` for every plain
        // command), so build the owned `(index, word, raw)` key only when
        // a map exists — two String allocations per command word otherwise
        // bought nothing. Same lookup, same insert, same restore order.
        let memo_key = if self.pipeline_stage_word_memo.borrow().is_some() {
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
            Some(memo_key)
        } else {
            None
        };
        let saved_memo = self.pipeline_stage_word_memo.take();
        let saved_frame = self
            .comsub_site_frame
            .replace(Some(crate::executor::ComsubSiteFrame {
                generation: self.preopened_generation.get(),
                slot: crate::executor::ComsubElementSlot::CommandWord(index as u32),
                line: frame_line,
            }));
        let expanded = self.expand_command_word_inner(cmd, index, word, raw, expand_braces);
        self.comsub_site_frame.set(saved_frame);
        if let (Some(mut map), Some(memo_key)) = (saved_memo, memo_key) {
            map.insert(memo_key, expanded.clone());
            self.pipeline_stage_word_memo.replace(Some(map));
        }
        expanded
    }

    /// A quoted element-assignment value: `"$@"` joins with a space
    /// (subst.c string_list_dollar_at under PF_ASSIGNRHS), and the marks
    /// that protect those spaces from splitting are dropped.
    fn expand_element_assignment_value(&mut self, value: &str) -> String {
        let saved = self.inside_assignment_rhs.replace(true);
        let expanded = self.expand_quoted_parameter_word(value);
        self.inside_assignment_rhs.set(saved);
        strip_ifs_protection_markers(&expanded).into_owned()
    }

    fn expand_command_word_inner(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        word: &str,
        raw: Option<&str>,
        expand_braces: bool,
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
        if raw.is_none_or(|raw| raw == word)
            && cmd.process_substitutions.is_empty()
            && cmd
                .word_metadata
                .get(index)
                .is_none_or(|metadata| metadata.process_substitutions.is_empty())
        {
            if let Some(value) = self.expand_inert_scalar_word(word) {
                return vec![value];
            }
        }
        // expw hotspot H10, per-word form: a quoted literal word (see
        // is_quoted_literal_word) expands to its cooked text, one field,
        // in a command whose other words need the full pipeline. `[[`
        // operands keep the general path (quoting changes their
        // pattern semantics).
        if raw.is_some_and(|raw| is_quoted_literal_word(raw, word))
            && cmd.process_substitutions.is_empty()
            && cmd.conditional_command.is_none()
            && cmd.words.first().is_none_or(|first| first != "[[")
        {
            return vec![word.to_string()];
        }
        // An unquoted `NAME=literal$name` operand of a declaration builtin:
        // the assignment funnel at the end of this pipeline answers it with
        // this same splice, and no step in between can act on its bytes.
        if index > 0 && raw == Some(word) && is_unquoted_declaration_builtin(cmd) {
            if let Some((name, value)) =
                word.split_once('=').filter(|(name, _)| is_shell_name(name))
            {
                if let Some(spliced) = self.fast_assignment_plain_splice(value) {
                    return vec![format!("{name}={spliced}")];
                }
            }
        }
        if let Some(value) = self.expand_typed_command_word(cmd, index, word, raw) {
            return vec![value];
        }
        if let Some(value) = self.plain_quoted_array_word(cmd, index, word, raw) {
            return vec![value];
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
        if let Some(value) = self.plain_quoted_concat_word(cmd, index, word, raw) {
            return vec![value];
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
                return vec![self.expand_raw_embedded_parameters_mut(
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
                return vec![self
                    .expand_raw_embedded_parameters_mut(raw, SubstitutionQuoteContext::Unquoted)];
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
            // rubash#4689: preserve already-diagnosed non-fatal expansion errors
            // (e.g. `${#UNDEF[@]}` under `set -u`) without promoting to fatal.
            if self.shell_state.arithmetic_nonfatal_error.get()
                && !self.shell_state.arithmetic_fatal_error.get()
                && !self.shell_state.arithmetic_nounset_error.get()
            {
                return Vec::new();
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
        // `name[sub]=value` is an assignment word too (general.c:480
        // assignment()): its value expands with W_ASSIGNRHS
        // (subst.c:4357 expand_string_assignment), so it takes the same
        // exemption from the word-list fan-outs.
        let element_assignment_word = cmd
            .array_element_assignments
            .iter()
            .any(|assignment| assignment.word_index == Some(index));
        let declare_assignment_word = element_assignment_word
            || assignment_builtin_receives_assignment_word(cmd, index, word);
        if !declare_assignment_word {
            if !word.starts_with(STORAGE_WORD_PREFIX) {
                if let Some(values) = self.braced_alternate_word_values(word, raw) {
                    // rubash#3649: commit deferred substring-offset writes.
                    self.apply_pending_subscript_writes();
                    return values;
                }
            }
            if let Some(values) =
                self.array_at_word_values_with_raw_quote(word, raw_braced_expansion_is_quoted(raw))
            {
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
        // subst.c:12154 expand_word_internal splits joined positional
        // lists with quoted=1, preserving leading delimiter context.
        if matches!(word, "$@" | "${@}" | "$*") && !raw_word_is_quoted(raw) {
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
        let raw_has_braces =
            raw.is_some_and(|r| r.contains('{') && crate::expand::braces::has_brace_expansion(r));
        // GNU subst.c:13219 expand_word_list_internal: brace_expand_word_list
        // runs before any word expansion, so a word with a brace expansion
        // is not a positional word list yet; its products are.
        let braces_expand_first = raw_has_braces
            && self.is_brace_expand_enabled()
            && !compound_assignment_operand_word(cmd, index, word);
        if let Some(values) = if declare_assignment_word || braces_expand_first {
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
        // GNU subst.c:12727-12732 brace_expand_word_list: a W_COMPASSIGN|W_ASSIGNARG
        // word (`declare e=({1..3})`) must NOT undergo outer brace expansion at
        // command-word time; its element list is brace-expanded inside
        // expand_compound_array_assignment -> expand_words_no_vars (rubash#3970).
        // An element assignment is never brace-expanded either: GNU takes it
        // out of the word list first (subst.c:13230
        // separate_out_assignments).
        if expand_braces
            && !element_assignment_word
            && !compound_assignment_operand_word(cmd, index, word)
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
                        // The product text has lost its quotes; `"$@"` needs
                        // them to stay one word per element.
                        if let Some(list) = self.quoted_positional_at_word_values_with_raw(
                            &product.text,
                            Some(raw_product),
                            None,
                        ) {
                            // GNU subst.c:12026 keeps an explicit quoted null beside empty "$@".
                            if list.is_empty() && raw_empty_word_keeps_field(raw_product, self) {
                                values.push(String::new());
                            } else {
                                values.extend(list);
                            }
                            continue;
                        }
                    }
                    // Read per product: an earlier product's side effects
                    // (`{1,2}$((i++))$v`) are visible here.
                    if cmd.process_substitutions.is_empty() {
                        if let Some(value) = self.expand_inert_scalar_word(&product.text) {
                            values.push(value);
                            continue;
                        }
                    }
                    // subst.c:13250 expand_word_list_internal runs braces once.
                    // Keep product quotes for expand_word_internal (11952).
                    values.extend(self.expand_command_word_pass(
                        cmd,
                        index,
                        &product.text,
                        product.raw.as_deref(),
                        false,
                    ));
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
                .unwrap_or(" \t\n");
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
            let raw_has_quote_bytes = raw.is_some_and(raw_has_ifs_quote_bytes);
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
        let decl_assignment_operand = is_unquoted_declaration_builtin(cmd)
            && cmd
                .word_metadata
                .get(index)
                .is_some_and(|metadata| Self::raw_word_is_assignment(&metadata.raw));
        // An element assignment's value is an assignment RHS as well.
        let assignment_rhs_word = decl_assignment_operand || element_assignment_word;
        let saved_assignment_rhs = self.inside_assignment_rhs.get();
        if assignment_rhs_word {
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
        if assignment_rhs_word {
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
                        let value = self.expand_element_assignment_value(assignment.value.as_str());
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
                    let value = self.expand_element_assignment_value(cooked);
                    return vec![format!("{left}={value}")];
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
            && expanded_word_has_process_substitution(expanded)
        {
            vec![strip_ifs_protection_markers(expanded).into_owned()]
        } else if let Some(values) = (!crate::executor::markers::contains_bare_sentinel(
            expanded,
            crate::executor::markers::QUOTED_NULL_MARKER,
        ))
        .then(|| self.field_split_word_with_quoted_empty_suffix(raw, expanded))
        .flatten()
        {
            values
        } else if self.splits_unquoted_expanded_word(
            cmd,
            index,
            &decode_command_substitution_payload_cow(expanded),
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
            let decoded = decode_command_substitution_payload_cow(expanded);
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
            let ifs = self.shell_state.env_vars.get("IFS").map(String::as_str);
            if crate::executor::markers::contains_bare_sentinel(
                &decoded,
                crate::executor::markers::QUOTED_NULL_MARKER,
            ) {
                field_split_values_with_quoted_nulls(&decoded, ifs)
            } else {
                field_split_values_with_ifs(&decoded, ifs)
            }
        } else {
            vec![strip_ifs_protection_markers(expanded).into_owned()]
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
        if let Some(indirect_name) = var_name.strip_prefix('!') {
            if is_shell_name(indirect_name) && self.nameref_target_name(indirect_name).is_some() {
                return None;
            }
            let target = self.indirect_holder_target_name(indirect_name)?;
            if !Self::is_valid_indirect_target(&target) {
                return None;
            }
            return self.braced_operator_list_values(&target);
        }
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
        let rest = word.strip_prefix("${")?;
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
                Some(ifs) if (alternate == "$@" || alternate == "${@}") => {
                    let joined = self.shell_state.positional_window().join(" ");
                    return Some(field_split_values_with_ifs(&joined, Some(ifs)));
                }
                // the guard above collapses a nested `if`; other non-empty
                // IFS values fall through unchanged (GNU leaves the word on
                // the per-parameter path)
                Some(_) => {}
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
                                    .is_none_or(|values| values.is_empty())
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
        self.expand_fragment_fields(fragment, outer_double_quoted, false)
    }

    /// Indexed compound elements go through glob_expand_word_list after
    /// field splitting (arrayfunc.c:610, subst.c:12602). Preserve quoted
    /// pattern bytes until then, even when a list has unquoted affixes.
    pub(in crate::executor) fn expand_indexed_element_fields(&mut self, raw: &str) -> Vec<String> {
        self.expand_fragment_fields(raw, false, true)
    }

    fn expand_fragment_fields(
        &mut self,
        fragment: &str,
        outer_double_quoted: bool,
        preserve_quoted_globs: bool,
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
        if !preserve_quoted_globs
            && self.posix_mode_enabled()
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
                preserve_quoted_globs,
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
        if let Some((name, rhs, false, require_non_empty)) =
            embedded_braced_list_default_parts(inner)
        {
            let is_at_target = match self.braced_operator_list_values(name) {
                Some((values, true)) => {
                    let null = values.join(" ").is_empty();
                    if !values.is_empty() && !(require_non_empty && null) {
                        return Some(values);
                    }
                    true
                }
                Some((_, false)) => false,
                None => {
                    name.strip_suffix("[@]").is_some_and(is_shell_name)
                        || name.strip_prefix('!').is_some_and(|holder| {
                            !(is_shell_name(holder) && self.nameref_target_name(holder).is_some())
                                && self
                                    .indirect_holder_target_name(holder)
                                    .is_some_and(|target| {
                                        target.strip_suffix("[@]").is_some_and(is_shell_name)
                                    })
                        })
                }
            };
            if is_at_target {
                if !alternate_raw_has_dollar_at(rhs, true) {
                    return Some(vec![self.expand_parameter_word(rhs)]);
                }
                let fields = self.expand_alternate_word_fragment(rhs, true);
                return Some(if fields.is_empty() {
                    vec![String::new()]
                } else {
                    fields
                });
            }
        }
        let (name, rhs, use_when_set, require_non_empty) = embedded_braced_alternate_parts(inner)?;
        let resolved = self.resolved_variable_name(name)?;
        let value = self.shell_state.env_vars.get(&resolved);
        let use_rhs = if use_when_set {
            value.is_some_and(|v| !require_non_empty || !v.is_empty())
        } else {
            value.is_none_or(|v| require_non_empty && v.is_empty())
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
        preserve_quoted_globs: bool,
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
                            let field = if preserve_quoted_globs {
                                crate::executor::markers::protect_glob_chars(&field)
                            } else {
                                field
                            };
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
                        let end = if (ch == '$'
                            && index + 1 < chars.len()
                            && matches!(chars[index + 1], '(' | '{' | '`'))
                            || ch == '`'
                        {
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
        if self.aliases_inactive() {
            self.alias_introduced_words.set(0);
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
        // A call with no redirect, no recorded substitution and no
        // substitution-shaped word is untouched by the materialization
        // pass: borrow it instead of cloning the whole node per call.
        let (materialized_cmd, process_substitution_files): (
            std::borrow::Cow<'_, CommandNode>,
            ProcessSubstitutionFiles,
        ) = if super::external_setup::command_has_no_process_substitution_work(cmd) {
            (
                std::borrow::Cow::Borrowed(cmd),
                ProcessSubstitutionFiles::default(),
            )
        } else {
            match self.command_with_process_substitution_files(cmd) {
                Ok((materialized, files)) => (std::borrow::Cow::Owned(materialized), files),
                Err(error) => return Some(Err(error)),
            }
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
        .then_some(materialized_cmd.assignment_raws.as_slice());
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
            .then_some(cmd.assignment_raws.as_slice());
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

/// GNU keeps W_ASSIGNMENT on the word itself (parse.y:5786, general.c:480
/// on the raw token), so `"t[0]=x"` or `$c` stays a command name after
/// expansion. Expansion drops word metadata here; for the leading words that
/// now READ as element assignments without having been written as one, keep
/// the source token so command_word_is_array_element_assignment can say no.
fn carry_non_assignment_raws(source: &CommandNode, expanded: &mut CommandNode) {
    for (index, word) in expanded.words.iter().enumerate() {
        if !super::arrays::is_array_element_assignment_word(word) {
            break;
        }
        let Some(origin) = source.word_metadata.iter().find(|m| m.word_index == index) else {
            break;
        };
        if crate::lexer::classification::is_assignment_word(&origin.raw) {
            continue;
        }
        if !expanded.word_metadata.iter().any(|m| m.word_index == index) {
            expanded.word_metadata.push(origin.clone());
        }
        break;
    }
}

#[cfg(test)]
#[path = "../command_prepare_tests.rs"]
mod command_word_materialization_tests;

/// True when the first unescaped `${` expansion in `raw` sits inside double
/// quotes (distinguishing `''"${!ref@U}"` from `''${!ref@U}`).
fn raw_braced_expansion_is_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if !in_single => {
                i += 2;
                continue;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'$' if !in_single && bytes.get(i + 1) == Some(&b'{') => {
                return in_double;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// expw hotspot H3: `value.replace(CTLESC, "")` followed by
/// `.contains("<(") || .contains(">(")`, without the two String
/// allocations per word (`preserves_word_metadata` runs it for every
/// word of every non-literal command). CTLESC is transparent: the
/// opener matches when a `<`/`>` and a `(` are adjacent once CTLESC
/// chars are dropped, exactly as in the replaced form.
pub(in crate::executor) fn ctlesc_transparent_procsub_opener(value: &str) -> bool {
    if !value.as_bytes().contains(&b'(') {
        return false;
    }
    let mut previous: Option<char> = None;
    for ch in value.chars() {
        if ch == crate::executor::markers::CTLESC {
            continue;
        }
        if ch == '(' && matches!(previous, Some('<' | '>')) {
            return true;
        }
        previous = Some(ch);
    }
    false
}

/// expw hotspot H10: `raw` is a quoted literal word whose quote removal
/// is exactly `word`. Admitted raw bytes: ASCII letters and digits,
/// space, `_ . , : / - %`, and `'`/`"` used only as delimiters (a
/// quote character inside the other kind of quotes declines). Nothing
/// in that set can introduce an expansion (`$`, backtick, backslash),
/// a glob (`* ? [ ]`, extglob `@ ! (`), a brace or tilde expansion
/// (`{`, `~`), an extglob operator the lexer CTLESC-marks inside quotes
/// (`+`), an assignment or subscript (`=`, `[`), a redirection
/// or process substitution (`<`, `>`), or a marker byte. At least one
/// delimiter must be present (the unquoted form is the plain literal
/// path), quotes must balance, and the word must be non-empty (an
/// empty quoted word is a quoted null, which keeps the general path).
/// The byte-for-byte comparison with the cooked word also rejects any
/// word the lexer decorated with a marker.
pub(in crate::executor) fn is_quoted_literal_word(raw: &str, word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    let mut cooked = word.bytes();
    let mut open: Option<u8> = None;
    let mut saw_delimiter = false;
    for byte in raw.bytes() {
        match (open, byte) {
            (None, b'\'' | b'"') => {
                open = Some(byte);
                saw_delimiter = true;
                continue;
            }
            (Some(quote), _) if byte == quote => {
                open = None;
                continue;
            }
            _ => {}
        }
        let inert = byte.is_ascii_alphanumeric()
            || matches!(byte, b' ' | b'_' | b'.' | b',' | b':' | b'/' | b'-' | b'%');
        if !inert || cooked.next() != Some(byte) {
            return false;
        }
    }
    open.is_none() && saw_delimiter && cooked.next().is_none()
}

enum FastPlainScalarCopy {
    Empty,
    Inline([u8; 128], usize),
    Owned(String),
}

impl FastPlainScalarCopy {
    fn as_str(&self) -> &str {
        match self {
            Self::Empty => "",
            Self::Inline(buf, len) => {
                // SAFETY: `buf[..*len]` was copied verbatim from a valid `&str`.
                unsafe { std::str::from_utf8_unchecked(&buf[..*len]) }
            }
            Self::Owned(s) => s.as_str(),
        }
    }
}
