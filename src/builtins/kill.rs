//! kill module.
//!
//! GNU Bash source ownership:
// - builtins/kill.def
//!
//! The builtin's own face only: the option loop, the listing, and the
//! diagnostics. Signal resolution (`signals::table`: decode_signal,
//! valid_number, the pid operand check) and delivery
//! (`signals::delivery::kill_pid`, GNU jobs.c:3961) live in the shared
//! `crate::signals` runtime, which crate-internal callers address
//! directly (rubash#4205). The glob re-export below is kept only as the
//! historical public path (`rubash::builtins::kill::...`, e.g. the CLI's
//! `apply_async_child_entry_ignores`).

use crate::platform::Platform;
use crate::signals::delivery::{kill_pid, KillPidVerdict};
use crate::signals::table::{
    decode_signal_name_for_platform, decode_signal_spec_for_platform, parse_pid_operand,
    signal_name_for_platform, valid_number,
};
use std::io::{self, Write};

pub use crate::signals::*;

pub fn execute(args: &[String]) -> io::Result<i32> {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    execute_with_io(args, &mut stdout, &mut stderr)
}

pub fn execute_with_io<W, E>(args: &[String], stdout: &mut W, stderr: &mut E) -> io::Result<i32>
where
    W: Write,
    E: Write,
{
    execute_with_io_posix(args, stdout, stderr, false)
}

/// [`execute_with_io`] with the POSIX-mode flag. POSIX mode rejects signal
/// specifications bearing the `SIG` prefix (bash posix-mode notes, item 58:
/// `kill -s SIGKILL` and `kill -SIGKILL` report "invalid signal
/// specification" with status 1); the default mode keeps the historical
/// acceptance of both spellings.
pub fn execute_with_io_posix<W, E>(
    args: &[String],
    stdout: &mut W,
    stderr: &mut E,
    posix: bool,
) -> io::Result<i32>
where
    W: Write,
    E: Write,
{
    execute_with_io_posix_for_platform(args, stdout, stderr, posix, Platform::host())
}

/// [`execute_with_io_posix`] parameterized by runtime [`Platform`].
pub fn execute_with_io_posix_for_platform<W, E>(
    args: &[String],
    stdout: &mut W,
    stderr: &mut E,
    posix: bool,
    platform: Platform,
) -> io::Result<i32>
where
    W: Write,
    E: Write,
{
    if args.is_empty() {
        write_kill_usage(stderr)?;
        return Ok(2);
    }

    // GNU builtins/kill.def:104-168 kill_builtin: ONE option loop feeds
    // both the listing dispatch and the delivery loop. `-l`/`-L` only set
    // the listing flag, `-s`/`-n` (separate or attached) and a leading
    // `-sigspec` word decode a signal (an invalid spec is remembered, not
    // reported yet — with listing set it is never reported at all), `--`
    // ends the loop, and the first non-option word ends it too. After
    // the loop: listing -> display_signal_list(rest); else a NO_SIG spec
    // -> sh_invalidsig; else no operands -> builtin_usage (EX_USAGE).
    // The previous two-branch shape (a `-l`-first branch plus a delivery
    // loop) diverged on the whole option-soup class: `kill -l -s TERM`
    // listed nothing instead of the full list, `kill -s TERM -l` read
    // `-l` as a pid operand, and `kill -l --` reported `--` as a bad
    // sigspec (rubash#1399 family).
    let mut listing = false;
    let mut signal: Option<i32> = Some(15);
    let mut sigspec: &str = "TERM";
    // kill.def saw_signal: once any signal spec is seen (separate or
    // attached), a later `-word` is an operand (process group) rather
    // than another signal specification.
    let mut saw_signal = false;
    let mut index = 0;
    while let Some(value) = args.get(index).map(String::as_str) {
        if value == "-l" || value == "-L" {
            listing = true;
            index += 1;
            continue;
        }
        // kill.def:114-142: `-s`/`-n` take the next word; the spec may
        // also be attached (`-sNAME` with an alphabetic next char,
        // `-nNUM` with a digit). A trailing separate form with no next
        // word is sh_needarg ("option requires an argument", kill.def:
        // 130-131) and returns EXECUTION_FAILURE immediately — even in
        // listing mode (rubash#1399: `kill -l -s`).
        let spec_form: Option<(&str, usize)> = if value == "-s" || value == "-n" {
            match args.get(index + 1).map(String::as_str) {
                Some(spec) => Some((spec, 2)),
                None => {
                    writeln!(
                        stderr,
                        "{}kill: {value}: option requires an argument",
                        diagnostic_prefix()
                    )?;
                    return Ok(1);
                }
            }
        } else if let Some(spec) = value
            .strip_prefix("-s")
            .filter(|s| s.chars().next().is_some_and(|c| c.is_ascii_alphabetic()))
        {
            Some((spec, 1))
        } else if let Some(spec) = value
            .strip_prefix("-n")
            .filter(|s| s.chars().next().is_some_and(|c| c.is_ascii_digit()))
        {
            Some((spec, 1))
        } else {
            None
        };
        if let Some((spec, advance)) = spec_form {
            sigspec = spec;
            signal = decode_signal_spec_for_platform(spec, posix, platform);
            saw_signal = true;
            index += advance;
            continue;
        }
        if value == "--" {
            index += 1;
            break;
        }
        if value == "-?" {
            // kill.def ISOPTION(word, '?'): builtin_usage, EX_USAGE.
            write_kill_usage(stderr)?;
            return Ok(2);
        }
        if value.starts_with('-') && !saw_signal {
            // kill.def takes the signal spec as the word after exactly
            // one leading dash, so `--badflag` reports `-badflag` in the
            // diagnostic (rubash#1259) and a bare `-` decodes the empty
            // spec (invalid, per the GNU oracle).
            sigspec = value.strip_prefix('-').unwrap_or(value);
            signal = decode_signal_spec_for_platform(sigspec, posix, platform);
            saw_signal = true;
            index += 1;
            continue;
        }
        break;
    }
    let operands_start = index;

    if listing {
        return display_kill_list(&args[operands_start..], posix, platform, stdout, stderr);
    }

    let Some(signal) = signal else {
        // kill.def:171-175: sig == NO_SIG -> sh_invalidsig(sigspec).
        writeln!(
            stderr,
            "{}kill: {sigspec}: invalid signal specification",
            diagnostic_prefix()
        )?;
        return Ok(1);
    };

    if operands_start >= args.len() {
        write_kill_usage(stderr)?;
        return Ok(2);
    }

    // GNU kill.def:87-268: only real kill_pid attempts move the counters
    // — any_succeeded for a delivered signal, any_failed for a failed
    // delivery. sh_badpid/DUP_JOB diagnostics touch neither counter, so
    // `kill -0 pid badspec` still returns 0. The final status is
    // `any_succeeded ? 0 : 1` (posix: `any_failed == 0 ? 0 : 1`).
    let mut any_succeeded = false;
    let mut any_failed = false;
    for operand in &args[operands_start..] {
        if signal == 0 && matches!(operand.as_str(), "-1" | "0") {
            // Windows cannot address a Unix process group through
            // OpenProcess, but signal 0 is only an existence probe. These
            // group targets are valid Bash operands and do not require a
            // native termination call — GNU's kill(0|-1, 0) probe itself
            // succeeds, so they count as delivered.
            any_succeeded = true;
            continue;
        }

        let Some(pid) = parse_pid_operand(operand) else {
            // GNU builtins/common.c:236 sh_badpid: "`%s': not a pid or
            // valid job spec"
            writeln!(
                stderr,
                "{}kill: `{operand}': not a pid or valid job spec",
                diagnostic_prefix()
            )?;
            continue;
        };

        match report_kill_pid(pid, signal, sigspec, stderr)? {
            KillCounter::Succeeded => any_succeeded = true,
            KillCounter::Failed => any_failed = true,
            KillCounter::Untouched => {}
        }
    }

    Ok(if posix {
        i32::from(any_failed)
    } else {
        i32::from(!any_succeeded)
    })
}

/// The kill.def:87-268 counter one delivery attempt moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KillCounter {
    /// `any_succeeded++`.
    Succeeded,
    /// `any_failed++`.
    Failed,
    /// Neither (an operand with no delivery target on this platform).
    Untouched,
}

/// GNU kill.def:196-207: one jobs.c:3961 kill_pid attempt
/// (`signals::delivery::kill_pid`) and the diagnostic its failure
/// leaves — sh_invalidsig(sigspec) for EINVAL, kill_error's
/// `(pid) - <strerror>` for every other errno.
fn report_kill_pid<E>(
    pid: i32,
    signal: i32,
    sigspec: &str,
    stderr: &mut E,
) -> io::Result<KillCounter>
where
    E: Write,
{
    Ok(match kill_pid(pid, signal) {
        KillPidVerdict::Delivered => KillCounter::Succeeded,
        KillPidVerdict::Unaddressable => KillCounter::Untouched,
        KillPidVerdict::InvalidSignal => {
            writeln!(
                stderr,
                "{}kill: {sigspec}: invalid signal specification",
                diagnostic_prefix()
            )?;
            KillCounter::Failed
        }
        KillPidVerdict::Failed(message) => {
            writeln!(stderr, "{}kill: ({pid}) - {message}", diagnostic_prefix())?;
            KillCounter::Failed
        }
    })
}

/// `kill -<signal> <operand>` for one operand, through the builtin's own
/// decode, operand and diagnostic rules — the single delivery the
/// executor's tracked-job paths need (a job member of a walked pipeline,
/// a signed process-group operand, a tracked pid; executor
/// limit_builtins.rs). Those paths used to re-enter the whole builtin
/// with synthesized argv (`["-15", "1234"]`) to deliver a signal they had
/// already decoded; this is exactly that call's behavior without the
/// argv round trip (rubash#4205): the numeric spec's decode check
/// (kill.def:160 decode_signal -> sh_invalidsig), the signal-0 group
/// probe arm, the pid operand check (kill.def:192 valid_number) and the
/// kill_pid diagnostics, byte-identical. Returns whether the delivery
/// succeeded — the builtin's exit status 0 in its default mode.
pub(crate) fn kill_single_operand<E>(operand: &str, signal: i32, stderr: &mut E) -> io::Result<bool>
where
    E: Write,
{
    let sigspec = signal.to_string();
    let Some(signal) = decode_signal_spec_for_platform(&sigspec, false, Platform::host()) else {
        writeln!(
            stderr,
            "{}kill: {sigspec}: invalid signal specification",
            diagnostic_prefix()
        )?;
        return Ok(false);
    };
    if signal == 0 && matches!(operand, "-1" | "0") {
        return Ok(true);
    }
    let Some(pid) = parse_pid_operand(operand) else {
        writeln!(
            stderr,
            "{}kill: `{operand}': not a pid or valid job spec",
            diagnostic_prefix()
        )?;
        return Ok(false);
    };
    Ok(report_kill_pid(pid, signal, &sigspec, stderr)? == KillCounter::Succeeded)
}

fn write_kill_usage<E>(stderr: &mut E) -> io::Result<()>
where
    E: Write,
{
    // GNU builtins/common.c:128-135 builtin_usage: prints only
    // "this_command_name: usage: " + short_doc, WITHOUT the script/line
    // prolog from builtin_error_prolog.
    writeln!(
        stderr,
        "kill: usage: kill [-s sigspec | -n signum | -sigspec] pid | jobspec ... or kill -l [sigspec]"
    )
}

/// GNU builtins/common.c:747 display_signal_list over the words left
/// after kill's option loop: no words -> the full list (POSIX mode: the
/// one-line bare-names form, rubash#1054); a numeric word prints the
/// signal name (with the >128 exit-status adjustment; an in-range hole
/// prints nothing and keeps rc 0, rubash#230; 0 prints EXIT); a name
/// word prints its number via decode_signal; an undecodable word is
/// sh_invalidsig and the status becomes EXECUTION_FAILURE.
fn display_kill_list<W, E>(
    list: &[String],
    posix: bool,
    platform: Platform,
    stdout: &mut W,
    stderr: &mut E,
) -> io::Result<i32>
where
    W: Write,
    E: Write,
{
    if list.is_empty() {
        if posix {
            write_signal_list_posix(platform, stdout)?;
        } else {
            write_signal_list(platform, stdout)?;
        }
        return Ok(0);
    }
    let mut status = 0;
    for value in list {
        let value = value.as_str();
        if let Some(mut number) = valid_number(value) {
            if number > 128 {
                number -= 128;
            }
            if number == 0 {
                writeln!(stdout, "EXIT")?;
            } else if !(0..=64).contains(&number) {
                writeln!(
                    stderr,
                    "{}kill: {value}: invalid signal specification",
                    diagnostic_prefix()
                )?;
                status = 1;
            } else if let Some(translation) = signal_name_for_platform(platform, number as i32) {
                writeln!(stdout, "{translation}")?;
            }
            continue;
        }
        if let Some(translation) = decode_signal_name_for_platform(value, !posix, platform) {
            writeln!(stdout, "{translation}")?;
        } else {
            writeln!(
                stderr,
                "{}kill: {value}: invalid signal specification",
                diagnostic_prefix()
            )?;
            status = 1;
        }
    }
    Ok(status)
}

fn write_signal_list<W>(platform: Platform, stdout: &mut W) -> io::Result<()>
where
    W: Write,
{
    // GNU kill.def list_signals: 5 entries per line, tab-separated; the
    // final partial line still carries the tab separator before the closing
    // newline (captured from GNU 5.3.0 `kill -l` on the WSL baseline).
    let entries: Vec<_> = platform
        .signal_table()
        .iter()
        .filter(|entry| !entry.bare_name.is_empty())
        .collect();
    let total = entries.len();
    for (position, entry) in entries.iter().enumerate() {
        let position = position + 1;
        if position > 1 && (position - 1) % 5 == 0 {
            writeln!(stdout)?;
        } else if position > 1 {
            write!(stdout, "\t")?;
        }
        write!(stdout, "{:>2}) {}", entry.number, entry.sig_name)?;
        if position == total && position % 5 != 0 {
            write!(stdout, "\t")?;
        }
    }
    writeln!(stdout)?;
    Ok(())
}

/// POSIX-mode `kill -l` with no operand (rubash#1054): one line, bare
/// names in signal-number order, single-space separated.
fn write_signal_list_posix<W>(platform: Platform, stdout: &mut W) -> io::Result<()>
where
    W: Write,
{
    let names: Vec<&str> = platform
        .signal_table()
        .iter()
        .filter(|entry| !entry.bare_name.is_empty())
        .map(|entry| entry.bare_name)
        .collect();
    writeln!(stdout, "{}", names.join(" "))?;
    Ok(())
}

fn diagnostic_prefix() -> String {
    // The single argv[0] carrier chain (builtins::prefix,
    // rubash#2791): the old fallback's "rubash: " literal named
    // every renamed shell "rubash" whenever one arm was missing.
    crate::builtins::prefix::diagnostic_prefix(&crate::builtins::prefix::session_carrier)
}

#[cfg(test)]
#[path = "kill_tests.rs"]
mod posix_sigspec_tests;
