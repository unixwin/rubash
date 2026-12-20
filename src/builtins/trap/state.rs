//! Trap table storage, inherited-ignore tracking, and subshell reset helpers.

use super::{normalize_signal, TRAP_LIST, TRAP_ORIG_IGNORES, TRAP_PREFIX, TRAP_RESET};
use crate::platform::Platform;
use crate::shell::var_table::VarTable;
use std::collections::{BTreeSet, HashMap};
use std::hash::BuildHasher;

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
    env_vars.remove(&trap_key(signal));
    let mut signals = trap_list(env_vars);
    signals.remove(signal);
    store_trap_list(env_vars, signals);
    let mut reset = reset_trap_signals(env_vars);
    if reset.remove(signal) {
        store_reset_traps(env_vars, reset);
    }
}

pub(crate) fn is_hard_ignored<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    signal: &str,
) -> bool {
    // rubash#2588: GNU's pseudo-signal set is EXIT/DEBUG/ERR/RETURN
    // (signames.h:71-73) — "ERROR" is not a trap name (normalize_signal
    // never produces it; `trap ... ERROR` is rejected), so the arm
    // was dead on every call.
    if matches!(signal, "EXIT" | "DEBUG" | "ERR" | "RETURN") {
        return false;
    }
    orig_ignored_signals(env_vars)
        .iter()
        .any(|ignored| ignored == signal)
}

pub(super) fn orig_ignored_signals<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<String> {
    env_vars
        .get(TRAP_ORIG_IGNORES)
        .map(|value| {
            value
                .split(':')
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Value for the child process's TRAP_ORIG_IGNORES at a spawn boundary.
/// GNU's fork passes the parent's SIG_IGN dispositions through the kernel:
/// signals the parent ignores at runtime (empty trap actions) become
/// SIG_HARD_IGNORE in the child, alongside the parent's own inherited
/// ignores. Windows environment blocks cannot carry empty values (the
/// per-signal trap keys with "" actions are dropped), so the merged set is
/// transported in the single non-empty ORIG_IGN variable instead.
pub(crate) fn transport_inherited_ignores<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> String {
    let mut ignored: Vec<String> = trap_list(env_vars)
        .into_iter()
        .filter(|signal| {
            !matches!(signal.as_str(), "EXIT" | "DEBUG" | "ERR" | "RETURN")
                && env_vars
                    .get(&trap_key(signal))
                    .is_some_and(String::is_empty)
        })
        .collect();
    ignored.extend(orig_ignored_signals(env_vars));
    ignored.sort();
    ignored.dedup();
    ignored.join(":")
}

fn store_orig_ignored_signals(env_vars: &mut VarTable, mut signals: Vec<String>) {
    signals.sort();
    signals.dedup();
    if signals.is_empty() {
        env_vars.remove(TRAP_ORIG_IGNORES);
    } else {
        env_vars.insert(TRAP_ORIG_IGNORES.to_string(), signals.join(":"));
    }
}

/// Trap-table key for an entry-ignored signal number. Named slots key by
/// name; hole slots (no name in SIGNALS — Linux 32/33, bionic 32..40)
/// key by the bare number, exactly as normalize_signal keys a numeric
/// operand and canonical_trap_order lists them. Dropping holes here lost
/// the entry-ignored bionic signal 38 of rubash#1124: GNU lists it as
/// `trap -- '' 38`, rubash listed nothing.
pub(super) fn entry_ignored_key(number: i32) -> Option<String> {
    let entry = Platform::host()
        .signal_table()
        .get(number.checked_sub(1)? as usize)?;
    if entry.sig_name.is_empty() {
        Some(number.to_string())
    } else {
        Some(entry.sig_name.to_string())
    }
}

fn add_orig_ignored_signal(env_vars: &mut VarTable, signal: &str) {
    let mut signals = orig_ignored_signals(env_vars);
    if signals.iter().any(|ignored| ignored == signal) {
        return;
    }
    signals.push(signal.to_string());
    store_orig_ignored_signals(env_vars, signals);
}

/// Canonicalize the transported entry-ignore set (TRAP_ORIG_IGNORES) to
/// the trap table's number-derived keys, in place. GNU keeps the entry
/// dispositions as original_signals[] indexed by signal NUMBER
/// (trap.c:136-150) and decode_signal (trap.c:236) resolves every
/// operand spelling to that number; names are a display spelling only.
/// The transport's own writer emits this table's canonical names, but a
/// foreign parent may spell an entry any way the signal can be written:
/// a bare number — the ONLY spelling for a bionic hole, whose table has
/// no name to give (rubash#1124/#2193) — or a short name (`USR1` for
/// `SIGUSR1`). Consumption keyed on the raw spelling dropped those
/// entries onto a phantom key no lookup ever uses: the rebuild below
/// inserted `__RUBASH_TRAP_38` / `__RUBASH_TRAP_USR1` while every reader
/// (canonical_trap_order, normalized operands, is_hard_ignored) keys by
/// the canonical slot key. Map each entry through normalize_signal —
/// numeric payloads land on their slot, name payloads resolve through
/// SIGNALS to the same slot — and store the result back, so the rebuild,
/// the hard-ignore checks, and the child-boundary re-export all read one
/// canonical set (store_orig_ignored_signals sorts/dedups, so dual
/// spellings of one signal collapse). Entries naming no signal in this
/// platform's table, and the EXIT/DEBUG/ERR/RETURN pseudo-signals (never
/// transportable dispositions — the writer excludes them), are dropped:
/// they key no trap here.
pub(super) fn canonicalize_orig_ignored_signals(env_vars: &mut VarTable) {
    if !env_vars.contains_key(TRAP_ORIG_IGNORES) {
        return;
    }
    let canonical: Vec<String> = orig_ignored_signals(env_vars)
        .into_iter()
        .filter_map(|entry| normalize_signal(&entry))
        .filter(|key| !matches!(key.as_str(), "EXIT" | "DEBUG" | "ERR" | "RETURN"))
        .collect();
    store_orig_ignored_signals(env_vars, canonical);
}

/// Seed the traps a shell inherits from its environment at startup. WSL's
/// init leaves SIGRTMIN ignored for every child process, so the GNU 5.3.0
/// contract baseline lists "trap -- '' SIGRTMIN" in every shell; model that
/// inherited ignore here. Ignored-disposition traps carried in through the
/// environment (a parent shell's "trap '' SIG" reaching a fresh rubash
/// child) become hard-ignored for this shell, matching trap.c's
/// original_signals == SIG_IGN startup handling.
pub(crate) fn seed_startup_traps(env_vars: &mut VarTable) {
    // rubash#2193: the transported set is consumed here, at startup —
    // key it by signal number before the fold and the rebuild read it,
    // so a bare-number or short-name payload reconstructs the same
    // entry-ignore a full-name payload does.
    canonicalize_orig_ignored_signals(env_vars);
    // rubash#1124: fold this process's ENTRY dispositions into the
    // transported set before the rebuild below. GNU trap.c
    // initialize_traps snapshots original_signals[] at startup: a
    // signal ignored on entry (launcher/harness SIG_IGN, e.g. SIGUSR1,
    // SIGPIPE, SIGXFSZ, SIGRTMIN+4) is SIG_HARD_IGNORE — `trap -p`
    // lists it as `trap -- '' SIG` and set/reset are silent no-ops.
    // The env transports only cover rubash-to-rubash spawns; a foreign
    // parent's ignores are visible solely through the kernel probe.
    // Idempotent (orig list is sorted/deduped), so subshell executors
    // re-entering this constructor keep the same set.
    for number in crate::signals::entry_ignored_signal_numbers() {
        // rubash#1035 vs the golden trap-signal-matrix: an async child's
        // entry SIGINT/SIGQUIT ignore comes from the spawn site's
        // setup_async_signals, not from inheritance — it must NOT become
        // a hard ignore, or a compound background body's later `trap`
        // would be silently refused (the spawn site deliberately merges
        // ORIG_IGN only for exec-like bodies; compound bodies stay
        // trappable). Foreign entry ignores still fold to hard here, and
        // exec-like bodies still arrive hard via the ORIG_IGN transport.
        #[cfg(unix)]
        if crate::signals::async_child_entry()
            && (number == libc::SIGINT || number == libc::SIGQUIT)
        {
            continue;
        }
        if let Some(key) = entry_ignored_key(number) {
            add_orig_ignored_signal(env_vars, &key);
        }
    }
    // Rebuild the empty trap-table entries for ignores transported across a
    // process boundary (transport_inherited_ignores): the per-signal "" keys
    // cannot survive a Windows environment block, so the ORIG_IGN list is
    // the only record the child has. GNU's child displays these as
    // `trap -- '' SIG` and refuses to trap or reset them.
    for signal in orig_ignored_signals(env_vars) {
        if env_vars.get(&trap_key(&signal)).is_none() {
            env_vars.insert(trap_key(&signal), String::new());
            let mut signals = trap_list(env_vars);
            signals.insert(signal);
            store_trap_list(env_vars, signals);
        }
    }
    for entry in Platform::host().signal_table() {
        if entry.sig_name.is_empty() {
            continue;
        }
        let signal = entry.sig_name;
        let key = trap_key(signal);
        if env_vars.get(&key).is_some_and(String::is_empty) {
            let mut signals = trap_list(env_vars);
            signals.insert(signal.to_string());
            store_trap_list(env_vars, signals);
            add_orig_ignored_signal(env_vars, signal);
        }
    }
    // rubash#546 (cell 1): a fresh shell lists NOTHING for signals the
    // SHELL ignores on its own behalf. The old hard-seed here planted
    // `trap -- '' SIGRTMIN` in every fresh shell on the premise that WSL's
    // init leaves SIGRTMIN ignored for every child — a premise today's
    // GNU 5.3.0 oracle falsifies (`bash -c 'trap'` prints an empty table
    // across -c/-i/--norc/POSIXLY_CORRECT probes, 2026-10-12). GNU lists a
    // signal only when it was ignored BEFORE startup — an inherited SIG_IGN
    // disposition (probe: a parent `trap '' RTMIN` makes the child list
    // `trap -- '' SIGRTMIN`) — and that path is served by the
    // TRAP_ORIG_IGNORES / per-signal-"" transports above, not by a seed.
    //
    // Async-child tail (see the entry-fold skip above): GNU's async child
    // still LISTS `trap -- '' SIGINT` — the ignore is a real trap-table
    // entry with an empty action, just not a hard one. Seed those empty
    // entries here, AFTER the loop above that promotes empty entries to
    // ORIG_IGN, so they stay listed-but-trappable. A body that already
    // set a real action (or an exec-like body that arrived hard via the
    // transport) keeps its entry untouched.
    #[cfg(unix)]
    if crate::signals::async_child_entry() {
        for signal in ["INT", "QUIT"] {
            let key = trap_key(signal);
            if env_vars.get(&key).is_none() {
                env_vars.insert(key, String::new());
                let mut signals = trap_list(env_vars);
                signals.insert(signal.to_string());
                store_trap_list(env_vars, signals);
            }
        }
    }
}

/// A script executed through the same-shell ENOEXEC path runs in a fresh
/// shell context: every real signal the parent currently ignores becomes an
/// original ignore for the script (the fork child inherits the SIG_IGN
/// disposition, and trap.c re-derives SIG_HARD_IGNORE from it). Runtime
/// ignores of plain subshells stay mutable; only this shell-entry boundary
/// freezes them.
pub(crate) fn mark_startup_ignores(env_vars: &mut VarTable) {
    let ignored: Vec<String> = trap_list(env_vars)
        .into_iter()
        .filter(|signal| {
            !matches!(signal.as_str(), "EXIT" | "DEBUG" | "ERR" | "RETURN")
                && env_vars
                    .get(&trap_key(signal))
                    .is_some_and(String::is_empty)
        })
        .collect();
    for signal in ignored {
        add_orig_ignored_signal(env_vars, &signal);
    }
}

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

pub(super) fn trap_key(signal: &str) -> String {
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
    let mut reset = reset_trap_signals(env_vars);
    reset.insert("DEBUG".to_string());
    reset.insert("ERR".to_string());
    store_reset_traps(env_vars, reset);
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

fn reset_trap_signals<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> BTreeSet<String> {
    env_vars
        .get(TRAP_RESET)
        .map(|value| value.split(':').map(str::to_string).collect())
        .unwrap_or_default()
}

fn store_reset_traps(env_vars: &mut VarTable, signals: BTreeSet<String>) {
    if signals.is_empty() {
        env_vars.remove(TRAP_RESET);
    } else {
        env_vars.insert(
            TRAP_RESET.to_string(),
            signals.into_iter().collect::<Vec<_>>().join(":"),
        );
    }
}

pub(super) fn trap_list<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> BTreeSet<String> {
    env_vars
        .get(TRAP_LIST)
        .map(|value| value.split(':').map(str::to_string).collect())
        .unwrap_or_default()
}

fn store_trap_list(env_vars: &mut VarTable, signals: BTreeSet<String>) {
    if signals.is_empty() {
        env_vars.remove(TRAP_LIST);
    } else {
        env_vars.insert(
            TRAP_LIST.to_string(),
            signals.into_iter().collect::<Vec<_>>().join(":"),
        );
    }
}
