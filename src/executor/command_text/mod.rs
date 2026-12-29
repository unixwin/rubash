use super::*;

mod render;

pub(in crate::executor) use render::{
    append_source_redirects, bash_command_sequence_text, bash_command_source_text,
    bash_command_text, bash_job_stage_commands, case_command_head_source_text,
    command_words_source_text, flat_subshell_region_source_text, push_command_separator,
    render_ended_with_heredoc, try_render_literal_command, try_render_raw_join_command,
};

pub(in crate::executor) fn unset_args_need_builtin_diagnostics(args: &[String]) -> bool {
    // GNU builtins/set.def unset_builtin scans with internal_getopt,
    // which stops at the first operand (builtins/bashgetopt.c:77-84):
    // only the option region can carry -f/-v or an unknown option
    // letter. Reuse the shared option_region_end definition (rubash
    // #3338/#3342) instead of a hand scan — a word past the first
    // operand is a NAME, never an option. (The hand scan also read
    // `--help` as unknown option letters; the region ends before it,
    // and the executor route's lib call still dispatches help there,
    // so the outcome is unchanged.)
    let region = &args[..super::builtin_opt::option_region_end(args, false)];
    let mut functions = false;
    let mut variables = false;

    for arg in region {
        for option in arg[1..].chars() {
            match option {
                'f' => functions = true,
                'v' => variables = true,
                'n' => {}
                _ => return true,
            }
        }
    }

    functions && variables
}

pub(in crate::executor) fn command_has_no_effect(cmd: &CommandNode) -> bool {
    // A command carrying words is executable — GNU execute_cmd.c dispatches
    // every word-bearing command through execute_simple_command (and a brace
    // group's body through execute_command), so `time { echo x; }` must run
    // the group body. This predicate only recognizes nodes with literally
    // nothing to execute.
    cmd.words.is_empty()
        && cmd.assignments.is_empty()
        && cmd.redirect_in.is_none()
        && cmd.redirect_out.is_none()
        && cmd.append.is_none()
        && cmd.redirect_err.is_none()
        && cmd.redirect_err_append.is_none()
        && cmd.redirects.is_empty()
        && cmd.heredoc.is_none()
        && cmd.heredoc_delimiter.is_none()
        && cmd.here_string.is_none()
        && cmd.pipe.is_none()
        && cmd.and_or.is_none()
        && !cmd.background
        && !cmd.inverted
        && cmd.pipeline_command.is_none()
        && cmd.and_or_list.is_none()
        && cmd.time_command.is_none()
        && cmd.background_command.is_none()
        && cmd.inverted_command.is_none()
        && !cmd.subshell
        && !cmd.subshell_end
        && cmd.pipeline_command.is_none()
        && cmd.and_or_list.is_none()
        && cmd.time_command.is_none()
        && cmd.background_command.is_none()
        && cmd.inverted_command.is_none()
        && cmd.for_command.is_none()
        && cmd.arithmetic_command.is_none()
        && cmd.if_command.is_none()
        && cmd.loop_command.is_none()
        && cmd.conditional_command.is_none()
        && cmd.subshell_command.is_none()
        && cmd.case_command.is_none()
        && cmd.function_command.is_none()
        && cmd
            .brace_group
            .as_ref()
            .is_none_or(|bg| bg.body.iter().all(command_has_no_effect))
}

pub(in crate::executor) fn normalize_leading_assignment_words(cmd: &mut CommandNode) {
    let mut count = 0;
    while let Some(word) = cmd.words.get(count) {
        let Some((name, value)) = split_assignment_word(word) else {
            break;
        };
        cmd.insert_assignment(name.to_string(), value.to_string());
        count += 1;
    }
    if count > 0 {
        cmd.words.drain(0..count);
    }
}

pub(in crate::executor) fn command_has_redirect(cmd: &CommandNode) -> bool {
    cmd.redirect_in.is_some()
        || cmd.redirect_out.is_some()
        || cmd.append.is_some()
        || cmd.redirect_err.is_some()
        || cmd.redirect_err_append.is_some()
        || !cmd.redirects.is_empty()
}

pub(in crate::executor) fn fd_stdin_key(fd: u32) -> String {
    format!("{FD_STDIN_PREFIX}{fd}")
}

pub(in crate::executor) fn fd_stdin_offset_key(fd: u32) -> String {
    format!("{FD_STDIN_OFFSET_PREFIX}{fd}")
}

pub(in crate::executor) fn fd_dynamic_input_key(fd: u32) -> String {
    format!("{FD_DYNAMIC_INPUT_PREFIX}{fd}")
}

pub(in crate::executor) fn fd_output_key(fd: u32) -> String {
    format!("{FD_OUTPUT_PREFIX}{fd}")
}

pub(in crate::executor) fn fd_output_process_substitution_key(fd: u32) -> String {
    format!("{FD_OUTPUT_PROCESS_SUBSTITUTION_PREFIX}{fd}")
}

pub(in crate::executor) fn fd_closed_key(fd: u32) -> String {
    format!("{FD_CLOSED_PREFIX}{fd}")
}

pub(in crate::executor) fn fd_terminal_key(fd: u32) -> String {
    format!("{FD_TERMINAL_PREFIX}{fd}")
}

pub(in crate::executor) fn command_has_output_redirects(cmd: &CommandNode) -> bool {
    cmd.redirect_out.is_some()
        || cmd.append.is_some()
        || cmd.redirect_err.is_some()
        || cmd.redirect_err_append.is_some()
        || cmd
            .redirects
            .iter()
            .any(|redirect| redirect.is_output_side())
}

pub(in crate::executor) fn command_has_input_or_output_redirects(cmd: &CommandNode) -> bool {
    cmd.redirect_in.is_some()
        || cmd.heredoc.is_some()
        || cmd.here_string.is_some()
        || cmd
            .redirects
            .iter()
            .any(|redirect| redirect.is_input_side())
        || command_has_output_redirects(cmd)
}

/// GNU `line_number` ownership (execute_cmd.c): these command kinds stamp
/// `line_number` from their own `->line` field while they execute —
/// cm_simple (:936), cm_subshell (:696), cm_for (:3001), cm_select
/// (:3513), cm_case (:3653), cm_arith (:3904), cm_cond (:4138),
/// cm_arith_for (:3236). Everything else — while/until, if, `{ }`,
/// coproc, function definitions, and the pipeline/&&/||/&/!/time wrapper
/// nodes — runs under the ambient `line_number` left by the reader or
/// the enclosing command.
pub(in crate::executor) fn command_sets_own_line(cmd: &CommandNode) -> bool {
    cmd.loop_command.is_none()
        && cmd.if_command.is_none()
        && cmd.brace_group.is_none()
        && cmd.coproc_command.is_none()
        && cmd.function_command.is_none()
        && cmd.pipeline_command.is_none()
        && cmd.and_or_list.is_none()
        && cmd.background_command.is_none()
        && cmd.inverted_command.is_none()
        && cmd.time_command.is_none()
        && !command_is_time_prefixed_compound(cmd)
}

/// Whether THIS command kind stamps GNU `line_number_for_err_trap`
/// (execute_cmd.c:295 SET_LINE_NUMBER callers): simple :936, subshell
/// :696 — the leaf commands whose own line lands before their
/// redirections run. while/until/if/group/for/select/case never stamp
/// at all, so a failing one reports the previous leaf's line in the
/// ERR trap (rubash#3553). Arith/cond stamp their own line too, but
/// only from inside execute_arith_command :3904 / execute_cond_command
/// :4138 — AFTER the :1141 frame's do_redirections has passed — so
/// they take the ambient entry pin here and the own-line stamp at
/// their real execution point instead.
pub(in crate::executor) fn command_stamps_err_trap_line(cmd: &CommandNode) -> bool {
    command_sets_own_line(cmd)
        && cmd.for_command.is_none()
        && cmd.select_command.is_none()
        && cmd.case_command.is_none()
        && cmd.arithmetic_command.is_none()
        && cmd.conditional_command.is_none()
}

/// The ambient-line stamps of the same tracker: execute_cmd.c:2895 pins
/// `line_number_for_err_trap` to `line_number` at pipeline entry, and
/// :1141's misc-compound frame does the same for a function-def/
/// arithmetic/conditional statement — all three read as "the current
/// line", which the caller's computed `line` already is.
pub(in crate::executor) fn command_stamps_err_trap_line_ambient(cmd: &CommandNode) -> bool {
    cmd.pipeline_command.is_some()
        || cmd.function_command.is_some()
        || cmd.arithmetic_command.is_some()
        || cmd.conditional_command.is_some()
}

/// Whether a failure opening THIS command's own redirections reports
/// at the command's COMPLETION line (its parse-end line) rather than
/// its first line. GNU's parser stamps cm_arith / cm_cond nodes when
/// the closing token is read, so a construct completed on a later
/// physical line (continuation, multiline condition) reports that
/// later line from do_redirections and from the executing_line_number
/// special case alike (execute_cmd.c:412-428); cm_arith_for keeps the
/// `for' keyword's line (rubash#3183, measured).
pub(in crate::executor) fn redirect_error_uses_completion_line(cmd: &CommandNode) -> bool {
    cmd.arithmetic_command.is_some() || cmd.conditional_command.is_some()
}

/// The completion line for `redirect_error_uses_completion_line` owners:
/// `ConditionalCommand::line` (`Cond->line` at `]]`, execute_cmd.c:419-420)
/// for `[[ ... ]]`, and `cmd.end_line` for `(( ... ))`, falling back to
/// `cmd.end_line.or(cmd.line)`.
pub(in crate::executor) fn redirect_error_completion_line(cmd: &CommandNode) -> Option<usize> {
    if let Some(cond) = &cmd.conditional_command {
        return cond.line.or(cmd.end_line).or(cmd.line);
    }
    cmd.end_line.or(cmd.line)
}

/// Whether a failure opening THIS command's own redirections reports
/// at the ambient line instead of the command's own line. GNU
/// execute_cmd.c:854 do_redirections runs before the dispatch switch
/// stamps any line, and error_prolog reads the global line_number —
/// the reader/enclosing frame's line — for every command kind except
/// cm_cond / cm_arith / cm_arith_for, whose executing_line_number
/// (execute_cmd.c:412-428) substitutes the node's own line. Simple
/// commands keep their own line (cm_simple stamps Simple->line before
/// its redirections are serviced, execute_cmd.c:936). Everything
/// compound that is not in the special set is ambient (rubash#3183).
pub(in crate::executor) fn compound_redirect_error_is_ambient(cmd: &CommandNode) -> bool {
    let own_line_special = cmd.conditional_command.is_some()
        || cmd.arithmetic_command.is_some()
        || cmd
            .for_command
            .as_ref()
            .is_some_and(|for_command| for_command.arithmetic.is_some());
    if own_line_special {
        return false;
    }
    cmd.for_command.is_some()
        || cmd.select_command.is_some()
        || cmd.loop_command.is_some()
        || cmd.if_command.is_some()
        || cmd.case_command.is_some()
        || cmd.function_command.is_some()
        || cmd.brace_group.is_some()
        || cmd.subshell_command.is_some()
        || cmd.coproc_command.is_some()
        || cmd.pipeline_command.is_some()
        || cmd.and_or_list.is_some()
}

/// GNU `Simple->line` for a plain simple command is `simplecmd_lineno`
/// (parse.y:316), which read_token_word captures at the END of the first
/// word in command position (parse.y:5849-5851 `simplecmd_lineno =
/// line_number`). A first word that spans physical lines — a multi-line
/// assignment RHS or a quoted multi-line word — therefore stamps the line
/// where that word FINISHED reading, not the line where it started
/// (rubash#201: `x="$(for ...; done)"` spanning lines 1-3 executes with
/// line_number 3, so the comsub string is numbered from 3; verified
/// against WSL GNU Bash 5.3.0, probes q4/q7/q9 under
/// target/deep201/probes). Only plain simple commands use this; compound
/// keywords keep their own token line (For->line etc.).
///
/// rubash#3028: the newline count below only sees literal newlines in
/// the word text, so a first word split by backslash-newline
/// CONTINUATIONS (whose newline bytes the lexer elided) measured 0 and
/// the stamp kept the start line. The parser now records the exact
/// value on the node (`CommandNode::first_word_end_line`, from the
/// lexer's per-token end line); this function prefers it and keeps the
/// text count as the floor/fallback for unstamped nodes.
pub(in crate::executor) fn simple_command_first_word_end_line(cmd: &CommandNode) -> Option<usize> {
    let start = cmd.line?;
    if !command_is_plain_simple(cmd) {
        return Some(start);
    }
    let first_word_newlines = if !cmd.assignments.is_empty() {
        let raw = cmd
            .assignment_raws
            .first()
            .filter(|raw| !raw.is_empty())
            .unwrap_or(&cmd.assignments[0].1);
        raw.matches('\n').count()
    } else {
        cmd.words.first().map(|word| word.matches('\n').count())?
    };
    let text_based = start + first_word_newlines;
    // rubash#3028: the parser's first-element end-line stamp is the
    // exact value — it counts the physical lines the reader crossed
    // while reading the first element, including backslash-newline
    // continuations, which the word text no longer contains (the lexer
    // elides the pair). The text count remains as the floor for nodes
    // whose stamp is absent or stale (synthetic nodes, bodies re-parsed
    // from rendered text): it is exact for the quoted-newline shapes
    // that produced those nodes, and the stamp is exact whenever the
    // feeder produced the tokens, so the max is the GNU value in both
    // worlds.
    match cmd.first_word_end_line {
        Some(stamped) if stamped >= start => Some(stamped),
        _ => Some(text_based),
    }
}

/// execute_cmd.c:1799-1806 (execute_in_subshell): a user `( )` body
/// that is one simple foreground command is marked CMD_NO_FORK, so a
/// disk command execs in the subshell process itself
/// (execute_cmd.c:5828-5834). Its signal death is therefore the parent
/// table's whole-`( ... )` job; members of a multi-command body are
/// forked and their notices name the bare member text (jobs.c:2172
/// pretty_print_job -> print_pipeline). `body` is the region's command
/// list.
pub(in crate::executor) fn subshell_body_runs_in_parens_process(body: &[CommandNode]) -> bool {
    let [node] = body else {
        return false;
    };
    command_is_plain_simple(node) && !node.background
}

/// Whether `cmd` is a plain simple command — no compound payload and
/// no wrapper payload (the exact predicate
/// `simple_command_first_word_end_line` used inline before rubash#3299;
/// extracted so the procsub seed can share the classification without
/// drifting from it).
fn command_is_plain_simple(cmd: &CommandNode) -> bool {
    cmd.for_command.is_none()
        && cmd.select_command.is_none()
        && cmd.loop_command.is_none()
        && cmd.if_command.is_none()
        && cmd.case_command.is_none()
        && cmd.function_command.is_none()
        && cmd.brace_group.is_none()
        && cmd.subshell_command.is_none()
        && cmd.coproc_command.is_none()
        && cmd.conditional_command.is_none()
        && cmd.arithmetic_command.is_none()
        && cmd.pipeline_command.is_none()
        && cmd.and_or_list.is_none()
        && cmd.background_command.is_none()
        && cmd.inverted_command.is_none()
        && cmd.time_command.is_none()
}

/// rubash#3210: the process-substitution body seed line — the enclosing
/// simple command's first-element end line (GNU execute_cmd.c:936
/// `SET_LINE_NUMBER (command->value.Simple->line)`), which the fork
/// inherits (subst.c:6362 `make_child`) and the child counts up from
/// (evalstring.c:315). This is the value `set_current_line` already
/// computes; spawn sites that pass `cmd.line` (the command's START
/// line) under-report split first elements (d8: 1 instead of 2).
/// Falls back to `cmd.line` when no stamp exists.
///
/// rubash#3299: a subshell keeps its `(` line (execute_cmd.c:696
/// `SET_LINE_NUMBER (command->value.Subshell->line)` before the fork,
/// so the re-executed do_redirections inherits it); every other
/// non-simple shape expands its redirections under the ambient
/// `line_number` — execute_cmd.c:854 `do_redirections` runs before
/// the dispatch switch stamps anything, so `for`/`select`/`case`/
/// arith/cond stamp their own `->line` only for the BODY, never for
/// the command's own redirects. The ambient is the enclosing frame's
/// frozen line (`ambient`, the executor's `ambient_line` cell: the
/// top-level command's parse-end line, or the enclosing compound's
/// established line inside a pre-parsed body), falling back to the
/// command's own parse-end line (`cmd.end_line`) and then its start
/// line — the same chain `set_current_line` uses for ambient
/// commands. A subshell's own line is its start line, so it keeps
/// `cmd.line` here, not the ambient.
pub(in crate::executor) fn procsub_body_seed_line(
    cmd: &CommandNode,
    ambient: Option<usize>,
) -> Option<usize> {
    if command_is_plain_simple(cmd) {
        return simple_command_first_word_end_line(cmd).or(cmd.line);
    }
    if cmd.subshell_command.is_some() {
        return cmd.line;
    }
    ambient.or(cmd.end_line).or(cmd.line)
}
