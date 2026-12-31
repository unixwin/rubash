//! Trap table storage, inherited-ignore tracking, and subshell reset helpers.

use super::{normalize_signal, TRAP_PREFIX, TRAP_RESET};
use crate::shell::var_table::VarTable;
use std::collections::HashMap;
use std::hash::BuildHasher;

mod orig_ignores;
mod reset_and_restore;

pub(in crate::builtins::trap) use orig_ignores::orig_ignored_signals;
#[cfg(test)]
pub(in crate::builtins::trap) use orig_ignores::{
    canonicalize_orig_ignored_signals, entry_ignored_key,
};
pub(crate) use orig_ignores::{
    is_hard_ignored, mark_startup_ignores, seed_startup_traps, transport_inherited_ignores,
};
pub(crate) use reset_and_restore::{
    clear_debug_trap, clear_error_trap, clear_return_trap, mark_inherited_signal_traps_reset,
    maybe_restore_debug_trap, maybe_restore_error_trap, maybe_restore_return_trap,
    reset_for_subshell, reset_for_subshell_child, reset_traps_for_background_wrapper,
};
use reset_and_restore::{reset_trap_signals, store_reset_traps, store_trap_list};
pub(in crate::builtins::trap) use reset_and_restore::{trap_key, trap_list};

pub(crate) fn take_exit_trap(env_vars: &mut VarTable) -> Option<String> {
    if reset_trap_signals(env_vars).contains("EXIT") {
        return None;
    }
    let action = env_vars.remove(&trap_key("EXIT"));
    let mut signals = trap_list(env_vars);
    signals.remove("EXIT");
    store_trap_list(env_vars, signals);
    action
}

/// Install signals whose ignored disposition crosses a GNU fork. GNU
/// reset_or_restore_signal_handlers (trap.c:1433-1452), reached through
/// restore_original_signals at subst.c:6426, resets caught traps but
/// leaves SIG_IGN entries ignored; unlike seed_startup_traps these are
/// runtime ignores, so they stay visible to `trap -p` and may be
/// re-trapped — no TRAP_ORIG_IGNORES hard-ignore entry.
pub(crate) fn install_fork_inherited_ignore(env_vars: &mut VarTable, signal: &str) {
    let Some(signal) = normalize_signal(signal) else {
        return;
    };
    let key = trap_key(&signal);
    if !env_vars.contains_key(&key) {
        env_vars.insert(key, String::new());
    }
    let mut signals = trap_list(env_vars);
    signals.insert(signal);
    store_trap_list(env_vars, signals);
}

pub(crate) fn get_trap_action<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    signal: &str,
) -> Option<String> {
    if reset_trap_signals(env_vars).contains(signal) {
        return None;
    }
    env_vars.get(&trap_key(signal)).cloned()
}

/// Borrowing, allocation-free form of the old `get_trap_action_fast`
/// for the
/// function-entry save triple (rubash#4324 C4): identical semantics —
/// the reset-list membership test is the same split-scan, and EMPTY
/// actions stay `Some("")` exactly like the cloning form. (Unlike
/// `active_trap_action_ref`, whose empty-means-unset filter serves the
/// per-firing dispatch and must NOT be applied to frame saves: a
/// `trap '' DEBUG` frame save is observable state.) The key lookup
/// goes through a stack buffer, the pattern `active_trap_action_ref`
/// already uses, so an untrapped signal — the hot case — allocates
/// nothing; callers clone only when an action exists.
pub(crate) fn get_trap_action_fast_ref<'a, S: BuildHasher>(
    env_vars: &'a HashMap<String, String, S>,
    signal: &str,
) -> Option<&'a str> {
    if env_vars
        .get(TRAP_RESET)
        .is_some_and(|value| value.split(':').any(|reset| reset == signal))
    {
        return None;
    }
    let mut key_buffer = [0u8; 32];
    let prefix = TRAP_PREFIX.as_bytes();
    if prefix.len() + signal.len() <= key_buffer.len() {
        key_buffer[..prefix.len()].copy_from_slice(prefix);
        key_buffer[prefix.len()..prefix.len() + signal.len()].copy_from_slice(signal.as_bytes());
        if let Ok(key) = std::str::from_utf8(&key_buffer[..prefix.len() + signal.len()]) {
            return env_vars.get(key).map(String::as_str);
        }
    }
    env_vars.get(&trap_key(signal)).map(String::as_str)
}

/// Borrowing, allocation-free `get_trap_action` for the per-firing trap
/// dispatches (rubash#375). GNU `_run_trap_internal` (trap.c:1154-1155)
/// reads `trap_list[sig]` — a pointer — and savestrings it once; it never
/// builds a container to decide whether the trap is live. `reset_trap_
/// signals` collects a BTreeSet per call and `trap_key` formats a String
/// per call; under a DEBUG trap that ran once per firing (~2300 firings
/// per bats gather, 70000+ in the probe loop). Semantics identical to
/// `get_trap_action`: reset-list signals read as unset, empty actions
/// read as unset.
pub(crate) fn active_trap_action_ref<'a, S: BuildHasher>(
    env_vars: &'a HashMap<String, String, S>,
    signal: &str,
) -> Option<&'a str> {
    if env_vars
        .get(TRAP_RESET)
        .is_some_and(|value| value.split(':').any(|reset| reset == signal))
    {
        return None;
    }
    let mut key_buffer = [0u8; 32];
    let prefix = TRAP_PREFIX.as_bytes();
    if prefix.len() + signal.len() > key_buffer.len() {
        return env_vars
            .get(&trap_key(signal))
            .map(String::as_str)
            .filter(|action| !action.is_empty());
    }
    key_buffer[..prefix.len()].copy_from_slice(prefix);
    key_buffer[prefix.len()..prefix.len() + signal.len()].copy_from_slice(signal.as_bytes());
    let key = std::str::from_utf8(&key_buffer[..prefix.len() + signal.len()]).ok()?;
    env_vars
        .get(key)
        .map(String::as_str)
        .filter(|action| !action.is_empty())
}

/// rubash#186: non-cloning `get_trap_action(...).is_some_and(|a| !a.is_empty())`
/// for the per-command hot path. get_trap_action builds a BTreeSet from the
/// reset list and clones the whole action string on every call; the ast_exec
/// preamble only needs the presence test, so share its exact semantics
/// (reset-list signals are absent; empty actions count as unset) without the
/// allocations.
pub(crate) fn has_active_trap_action<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    signal: &str,
    action_key: &str,
) -> bool {
    if env_vars
        .get(TRAP_RESET)
        .is_some_and(|value| value.split(':').any(|reset| reset == signal))
    {
        return false;
    }
    env_vars
        .get(action_key)
        .is_some_and(|action| !action.is_empty())
}

/// GNU trap.c set_signal for the special traps. `pub(crate)` for the
/// source builtin's entry-trap restore (source.def:216's
/// uw_maybe_set_debug_trap -> trap.c:737-743 trap_if_untrapped ->
/// set_signal).
pub(crate) fn set_trap(env_vars: &mut VarTable, signal: &str, action: &str) {
    // GNU trap.c set_signal: "A signal ignored on entry to the shell cannot
    // be trapped or reset, but no error is reported" (SIG_HARD_IGNORE).
    // Only real signals are hard-ignored; the EXIT/DEBUG/ERROR/RETURN
    // special traps are always settable (trap.c SPECIAL_TRAP branch runs
    // before the hard-ignore check).
    if is_hard_ignored(env_vars, signal) {
        return;
    }
    if signal == "EXIT" && !action.is_empty() {
        env_vars.terminating_signals.initialize();
    } else if signal.starts_with("SIG") {
        env_vars.terminating_signals.note_trap(signal, false);
    }
    env_vars.insert(trap_key(signal), action.to_string());
    let mut signals = trap_list(env_vars);
    signals.insert(signal.to_string());
    store_trap_list(env_vars, signals);
    // GNU set_signal re-arms a subshell-reset disposition: the new handler
    // is trapped, not reset, so it fires and stays listed.
    let mut reset = reset_trap_signals(env_vars);
    if reset.remove(signal) {
        store_reset_traps(env_vars, reset);
    }
}

/// GNU trap.c restore_default_signal for the special traps. `pub(crate)`
/// for the source builtin's entry-trap save (source.def:214-215).
pub(crate) fn remove_trap(env_vars: &mut VarTable, signal: &str) {
    if is_hard_ignored(env_vars, signal) {
        return;
    }
    if signal == "SIGQUIT" {
        // GNU builtins/trap.def:253-260 explicitly ignores a reverted QUIT.
        env_vars.terminating_signals.quit_ignored = true;
    } else if signal.starts_with("SIG") {
        let trapped = get_trap_action_fast_ref(env_vars, signal).is_some();
        env_vars.terminating_signals.note_trap(signal, trapped);
    }
    env_vars.remove(&trap_key(signal));
    let mut signals = trap_list(env_vars);
    signals.remove(signal);
    store_trap_list(env_vars, signals);
    let mut reset = reset_trap_signals(env_vars);
    if reset.remove(signal) {
        store_reset_traps(env_vars, reset);
    }
}
