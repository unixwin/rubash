use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::{self, Write};

use crate::executor::mark_env_name;

#[derive(Clone, Copy)]
struct ShellOption {
    name: &'static str,
}

const SHELL_OPTIONS: &[ShellOption] = &[
    ShellOption { name: "allexport" },
    ShellOption {
        name: "braceexpand",
    },
    ShellOption {
        name: "emacs",
        // Non-interactive Bash starts with both readline editing modes off.
        // The executor uses this same state for `bash -c`/script execution.
    },
    ShellOption { name: "errexit" },
    ShellOption { name: "errtrace" },
    ShellOption { name: "functrace" },
    ShellOption { name: "hashall" },
    ShellOption { name: "histexpand" },
    ShellOption {
        name: "history",
        // History is an interactive-shell feature and is off for scripts.
    },
    // GNU builtins/set.def:194-237 (o_options): `igncr` is a Cygwin-only
    // option and does not exist upstream.
    ShellOption { name: "ignoreeof" },
    ShellOption {
        name: "interactive-comments",
    },
    ShellOption { name: "keyword" },
    ShellOption { name: "monitor" },
    ShellOption { name: "noclobber" },
    ShellOption { name: "noexec" },
    ShellOption { name: "noglob" },
    ShellOption { name: "nolog" },
    ShellOption { name: "notify" },
    ShellOption { name: "nounset" },
    ShellOption { name: "onecmd" },
    ShellOption { name: "physical" },
    ShellOption { name: "pipefail" },
    ShellOption { name: "posix" },
    ShellOption { name: "privileged" },
    // GNU builtins/set.def:194-237 (o_options): `restricted` is not a
    // `set -o` option upstream — restriction is a separate shell flag set
    // by `set -r`/`bash -r` (flags.c change_flag) and never appears in the
    // o_options enumeration or SHELLOPTS.
    ShellOption { name: "verbose" },
    ShellOption { name: "vi" },
    ShellOption { name: "xtrace" },
];

// GNU prints `set -o` listings with MINUS_O_FORMAT "%-15s\t%s\n"
// (builtins/set.def:281) and `shopt -o` listings with OPTFMT "%-20s\t%s\n"
// (builtins/shopt.def:73) — the caller supplies the column width.
pub(crate) const SET_O_PRINT_WIDTH: usize = 15;
pub(crate) const SHOPT_O_PRINT_WIDTH: usize = 20;

pub(crate) fn print_shell_options<W, S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    recreate: bool,
    width: usize,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    for option in SHELL_OPTIONS.iter().map(|option| option.name) {
        let enabled = shell_option_enabled(env_vars, option);
        if recreate {
            writeln!(
                stdout,
                "set {}o {}",
                if enabled { "-" } else { "+" },
                option
            )?;
        } else {
            writeln!(
                stdout,
                "{:<width$}\t{}",
                option,
                if enabled { "on" } else { "off" },
                width = width
            )?;
        }
    }

    Ok(())
}

pub(crate) fn print_shell_options_by_state<W, S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    enabled_state: bool,
    recreate: bool,
    width: usize,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    for option in SHELL_OPTIONS.iter().map(|option| option.name) {
        if shell_option_enabled(env_vars, option) != enabled_state {
            continue;
        }
        if recreate {
            writeln!(
                stdout,
                "set {}o {}",
                if enabled_state { "-" } else { "+" },
                option
            )?;
        } else {
            writeln!(
                stdout,
                "{:<width$}\t{}",
                option,
                if enabled_state { "on" } else { "off" },
                width = width
            )?;
        }
    }
    Ok(())
}

pub(crate) fn print_shell_option<W, S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    name: &str,
    recreate: bool,
    width: usize,
    stdout: &mut W,
) -> io::Result<Option<()>>
where
    W: Write,
{
    if !is_shell_option(name) {
        return Ok(None);
    }
    let enabled = shell_option_enabled(env_vars, name);
    if recreate {
        writeln!(stdout, "set {}o {}", if enabled { "-" } else { "+" }, name)?;
    } else {
        writeln!(
            stdout,
            "{:<width$}\t{}",
            name,
            if enabled { "on" } else { "off" },
            width = width
        )?;
    }
    Ok(Some(()))
}

pub(crate) fn is_shell_option(name: &str) -> bool {
    SHELL_OPTIONS.iter().any(|option| option.name == name)
}

/// Flag-only shell options: owned by the single-letter `shell_flags[]`
/// table (GNU flags.c:168-204; the sole current instance is `restricted`
/// at flags.c:182 `{ 'r', &restricted }`) and armed through change_flag's
/// letter branch (`set -r`, the set builtin's `r` arm), but absent from
/// the `set -o` enumeration (GNU set.def:194-237 o_options[]) and from
/// SHELLOPTS — so [`is_shell_option`] rejects them by design. The state
/// view consults this predicate so a legal flag-only name resolves to
/// the same `set_shell_option` machinery instead of falling through both
/// families as unknown (rubash#2040).
pub(crate) fn is_flag_only_shell_option(name: &str) -> bool {
    matches!(name, "restricted")
}

// Consumed previously by the completion setopt action, which now carries its
// own GNU-aligned table (see builtins/complete.rs).
#[allow(dead_code)]
pub(crate) fn shell_option_names() -> impl Iterator<Item = &'static str> {
    SHELL_OPTIONS.iter().map(|option| option.name)
}

pub(crate) fn shell_option_enabled<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    name: &str,
) -> bool {
    // The option key (`__RUBASH_SETOPT_<name>` with `-` folded to `_`) is
    // short ASCII; build it in a stack buffer so the per-command/per-word
    // consults (is_brace_expand_enabled during word expansion, the
    // errexit/xtrace/noexec preambles) do not allocate a String per probe.
    // Same key bytes and same lookups as shell_option_key — names longer
    // than the buffer (none in SHELL_OPTIONS) fall back to it.
    const PREFIX: &str = "__RUBASH_SETOPT_";
    let mut buf = [0u8; 48];
    if PREFIX.len() + name.len() <= buf.len() {
        buf[..PREFIX.len()].copy_from_slice(PREFIX.as_bytes());
        let mut end = PREFIX.len();
        for &byte in name.as_bytes() {
            buf[end] = if byte == b'-' { b'_' } else { byte };
            end += 1;
        }
        if let Ok(key) = std::str::from_utf8(&buf[..end]) {
            return match env_vars.get(key) {
                Some(value) => value == "1",
                None => shell_option_default(name),
            };
        }
    }
    let key = shell_option_key(name);
    env_vars
        .get(&key)
        .map(|value| value == "1")
        .unwrap_or_else(|| shell_option_default(name))
}

/// Bit position of `name` in the cached option bitmap (rubash#3232):
/// `SHELL_OPTIONS` in declaration order, with the flag-only
/// `restricted` in the slot right after them. `None` for a name outside
/// the bitmap universe.
pub(crate) fn shell_option_bit(name: &str) -> Option<u32> {
    if name == "restricted" {
        return Some(SHELL_OPTIONS.len() as u32);
    }
    // A `match` on the name switches on length first, so a hit is a
    // couple of memcmps instead of a compare per table entry (the linear
    // scan was ~10% of a `for` loop, rubash#3232). The arms are the
    // SHELL_OPTIONS order; `shell_option_bit_matches_table_order` pins it.
    match name {
        "allexport" => Some(0),
        "braceexpand" => Some(1),
        "emacs" => Some(2),
        "errexit" => Some(3),
        "errtrace" => Some(4),
        "functrace" => Some(5),
        "hashall" => Some(6),
        "histexpand" => Some(7),
        "history" => Some(8),
        "ignoreeof" => Some(9),
        "interactive-comments" => Some(10),
        "keyword" => Some(11),
        "monitor" => Some(12),
        "noclobber" => Some(13),
        "noexec" => Some(14),
        "noglob" => Some(15),
        "nolog" => Some(16),
        "notify" => Some(17),
        "nounset" => Some(18),
        "onecmd" => Some(19),
        "physical" => Some(20),
        "pipefail" => Some(21),
        "posix" => Some(22),
        "privileged" => Some(23),
        "verbose" => Some(24),
        "vi" => Some(25),
        "xtrace" => Some(26),
        _ => None,
    }
}

/// The whole `set -o` option state as one bitmap (bit layout:
/// [`shell_option_bit`]), built by probing every option once through
/// [`shell_option_enabled`]. `VarTable` caches this against the SETOPT
/// write generation so the per-command option probes become one
/// integer read (rubash#3232 plan item 4).
pub(crate) fn shell_option_bitmap<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> u64 {
    let mut bitmap = 0u64;
    for (index, option) in SHELL_OPTIONS.iter().enumerate() {
        if shell_option_enabled(env_vars, option.name) {
            bitmap |= 1u64 << index;
        }
    }
    if shell_option_enabled(env_vars, "restricted") {
        bitmap |= 1u64 << SHELL_OPTIONS.len();
    }
    bitmap
}

fn shell_option_default(name: &str) -> bool {
    // Hot path: `shell_option_enabled` is consulted per command (verbose in
    // set_current_command, errexit/xtrace in the dispatch preambles) and per
    // expansion (nounset/braceexpand), and the option key is ABSENT from
    // env_vars whenever the option still holds its default, so this fallback
    // ran on every such probe. A linear scan of SHELL_OPTIONS with a `str`
    // compare per entry was the leaf cost (xtrace is the last of ~28 entries).
    // Match on the name instead: the compiler switches on length first, so a
    // hit is a couple of memcmps, and the arms are exactly the table above
    // (a name outside it is not a shell option — default off, same as before).
    match name {
        "allexport" | "emacs" | "errexit" | "errtrace" | "functrace" | "histexpand" | "history"
        | "ignoreeof" | "keyword" | "monitor" | "noclobber" | "noexec" | "noglob" | "nolog"
        | "notify" | "nounset" | "onecmd" | "physical" | "pipefail" | "posix" | "privileged"
        | "verbose" | "vi" | "xtrace" => false,
        "braceexpand" | "hashall" | "interactive-comments" => true,
        _ => false,
    }
}

pub(crate) fn shellopts_value<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> String {
    SHELL_OPTIONS
        .iter()
        .map(|option| option.name)
        .filter(|name| shellopts_includes_option(name))
        .filter(|name| shell_option_enabled(env_vars, name))
        .collect::<Vec<_>>()
        .join(":")
}

/// GNU variables.c:6205-6217 sv_ignoreeof direction: set only the option
/// flag (+ SHELLOPTS) without running the binary-option side effects —
/// used when the VARIABLE was assigned/unset rather than the option.
pub(crate) fn sync_shell_option_flag(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    enabled: bool,
) {
    env_vars.insert(
        shell_option_key(name),
        if enabled { "1" } else { "0" }.to_string(),
    );
    let shelopts = shellopts_value(env_vars);
    env_vars.insert("SHELLOPTS".to_string(), shelopts);
}

pub(crate) fn set_shell_option(
    env_vars: &mut crate::shell::var_table::VarTable,
    name: &str,
    enabled: bool,
) {
    // GNU builtins/set.def:403-418 set_posix_mode short-circuits no-op
    // flips before sv_strict_posix runs, so capture the prior state before
    // the key write below makes `posix` look already-flipped.
    let posix_prior = (name == "posix").then(|| shell_option_enabled(env_vars, "posix"));
    env_vars.insert(
        shell_option_key(name),
        if enabled { "1" } else { "0" }.to_string(),
    );
    // GNU builtins/set.def set_edit_mode (the shared setter for the
    // emacs/vi o_options): turning one editing mode ON turns the other
    // OFF — the two are never on together (rubash#1073). Turning one off
    // does not turn the other on.
    if enabled && matches!(name, "emacs" | "vi") {
        let other = if name == "emacs" { "vi" } else { "emacs" };
        env_vars.insert(shell_option_key(other), "0".to_string());
    }
    let shelopts = shellopts_value(env_vars);
    env_vars.insert("SHELLOPTS".to_string(), shelopts);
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
            mark_env_name(env_vars, super::READONLY_VARS, variable);
        }
    }
    // GNU builtins/shopt.def:617-627 (shopt_set_debug_mode):
    // error_trace_mode = function_trace_mode = debugging_mode. Turning
    // extdebug on enables functrace (and errtrace); turning it off clears
    // them, so a later \`set +T\` still stops DEBUG/RETURN inheritance into
    // functions even with extdebug active (dbg-support.tests sets extdebug
    // at line 19 and set +T at line 91).
    if name == "extdebug" {
        for option in ["functrace", "errtrace"] {
            env_vars.insert(
                shell_option_key(option),
                if enabled { "1" } else { "0" }.to_string(),
            );
        }
        let shelopts = shellopts_value(env_vars);
        env_vars.insert("SHELLOPTS".to_string(), shelopts);
    }
}

fn shell_option_key(name: &str) -> String {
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
    let prior = shell_option_enabled(env_vars, "posix");
    env_vars.insert(
        shell_option_key("posix"),
        if variable_isset { "1" } else { "0" }.to_string(),
    );
    // set_shellopts (builtins/set.def:531): $SHELLOPTS re-derives from
    // the option flags, so `posix` enters/leaves it with the flip.
    let shelopts = shellopts_value(env_vars);
    env_vars.insert("SHELLOPTS".to_string(), shelopts);
    apply_posix_mode_walk(env_vars, variable_isset, prior);
}

fn shellopts_includes_option(name: &str) -> bool {
    !matches!(name, "emacs" | "history" | "vi")
}

#[cfg(test)]
mod shell_option_bit_tests {
    use super::*;

    #[test]
    fn shell_option_bit_matches_table_order() {
        for (index, option) in SHELL_OPTIONS.iter().enumerate() {
            assert_eq!(shell_option_bit(option.name), Some(index as u32));
        }
        assert_eq!(
            shell_option_bit("restricted"),
            Some(SHELL_OPTIONS.len() as u32)
        );
        assert_eq!(shell_option_bit("not-an-option"), None);
    }
}
