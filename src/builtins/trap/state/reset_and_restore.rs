use super::set_trap;
use crate::builtins::trap::{TRAP_BG_REARM, TRAP_LIST, TRAP_PREFIX, TRAP_RESET};
use crate::shell::var_table::VarTable;
use std::collections::{BTreeSet, HashMap};
use std::hash::BuildHasher;

/// GNU execute_cmd.c uw_maybe_set_debug_trap: restore a saved DEBUG trap at
/// function exit only when the body did not set a new one.
pub(crate) fn maybe_restore_debug_trap(env_vars: &mut VarTable, action: String) {
    if env_vars.contains_key(&trap_key("DEBUG")) {
        return;
    }
    set_trap(env_vars, "DEBUG", &action);
}

/// GNU execute_cmd.c uw_maybe_set_error_trap: at function exit the saved ERR
/// action is restored only when the body did not set a new one.
pub(crate) fn maybe_restore_error_trap(env_vars: &mut VarTable, action: String) {
    if env_vars.contains_key(&trap_key("ERR")) {
        return;
    }
    set_trap(env_vars, "ERR", &action);
}

/// GNU execute_cmd.c restore_default_signal(ERROR_TRAP) at function entry
/// (execute_cmd.c:5279-5286): the inherited ERR trap is removed for the
/// function body unless error_trace_mode (set -E) makes functions inherit
/// it — so `trap -p ERR` inside the body reports nothing and the trap table
/// matches the effective (non-inherited) state.
pub(crate) fn clear_error_trap(env_vars: &mut VarTable) {
    env_vars.remove(&trap_key("ERR"));
    let mut signals = trap_list(env_vars);
    signals.remove("ERR");
    store_trap_list(env_vars, signals);
}

/// GNU execute_cmd.c:5291-5303 (execute_function): shell functions inherit
/// the RETURN trap only when function tracing is on globally (functrace) or
/// for the function itself (`declare -ft`, trace_p) — and never while the
/// DEBUG trap is executing (signal_in_progress (DEBUG_TRAP)). Otherwise the
/// inherited action is removed for the body (restore_default_signal), so
/// `trap -p RETURN` inside an untraced body reports nothing. A trap the
/// body installs is global (set_signal) and survives the call.
pub(crate) fn clear_return_trap(env_vars: &mut VarTable) {
    env_vars.remove(&trap_key("RETURN"));
    let mut signals = trap_list(env_vars);
    signals.remove("RETURN");
    store_trap_list(env_vars, signals);
}

/// GNU execute_cmd.c uw_maybe_set_return_trap (trap.c:786-789,
/// trap_if_untrapped): at function exit the saved RETURN action is restored
/// only when the body left the trap untrapped — a body install (or a body
/// `trap - RETURN` after an inherited... no: entry removal means a body
/// `trap - RETURN` is a no-op and the saved action comes back, GNU probe
/// v4) persists. Restoring only when unset is exactly trap_if_untrapped.
pub(crate) fn maybe_restore_return_trap(env_vars: &mut VarTable, action: String) {
    if env_vars.contains_key(&trap_key("RETURN")) {
        return;
    }
    set_trap(env_vars, "RETURN", &action);
}

/// GNU execute_cmd.c restore_default_signal(DEBUG_TRAP) at function entry:
/// remove the inherited DEBUG trap for the function body.
pub(crate) fn clear_debug_trap(env_vars: &mut VarTable) {
    env_vars.remove(&trap_key("DEBUG"));
    let mut signals = trap_list(env_vars);
    signals.remove("DEBUG");
    store_trap_list(env_vars, signals);
}

pub(in crate::builtins::trap) fn trap_key(signal: &str) -> String {
    format!("{TRAP_PREFIX}{signal}")
}

/// Reset caught signal traps when entering a subshell. GNU
/// reset_signal_handlers (trap.c:1480) restores the original handler for
/// trapped signals but does not free trap_list strings: `trap` in a subshell
/// still lists the parent's traps (`trap 'x' TERM; (trap)` prints the TERM
/// entry). Ignored dispositions (`trap ''`) stay ignored. Keep every table
/// entry and record the reset dispositions so get_trap_action/take_exit_trap
/// skip firing them while the listing still shows them.
pub(crate) fn reset_for_subshell(env_vars: &mut VarTable) {
    reset_for_subshell_inner(env_vars, false);
}

/// Reset caught signal traps when entering a forked `( )` / `f() ( )`
/// subshell child. Identical to [`reset_for_subshell`] except that the ERR
/// trap follows GNU's error_trace_mode (`set -E`) inheritance, the way
/// DEBUG/RETURN follow functrace: a subshell child keeps the parent's ERR
/// trap when `-E` is on, so `set -E; trap 'echo ERR' ERR; ( false )` fires
/// ERR for the inner `false` and again for the failing subshell command
/// (rubash#702). Command substitutions use this variant too: bash's `-E`
/// contract names them explicitly (rubash#1133). Pipeline elements are
/// subshells in GNU as well and use this variant since rubash#2482
/// (face b); the `read` builtin copy path keeps the unconditional
/// [`reset_for_subshell`] (no user commands run inside `read`).
pub(crate) fn reset_for_subshell_child(env_vars: &mut VarTable) {
    reset_for_subshell_inner(env_vars, true);
}

/// Background-wrapper respawn (rubash#2982): the `rubash -c` child
/// re-defines the parent's functions from a textual prelude, so its
/// function table is incomplete until the prelude has been evaluated —
/// and under functrace/errtrace reset_for_subshell_child leaves the
/// DEBUG and ERR traps live, so they can fire while handler functions
/// (or their callees) do not exist yet, and the failure cascades
/// through the ERR trap (whose handler is likewise undefined). GNU's
/// forked async child never has this window: execute_cmd.c:1576
/// execute_in_subshell copies the table whole, so the traps only ever
/// fire with every function defined. Force-reset DEBUG and ERR in the
/// transported table (the spawn site re-arms them after the prelude, so
/// the body still runs traced exactly as GNU's forked child).
/// In-process subshells are unaffected — they keep the shared
/// reset_for_subshell_child rule, and their table is complete from the
/// start. (The observed trap errors were downstream of the prelude
/// parse truncation, rubash#2982 defect C1, which left the table
/// partial when the trap fired before the body; this reset closes the
/// window as defense-in-depth for the textual respawn.)
pub(crate) fn reset_traps_for_background_wrapper(env_vars: &mut VarTable) {
    let mut rearm = BTreeSet::new();
    if crate::builtins::set::shell_option_enabled(env_vars, "functrace")
        && crate::builtins::trap::get_trap_action(env_vars, "DEBUG")
            .is_some_and(|action| !action.is_empty())
    {
        rearm.insert("DEBUG".to_string());
    }
    if crate::builtins::set::shell_option_enabled(env_vars, "errtrace")
        && crate::builtins::trap::get_trap_action(env_vars, "ERR")
            .is_some_and(|action| !action.is_empty())
    {
        rearm.insert("ERR".to_string());
    }
    let mut reset = reset_trap_signals(env_vars);
    reset.insert("DEBUG".to_string());
    reset.insert("ERR".to_string());
    store_reset_traps(env_vars, reset);
    store_bg_rearm_traps(env_vars, rearm);
}

pub(crate) fn consume_bg_rearm_trap(env_vars: &mut VarTable, signal: &str) -> bool {
    let mut pending = bg_rearm_trap_signals(env_vars);
    if !pending.remove(signal) {
        return false;
    }
    store_bg_rearm_traps(env_vars, pending);
    true
}

/// Record inherited caught signal traps as reset for the duration of
/// an in-place pipeline element (rubash#4445). The element runs on the
/// shared executor (`emulated_child_depth`), which never passed through
/// a subshell boundary, so without this bookkeeping the parent's live
/// actions are indistinguishable from ones the element installed
/// itself — disposition predicates such as
/// `fork_child_broken_pipe_dies` read `get_trap_action`, where GNU's
/// forked element starts from reset handlers (execute_cmd.c:1670 ->
/// trap.c:1480): inherited caught signals read as unset, while a
/// `set_trap` inside the element removes the reset marker and is
/// unambiguously local. Pseudo traps (DEBUG/RETURN/ERR/EXIT) are not
/// signal dispositions and keep the element's existing inheritance
/// rules, so they are not marked here. The caller snapshots the trap
/// family and restores it at the element's exit; the listing entries
/// themselves are untouched, matching reset_signal_handlers.
pub(crate) fn mark_inherited_signal_traps_reset(env_vars: &mut VarTable) {
    let mut reset = reset_trap_signals(env_vars);
    for signal in trap_list(env_vars) {
        if matches!(signal.as_str(), "DEBUG" | "RETURN" | "ERR" | "EXIT") {
            continue;
        }
        let key = trap_key(&signal);
        if env_vars.get(&key).is_some_and(|action| !action.is_empty()) {
            reset.insert(signal);
        }
    }
    store_reset_traps(env_vars, reset);
}

fn reset_for_subshell_inner(env_vars: &mut VarTable, inherit_errtrace: bool) {
    let mut reset = reset_trap_signals(env_vars);
    for signal in trap_list(env_vars) {
        // DEBUG and RETURN are tracing hooks, not OS signal dispositions;
        // functrace/extdebug controls their inheritance separately
        // (subshell setup -> trap.c:1588 reset_or_restore_signal_handlers:
        // a subshell keeps the DEBUG trap only when function_trace_mode is
        // set). Without functrace the inherited hook is reset here —
        // get_trap_action then reports it unset, so nothing fires, while
        // the listing still shows the entry. A trap ARMED INSIDE the
        // subshell re-arms the disposition (set_trap removes the reset
        // marker, GNU set_signal) and fires for the remaining subshell
        // commands (rubash#345: `echo "$(trap 'echo DC' DEBUG; echo x)"`
        // prints DC then x).
        if matches!(signal.as_str(), "DEBUG" | "RETURN") {
            if crate::builtins::set::shell_option_enabled(env_vars, "functrace") {
                continue;
            }
            if env_vars
                .get(&trap_key(&signal))
                .is_some_and(|action| !action.is_empty())
            {
                reset.insert(signal);
            }
            continue;
        }
        // ERR inherits under `set -E` exactly as DEBUG/RETURN inherit under
        // `set -T`: the child keeps the parent's ERR action live, so its
        // failing commands fire the trap. An ERR trap armed inside the
        // subshell re-arms through set_trap regardless (rubash#702).
        if signal == "ERR" && inherit_errtrace {
            if crate::builtins::set::shell_option_enabled(env_vars, "errtrace") {
                continue;
            }
            let key = trap_key(&signal);
            if env_vars.get(&key).is_some_and(|action| !action.is_empty()) {
                reset.insert(signal);
            }
            continue;
        }
        let key = trap_key(&signal);
        if env_vars.get(&key).is_some_and(|action| !action.is_empty()) {
            reset.insert(signal);
        }
    }
    store_reset_traps(env_vars, reset);
}

/// GNU trap.c free_trap_strings, which trap.def trap_builtin runs once,
/// before the first signal it sets or resets in a subshell: the inherited
/// entries that reset_signal_handlers only disarmed are now forgotten.
/// Ignored signals and still-armed DEBUG/ERR/RETURN traps are not in the
/// reset set, so they stay.
pub(crate) fn free_reset_trap_strings(env_vars: &mut VarTable) {
    let reset = reset_trap_signals(env_vars);
    if reset.is_empty() {
        return;
    }
    let mut signals = trap_list(env_vars);
    for signal in &reset {
        env_vars.remove(&trap_key(signal));
        signals.remove(signal);
    }
    store_trap_list(env_vars, signals);
    env_vars.remove(TRAP_RESET);
    env_vars.remove(TRAP_BG_REARM);
}

pub(super) fn reset_trap_signals<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> BTreeSet<String> {
    env_vars
        .get(TRAP_RESET)
        .map(|value| value.split(':').map(str::to_string).collect())
        .unwrap_or_default()
}

pub(super) fn store_reset_traps(env_vars: &mut VarTable, signals: BTreeSet<String>) {
    if signals.is_empty() {
        env_vars.remove(TRAP_RESET);
    } else {
        env_vars.insert(
            TRAP_RESET.to_string(),
            signals.into_iter().collect::<Vec<_>>().join(":"),
        );
    }
}

fn bg_rearm_trap_signals<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> BTreeSet<String> {
    env_vars
        .get(TRAP_BG_REARM)
        .map(|value| value.split(':').map(str::to_string).collect())
        .unwrap_or_default()
}

fn store_bg_rearm_traps(env_vars: &mut VarTable, signals: BTreeSet<String>) {
    if signals.is_empty() {
        env_vars.remove(TRAP_BG_REARM);
    } else {
        env_vars.insert(
            TRAP_BG_REARM.to_string(),
            signals.into_iter().collect::<Vec<_>>().join(":"),
        );
    }
}

pub(in crate::builtins::trap) fn trap_list<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> BTreeSet<String> {
    env_vars
        .get(TRAP_LIST)
        .map(|value| value.split(':').map(str::to_string).collect())
        .unwrap_or_default()
}

pub(super) fn store_trap_list(env_vars: &mut VarTable, signals: BTreeSet<String>) {
    if signals.is_empty() {
        env_vars.remove(TRAP_LIST);
    } else {
        env_vars.insert(
            TRAP_LIST.to_string(),
            signals.into_iter().collect::<Vec<_>>().join(":"),
        );
    }
}
