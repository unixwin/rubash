use super::run_source_groups;
use crate::executor::{ExecuteError, Executor};
use crate::parser::CommandNode;

pub(super) fn execute_source_with_args(
    executor: &mut Executor,
    source: &str,
    args: &[String],
    source_name: Option<&str>,
    redirect_cmd: Option<&CommandNode>,
) -> Result<(), ExecuteError> {
    let had_source_args = !args.is_empty();
    let old_positional_params = if had_source_args {
        Some(executor.positional_params())
    } else {
        None
    };
    let old_source_marker = executor.get_env("__RUBASH_IN_SOURCE").map(str::to_string);
    let old_script_name = executor.get_env("__RUBASH_SCRIPT_NAME").map(str::to_string);
    let old_bash_argv0 = executor.get_env("BASH_ARGV0").map(str::to_string);
    executor.set_env("__RUBASH_IN_SOURCE", "1");
    if executor.get_env("__RUBASH_TOP_LEVEL_NAME").is_none() {
        let top_level_name = old_bash_argv0
            .as_deref()
            .or(old_script_name.as_deref())
            .unwrap_or("rubash");
        executor.set_env("__RUBASH_TOP_LEVEL_NAME", top_level_name);
    }
    let old_current_line = executor
        .get_env("__RUBASH_CURRENT_LINE")
        .map(str::to_string);
    // rubash#817: GNU evalfile.c:253-257 push_stream gives the sourced
    // file its own input stream — a read unit distinct from the sourcer's.
    // Alias definitions inside record (read-generation, line) identity
    // (arithmetic_aliases.rs), and this fresh generation is what keeps a
    // definition at the file's line N from colliding with the sourcer's
    // own later physical line N. Popped right after run_source_groups,
    // where GNU's run_unwind_frame restores line_number.
    let saved_read_generation = executor.enter_read_unit();
    if let Some(source_name) = source_name {
        // GNU builtins/evalfile.c:253-257 pushes a "source" frame for a
        // sourced file: BASH_SOURCE += filename, BASH_LINENO += the source
        // command's line, FUNCNAME += "source". The frame is popped (and
        // line_number restored) by run_unwind_frame before source_file's
        // run_return_trap (evalfile.c:395), which is why the RETURN trap at
        // sourced-file exit reports the sourcer's context with the source
        // call line (dbg-support.tests: "return lineno: 59 fn3").
        let source_call_line = executor
            .get_env("__RUBASH_CURRENT_LINE")
            .unwrap_or("0")
            .to_string();
        executor.push_source_call_frame(source_call_line);
        executor.push_bash_source(source_name.to_string());
        if let Some(top_level_name) = old_script_name.as_deref().or(old_bash_argv0.as_deref()) {
            executor.set_env("BASH_ARGV0", top_level_name);
        }
        executor.set_env("__RUBASH_SCRIPT_NAME", source_name);
    }
    if had_source_args {
        executor.set_positional_params(args.to_vec());
    }

    let old_dollar_vars_changed = executor.shell_state.dollar_vars_changed_by_set;
    executor.shell_state.dollar_vars_changed_by_set = false;
    // GNU builtins/source.def:209-217 (source_builtin): with functrace off
    // the ENTRY DEBUG trap is snapshotted and restore_default_signal()d, so
    // the file's own commands do not fire it — but the scoping is
    // TABLE-driven, not a duration flag: a trap the file INSTALLS is live
    // state and fires for the file's remaining commands (trap.c:750-756;
    // rubash#797: bash-preexec sources install the preexec DEBUG trap and
    // every later command in the same file must fire it). The unwind-protect
    // (trap_if_untrapped) restores the entry trap only after source_file's
    // run_return_trap (evalfile.c:395), so the RETURN-trap action still runs
    // with the entry trap absent (dbg-support.tests:98 emits only
    // `debug lineno: 98 main`, no fires inside dbg-support.sub).
    let functrace = executor.env_vars_table().shell_option_enabled("functrace");
    let saved_entry_debug_trap = if functrace {
        None
    } else {
        executor.source_entry_debug_trap_save()
    };
    // GNU execute_cmd.c:5080: the source builtin holds sourcenest for its
    // whole execution — the sourced body AND the RETURN trap action at
    // evalfile.c:395 both run one nesting level deeper than the sourcer.
    // The depth feeds the trap bare-exit context check (rubash#524).
    executor.push_source_nest();
    // rubash#1563: the file runs through GNU's parse_and_execute
    // (evalfile.c source_file -> evalstring.c) — push its frame (the
    // DISCARD fold catch, and the CMD_IGNORE_RETURN errexit-clearing
    // frame when this source was itself dispatched from an exempt
    // position) for the groups' duration, restored before the unwind
    // tail below.
    let saved_frame = executor.enter_parse_and_execute_frame();
    // evalfile.c:237,292-305,393-395: the file catches returns only
    // during evaluation. Its RETURN trap runs in the caller's context.
    let function_depth = executor.shell_state.function_depth;
    let outer_source = executor
        .shell_state
        .source_body_function_depth
        .replace(function_depth);
    let result = run_source_groups(executor, source, redirect_cmd);
    executor.shell_state.source_body_function_depth = outer_source;
    executor.exit_parse_and_execute_frame(saved_frame);

    // evalfile.c:395: run_unwind_frame pops the pushed stream (restoring
    // line_number) BEFORE source_file's run_return_trap — the read
    // generation drops with it, so the trap action and every later
    // sourcer command are read by the sourcer's own unit again
    // (rubash#817).
    executor.exit_read_unit(saved_read_generation);

    if source_name.is_some() {
        // evalfile_internal's run_unwind_frame pops the "source" frame and
        // restores line_number before source_file runs the RETURN trap.
        executor.pop_bash_source();
        executor.pop_source_call_frame();
        match &old_current_line {
            // wt34/perf2: the single CURRENT_LINE author is the gated
            // writer; the saved value round-trips through it (canonical
            // renderings parse; a hand-corrupted non-numeric entry keeps
            // its verbatim bytes via the fallback).
            Some(line) => match line.parse::<usize>() {
                Ok(saved) => executor.set_current_line_value(saved),
                Err(_) => executor.set_env("__RUBASH_CURRENT_LINE", line),
            },
            None => executor.remove_env("__RUBASH_CURRENT_LINE"),
        }
    }

    // Restore the sourcer's shell state while __RUBASH_IN_SOURCE is still
    // set, so set_env's top-level BASH_SOURCE rebinding stays skipped and
    // the sourcer's BASH_SOURCE frames survive (GNU evalfile_internal's
    // run_unwind_frame restores its own state without touching the
    // sourcer's stack). The in-source marker itself must be removed last.
    match old_script_name {
        Some(value) => executor.set_env("__RUBASH_SCRIPT_NAME", &value),
        None => executor.remove_env("__RUBASH_SCRIPT_NAME"),
    }
    match old_bash_argv0 {
        Some(value) => executor.set_env("BASH_ARGV0", &value),
        None => executor.remove_env("BASH_ARGV0"),
    }
    match old_source_marker {
        Some(value) => executor.set_env("__RUBASH_IN_SOURCE", &value),
        None => executor.remove_env("__RUBASH_IN_SOURCE"),
    }

    // GNU Bash runs the RETURN trap when a sourced script finishes
    // (builtins/evalfile.c source_file: run_return_trap after
    // evalfile_internal). Inside a function that does not inherit the
    // RETURN trap it was already restored to default (execute_cmd.c:5295),
    // so nothing fires (dbg-support.tests:96/97 have no `return lineno`
    // inside the functrace-off fn3, while the top-level tests:98 exit
    // still reports `return lineno: 98 main`). The DEBUG suppression above
    // stays active through the trap action itself, matching GNU's
    // unwind-protect ordering. The source nesting level is still held
    // while the trap action runs and drops immediately afterwards.
    //
    // Audit B3-F01: the fire belongs to source_file's RETURN, so it is
    // gated on the completion class — an `exit` inside the file unwinds
    // with jump_to_top_level (EXITPROG) and never reaches evalfile.c:395,
    // while plain completion, a top-level `return`, a DISCARD-class
    // expansion failure (parse_and_execute's local catch returns
    // ordinarily), and a syntax error (evalstring.c:585-606 returns
    // EX_BADUSAGE as an ordinary value) all do.
    let completes_as_return = match &result {
        Ok(()) => true,
        Err(ExecuteError::Return(_)) | Err(ExecuteError::ExpansionFailure(_)) => true,
        Err(ExecuteError::ExitCode(_)) => executor.parse_error_pending(),
        _ => false,
    };
    let return_trap_result = if completes_as_return && executor.return_trap_in_scope() {
        executor.run_return_trap()
    } else {
        Ok(())
    };
    executor.pop_source_nest();
    // source.def:216's unwind-protect pops with run_unwind_frame("source"),
    // after run_return_trap: the file's own install (or the RETURN action's)
    // keeps SIG_TRAPPED and survives; otherwise the entry trap comes back.
    executor.source_exit_debug_trap_restore(saved_entry_debug_trap);
    // An enclosing file cleans up the inner source before firing its own
    // RETURN trap (evalfile.c:298, evalstring.c:212). A function fires
    // its trap first (execute_cmd.c:5374-5379), with the inner args live.
    let returning_to_source = matches!(return_trap_result, Err(ExecuteError::Return(_)))
        && outer_source == Some(function_depth);
    if return_trap_result.is_ok() || returning_to_source {
        // source.def:102 uw_maybe_pop_dollar_vars keeps a top-level `set --`.
        if let Some(saved) = old_positional_params {
            if function_depth > 0 || !executor.shell_state.dollar_vars_changed_by_set {
                executor.set_positional_params(saved);
            }
        }
        executor.shell_state.dollar_vars_changed_by_set = old_dollar_vars_changed;
    }
    return_trap_result?;

    match result {
        Err(ExecuteError::Return(status)) => {
            executor.set_exit_code(status);
            Ok(())
        }
        // GNU builtins/evalstring.c:585-606 (parse_and_execute): a syntax
        // error aborts the remaining string (`break` — "syntax errors in a
        // script abort the execution of the script") and the caller gets
        // EX_BADUSAGE (shell.h:56 = 2) as an ORDINARY return value — no
        // longjmp, so the sourcing script continues (rubash#203). `exit N`
        // inside the file is a different unwinder (jump_to_top_level
        // EXITPROG) and must still propagate, hence the parse-error flag
        // gate rather than catching every ExitCode.
        Err(ExecuteError::ExitCode(status)) if executor.take_parse_error() => {
            executor.set_exit_code(status);
            // The flagged jump is the parse abort's reader-discard, not an
            // exit-shell jump (see run_source_groups' arms above): consume it
            // so the sourcing driver keeps reading (rubash#451 class B).
            executor.take_exit_jump_pending();
            // rubash#2126: the "no longjmp" reading above holds only
            // outside evalstring.c:588-596's four conditions — a
            // non-interactive posixly_correct shell whose most recent
            // dispatch is this source/eval takes the ERREXIT jump at
            // EX_BADUSAGE instead of the ordinary return.
            if executor.evalstring_syntax_error_exits() {
                executor.set_exit_code(2);
                return Err(ExecuteError::ExitCode(2));
            }
            Ok(())
        }
        other => other,
    }
}
