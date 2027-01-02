//! Shopt option mutation and state persistence helpers.

use super::{
    bashopts_from_bits, bashopts_value, canonical_shopt_name, compat, compatibility_level,
    default_state, first_set_compat_level, is_compat_flag, level_for_flag, state_bits, support,
    CHECKHASH, DEFAULT_COMPAT_LEVEL, SHOPT_OPTIONS, SHOPT_STATE, SOURCEPATH, XPG_ECHO,
};
use crate::executor::markers::{DATA_DOLLAR, DATA_DOLLAR_STR};
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::sync::atomic::Ordering;

// GNU builtins/shopt.def:750 set_restricted_shell has a fork-inherited
// static. Keep it in the shell's journaled table, separate from both the
// visible shopt bit and the live restriction used for enforcement.
const SAVED_RESTRICTED: &str = "__RUBASH_SHOPT_RESTRICTED_SAVED";

/// GNU shell.c:682 main assigns the invocation value directly, after
/// BASHOPTS initialization. Only an explicit -O/+O (run_shopt_alist at
/// shell.c:576) has already called the setter and updated the snapshot.
pub(crate) fn initialize_restricted_shell(
    env_vars: &mut crate::shell::var_table::VarTable,
    restricted: bool,
    by_name: bool,
    explicit: bool,
) {
    // shell.c:1258 shell_is_restricted is always true for rbash, even
    // while the live flag is clear during startup.
    if explicit || by_name {
        env_vars.insert(
            SAVED_RESTRICTED.into(),
            if restricted { "1" } else { "0" }.into(),
        );
    }
    if restricted || explicit {
        let _ = set_option_inner(env_vars, "restricted_shell", restricted, explicit);
    }
}

pub(crate) fn set_option(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    enabled: bool,
) -> Option<String> {
    // Both -s and -u restore the first write's shell_is_restricted
    // result. Reads, unrelated shopt writes and runtime set -r never
    // initialize this saved value.
    let enabled = if name == "restricted_shell" {
        let live = env_vars.shell_option_enabled("restricted");
        env_vars
            .entry(SAVED_RESTRICTED.into())
            .or_insert_with(|| if live { "1" } else { "0" }.into())
            == "1"
    } else {
        enabled
    };
    set_option_inner(env_vars, name, enabled, true)
}

/// GNU general.c:103-128 posix_initialize writes the posix_vars C
/// variables directly; it does NOT go through shopt.def toggle_shopts,
/// so a posix-mode flip never rebinds $BASHOPTS (rubash#1055: runtime
/// `set -o posix` leaves $BASHOPTS at its startup/shopt-builtin snapshot
/// even though `shopt` queries show the flipped values). The posix walk
/// in builtins/set/options.rs therefore sets its options through this
/// entry, which skips the set_bashopts rebind at the bottom.
pub(crate) fn set_option_from_posix_walk(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    enabled: bool,
) -> Option<String> {
    set_option_inner(env_vars, name, enabled, false)
}

fn set_option_inner(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    enabled: bool,
    rebind_bashopts: bool,
) -> Option<String> {
    crate::executor::loop_plan::bump_armed_epoch();
    // rubash#131: keep the parse-time extglob gate in step with the runtime
    // shopt (GNU builtins/shopt.def updates extglob_flag; reset_parser
    // parse.y:3502 propagates it into the parser's extended_glob). Later
    // in-process parses (`eval`, ${THIS_SH} scripts) then see the same
    // value GNU's parser would.
    if name == "extglob" {
        crate::lexer::set_parse_extended_glob(enabled);
        // rubash#1093: record the line whose execution enabled extglob so
        // the executor can tell a runtime flip on an EARLIER line (GNU's
        // read-execute cadence parses later lines with the gate on) from
        // a same-line `shopt -s extglob; case ...` unit (GNU parses the
        // whole line first and rejects the pattern).
        if enabled {
            let line = env_vars
                .get("__RUBASH_CURRENT_LINE")
                .cloned()
                .unwrap_or_else(|| "0".to_string());
            env_vars.insert("__RUBASH_EXTGLOB_ENABLED_LINE".to_string(), line);
        } else {
            env_vars.remove("__RUBASH_EXTGLOB_ENABLED_LINE");
        }
    }
    match name {
        "xpg_echo" => XPG_ECHO.store(enabled, Ordering::Relaxed),
        "sourcepath" => SOURCEPATH.store(enabled, Ordering::Relaxed),
        "checkhash" => {
            CHECKHASH.store(enabled, Ordering::Relaxed);
            // G-03: route through the mirror funnel so the write is
            // journaled to the running executor's lineage.
            if enabled {
                crate::executor::local_helpers::set_session_env("__RUBASH_SHOPT_CHECKHASH", "1");
            } else {
                crate::executor::local_helpers::unset_session_env("__RUBASH_SHOPT_CHECKHASH");
            }
        }
        // GNU builtins/shopt.def:617-627 (shopt_set_debug_mode):
        // error_trace_mode = function_trace_mode = debugging_mode, so turning
        // extdebug on also enables the functrace and errtrace flags, and
        // turning it off clears them (a later `set +T` then stops
        // DEBUG/RETURN inheritance even with extdebug active,
        // dbg-support.tests:19 vs :91).
        "extdebug" => {
            for option in ["functrace", "errtrace"] {
                crate::builtins::set::set_shell_option(env_vars, option, enabled);
            }
        }
        _ => {}
    }

    // The expand-once pair shares one flag (canonical_shopt_name); the
    // alias name never persists in the state set so both names always
    // report the same value.
    let name = canonical_shopt_name(name);

    // GNU `builtins/shopt.def:654-708 set_compatibility_level()`: compatNN
    // flags are mutually exclusive and rebind BASH_COMPAT — a plain state
    // insert would leave siblings on and the level stale (rubash#1107).
    // Returns the bind-hook diagnostic for the caller to emit (a readonly
    // BASH_COMPAT refuses the rebind but the flag is still set, and the
    // status stays 0 — verified oracle).
    if is_compat_flag(name) {
        return apply_shopt_compat_change(env_vars, name, enabled);
    }

    let (bits, complete) = state_bits(env_vars);
    if let (true, Some(bit), Some(alias)) = (
        complete,
        support::shopt_bit(name),
        support::shopt_bit("assoc_expand_once"),
    ) {
        let mask = 1u64 << bit;
        let bits = bits & !(1u64 << alias);
        let updated = if enabled { bits | mask } else { bits & !mask };
        store_option_bits(env_vars, updated, rebind_bashopts);
    } else {
        // Keep the general set path for names outside the table.
        let mut state = state(env_vars);
        state.remove("assoc_expand_once");
        if enabled {
            state.insert(name.to_string());
        } else {
            state.remove(name);
        }
        store_state(env_vars, state, rebind_bashopts);
    }
    None
}

/// Keep each mirror write, even on a redundant operand: the VarTable write
/// is observable and a preceding POSIX walk can leave BASHOPTS out of date.
/// The sorted table gives the same byte order as serialize_state.
fn store_option_bits(
    env_vars: &mut crate::shell::var_table::VarTable,
    bits: u64,
    rebind_bashopts: bool,
) {
    if bits == support::default_state_bits() {
        env_vars.remove(SHOPT_STATE);
    } else {
        let value = env_vars
            .entry(SHOPT_STATE.to_string())
            .or_insert_with(|| String::with_capacity(320));
        value.clear();
        let mut remaining = bits;
        while remaining != 0 {
            let index = remaining.trailing_zeros() as usize;
            if !value.is_empty() {
                value.push(DATA_DOLLAR);
            }
            value.push_str(SHOPT_OPTIONS[index]);
            remaining &= remaining - 1;
        }
    }
    if rebind_bashopts {
        let value = bashopts_from_bits(bits);
        env_vars.insert("BASHOPTS".to_string(), value);
    }
}

/// GNU `builtins/shopt.def:654-708 set_compatibility_level()`: setting a
/// compat flag clears every sibling and rebinds `BASH_COMPAT` to the flag's
/// level; unsetting falls back through the remaining flags in priority
/// order, keeps a flag-less 45..52 level (`oldval > 44 && level < default`
/// — e.g. `BASH_COMPAT=51; shopt -u compat44` stays at 51), else restores
/// the default and rebinds `BASH_COMPAT` to it (even when unsetting an
/// already-off flag, verified oracle).
fn apply_shopt_compat_change(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    enabled: bool,
) -> Option<String> {
    // `oldval` predates the toggle (`shopt.def:661` — toggle_shopts already
    // flipped the C int before the set-func runs).
    let old_level = compatibility_level(env_vars);
    let mut current = state(env_vars);
    if enabled {
        for (flag, _) in compat::COMPAT_FLAGS {
            current.remove(*flag);
        }
        current.insert(name.to_string());
    } else {
        current.remove(name);
    }
    store_state(env_vars, current, true);
    // GNU `shopt.def:675-693` priority chain over what remains.
    let new_level = if enabled {
        level_for_flag(name).unwrap_or(DEFAULT_COMPAT_LEVEL)
    } else {
        first_set_compat_level(env_vars).unwrap_or({
            if old_level > 44 && old_level < DEFAULT_COMPAT_LEVEL {
                old_level
            } else {
                DEFAULT_COMPAT_LEVEL
            }
        })
    };
    // GNU bind_variable refuses a readonly BASH_COMPAT (sh_readonly): the
    // rebind is skipped but the flag change above stands and the status
    // stays 0 (toggle_shopts ignores the set-func return; verified oracle
    // reports `BASH_COMPAT: readonly variable` with rc 0 and the flag on).
    if env_vars.is_marked(crate::executor::types::READONLY_VARS, "BASH_COMPAT") {
        return Some("BASH_COMPAT: readonly variable".to_string());
    }
    env_vars.insert("BASH_COMPAT".to_string(), new_level.to_string());
    None
}

pub(super) fn state<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> HashSet<String> {
    let Some(value) = env_vars.get(SHOPT_STATE) else {
        return default_state();
    };
    value
        .split(DATA_DOLLAR)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

/// Persist a mutated shopt state: normalize back to ABSENT when it equals
/// the defaults (perf: keeps every option_enabled lookup on the
/// allocation-free static path — a single redundant startup write used to
/// flip ALL lookups to the serialized split-scan, ~1us per simple
/// command), then rebind BASHOPTS (GNU shopt.def toggle_shopts ->
/// set_bashopts, so an exported BASHOPTS carries live state to child
/// shells — invocation1.sub:28-31).
pub(super) fn store_state(
    env_vars: &mut crate::shell::var_table::VarTable,
    state: HashSet<String>,
    rebind_bashopts: bool,
) {
    // Normalization (perf): a state equal to the defaults is stored as
    // ABSENT, keeping every option_enabled lookup on the allocation-free
    // static path (state_contains's None arm). A single redundant startup
    // write — e.g. a host pinning expand_aliases off — used to flip ALL
    // lookups to the serialized split-scan for the whole session, a
    // measured ~1us per simple command. Reads treat absent as default, so
    // nothing observable changes (same shopt -p/BASHOPTS rendering).
    if is_default_state(&state) {
        env_vars.remove(SHOPT_STATE);
    } else {
        env_vars.insert(SHOPT_STATE.to_string(), serialize_state(&state));
    }
    // GNU shopt.def toggle_shopts -> set_bashopts: every shopt change
    // rebinds the BASHOPTS variable, so an export of BASHOPTS carries the
    // live state to child shells (invocation1.sub:28-31). The posix walk
    // (set_option_from_posix_walk) is the one caller that must not
    // rebind: GNU posix_initialize bypasses toggle_shopts (rubash#1055).
    if rebind_bashopts {
        let bashopts = bashopts_value(env_vars);
        env_vars.insert("BASHOPTS".to_string(), bashopts);
    }
}

/// `state == default_state()` without materializing the default set
/// (13 String allocations + hashing per shopt change): two sets are equal
/// when they have the same size and one is contained in the other.
pub(super) fn is_default_state(state: &HashSet<String>) -> bool {
    state.len() == support::default_state_len()
        && state
            .iter()
            .all(|name| support::default_state_contains(name))
}

pub(super) fn serialize_state(state: &HashSet<String>) -> String {
    let mut names: Vec<&str> = state.iter().map(String::as_str).collect();
    names.sort();
    names.join(DATA_DOLLAR_STR)
}
