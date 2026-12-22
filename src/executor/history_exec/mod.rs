//! The history builtin over the session history list (builtins/history.def
//! operating on the shell's own list, not a host provider).
//!
//! GNU source ownership: builtins/history.def (history_builtin), with the
//! -p expansion going through histexpand.c history_expand.

mod session;

pub(in crate::executor) use session::execute_history_session;

use super::Executor;
use crate::history::SessionHistory;
use crate::history_expand::{HistChars, HistCtx};

/// The listing subcommands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryMode {
    List,
    Delete,
    Print,
    Save,
    Append,
    Write,
    Read,
    ReadNew,
}

/// Build the expansion context (histchars plus posix mode) from the shell env.
pub(in crate::executor) fn hist_ctx(executor: &Executor) -> HistCtx {
    let chars = executor.get_env("histchars").unwrap_or("!^#");
    let mut it = chars.chars();
    HistCtx {
        chars: HistChars {
            expand: it.next().unwrap_or('!'),
            subst: it.next().unwrap_or('^'),
            comment: it.next().unwrap_or('#'),
        },
        posix: executor
            .get_env("__RUBASH_POSIX_MODE")
            .map(|v| v == "1")
            .unwrap_or(false),
    }
}

/// variables.c sv_histsize: unset/empty/negative/non-numeric HISTSIZE means
/// unstifled; a valid non-negative number stifles the list.
pub(super) fn histsize_of(executor: &Executor) -> Option<usize> {
    SessionHistory::size_limit(executor.get_env("HISTSIZE"))
}

/// histfile.c:121 + variables.c:6168 sv_histtimefmt: timestamps are written
/// whenever HISTTIMEFORMAT exists as a shell variable (even set-but-empty).
pub(super) fn write_timestamps_of(executor: &Executor) -> bool {
    executor.get_env("HISTTIMEFORMAT").is_some()
}

/// variables.c:6168-6177 sv_histtimefmt: history_comment_char is armed
/// by the first bind that leaves HISTTIMEFORMAT existing and is never
/// disarmed afterwards — the sticky latch on ShellState, or the
/// variable existing right now (its bind armed the latch at the latest
/// by the per-command boundary, but a face running inside that very
/// command — a prefix bind's own `history -r` — must see it too).
pub(super) fn comment_char_armed_of(executor: &Executor) -> bool {
    executor.shell_state.history_comment_char_armed || write_timestamps_of(executor)
}

/// GNU's remember_on_history as the `history -s` pop gate in
/// push_history sees it (builtins/history.def:435-439): the
/// `set -o history` option, minus every parse unit GNU runs with
/// history remembering disabled. Trap actions execute through
/// parse_and_execute with SEVAL_NOHIST (trap.c:494 signal traps,
/// :1069 exit trap, :1195 _run_trap_internal), and
/// evalstring.c:291-292 turns that flag into bash_history_disable()
/// (bashhist.c:297-302) for the action's duration; the plain string
/// units through execute_eval_source carry the same flag and are
/// counted by nohist_parse_depth. Inside any such unit a `-s` only
/// appends — it must not pop the line the enclosing reader recorded
/// (rubash#2824: an EXIT trap's `history -s` ate the `trap ... EXIT`
/// line itself).
///
/// This gate belongs to `-s` only. The `-p` delete at the head of
/// expand_and_print_history (history.def:462) is conditioned on
/// `hist_last_line_pushed == 0 && hist_last_line_added` alone — no
/// remember_on_history term — so a `-p` inside a SEVAL_NOHIST unit
/// still pops the enclosing line (an `eval 'history -p …'` loses its
/// eval line). The Print arm below therefore keeps the plain option
/// gate, not this helper.
pub(super) fn history_remembering(executor: &Executor) -> bool {
    executor.shell_state.env_vars.shell_option_enabled("history")
        && executor.nohist_parse_depth.get() == 0
        // PROMPT_COMMAND runs through execute_variable_command's own
        // parse_and_execute (eval.c:305, SEVAL_NOHIST) rather than
        // execute_eval_source; its runner raises this marker for the
        // text's duration — the same disabled-remembering window.
        && executor.get_env(Executor::PROMPT_COMMAND_NOHIST).is_none()
        && !executor.debug_trap_running
        && !executor.error_trap_running
        && !executor.return_trap_running
        && !executor.signal_trap_running
        && !executor.exit_trap_running
}
