use std::fs;
use std::io;

use crate::executor::Executor;
use crate::history::SessionHistory;

/// (rows, cols) of the console attached to `handle`, or None when the
/// handle is not a console. Only the visible window rectangle is used —
/// TIOCGWINSZ semantics, not the (usually wider) buffer dwSize.
#[cfg(windows)]
fn windows_console_size_of(handle: *mut std::ffi::c_void) -> Option<(i32, i32)> {
    use windows_sys::Win32::System::Console::{
        GetConsoleScreenBufferInfo, CONSOLE_SCREEN_BUFFER_INFO,
    };

    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    if unsafe { GetConsoleScreenBufferInfo(handle, &mut info) } == 0 {
        return None;
    }
    let rows = i32::from(info.srWindow.Bottom) - i32::from(info.srWindow.Top) + 1;
    let cols = i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1;
    Some((rows, cols))
}

#[cfg(not(windows))]
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_console_size_of(_handle: *mut std::ffi::c_void) -> Option<(i32, i32)> {
    None
}

/// Windows analog of the controlling-terminal winsize query
/// (winsize.c:97 input_tty -> tcgetwinsize): the process console, found via
/// CONOUT$ so it works even when stdin/stdout/stderr are all redirected,
/// with the std handles as fallbacks for consoles without a CONOUT$ open.
#[cfg(windows)]
pub(crate) fn process_console_size() -> Option<(i32, i32)> {
    use std::os::windows::io::AsRawHandle;
    if let Ok(conout) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("CONOUT$")
    {
        if let Some(size) = windows_console_size_of(conout.as_raw_handle() as *mut _) {
            return Some(size);
        }
    }
    use windows_sys::Win32::System::Console::GetStdHandle;

    // STD_INPUT_HANDLE / STD_OUTPUT_HANDLE / STD_ERROR_HANDLE
    for std_handle in [-10i32 as u32, -11i32 as u32, -12i32 as u32] {
        let handle = unsafe { GetStdHandle(std_handle) };
        if !handle.is_null() {
            if let Some(size) = windows_console_size_of(handle) {
                return Some(size);
            }
        }
    }
    None
}

/// (rows, cols) of the terminal behind `fd` via TIOCGWINSZ, or None
/// when the fd is not a terminal or reports a degenerate size.
/// winsize.c tcgetwinsize is plain ioctl(fd, TIOCGWINSZ, &win); the
/// get_new_window_size caller only trusts ws_row > 0 && ws_col > 0,
/// so a zero dimension is None here rather than a size the callers
/// would have to re-filter (rubash#3330: the unix stub returned None
/// unconditionally, so every COLUMNS-unset consumer fell back to 80).
#[cfg(not(windows))]
fn unix_console_size_of_fd(fd: libc::c_int) -> Option<(i32, i32)> {
    // SAFETY: ioctl TIOCGWINSZ writes a plain winsize struct; the
    // fd is borrowed, never owned or closed here.
    unsafe {
        let mut win: libc::winsize = std::mem::zeroed();
        if libc::ioctl(fd, libc::TIOCGWINSZ, &mut win) != 0 {
            return None;
        }
        if win.ws_row > 0 && win.ws_col > 0 {
            Some((i32::from(win.ws_row), i32::from(win.ws_col)))
        } else {
            None
        }
    }
}

/// Unix analog of the controlling-terminal winsize query
/// (winsize.c:97 input_tty -> tcgetwinsize): the process console,
/// found via /dev/tty (GNU's shell_tty — the fd jobs.c opens on the
/// controlling terminal at startup, falling back to stderr) so it
/// works even when stdin/stdout/stderr are all redirected, with the
/// std fds as fallbacks (stderr first, GNU's input_tty fallback).
#[cfg(not(windows))]
pub(crate) fn process_console_size() -> Option<(i32, i32)> {
    // SAFETY: plain open/close of the terminal device; the fd is
    // closed before returning. Opening /dev/tty never acquires a
    // controlling terminal (only a by-path open of the tty device
    // does that — see acquire_controlling_terminal); without one
    // the open fails and we fall through to the std fds.
    unsafe {
        let dev_tty = b"/dev/tty\0";
        let fd = libc::open(
            dev_tty.as_ptr() as *const libc::c_char,
            libc::O_RDONLY | libc::O_NONBLOCK,
        );
        if fd >= 0 {
            let size = unix_console_size_of_fd(fd);
            libc::close(fd);
            if size.is_some() {
                return size;
            }
        }
    }
    // GNU's input_tty fallback is stderr; stdin/stdout follow so a
    // session whose stderr is redirected but whose stdin or stdout
    // is still a tty reports its size.
    for fd in [libc::STDERR_FILENO, libc::STDIN_FILENO, libc::STDOUT_FILENO] {
        if let Some(size) = unix_console_size_of_fd(fd) {
            return Some(size);
        }
    }
    None
}

/// Size of the console on STDIN itself (readline's rl_instream winsize).
#[cfg(windows)]
fn stdin_console_size() -> Option<(i32, i32)> {
    use std::os::windows::io::AsRawHandle;
    windows_console_size_of(std::io::stdin().as_raw_handle() as *mut _)
}

/// Size of the console on STDIN itself (readline's rl_instream winsize:
/// lib/readline/terminal.c _rl_get_screen_size ioctls the tty fd).
/// Same TIOCGWINSZ query as the process console above; the unix stub
/// used to return None, so the screen-size bind never saw a stdin
/// terminal (rubash#3330).
#[cfg(not(windows))]
fn stdin_console_size() -> Option<(i32, i32)> {
    unix_console_size_of_fd(libc::STDIN_FILENO)
}

/// variables.c:1039 sh_set_lines_and_columns: bind LINES then COLUMNS as
/// (non-exported) shell variables. bind_variable does not export, so the
/// session's environment view is only updated for names the parent had
/// already exported (an exported var stays exported across rebinds).
fn bind_lines_columns(executor: &mut Executor, lines: i32, columns: i32) {
    executor
        .shell_state
        .env_vars
        .insert("LINES".to_string(), lines.to_string());
    executor
        .shell_state
        .env_vars
        .insert("COLUMNS".to_string(), columns.to_string());
    // variables.c:1051/:1054: GNU binds each name with ONE bind_variable
    // into its single variable table. Rubash splits that table into the
    // env mirror above and the scalar records (`shell_state.variables`),
    // and `$name` expansion reads the record FIRST with a mirror
    // fallthrough (variable_state.rs shell_variable_value) — so a bind
    // that wrote only the mirror left any pre-existing record (parent
    // env import at Executor::new, or one user assignment) stuck at its
    // old value while the child env tracked the resize: shell-internal
    // and child views diverged (niubash#822). Dual-write like set_env
    // (public_accessors.rs): update the record's scalar in place so
    // attributes survive the rebind — the GNU shape is
    // bind_variable_internal's existing-entry arm (variables.c:3151
    // assign_value:), which replaces only the value cell
    // (variables.c:3207 var_setvalue) and, for an exported entry, flags
    // the environment rebuild (variables.c:3214-3215) so the exported
    // value tracks too. Absent records stay absent and keep reading
    // through the mirror fallthrough, matching set_env's sync and GNU's
    // "a fresh bind does not export" rule.
    for (name, value) in [("LINES", lines), ("COLUMNS", columns)] {
        if let Some(variable) = executor.shell_state.variables.get_mut(name) {
            if let crate::shell::ShellValue::Scalar(current) = &mut variable.value {
                *current = value.to_string();
            }
        }
    }
    // rubash#4205: the conditional refresh of an inherited LINES/COLUMNS
    // lands in this session's own environment view — it used to rewrite
    // the shared process block (under the G-01 lock), where a sibling
    // session's resize could overwrite this one's. Still only for names
    // the view already holds: a bind never creates them there.
    for (name, value) in [("LINES", lines), ("COLUMNS", columns)] {
        if executor.session_env_var(name).is_some() {
            executor.record_session_env(name, Some(&value.to_string()));
        }
    }
}

/// The Session API's terminal-size notification
/// (`api::Session::notify_terminal_size`): the host reports the
/// size as (columns, rows) — the order a terminal reports it —
/// and the session translates to this (lines, columns) bind
/// order. The values land through the same LINES/COLUMNS
/// binding the winsize machinery uses.
pub fn bind_terminal_size(executor: &mut Executor, lines: i32, columns: i32) {
    bind_lines_columns(executor, lines, columns);
}

/// jobs.c:2618 get_tty_state -> jobs.c:2647-2648 `if (check_window_size)
/// get_new_window_size(0, NULL, NULL)` -> winsize.c:98-100: with checkwinsize
/// on (default, config-top.h:148 CHECKWINSIZE_DEFAULT 1), an interactive
/// shell binds LINES/COLUMNS from the controlling terminal's winsize
/// (ws_row > 0 && ws_col > 0). Called from initialize_job_control's mirror
/// (pre-startup-files, shell.c:1969 -> jobs.c:4871 `if (interactive)
/// get_tty_state ()`) and again after the startup files (shell.c:816) —
/// rubash's post-file site is prepare_interactive_history, the port of the
/// shell.c:799-811 block that precedes it. Verified interactive-only: GNU
/// never binds COLUMNS/LINES for non-interactive shells
/// (jobs.c:4871 guard).
pub fn bind_interactive_console_winsize(executor: &mut Executor) {
    if !crate::builtins::shopt::option_enabled(&executor.shell_state.env_vars, "checkwinsize") {
        return;
    }
    let Some((rows, cols)) = process_console_size() else {
        return;
    };
    // winsize.c:98: both dimensions must be positive for the bind to fire.
    if rows > 0 && cols > 0 {
        bind_lines_columns(executor, rows, cols);
    }
}

/// lib/readline/terminal.c:293-374 _rl_get_screen_size — the bind readline
/// performs when it initializes at the first prompt (bashline.c:524
/// initialize_readline -> rl_initialize readline.c:1313 ->
/// _rl_init_terminal_io terminal.c:646 -> _rl_get_screen_size ->
/// sh_set_lines_and_columns terminal.c:374). Precedence, per the C:
///   1. winsize of rl_instream (stdin): width=ws_col, height=ws_row —
///      recomputed unconditionally when stdin itself is a console;
///   2. otherwise the query runs only when no screen size is set yet
///      (terminal.c:640-643 application-supplied size wins): positive
///      LINES/COLUMNS shell values bound by the console path survive;
///   3. env COLUMNS / env LINES (getenv, not shell vars) when unset;
///   4. the 80x24 defaults (terminal.c:366-371), with `width <= 1 -> 80`
///      applied last so a degenerate 1-column console still binds 80.
///      Windows has no termcap/tgetnum("co"/"li") step; the defaults 80/24
///      replace it exactly (GNU with tgetent but no winsize also lands on
///      80/24, verified: no-ctty WSL GNU binds COLUMNS=80 LINES=24 at the
///      first prompt while the rcfile still sees them unset).
pub fn bind_interactive_screen_size(executor: &mut Executor) {
    // terminal.c:318-319 with a working stdin ioctl: wc/ws_col, wr/ws_row.
    if let Some((rows, cols)) = stdin_console_size() {
        let mut width = cols;
        let mut height = rows;
        // terminal.c:366-371.
        if width <= 1 {
            width = 80;
        }
        if height <= 0 {
            height = 24;
        }
        bind_lines_columns(executor, height, width);
        return;
    }
    // terminal.c:640-643: an application-provided size (winsize.c:103
    // rl_set_screen_size from get_new_window_size, or sv_winsize from a
    // COLUMNS/LINES assignment) suppresses the query when both sides are
    // already positive.
    let columns_bound = executor
        .get_env("COLUMNS")
        .and_then(|v| v.parse::<i32>().ok())
        .is_some_and(|v| v > 0);
    let lines_bound = executor
        .get_env("LINES")
        .and_then(|v| v.parse::<i32>().ok())
        .is_some_and(|v| v > 0);
    if columns_bound && lines_bound {
        return;
    }
    // terminal.c sh_get_env_value is getenv(), which bash answers from
    // its own variable space (lib/sh/getenv.c:40-67); the session view
    // is rubash's environ-shaped face of it (rubash#4205).
    let env_positive = |name: &str| {
        executor
            .session_env_var(name)
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|v| *v > 0)
    };
    let mut width = env_positive("COLUMNS").unwrap_or(-1);
    let mut height = env_positive("LINES").unwrap_or(-1);
    if width <= 1 {
        width = 80;
    }
    if height <= 0 {
        height = 24;
    }
    bind_lines_columns(executor, height, width);
}

/// GNU shell.c:806-811: interactive shells run bash_initialize_history and
/// load_history at startup. bashhist.c:320-345 load_history: default
/// HISTSIZE (500) and HISTFILESIZE (=HISTSIZE), apply sv_histsize to the
/// file (truncating it to HISTFILESIZE lines), then read HISTFILE into the
/// list when it exists.
pub fn initialize_interactive_history(executor: &mut Executor) {
    // GNU shell.c:1835-1837 init_interactive (shell.c:1866-1867
    // init_interactive_script for the `-i script` arm this site also
    // serves): `if (enable_history_list == -1) enable_history_list = 1;`
    // — the interactive default arms history only when nothing has set
    // the option yet. This used to force the option ON unconditionally,
    // which re-armed recording after a startup file had opted out with
    // `set +o history`: the session recorded and its lines were saved to
    // $HISTFILE at exit anyway (niubash#660). GNU's post-startup load
    // site (shell.c:806-811) never touches the option.
    if executor.get_env("__RUBASH_SETOPT_history").is_none() {
        executor.set_shell_option("history", true);
    }
    // shell.c init_interactive: interactive shells also default histexpand
    // (set -H) on, so !!/!str expand on each accepted line. This site runs
    // AFTER the startup files, so the default must be set-if-unset: an
    // explicit `+H` at invocation or a startup file's `set +H` has already
    // written the carrier and is the user's word (rubash#2733 — the
    // unconditional set re-armed H over both).
    if executor.get_env("__RUBASH_SETOPT_histexpand").is_none() {
        executor.set_shell_option("histexpand", true);
    }
    // The HISTFILE default is NOT this site's business. GNU defaults
    // HISTFILE once, at shell_initialize (shell.c:580) — variables.c:654-661
    // `if (remember_on_history) { name = bash_default_histfile();
    // set_if_not("HISTFILE", name); }` — BEFORE the startup files run
    // (shell.c:722), and the load site reads whatever HISTFILE then holds
    // (bashhist.c:336 get_string_value at load time). Re-defaulting here —
    // AFTER the startup files — resurrected the default after an rcfile
    // `unset HISTFILE`, so an unset-redirected session still loaded and
    // saved the default file (niubash#661); an rcfile reassignment was
    // honored only by luck of set_if_not. rubash main.rs
    // apply_interactive_history_defaults now owns the default, pre-startup.
    let Some(session) = executor.get_session_history() else {
        return;
    };
    // GNU shell.c:810-811: the whole load — the HISTSIZE/HISTFILESIZE
    // defaults inside load_history (bashhist.c:323-328), the
    // sv_histsize("HISTFILESIZE") file truncation and the read itself —
    // runs only when the startup files have not already put lines into
    // the list (`history -s` in an rcfile must not be doubled by the
    // file load): `if (shell_initialized == 0 && history_lines_this_session
    // == 0) load_history();`.
    let lines_this_session = session.borrow().lines_this_session;
    if lines_this_session != 0 {
        return;
    }
    if executor.get_env("HISTSIZE").is_none() {
        executor.set_env("HISTSIZE", "500");
    }
    if executor.get_env("HISTFILESIZE").is_none() {
        if let Some(histsize) = executor.get_env("HISTSIZE").map(String::from) {
            executor.set_env("HISTFILESIZE", &histsize);
        }
    }
    let Some(histfile) = executor.get_env("HISTFILE").map(String::from) else {
        return;
    };
    if histfile.is_empty() {
        return;
    }
    let path = executor.resolve_shell_path(&histfile);
    let write_ts = executor.get_env("HISTTIMEFORMAT").is_some();
    // bashhist.c:331-332: sv_histsize("HISTFILESIZE") truncates the file
    // before it is read.
    if let Some(max) = SessionHistory::size_limit(executor.get_env("HISTFILESIZE")) {
        let _ = session
            .borrow_mut()
            .truncate_file(&path.to_string_lossy(), max, write_ts);
    }
    if path.exists() {
        let histsize = SessionHistory::size_limit(executor.get_env("HISTSIZE"));
        let mut shell = session.borrow_mut();
        shell.histfile_loaded = true;
        // bashhist.c load_history -> read_history: the startup read takes
        // the same read-time HISTTIMEFORMAT state as `history -r` — it
        // arms the comment char (variables.c:6168 sv_histtimefmt) and
        // gates multi-line regrouping (histfile.c:384, rubash#3393).
        // The comment-char arming is sticky (rubash#3535): include the
        // latch a previous session segment may have set.
        let comment_armed = executor.shell_state.history_comment_char_armed || write_ts;
        let _ =
            shell.load_file_with_arming(&path.to_string_lossy(), histsize, write_ts, comment_armed);
    }
}

pub(super) fn session_entries_len(executor: &Executor) -> usize {
    executor
        .get_session_history()
        .map(|s| s.borrow().entries.len())
        .unwrap_or(0)
}

/// history_base: the absolute 1-based history number of entries[0]
/// (history.c stifle_history advances it as entries drop off the front).
pub(super) fn session_history_base(executor: &Executor) -> usize {
    executor
        .get_session_history()
        .map(|s| s.borrow().base)
        .unwrap_or(1)
}

/// Incremental reverse-i-search state (readline/isearch.c). `search` is the
/// accumulated search string; `match_index` is the history entry currently
/// displayed.
pub(super) struct ISearchState {
    search: String,
    orig_buffer: String,
    orig_index: Option<usize>,
    match_index: Option<usize>,
}

/// flags.c:294 which_set_flags appends `s` to `$-` while GNU's
/// `read_from_stdin` (shell.c:301) is set: explicit `-s` at startup
/// (shell.c:928), a non-interactive shell reading commands from a
/// piped/redirected stdin (shell.c:780-786), or an interactive shell with
/// no script operand (shell.c:787-790). This marker is rubash's
/// process-local equivalent, set by the stdin command drivers; like the C
/// global it never reaches child processes (the `__RUBASH_` env filter,
/// compound_exec.rs rubash_spawn_inherited_state, keeps it internal).
pub const READ_STDIN_MARKER: &str = "__RUBASH_READ_STDIN";

/// rubash#2233: GNU general.c:651 check_dev_tty, called from main
/// (shell.c:410) before anything else: try /dev/tty; if that fails,
/// open the stdin terminal BY PATH (ttyname(0)). For a session leader
/// with no controlling terminal yet, the by-path open is what makes
/// that terminal its controlling terminal under the kernel's open
/// rules — and only with a controlling terminal does the kernel
/// deliver SIGHUP to the foreground process group when the terminal
/// hangs up (master closed, ssh drop). Without it an interactive
/// shell spawned on a bare pty slave (setsid + inherited fd, the
/// hosted-embedding shape) never learns of the hangup at all: its
/// next read just returns EIO and it folds into a graceful EOF exit.
/// A process that already has a controlling terminal takes the
/// /dev/tty arm, a non-leader's by-path open cannot acquire, and a
/// non-tty stdin has no ttyname — every other shape is a no-op.
#[cfg(unix)]
pub fn acquire_controlling_terminal() {
    // SAFETY: plain open/close of the terminal device; no retained
    // state. ttyname's static buffer is consumed immediately.
    unsafe {
        let dev_tty = b"/dev/tty\0";
        let fd = libc::open(
            dev_tty.as_ptr() as *const libc::c_char,
            libc::O_RDWR | libc::O_NONBLOCK,
        );
        if fd >= 0 {
            libc::close(fd);
            return;
        }
        if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            return;
        }
        let name = libc::ttyname(0);
        if name.is_null() {
            return;
        }
        let fd = libc::open(name, libc::O_RDWR | libc::O_NONBLOCK);
        if fd >= 0 {
            libc::close(fd);
        }
    }
}

/// Non-unix hosts have no controlling-terminal/SIGHUP model; the
/// Windows console hangup face is a separate mechanism.
#[cfg(not(unix))]
pub fn acquire_controlling_terminal() {}

/// The outcome of GNU's job-control availability determination
/// (jobs.c:4731-4869 `initialize_job_control`): a terminal the shell
/// can take, no terminal at all, or a terminal whose foreground
/// process group the shell cannot join (the background bail,
/// jobs.c:4797).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TerminalAvailability {
    /// Foreground on the controlling terminal: job control on.
    Available,
    /// No controlling terminal to take (the #2948 face): monitor
    /// off, both diagnostics.
    Unavailable,
    /// A controlling terminal exists but the shell stayed in a
    /// background process group through the SIGTTIN wait
    /// (jobs.c:4786-4810): monitor off, only the background
    /// diagnostic — the `goto just_bail` skips the second line.
    // Unix-only producer/consumer: controlling-terminal job-control establishment.
    #[cfg_attr(not(unix), allow(dead_code))]
    BackgroundBail,
}

/// Whether this process can take a controlling terminal for job
/// control (GNU jobs.c:4731-4869 `initialize_job_control`): stderr
/// is already a terminal, or /dev/tty opens (jobs.c:4755-4766 — GNU
/// reaches for /dev/tty only when forced_interactive made stderr's
/// shape irrelevant; every caller of the establishment below is an
/// interactive entry, which is exactly that population — and the arm
/// is load-bearing there, since GNU establishes job control when
/// /dev/tty opens while stdin (and even stderr) is piped). That is
/// only the first half: rubash#3321 — a terminal that merely EXISTS
/// is not one the shell can take. GNU then waits to become the
/// terminal's foreground process group (jobs.c:4786-4810): while
/// `tcgetpgrp` says otherwise it restores SIGTTIN to DFL and stops
/// itself, and after the 18th kill (`tty_sigs++ > 16`, the
/// comparison uses the pre-increment value) it bails with job
/// control off. A shell that only asks "is stderr a tty /
/// does /dev/tty open" never stops and never reports the failure, so
/// a background process group with a controlling terminal was
/// misjudged as job-control-available. Non-unix hosts have no
/// /dev/tty and no process groups: the console on stderr is the
/// whole question (the same honest port the binary's `-m` arm makes).
#[cfg(unix)]
fn controlling_terminal_available() -> TerminalAvailability {
    use std::os::unix::io::RawFd;
    // GNU shell_tty selection (jobs.c:4749-4766): stderr when it is
    // a tty, else open("/dev/tty"). The fd stays open while the
    // foreground check runs; an opened /dev/tty is owned and closed
    // on the way out.
    let (tty_fd, owned): (RawFd, bool) = if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
        (libc::STDERR_FILENO, false)
    } else {
        // SAFETY: plain open of the terminal device; no retained
        // state.
        let fd = unsafe {
            let dev_tty = b"/dev/tty\0";
            libc::open(
                dev_tty.as_ptr() as *const libc::c_char,
                libc::O_RDWR | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return TerminalAvailability::Unavailable;
        }
        (fd, true)
    };
    let outcome = {
        let shell_pgrp = shell_process_group_id();
        let mut tty_sigs = 0;
        loop {
            // SAFETY: tcgetpgrp on a tty fd; -1 on error.
            let terminal_pgrp = unsafe { libc::tcgetpgrp(tty_fd) };
            if terminal_pgrp == -1 {
                // No terminal to take (the fd is not a terminal
                // after all): the #2948 face.
                break TerminalAvailability::Unavailable;
            }
            if terminal_pgrp == shell_pgrp {
                break TerminalAvailability::Available;
            }
            // Background group (jobs.c:4790-4806): restore SIGTTIN
            // to DFL and stop until foregrounded. The disposition
            // is restored right after the kill returns — or after
            // the process is continued — exactly as GNU restores
            // `ottin`. A blocked SIGTTIN makes the kill return at
            // once, so the loop spins to the cap below instead of
            // stopping.
            // The stop must be delivered to THIS thread, not to
            // the process group: rubash's main logic runs on a
            // spawned worker thread (main.rs, 512MiB stack) while
            // the OS thread parks in join, so a group-directed
            // kill(0, SIGTTIN) lands on an arbitrary thread and
            // the group stop reaches the looping thread only
            // asynchronously — measured: the kill returns in
            // 2-3us while the process keeps looping, and the loop
            // can spin all 18 iterations before any stop takes
            // effect (or stop a second time after fg). GNU is
            // single-threaded, so its kill is synchronous by
            // construction. pthread_kill to the looping thread
            // stops that thread synchronously inside the call
            // (measured 270-680us round-trip through fg+CONT in
            // a C model, one iteration, deterministic over 10
            // runs); the stop still arrests the whole process
            // group, so the session leader's waitpid sees it
            // exactly as with GNU's kill.
            // SAFETY: signal() with a valid signo always succeeds
            // and returns the previous disposition; pthread_self
            // and pthread_kill are valid on this thread.
            unsafe {
                let old = libc::signal(libc::SIGTTIN, libc::SIG_DFL);
                libc::pthread_kill(libc::pthread_self(), libc::SIGTTIN);
                libc::signal(libc::SIGTTIN, old);
            }
            // jobs.c:4798 `if (tty_sigs++ > 16)`: the comparison
            // uses the pre-increment value, so the 18th kill bails.
            if tty_sigs > 16 {
                break TerminalAvailability::BackgroundBail;
            }
            tty_sigs += 1;
        }
    };
    if owned {
        // SAFETY: fd was opened above and is no longer needed.
        unsafe {
            libc::close(tty_fd);
        }
    }
    outcome
}

#[cfg(not(unix))]
fn controlling_terminal_available() -> TerminalAvailability {
    if std::io::IsTerminal::is_terminal(&std::io::stderr()) {
        TerminalAvailability::Available
    } else {
        TerminalAvailability::Unavailable
    }
}

/// The process-group number GNU's job-control diagnostics print:
/// jobs.c:4737 `shell_pgrp = getpgid (0)` at initialize_job_control
/// entry, reported verbatim by jobs.c:4844/4853
/// `cannot set terminal process group (%d)`. It is the group the
/// shell BELONGS to, not the shell's pid — the two coincide only for
/// a session leader, and GNU's number is the group in every other
/// shape (verified against GNU bash 5.3.20 with pid != pgid: the
/// diagnostic names the inherited group). Non-unix targets have no
/// process groups; the pid is the honest stand-in there (the same
/// port the establishment's non-unix arm makes).
#[cfg(unix)]
pub fn shell_process_group_id() -> i32 {
    // SAFETY: getpgrp takes no arguments and always succeeds.
    unsafe { libc::getpgrp() }
}

/// Non-unix form of [`shell_process_group_id`].
#[cfg(not(unix))]
pub fn shell_process_group_id() -> i32 {
    std::process::id() as i32
}

/// GNU shell.c:1969 -> jobs.c:4731-4869 initialize_job_control, the
/// interactive establishment: jobs.c:4869 ends with
/// `change_flag ('m', job_control ? '-' : '+')` — the monitor letter
/// IS the establishment result, wholesale. An explicit `-m` does not
/// survive a terminal that cannot be taken (GNU `-i -m -c`, no tty:
/// the two diagnostics + `hiBHc`), and an explicit `+m` does not
/// suppress it when the terminal can be taken (GNU `+m -i -c` under
/// a PTY: `himBHc`). Establishment failure prints jobs.c:4844
/// "cannot set terminal process group (%d)" and jobs.c:4858
/// "no job control in this shell" — except the background bail
/// (jobs.c:4797), which prints only jobs.c:4797
/// "initialize_job_control: no job control in background" and skips
/// the second line via `goto just_bail`.
///
/// This is the engine's single establishment funnel (rubash#2948):
/// the binary's startup (main.rs apply_startup_job_control), the
/// invocation application (invocation.rs — library one-shot forms),
/// and the interactive stdin reader's fallback (run_interactive_stdin
/// below) all land here, so every host gets the same rule. A
/// respawned child is GNU's forked child: it inherits the parent's
/// job-control state and never re-runs initialize_job_control
/// (rubash#234), so it returns untouched.
pub fn establish_interactive_job_control(executor: &mut Executor) {
    if crate::executor::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let shell_name: String = executor
        .get_env("__RUBASH_SHELL_NAME")
        .or_else(|| executor.get_env("BASH_ARGV0"))
        .unwrap_or("bash")
        .to_string();
    match controlling_terminal_available() {
        TerminalAvailability::Available => {
            executor.set_shell_option("monitor", true);
        }
        TerminalAvailability::Unavailable => {
            executor.set_shell_option("monitor", false);
            eprintln!(
                "{shell_name}: cannot set terminal process group ({}): Inappropriate ioctl for device",
                shell_process_group_id()
            );
            eprintln!("{shell_name}: no job control in this shell");
        }
        TerminalAvailability::BackgroundBail => {
            executor.set_shell_option("monitor", false);
            // jobs.c:4797 bails with `goto just_bail`, which skips
            // the internal_error "no job control in this shell"
            // line: this face prints only the background
            // diagnostic. The strerror is GNU's deterministic errno
            // for this face (EBADF, verified on both stderr shapes
            // against 5.3.20); the pin asserts the stable prefix,
            // not the suffix.
            eprintln!(
                "{shell_name}: initialize_job_control: no job control in background: Bad file descriptor"
            );
        }
    }
}

/// GNU's interactive command reader for every shape this engine serves:
