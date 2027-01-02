use super::*;

/// live option state. Reads the table's cached bitmap, so the rebuild it
/// pays after a flip also re-primes the cache the next command's option
/// probes read (instead of the next probe paying it a second time).
pub(crate) fn rebind_shellopts(env_vars: &mut crate::shell::var_table::VarTable) {
    let shelopts = shellopts_from_bitmap(env_vars.shell_option_bitmap());
    env_vars.insert("SHELLOPTS".to_string(), shelopts);
}

/// Store one option flag. A bitmap-universe name overwrites its existing
/// value in place (no key or value allocation on the common re-flip);
/// both arms go through the VarTable choke-point, so the SETOPT
/// generation bumps exactly as before.
fn write_option_flag(env_vars: &mut crate::shell::var_table::VarTable, name: &str, enabled: bool) {
    let value = if enabled { "1" } else { "0" };
    let Some(bit) = shell_option_bit(name) else {
        env_vars.insert(shell_option_key(name), value.to_string());
        return;
    };
    let key = SETOPT_KEYS[bit as usize];
    if let Some(slot) = env_vars.get_mut(key) {
        slot.clear();
        slot.push_str(value);
        return;
    }
    env_vars.insert(key.to_string(), value.to_string());
}

/// GNU variables.c:6205-6217 sv_ignoreeof direction: set only the option
/// flag (+ SHELLOPTS) without running the binary-option side effects —
/// used when the VARIABLE was assigned/unset rather than the option.
pub(crate) fn sync_shell_option_flag(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    enabled: bool,
) {
    write_option_flag(env_vars, name, enabled);
    rebind_shellopts(env_vars);
}

pub(crate) fn set_shell_option(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    enabled: bool,
) {
    set_shell_option_deferred(env_vars, name, enabled);
    rebind_shellopts(env_vars);
}

/// [`set_shell_option`] without the trailing `$SHELLOPTS` rebind. GNU
/// set_builtin (builtins/set.def:716-788) runs change_flag per letter and
/// calls set_shellopts ONCE after the whole word list (`if
/// (opts_changed) set_shellopts ()`, set.def:787-788); a caller that
/// applies several flags of one `set` command uses this per flag and
/// [`rebind_shellopts`] once at the end. Nothing between the flips reads
/// `$SHELLOPTS`, so the observable result is identical.
pub(crate) fn set_shell_option_deferred(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    enabled: bool,
) {
    // GNU builtins/set.def:403-418 set_posix_mode short-circuits no-op
    // flips before sv_strict_posix runs, so capture the prior state before
    // the key write below makes `posix` look already-flipped.
    let posix_prior = (name == "posix").then(|| env_vars.shell_option_enabled("posix"));
    write_option_flag(env_vars, name, enabled);
    // GNU builtins/set.def set_edit_mode (the shared setter for the
    // emacs/vi o_options): turning one editing mode ON turns the other
    // OFF — the two are never on together (rubash#1073). Turning one off
    // does not turn the other on.
    if enabled && matches!(name, "emacs" | "vi") {
        let other = if name == "emacs" { "vi" } else { "emacs" };
        write_option_flag(env_vars, other, false);
    }
    if let Some(prior) = posix_prior {
        apply_posix_mode_transition(env_vars, enabled, prior);
    }
    // GNU builtins/set.def:388-399 set_ignoreeof: `set -o ignoreeof` binds
    // IGNOREEOF=10 (which sv_ignoreeof then reads back); `set +o` unbinds
    // the variable entirely.
    if name == "ignoreeof" {
        if enabled {
            env_vars.insert("IGNOREEOF".to_string(), "10".to_string());
        } else {
            env_vars.remove("IGNOREEOF");
        }
    }
    if name == "restricted" && enabled {
        // GNU shell.c maybe_make_restricted (shell.c:1278-1299): PATH, SHELL,
        // ENV, BASH_ENV and HISTFILE become read-only; CDPATH is untouched.
        for variable in ["PATH", "SHELL", "ENV", "BASH_ENV", "HISTFILE"] {
            mark_env_name(env_vars, super::super::READONLY_VARS, variable);
        }
    }
    // GNU builtins/shopt.def:617-627 (shopt_set_debug_mode):
    // error_trace_mode = function_trace_mode = debugging_mode. Turning
    // extdebug on enables functrace (and errtrace); turning it off clears
    // them, so a later \`set +T\` still stops DEBUG/RETURN inheritance into
    // functions even with extdebug active (dbg-support.tests sets extdebug
    // at line 19 and set +T at line 91). The caller's SHELLOPTS rebind
    // covers these writes.
    if name == "extdebug" {
        for option in ["functrace", "errtrace"] {
            write_option_flag(env_vars, option, enabled);
        }
    }
}

pub(super) fn shell_option_key(name: &str) -> String {
    if let Some(bit) = shell_option_bit(name) {
        return SETOPT_KEYS[bit as usize].to_string();
    }
    format!("__RUBASH_SETOPT_{}", name.replace('-', "_"))
}

/// GNU builtins/set.def:403-418 set_posix_mode -> variables.c:6257-6268
/// sv_strict_posix -> general.c:103-128 posix_initialize: flipping `posix`
/// is a transition-gated walk over the posix_vars table (general.c:85-92:
/// interactive_comments, source_uses_path/sourcepath, expand_aliases,
/// inherit_errexit, print_shift_error/shift_verbose).
///
/// * Enable: interactive_comments, sourcepath, expand_aliases,
///   inherit_errexit and shift_verbose turn on, and set_posix_mode binds
///   POSIXLY_CORRECT="y" (set.def:413, non-exported).
/// * Disable (general.c:122-128, the no-saved-bitmap branch): only
///   expand_aliases (to the interactive-shell default, off in scripts),
///   print_shift_error and source_searches_cwd are restored;
///   interactive_comments, source_uses_path and inherit_errexit are NOT
///   touched — GNU 5.3 keeps them sticky across the round trip
///   (rubash#383, WSL script-file probes). set_posix_mode unbinds
///   POSIXLY_CORRECT (set.def:415-416).
/// * set.def:406-409: a no-op flip returns before sv_strict_posix, so
///   none of the derived options move on `set -o posix` when already on
///   (or `set +o posix` when already off).
///
/// source_searches_cwd has no rubash shopt; its consumers (source.rs)
/// gate on __RUBASH_POSIX_MODE, written here for every posix flip so all
/// setter funnels (fast path, `shopt -o`, `local -` bitmap restore, CLI
/// startup) stay in sync.
fn apply_posix_mode_transition(
    env_vars: &mut crate::shell::var_table::VarTable,
    enabled: bool,
    prior: bool,
) {
    apply_posix_mode_walk(env_vars, enabled, prior);
    if enabled == prior {
        return;
    }
    // builtins/set.def:413-416: the OPTION side owns the variable
    // binding — enable binds POSIXLY_CORRECT="y", disable unbinds it.
    // The variable side (sv_strict_posix) never binds or unbinds; it
    // only re-derives the mode (sync_posix_mode_from_variable below).
    if enabled {
        env_vars.insert("POSIXLY_CORRECT".to_string(), "y".to_string());
    } else {
        env_vars.remove("POSIXLY_CORRECT");
    }
}

/// The state half of a posix flip, shared by both directions: the
/// __RUBASH_POSIX_MODE marker (+ its process-env mirror) and, on an
/// actual transition, the general.c:103-128 posix_initialize walk over
/// the derived shopt options. Never touches the POSIXLY_CORRECT
/// binding itself.
fn apply_posix_mode_walk(
    env_vars: &mut crate::shell::var_table::VarTable,
    enabled: bool,
    prior: bool,
) {
    env_vars.insert(
        "__RUBASH_POSIX_MODE".to_string(),
        if enabled { "1" } else { "0" }.to_string(),
    );
    // rubash#2588: keep the session-env view in the same write —
    // every other __RUBASH_* state key lives in both storages (the
    // funnel in Executor::set_env / local_helpers — the session's own
    // view, never the process environment since rubash#4205), and init
    // treats this key as mirrored (remove_session_env at construction).
    // The direct insert left the mirror stale after a script-side
    // `set -o posix` flip. (Host verification, 2026-11-02: the niu
    // host reads this key ONLY through the engine's variable store —
    // niubash-runtime shell.rs posix_mode_active via
    // executor().get_env and the parse gate via
    // session variables().resolved_value — never through the process
    // environment, so this is engine-side storage consistency, not a
    // host contract.)
    crate::executor::local_helpers::set_session_env(
        "__RUBASH_POSIX_MODE",
        if enabled { "1" } else { "0" },
    );
    if enabled == prior {
        return;
    }
    if enabled {
        for option in crate::shell::state::POSIX_DERIVED_OPTIONS {
            // general.c posix_initialize writes these directly, NOT via
            // toggle_shopts, so $BASHOPTS keeps its prior snapshot
            // (rubash#1055).
            crate::builtins::shopt::set_option_from_posix_walk(env_vars, option, true);
        }
    } else {
        // general.c:127: expand_aliases = interactive_shell. rubash models
        // the interactive default through __RUBASH_INTERACTIVE.
        let interactive_default =
            env_vars.get("__RUBASH_INTERACTIVE").map(String::as_str) == Some("1");
        crate::builtins::shopt::set_option_from_posix_walk(
            env_vars,
            "expand_aliases",
            interactive_default,
        );
        crate::builtins::shopt::set_option_from_posix_walk(env_vars, "shift_verbose", false);
    }
}

/// GNU variables.c:5820 (the special-variable table entry) +
/// 6257-6266 sv_strict_posix: ANY bind or unbind of POSIXLY_CORRECT
/// re-derives posixly_correct from the variable's isset-ness
/// (`posixly_correct = var && var_isset (var)` — an empty-but-set
/// value still counts), then runs posix_initialize + set_shellopts.
/// This is the variable -> mode direction; set_posix_mode
/// (set_shell_option above) is the mode -> variable direction, and
/// the two keep the invariant posix == isset(POSIXLY_CORRECT). The
/// variable's own value is NEVER written here: `POSIXLY_CORRECT=`
/// keeps its empty value (only `set -o posix` binds "y").
pub(crate) fn sync_posix_mode_from_variable(
    env_vars: &mut crate::shell::var_table::VarTable,
    variable_isset: bool,
) {
    let prior = env_vars.shell_option_enabled("posix");
    write_option_flag(env_vars, "posix", variable_isset);
    // set_shellopts (builtins/set.def:531): $SHELLOPTS re-derives from
    // the option flags, so `posix` enters/leaves it with the flip.
    rebind_shellopts(env_vars);
    apply_posix_mode_walk(env_vars, variable_isset, prior);
}
