//! trap module.
//!
//! GNU Bash source ownership:
//! - builtins/trap.def

use super::diagnostic::diagnostic_prefix;
use crate::platform::Platform;
use crate::shell::var_table::VarTable;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::{self, Write};

pub(crate) const TRAP_LIST: &str = "__RUBASH_TRAPS";
/// Action-key prefix for installed traps (`__RUBASH_TRAP_<SIGNAL>`).
/// `pub(crate)` for the arith-for counter fast driver's whitelist gate
/// (`compound_exec.rs`): the fast loop runs no commands, so any installed
/// action — including a reset-suppressed one, which the gate conservatively
/// treats as doubt — disqualifies and the slow loop runs instead.
pub(crate) const TRAP_PREFIX: &str = "__RUBASH_TRAP_";
/// Signals whose disposition was SIG_IGN when this shell started (trap.c
/// sigmodes SIG_HARD_IGNORE). They cannot be trapped or reset, and POSIX
/// reports no error when attempted (trap.c set_signal/ignore_signal).
pub(crate) const TRAP_ORIG_IGNORES: &str = "__RUBASH_TRAP_ORIG_IGN";
/// Signals whose dispositions were reset on subshell entry. GNU
/// reset_signal_handlers (trap.c:1480 -> reset_or_restore_signal_handlers:1433)
/// restores the original handler for trapped signals but deliberately does
/// not free trap_list strings, so `trap` in a subshell still lists the
/// parent's traps; the reset set records which entries may not fire.
/// `pub(crate)` alongside [`TRAP_PREFIX`] for the same fast-driver gate,
/// which skips exactly this metadata key (and [`TRAP_ORIG_IGNORES`]).
pub(crate) const TRAP_RESET: &str = "__RUBASH_TRAP_RESET";
/// Inherited DEBUG/ERR traps temporarily disarmed for the background
/// wrapper prelude (rubash#2982) and pending internal re-arm before the
/// user body runs. Consuming an entry here re-arms it without running
/// [`free_reset_trap_strings`], keeping inherited `trap -p` listings
/// intact until the user changes a trap.
pub(crate) const TRAP_BG_REARM: &str = "__RUBASH_TRAP_BG_REARM";
pub(crate) const EX_USAGE: i32 = 2;
/// GNU's internal EX_USAGE (builtins/common.h): what trap.def returns before
/// execute_cmd.c:4886-4888 converts it for `$?`. It exceeds EX_SHERRBASE,
/// which is exactly what the execute_trap wrapper's special_builtin_failed
/// gate keys on, so the POSIX reset-by-name usage failure surfaces THIS raw
/// status and the wrapper converts it back to the user-visible 2 in every
/// non-exiting mode.
const EX_USAGE_INTERNAL: i32 = 258;

pub fn execute(args: &[String]) -> io::Result<i32> {
    let mut env_vars = VarTable::default();
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    execute_with_io(args, &mut env_vars, &mut stdout, &mut stderr)
}

// The diagnostic prefix is the shared builtin_error prolog
// (`super::diagnostic::diagnostic_prefix`): GNU trap.def errors go
// through builtin_error -> error_prolog, which prefixes
// `./script: line N:` when running a script file (trap.tests line
// 118 baseline: `./trap.tests: line 118: trap: cannot specify both
// -p and -P`), and the shared builder names the frame's definition
// file (rubash#3035).

pub fn execute_with_io<W, E>(
    args: &[String],
    env_vars: &mut VarTable,
    stdout: &mut W,
    stderr: &mut E,
) -> io::Result<i32>
where
    W: Write,
    E: Write,
{
    execute_with_io_for_platform(args, env_vars, stdout, stderr, Platform::host())
}

/// [`execute_with_io`] parameterized by runtime [`Platform`].
pub fn execute_with_io_for_platform<W, E>(
    args: &[String],
    env_vars: &mut VarTable,
    stdout: &mut W,
    stderr: &mut E,
    platform: Platform,
) -> io::Result<i32>
where
    W: Write,
    E: Write,
{
    // TODO(builtins/trap.def/sig.c): Install real process signal handlers and
    // run EXIT/DEBUG/ERR/RETURN traps through Bash's unwind machinery. This
    // implements the shell-visible trap table and `trap -p` output.
    // GNU builtins/trap.def:114 internal_getopt(list, "lpP"): `--` ends option
    // scanning so a leading `--` makes a dash-prefixed handler (`trap -- -x INT`)
    // an action operand rather than an option.
    let mut index = 0;

    let mut list_signals = false;
    let mut print_trap_commands = false;
    let mut print_actions = false;
    while let Some(arg) = args.get(index) {
        if arg == "--" {
            index += 1;
            break;
        }
        if !arg.starts_with('-') || arg == "-" {
            break;
        }
        for option in arg[1..].chars() {
            match option {
                'l' => list_signals = true,
                'p' => print_trap_commands = true,
                'P' => print_actions = true,
                _ => {
                    let prefix = diagnostic_prefix(env_vars);
                    writeln!(stderr, "{prefix}trap: -{option}: invalid option")?;
                    print_usage(stderr)?;
                    return Ok(EX_USAGE);
                }
            }
        }
        index += 1;
    }

    if list_signals {
        print_signal_list(platform, stdout)?;
        return Ok(0);
    }

    if print_trap_commands && print_actions {
        let prefix = diagnostic_prefix(env_vars);
        writeln!(stderr, "{prefix}trap: cannot specify both -p and -P")?;
        return Ok(EX_USAGE);
    }

    if print_actions && index >= args.len() {
        let prefix = diagnostic_prefix(env_vars);
        writeln!(stderr, "{prefix}trap: -P requires at least one signal name")?;
        return Ok(EX_USAGE);
    }

    if index >= args.len() || print_trap_commands || print_actions {
        if args[index..].is_empty() {
            print_traps(
                env_vars,
                None,
                platform,
                stdout,
                print_actions,
                print_trap_commands,
            )?;
            return Ok(0);
        }
        // GNU builtins/trap.def:333 display_traps walks the operand list
        // one item at a time: a decodable signal is shown on the spot, an
        // undecodable one draws `sh_invalidsig` on the spot and processing
        // CONTINUES with the next operand; the result is EXECUTION_FAILURE
        // if any operand was invalid. Decoding the whole list up front
        // (normalized_signals) and returning early on `signals.invalid`
        // dropped every valid item (rubash#2638), and even without the
        // early return the diagnostics would all precede the listings
        // instead of interleaving in operand order — so the -p/-P face
        // walks the operands itself, printing each item where it stands.
        // print_traps keeps owning each item's rendering (POSIX
        // `trap -- - NAME` for untrapped selections, the DISP_ACTIONONLY
        // hard-ignore skip for -P), so a single-signal selection per
        // operand changes nothing about what an item prints.
        let prefix = diagnostic_prefix(env_vars);
        let mut invalid = false;
        for arg in &args[index..] {
            match normalize_signal_for_platform(arg, platform) {
                Some(signal) => {
                    print_traps(
                        env_vars,
                        Some(std::slice::from_ref(&signal)),
                        platform,
                        stdout,
                        print_actions,
                        print_trap_commands,
                    )?;
                }
                None => {
                    invalid = true;
                    writeln!(stderr, "{prefix}trap: {arg}: invalid signal specification")?;
                }
            }
        }
        return Ok(i32::from(invalid));
    }

    let action = args[index].as_str();
    index += 1;
    if index >= args.len() {
        // GNU builtins/trap.def lines 170-199: a single argument is either
        // a valid signal (REVERT), "-" (REVERT via else branch, but list->next
        // is NULL so builtin_usage + EX_USAGE), an all-digit string naming a
        // valid signal (first_signal REVERT, e.g. "trap 0" reverts EXIT), or
        // anything else. For anything else (empty string, non-signal name
        // like "zzz", all-digit invalid like "512"), the else branch advances
        // list to NULL, calls builtin_usage() and returns EX_USAGE.
        //   first_signal = *first_arg && all_digits && signal_object_p
        //   REVERT (non-posix) = *first_arg && (*first_arg != '-' || first_arg[1])
        //                         && signal_object_p && list->next == 0
        //   else: list = list->next; if list == 0: builtin_usage; return EX_USAGE
        // POSIX mode only takes the first_signal branch: the reset spec must
        // be all digits ("trap 15"), so `trap USR1` falls to the else branch
        // and returns EX_USAGE (bash posix-mode notes: use `trap -` to
        // reset). The EX_USAGE of a special builtin also exits the
        // non-interactive POSIX shell — the execute_trap wrapper marks
        // special_builtin_failed for that, so return GNU's RAW internal
        // status here (> EX_SHERRBASE is what execute_cmd.c:4886-4888 keys
        // the special-builtin failure on); the wrapper converts it back to
        // the user-visible 2 in every non-exiting mode.
        let digits_only = !action.is_empty() && action.bytes().all(|b| b.is_ascii_digit());
        if let Some(signal) = normalize_signal_for_platform(action, platform) {
            if !digits_only && crate::builtins::set::shell_option_enabled(env_vars, "posix") {
                print_usage(stderr)?;
                return Ok(EX_USAGE_INTERNAL);
            }
            free_reset_trap_strings(env_vars);
            remove_trap(env_vars, &signal);
            #[cfg(unix)]
            crate::signals::reconcile_kernel_trap_dispositions(env_vars);
            return Ok(0);
        }
        print_usage(stderr)?;
        return Ok(EX_USAGE);
    }

    // rubash#2982: the background wrapper emits `trap <action> DEBUG/ERR`
    // after its function prelude to re-arm inherited tracing hooks. That
    // internal re-arm must not consume the subshell's first-change cleanup,
    // so inherited trap listings survive until the user changes a trap.
    if action != "-" && action != "0" && args[index..].len() == 1 {
        if let Some(signal) = normalize_signal_for_platform(&args[index], platform) {
            if consume_bg_rearm_trap(env_vars, &signal) {
                set_trap(env_vars, &signal, action);
                return Ok(0);
            }
        }
    }

    // GNU builtins/trap.def trap_builtin: SUBSHELL_RESETTRAP is honoured
    // after the usage checks and before any signal is decoded.
    free_reset_trap_strings(env_vars);
    let signals = normalized_signals(&args[index..], env_vars, stderr)?;
    if action == "-" || action == "0" {
        for signal in signals.signals {
            remove_trap(env_vars, &signal);
            // rubash#2347: GNU trap_builtin's REVERT branch reinstalls
            // the fatal SIGINT handler even when SIGINT was ignored on
            // entry (builtins/trap.def:228-251, citing POSIX interp
            // 751) — the single exception to the hard-ignore no-op
            // remove_trap just applied. SIGQUIT is the opposite
            // hard-code (forced SIG_IGN, already matched) and TERM /
            // USR1 reverts on entry-ignored signals stay no-ops in both
            // shells, so this keys on SIGINT alone, and only when it is
            // actually entry-ignored (an ordinary reset already landed
            // through the reconcile below).
            if action == "-" && signal == "SIGINT" && is_hard_ignored(env_vars, "SIGINT") {
                #[cfg(unix)]
                crate::signals::revert_entry_ignored_sigint(
                    env_vars.get("__RUBASH_INTERACTIVE").map(String::as_str) == Some("1"),
                );
            }
        }
        // Bash treats the numeric zero action as clearing the EXIT trap too.
        if action == "0" {
            remove_trap(env_vars, "EXIT");
        }
        #[cfg(unix)]
        crate::signals::reconcile_kernel_trap_dispositions(env_vars);
        return Ok(i32::from(signals.invalid));
    }

    for signal in signals.signals {
        set_trap(env_vars, &signal, action);
    }
    // GNU trap.c trap_builtin installs/removes the kernel disposition
    // synchronously inside the builtin (sig.c:830 set_signal_handler for a
    // new action; restore_original_signal on reset). Keep the unix kernel
    // state in lockstep with the trap table (rubash#226): the very next
    // blocking command must see the new disposition.
    #[cfg(unix)]
    crate::signals::reconcile_kernel_trap_dispositions(env_vars);
    Ok(i32::from(signals.invalid))
}

pub fn list_first_signal_for_sed() -> &'static str {
    "SIGHUP"
}

struct NormalizedSignals {
    signals: Vec<String>,
    invalid: bool,
}

fn normalized_signals<E, S: BuildHasher>(
    args: &[String],
    env_vars: &HashMap<String, String, S>,
    stderr: &mut E,
) -> io::Result<NormalizedSignals>
where
    E: Write,
{
    let prefix = diagnostic_prefix(env_vars);
    let mut signals = Vec::new();
    let mut invalid = false;
    for arg in args {
        match normalize_signal(arg) {
            Some(signal) => signals.push(signal),
            None => {
                invalid = true;
                writeln!(stderr, "{prefix}trap: {arg}: invalid signal specification")?;
            }
        }
    }
    Ok(NormalizedSignals { signals, invalid })
}

fn print_usage<E>(stderr: &mut E) -> io::Result<()>
where
    E: Write,
{
    // GNU builtins/trap.def builtin_usage: "trap: usage: trap [-Plp] [[action] signal_spec ...]"
    writeln!(
        stderr,
        "trap: usage: trap [-Plp] [[action] signal_spec ...]"
    )
}

fn print_signal_list<W>(platform: Platform, stdout: &mut W) -> io::Result<()>
where
    W: Write,
{
    // GNU trap -l output is byte-identical to `kill -l` (Linux numbering,
    // 5 entries per line, tab-separated, trailing tab on the final partial
    // line). Slots 32/33 do not exist on Linux and are skipped.
    let numbered: Vec<(i32, &str)> = platform
        .signal_table()
        .iter()
        .filter(|entry| !entry.sig_name.is_empty())
        .map(|entry| (entry.number, entry.sig_name))
        .collect();
    let total = numbered.len();
    for (position, (number, signal)) in numbered.iter().enumerate() {
        let position = position + 1;
        if position > 1 && (position - 1) % 5 == 0 {
            writeln!(stdout)?;
        } else if position > 1 {
            write!(stdout, "\t")?;
        }
        write!(stdout, "{number:>2}) {signal}")?;
        if position == total && position % 5 != 0 {
            write!(stdout, "\t")?;
        }
    }
    writeln!(stdout)?;
    Ok(())
}

fn normalize_signal(signal: &str) -> Option<String> {
    normalize_signal_for_platform(signal, Platform::host())
}

fn normalize_signal_for_platform(signal: &str, platform: Platform) -> Option<String> {
    let signal = signal.to_ascii_uppercase();
    match signal.as_str() {
        "0" | "EXIT" => return Some("EXIT".to_string()),
        "DEBUG" => return Some("DEBUG".to_string()),
        "ERR" => return Some("ERR".to_string()),
        "RETURN" => return Some("RETURN".to_string()),
        _ => {}
    }

    let table = platform.signal_table();
    if let Ok(number) = signal.parse::<usize>() {
        return number.checked_sub(1).and_then(|index| {
            table.get(index).map(|entry| {
                // GNU trap.c keys a nameless (hole) slot by its number:
                // decode_signal has no name for Linux 32/33 (bionic
                // 32..40), yet the trap table holds those signals under
                // the bare number — `trap '' 32` lists back as
                // `trap -- '' 32`, and an entry-ignored hole (bionic
                // signal 38 in rubash#1124) lists the same way. Returning
                // the empty slot name here keyed every hole trap under
                // "", so listings dropped them and `-p 38` printed an
                // empty signal name.
                if entry.sig_name.is_empty() {
                    number.to_string()
                } else {
                    entry.sig_name.to_string()
                }
            })
        });
    }

    let name = signal.strip_prefix("SIG").unwrap_or(&signal);
    if name.is_empty() {
        return None;
    }
    table
        .iter()
        .find(|entry| !entry.bare_name.is_empty() && entry.bare_name == name)
        .map(|entry| entry.sig_name.to_string())
}

fn print_traps<W, S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    selected: Option<&[String]>,
    platform: Platform,
    stdout: &mut W,
    actions_only: bool,
    print_commands: bool,
) -> io::Result<()>
where
    W: Write,
{
    // GNU builtins/trap.def display_traps walks the trap table in signal
    // number order (trap.h: EXIT_TRAP == 0, real signals 1..NSIG-1, then
    // DEBUG_TRAP == NSIG, ERROR_TRAP == NSIG+1, RETURN_TRAP == NSIG+2), so
    // an unselected listing prints EXIT first, then every set signal trap in
    // numeric order, then DEBUG/ERROR/RETURN.
    let posix = crate::builtins::set::shell_option_enabled(env_vars, "posix");
    // POSIX mode `trap -p` with no signal operands lists EVERY signal
    // (trap.def display_traps under POSIX_MODE iterates the whole table,
    // printing `trap -- - NAME` for dispositions at SIG_DFL) — 68 lines
    // on this platform (rubash#1054). Bare `trap` keeps the trapped-only
    // listing in both modes.
    let list_all = posix && print_commands && selected.is_none();
    let orig_ignores = actions_only.then(|| orig_ignored_signals(env_vars));
    let mut show = |signal: &str| -> io::Result<()> {
        if let Some(action) = env_vars.get(&trap_key(signal)) {
            if let Some(orig_ignores) = &orig_ignores {
                // GNU display_traps DISP_ACTIONONLY: a signal that was
                // ignored when the shell started is skipped entirely; a
                // runtime ignore ("trap '' SIG") prints an empty line.
                if orig_ignores.iter().any(|ignored| ignored == signal) {
                    return Ok(());
                }
                writeln!(stdout, "{action}")?;
            } else {
                writeln!(
                    stdout,
                    "trap -- {} {}",
                    shell_quote(action),
                    display_signal_name(signal, posix)
                )?;
            }
        } else if posix && (selected.is_some() || list_all) {
            // GNU trap.def display_traps (POSIX_MODE): a signal with no
            // trap still lists as `trap -- - NAME` (bash posix-mode notes:
            // `trap -p` shows signals whose disposition is SIG_DFL, not
            // only trapped ones) — for explicitly selected signals and for
            // the whole-table `-p` listing (rubash#1054). The default
            // (non-posix) display never grows entries.
            writeln!(stdout, "trap -- - {}", display_signal_name(signal, posix))?;
        }
        Ok(())
    };

    if let Some(signals) = selected {
        return signals.iter().try_for_each(|signal| show(signal));
    }
    // GNU builtins/trap.def:333 display_traps visits each slot in order.
    // Decode our installed set once per listing, never once per slot.
    // POSIX -p also needs the default dispositions, even for an empty set.
    let installed = (!list_all).then(|| trap_list(env_vars));
    if installed.as_ref().is_some_and(|set| set.is_empty()) {
        return Ok(());
    }
    canonical_trap_order(platform)
        .filter(|signal| installed.as_ref().is_none_or(|set| set.contains(*signal)))
        .try_for_each(show)
}

/// The signal name `trap -p` prints for `signal`. POSIX mode strips the
/// `SIG` prefix (bash posix-mode notes: `trap` displays signal names
/// without the leading SIG); the default mode keeps the stored SIGx
/// spelling. EXIT/DEBUG/ERR/RETURN carry no prefix and pass through.
fn display_signal_name(signal: &str, posix: bool) -> &str {
    if posix {
        signal.strip_prefix("SIG").unwrap_or(signal)
    } else {
        signal
    }
}

/// Trap-table iteration order matching GNU trap.c display_traps: EXIT
/// (index 0), real signals in numeric order, then DEBUG, ERROR, RETURN
/// (rubash keys the ERR trap as "ERR").
fn canonical_trap_order(platform: Platform) -> impl Iterator<Item = &'static str> {
    std::iter::once("EXIT")
        .chain(platform.signal_table().iter().map(|entry| {
            // Slots 32/33 have no glibc name (sig_name holds ""); GNU's
            // whole-table listings print them as bare numbers
            // (`trap -- - 32`), so the order keeps them under their
            // signal number (rubash#1054).
            if entry.sig_name.is_empty() {
                entry.number_str
            } else {
                entry.sig_name
            }
        }))
        .chain(["DEBUG", "ERR", "RETURN"])
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

mod state;

pub(crate) use state::{
    active_trap_action_ref, clear_debug_trap, clear_error_trap, clear_return_trap,
    consume_bg_rearm_trap, free_reset_trap_strings, get_trap_action, get_trap_action_fast_ref,
    has_active_trap_action, install_fork_inherited_ignore, is_hard_ignored,
    mark_inherited_signal_traps_reset, mark_startup_ignores, maybe_restore_debug_trap,
    maybe_restore_error_trap, maybe_restore_return_trap, remove_trap, reset_for_subshell,
    reset_for_subshell_child, reset_traps_for_background_wrapper, seed_startup_traps, set_trap,
    take_exit_trap, transport_inherited_ignores,
};
#[cfg(test)]
use state::{canonicalize_orig_ignored_signals, entry_ignored_key};
use state::{orig_ignored_signals, trap_key, trap_list};

#[cfg(test)]
mod tests;
