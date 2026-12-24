use super::*;
use crate::shell::var_table::VarTable;

pub(in crate::executor) fn validate_local_options(args: &[String]) -> Result<(), char> {
    for arg in args {
        if arg == "--" {
            return Ok(());
        }
        // GNU declare.def CASE_HELPOPT: an exact `--help` in option
        // position prints the long help (the core's BuiltinOpt emits
        // it) — it is not an invalid-option cluster. `--foo`/`--hel`
        // still fail below on the leading `-`.
        if arg == "--help" {
            return Ok(());
        }
        if (!arg.starts_with('-') && !arg.starts_with('+')) || arg == "-" || arg == "+" {
            return Ok(());
        }
        for option in arg[1..].chars() {
            // rubash#2582: the letter set is the single GNU table
            // (declare.def:145 DECLARE_OPTS), derived from the row
            // (Stage-2 ④ Phase 4) — the hand-copied list was missing
            // `c` (capcase) and `G`, so `local -c x` was rejected even
            // though GNU accepts it.
            if super::declare_local::declare_option_letters().contains(option) {
            } else {
                return Err(option);
            }
        }
    }
    Ok(())
}

pub(in crate::executor) fn local_args_request_inherit(args: &[String]) -> bool {
    declare_args_contain_option(args, 'I', true) || declare_args_contain_option(args, 'I', false)
}

/// Whether an invocation carries `--help` in the option region
/// (before `--`/the first operand): GNU's getopt reports Help there
/// and the long help prints before any operand processing — the
/// function-depth check, the frame save, and the -p missing-name
/// reports below must not run for it.
pub(in crate::executor) fn local_args_request_help(args: &[String]) -> bool {
    for arg in args {
        if arg == "--" {
            return false;
        }
        if (!arg.starts_with('-') && !arg.starts_with('+')) || arg == "-" || arg == "+" {
            return false;
        }
        if arg == "--help" {
            return true;
        }
    }
    false
}

pub(in crate::executor) fn declare_args_force_global(args: &[String]) -> bool {
    declare_args_contain_option(args, 'g', true)
}

pub(in crate::executor) fn declare_args_request_print(args: &[String]) -> bool {
    declare_args_contain_option(args, 'p', true)
}

pub(in crate::executor) fn declare_args_contain_option(
    args: &[String],
    option: char,
    set_attr: bool,
) -> bool {
    for arg in args {
        if arg == "--" {
            return false;
        }
        // GNU bashgetopt CASE_HELPOPT: `--help` is the help word, not
        // an option-letter cluster (`--help` contains `l`/`p`).
        if arg == "--help" {
            continue;
        }
        if (!arg.starts_with('-') && !arg.starts_with('+')) || arg == "-" || arg == "+" {
            return false;
        }
        if arg.starts_with('-') != set_attr {
            continue;
        }
        if arg[1..].chars().any(|current| current == option) {
            return true;
        }
    }
    false
}

pub(in crate::executor) fn local_assignment_name(arg: &str) -> Option<&str> {
    let name = arg.split_once('=').map(|(name, _)| name).unwrap_or(arg);
    let name = name.strip_suffix('+').unwrap_or(name);
    let name = name.split_once('[').map(|(name, _)| name).unwrap_or(name);
    let name = name
        .strip_prefix(COMPOUND_ASSIGNMENT_MARKER)
        .unwrap_or(name);
    if is_shell_name(name) {
        Some(name)
    } else {
        None
    }
}

pub(in crate::executor) fn local_names(args: &[String]) -> Vec<String> {
    let mut names = Vec::with_capacity(args.len());
    for arg in args {
        if arg == "--" {
            continue;
        }
        if (arg.starts_with('-') || arg.starts_with('+')) && arg != "-" && arg != "+" {
            continue;
        }
        if let Some(name) = local_assignment_name(arg) {
            names.push(name.to_string());
        }
    }
    names
}

/// All operand words for `local`: flags before `--`/the first operand are
/// skipped, but everything after a bare `--` counts as an operand even when
/// it looks like a flag (`local -- -p` names `-p`, rubash#1377). Used to
/// tell "no operands" apart from "operands with invalid names".
pub(in crate::executor) fn local_operands(args: &[String]) -> Vec<&str> {
    let mut parsing_options = true;
    let mut operands = Vec::with_capacity(args.len());
    for arg in args {
        if parsing_options && arg == "--" {
            parsing_options = false;
            continue;
        }
        if parsing_options
            && (arg.starts_with('-') || arg.starts_with('+'))
            && arg != "-"
            && arg != "+"
        {
            continue;
        }
        parsing_options = false;
        operands.push(arg.as_str());
    }
    operands
}

pub(in crate::executor) fn local_stderr_from_declare(stderr: Vec<u8>) -> Vec<u8> {
    String::from_utf8(stderr)
        .map(|text| text.replace("declare:", "local:").into_bytes())
        .unwrap_or_default()
}

pub(in crate::executor) fn restore_optional_env_var(
    env_vars: &mut VarTable,
    name: &str,
    value: Option<String>,
) {
    match value {
        Some(value) => {
            env_vars.insert(name.to_string(), value);
        }
        None => {
            env_vars.remove(name);
        }
    }
}

pub(in crate::executor) fn restore_optional_shell_var(
    env_vars: &mut VarTable,
    name: &str,
    value: Option<String>,
) {
    match value {
        Some(value) => {
            if is_valid_process_env(name, &value) {
                set_session_env(name, &value);
            }
            env_vars.insert(name.to_string(), value);
        }
        None => {
            env_vars.remove(name);
            unset_session_env(name);
        }
    }
}

pub(in crate::executor) fn capture_var_attrs(
    env_vars: &crate::shell::var_table::VarTable,
    name: &str,
) -> VarAttrs {
    env_vars.attr_of(name)
}

pub(in crate::executor) fn set_var_attrs(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    attrs: VarAttrs,
) {
    // GNU variables.c pop_scope restores the frame's saved attribute word
    // in one assignment; VarTable::set_attrs rewrites only the serialized
    // lists whose bits actually flipped.
    env_vars.set_attrs(name, attrs);
}

#[inline]
pub(in crate::executor) fn is_valid_process_env(name: &str, value: &str) -> bool {
    !name.is_empty()
        && !name.as_bytes().iter().any(|&b| b == b'=' || b == 0)
        && !value.as_bytes().contains(&0)
}

#[cfg(unix)]
thread_local! {
    static PROCESS_STATE_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// G-01: RAII hold on the process-state lock (`super::EXECUTION_LOCK`).
/// The lock used to be held for whole `execute_ast` runs, serializing
/// every session behind the longest command. It now serializes only
/// the points that touch process-global mutable state: the kernel trap
/// disposition reconcile and its session snapshot/restore (unix only —
/// the Windows build has no kernel dispositions to guard). rubash#4205
/// retired the environment touch points — mirror writes, birth
/// snapshots, the Drop restore, the fresh-shell env swap — along with
/// the process-env mirror itself (see `session_env`). Reentrant per
/// thread, and pure session-state execution never takes it at all. The
/// audit of which surfaces stay inside the lock (and which were proven
/// self-synchronized or session-local) is in the ms-stopbleed cluster
/// REPORT.md.
#[cfg(unix)]
pub(crate) struct ProcessStateGuard {
    owned: Option<std::sync::MutexGuard<'static, ()>>,
}

#[cfg(unix)]
pub(crate) fn acquire_process_state() -> ProcessStateGuard {
    let depth = PROCESS_STATE_DEPTH
        .try_with(|depth| depth.get())
        .unwrap_or(0);
    if depth > 0 {
        let _ = PROCESS_STATE_DEPTH.try_with(|cell| cell.set(depth + 1));
        return ProcessStateGuard { owned: None };
    }
    let guard = super::EXECUTION_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = PROCESS_STATE_DEPTH.try_with(|depth| depth.set(1));
    ProcessStateGuard { owned: Some(guard) }
}

#[cfg(unix)]
impl Drop for ProcessStateGuard {
    fn drop(&mut self) {
        let _ = PROCESS_STATE_DEPTH.try_with(|depth| depth.set(depth.get().saturating_sub(1)));
        // The MutexGuard drops after the depth clears, so a reconcile
        // triggered by another thread's wakeup can never observe this
        // thread as still holding the lock.
        drop(self.owned.take());
    }
}

/// Removal counterpart of `set_session_env`, without the existence gate:
/// the init-time transport strips and the whole-table restores record the
/// removal whether or not the running lineage's view holds the name.
pub(crate) fn remove_session_env(name: &str) {
    super::session_env::record_active_session_env_write(name, None);
}

/// rubash#4205: bind one name in the running lineage's session
/// environment (`executor::session_env`) — formerly a `std::env::set_var`
/// mirror into the shared process block. The special-name gate (#916)
/// still decides which names the view tracks: every other name reaches
/// children through the explicit env built at spawn (env_clear +
/// per-var env) and is read from the table everywhere else. TMPDIR is
/// never recorded (safe_temp_dir_string reads the inherited value;
/// shadowing it would override sandbox configuration).
pub(crate) fn set_session_env(name: &str, value: impl AsRef<str>) {
    let value = value.as_ref();
    if name.as_bytes().first() == Some(&b'L') && crate::locale::is_locale_family_name(name) {
        crate::locale::update_synced_thread_locale_var(name, Some(value));
    }
    if name != "TMPDIR"
        && shell_assignment_needs_session_env(name)
        && is_valid_process_env(name, value)
    {
        super::session_env::record_active_session_env_write(name, Some(value));
    }
}

/// Unbinding counterpart of `set_session_env`. The #916 gate only governs
/// WRITES: a name the lineage inherited predates every write, so the
/// special-name gate can never see it, yet the inherited copy is read
/// back by every fallback that consults the session view
/// (`session_env_var_exact` bare-$NAME reads, the nounset existence
/// checks, the fork+exec env_map base — the #182 revival class,
/// rubash#917). GNU variables.c:3839 unbind_variable drops the name from
/// the export environment unconditionally, so the view must too; the
/// existence check keeps the common "never inherited" unset from
/// recording anything.
pub(crate) fn unset_session_env(name: &str) {
    if name.as_bytes().first() == Some(&b'L') && crate::locale::is_locale_family_name(name) {
        crate::locale::update_synced_thread_locale_var(name, None);
    }
    if is_valid_process_env(name, "") && super::session_env::active_session_env_contains(name) {
        super::session_env::record_active_session_env_write(name, None);
    }
}

impl Executor {
    /// rubash#1692: register one just-committed locale-family bind so
    /// GNU's sv_locale consequence runs (variables.c:6272 sv_locale ->
    /// locale.c:185 set_locale_var): the real setlocale attempt and,
    /// on failure, the `{prefix}warning: setlocale: ...` diagnostic.
    /// Callers invoke this AFTER the value lands in the variable store
    /// (sv_locale reads the stored binding). While a simple command's
    /// tempenv binds are deferred (its class is not known yet — see
    /// `defer_locale_assignment_warnings`), the bind is only recorded;
    /// the dispatch then flushes or drops the record.
    pub(in crate::executor) fn note_locale_assignment(&mut self, name: &str) {
        if name.as_bytes().first() != Some(&b'L') || !crate::locale::is_locale_family_name(name) {
            return;
        }
        if self.defer_locale_assignment_warnings.get() {
            self.deferred_locale_assignment_binds.push(name.to_string());
            return;
        }
        self.emit_locale_assignment_warning(name);
    }

    fn emit_locale_assignment_warning(&mut self, name: &str) {
        if let Some(warning) =
            crate::locale::locale_assignment_warning(name, &self.shell_state.env_vars)
        {
            let line = format!("{}warning: {}\n", self.diagnostic_prefix(), warning);
            let _ = self.write_default_stderr(line.as_bytes());
        }
    }

    /// The deferred tempenv binds belong to a command that DOES bind
    /// them (builtin/function): run GNU's attempts now, before the
    /// command body executes.
    pub(in crate::executor) fn flush_deferred_locale_assignment_binds(&mut self) {
        for name in std::mem::take(&mut self.deferred_locale_assignment_binds) {
            self.emit_locale_assignment_warning(&name);
        }
    }

    /// The deferred tempenv binds belong to a disk command: GNU never
    /// bound them in the shell, so no attempt ever ran.
    pub(in crate::executor) fn drop_deferred_locale_assignment_binds(&mut self) {
        self.deferred_locale_assignment_binds.clear();
    }
}

pub(crate) fn sync_shell_assignment_session_env(
    _env_vars: &crate::shell::var_table::VarTable,
    name: &str,
    value: impl AsRef<str>,
) {
    // #916: record iff the name belongs to the session view (special list
    // below). Exported-but-ordinary names reach children through the
    // explicit spawn env instead. (`_env_vars` is retained so every
    // assignment-shaped call site keeps the same funnel.)
    set_session_env(name, value);
}

/// rubash#2259: the invocation-classification keys. Each of these
/// names THIS process's own invocation shape — whether it is
/// interactive, a login shell, a `-c` string shell, or a debugger
/// session — and nothing else. GNU keeps exactly this state in
/// process-local globals (shell.c: `interactive_shell`, `login_shell`,
/// `shell_exec_string`; interactivity itself is derived from the
/// process's own argv/tty shape, shell.c:540-549, never read from the
/// environment), so the values are re-derived by every process's own
/// argv handling after import (main.rs / invocation.rs / session.rs)
/// and an inherited or exported copy can only mislead: pre-fix, a
/// parent's mirrored `__RUBASH_INTERACTIVE` rode the process env into
/// nested shells, which then classified THEMSELVES by the parent's
/// shape (the discard classification rubash#2236 proved live), and
/// into every plain child's `env` output. The set is therefore
/// enforced at all three environment boundaries from this one
/// declaration: the session-env gate below never records these keys,
/// the child-environment composition never projects them, and
/// Executor construction strips ambient copies at import (init.rs, the
/// rubash#2137 F7 adjudication for the debugger pair).
/// The rest of the `__RUBASH_*` family is NOT in this set on purpose:
/// host-stamped protocol markers are a deliberate transport (the
/// multi-session harness's mirrored-assignment visibility,
/// ms_stopbleed class 2) and keep reaching the session's children.
pub(crate) const INVOCATION_STATE_ENV_KEYS: &[&str] = &[
    "__RUBASH_INTERACTIVE",
    "__RUBASH_INTERACTIVE_FLAG_OFF",
    "__RUBASH_IS_C",
    "__RUBASH_LOGIN_SHELL",
    "__RUBASH_DEBUGGER_MODE",
    "__RUBASH_DEBUGGER_ATTEMPTED",
    // rubash#2537: the read-from-stdin marker is the same class —
    // GNU's `read_from_stdin` is a process-local C global
    // (shell.c:301) that no child inherits; a spawned `rubash -c`
    // child re-derives its own invocation shape from its argv, so an
    // inherited copy only forges the `s` in the child's `$-`
    // (flags.c:294 which_set_flags). Pre-fix the marker was absent
    // from this set, so arming it mirrored into the process env and
    // the child-environment composition (compose_child_environment in
    // readonly_functions.rs) projected it back into plain external
    // children, whose construction then imported it as their own.
    crate::script_driver::READ_STDIN_MARKER,
];

#[inline]
pub(crate) fn shell_assignment_needs_session_env(name: &str) -> bool {
    // Fast first-byte dispatch: every special/session-mirrored name starts
    // with `_`, `H`, `L`, `O`, `P`, `T`, or `U`; ordinary lowercase shell
    // variables exit in one byte comparison.
    let Some(&first) = name.as_bytes().first() else {
        return false;
    };
    match first {
        // rubash#2259: invocation-classification keys are never recorded
        // (see INVOCATION_STATE_ENV_KEYS above) — they live only in the live
        // variable table of the process that derived them.
        b'_' => name.starts_with("__RUBASH_") && !INVOCATION_STATE_ENV_KEYS.contains(&name),
        b'H' => name == "HOME",
        // rubash#1531: the locale family (LANG / LC_*).
        b'L' => matches!(
            name,
            "LANG"
                | "LC_ALL"
                | "LC_COLLATE"
                | "LC_CTYPE"
                | "LC_MESSAGES"
                | "LC_NUMERIC"
                | "LC_TIME"
        ),
        b'O' => name == "OLDPWD",
        b'P' => matches!(name, "PATH" | "PATHEXT" | "PWD"),
        b'T' => matches!(name, "TEMP" | "TMP" | "TMPDIR"),
        b'U' => name == "USERPROFILE",
        _ => false,
    }
}

pub(in crate::executor) fn safe_temp_dir_string() -> String {
    for name in ["TMPDIR", "TEMP", "TMP"] {
        // rubash#4205: the running session's view — an `unset TMPDIR`
        // or a `TEMP=...` assignment shows here exactly as the former
        // process-env mirror showed it, without touching the process.
        if let Some(value) = super::session_env::active_session_env_var(name) {
            if !value.is_empty() && !value.contains('\0') {
                return value;
            }
        }
    }

    // GNU coreutils temp-dir resolution (rubash#232): TMPDIR or /tmp on
    // POSIX. The cwd/target fallback keeps the Windows-side habit of
    // keeping scratch files inside the workspace (no /tmp on raw Windows).
    #[cfg(unix)]
    {
        "/tmp".to_string()
    }
    #[cfg(not(unix))]
    {
        env::current_dir()
            .map(|path| path.join("target").to_string_lossy().into_owned())
            .unwrap_or_else(|_| ".".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{remove_session_env, set_session_env, unset_session_env};
    use crate::executor::session_env::{
        active_session_env_var, push_session_env, SessionEnv, SessionEnvOverlay,
    };
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    fn overlay_over(pairs: &[(&str, &str)]) -> SessionEnv {
        let block: HashMap<String, String> = pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        Rc::new(RefCell::new(SessionEnvOverlay::over_block(block)))
    }

    /// rubash#4205: the funnel records into the running lineage's view
    /// and never into the process block — the set_var/remove_var calls
    /// it replaced are gone from every execution path.
    #[test]
    fn issue4205_funnel_records_into_the_session_view_only() {
        const MIRRORED: &str = "__RUBASH_ISSUE4205_FUNNEL";
        let env = overlay_over(&[("__RUBASH_ISSUE4205_INHERITED", "birth")]);
        {
            let _guard = push_session_env(&env);
            set_session_env(MIRRORED, "session");
            assert_eq!(active_session_env_var(MIRRORED).as_deref(), Some("session"));
            // #917: an unset drops an INHERITED copy from the view too.
            unset_session_env("__RUBASH_ISSUE4205_INHERITED");
            assert_eq!(active_session_env_var("__RUBASH_ISSUE4205_INHERITED"), None);
            remove_session_env(MIRRORED);
            assert_eq!(active_session_env_var(MIRRORED), None);
            // The #916 gate: ordinary names are not tracked by the view.
            set_session_env("ISSUE4205_ORDINARY", "x");
            assert_eq!(active_session_env_var("ISSUE4205_ORDINARY"), None);
        }
        for name in [
            MIRRORED,
            "__RUBASH_ISSUE4205_INHERITED",
            "ISSUE4205_ORDINARY",
        ] {
            assert!(
                std::env::var_os(name).is_none(),
                "{name} must never reach the process environment"
            );
        }
    }
}
