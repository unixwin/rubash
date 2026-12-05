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
mod posix_sigspec_tests {
    use super::*;
    use crate::signals::table::{signal_number_from_spec, sigspec_accepted};

    /// Bash posix-mode notes item 58: the SIG-prefixed spelling is an invalid
    /// signal specification in POSIX mode; the default mode keeps accepting
    /// both spellings. Probed on the validator itself - a live `kill` would
    /// either usage-out on the missing pid operand or signal the test process.
    #[test]
    fn posix_rejects_sig_prefixed_specifications() {
        assert!(!sigspec_accepted("SIGKILL", true));
        assert!(!sigspec_accepted("SIGUSR1", true));
        assert!(sigspec_accepted("SIGKILL", false));
        assert!(sigspec_accepted("SIGUSR1", false));
    }

    /// Numbers and bare names stay valid signal specifications in POSIX mode.
    #[test]
    fn posix_still_accepts_numbers_and_bare_names() {
        assert!(sigspec_accepted("9", true));
        assert!(sigspec_accepted("KILL", true));
        assert!(sigspec_accepted("15", true));
        assert!(sigspec_accepted("TERM", false));
    }

    /// rubash#1386: `kill -l` name lookup folds case on the whole spec —
    /// the SIG prefix included — so mixed/lowercase prefixed spellings
    /// print their number like the uppercase ones.
    #[test]
    fn mixed_case_prefixed_names_translate() {
        for spec in ["SigTerm", "sigterm", "SIGTERM", "sIgTeRm", "Term", "term"] {
            assert_eq!(translate_signal(spec), Some("15"), "{spec}");
        }
        assert_eq!(translate_signal("sighup"), Some("1"));
        assert_eq!(translate_signal("SigHup"), Some("1"));
        // The SIGNALS table is cfg-gated per platform (USR1 is 10 on
        // Linux/Android/Windows but 30 on macOS/FreeBSD); the test must
        // follow the platform number, not hardcode the Linux one, and
        // must not reach for libc: the crate is a unix-only dependency
        // while this test module also compiles on Windows (the goldens
        // job runs cargo test --lib there).
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        let usr1 = "30";
        #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
        let usr1 = "10";
        assert_eq!(translate_signal("sigusr1"), Some(usr1));
    }

    /// rubash#1386: the EXIT pseudo-signal takes no SIG prefix in GNU
    /// (signal_names[0] is "EXIT", not "SIGEXIT") — bare EXIT folds case
    /// and translates to 0; every prefixed spelling is invalid.
    #[test]
    fn exit_takes_no_sig_prefix_in_translation() {
        for spec in ["EXIT", "Exit", "exit"] {
            assert_eq!(translate_signal(spec), Some("0"), "{spec}");
        }
        for spec in ["SIGEXIT", "SigExit", "sigexit"] {
            assert_eq!(translate_signal(spec), None, "{spec}");
        }
    }

    /// rubash#1385: the `-s`/`-n`/`-SPEC` decode folds case on the whole
    /// spec, so mixed/lowercase prefixed spellings resolve to the same
    /// signal number as the uppercase ones.
    #[test]
    fn mixed_case_prefixed_specs_decode() {
        for spec in ["SigTerm", "sigterm", "SIGTERM", "sIgTeRm", "Term", "term"] {
            assert!(sigspec_accepted(spec, false), "{spec}");
            assert_eq!(signal_number_from_spec(spec), Some(15), "{spec}");
        }
        assert_eq!(signal_number_from_spec("sighup"), Some(1));
        assert_eq!(signal_number_from_spec("SigHup"), Some(1));
        // Same platform-number note as mixed_case_prefixed_names_translate.
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        assert_eq!(signal_number_from_spec("sigusr1"), Some(30));
        #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
        assert_eq!(signal_number_from_spec("sigusr1"), Some(10));
    }

    /// rubash#1385: bare EXIT (any case) decodes to signal 0 in both
    /// modes — the old exact-`EXIT` compare let `kill -s Exit` fall
    /// through to the TERM default — and every SIG-prefixed EXIT
    /// spelling is NO_SIG.
    #[test]
    fn exit_decodes_to_zero_without_prefix() {
        for spec in ["EXIT", "Exit", "exit"] {
            assert_eq!(signal_number_from_spec(spec), Some(0), "{spec}");
            assert!(sigspec_accepted(spec, true), "{spec}");
        }
        for spec in ["SIGEXIT", "SigExit", "sigexit"] {
            assert_eq!(signal_number_from_spec(spec), None, "{spec}");
            assert!(!sigspec_accepted(spec, false), "{spec}");
        }
    }

    /// rubash#4205: the executor's tracked-job deliveries go through
    /// `kill_single_operand` instead of re-entering the builtin with
    /// synthesized argv; every face of that old call must be kept — the
    /// numeric spec's decode check, the signal-0 group probe arm, the
    /// pid operand check, and the kill_pid diagnostics. A pid past every
    /// live pid (2147483646) is the deterministic dead target on both
    /// platforms (ESRCH / OpenProcess ERROR_INVALID_PARAMETER).
    #[test]
    fn single_operand_matches_the_synthesized_builtin_call() {
        const DEAD: &str = "2147483646";
        let run = |operand: &str, signal: i32| {
            let mut stderr = Vec::new();
            let delivered =
                kill_single_operand(operand, signal, &mut stderr).expect("write to a Vec");
            let mut via_builtin = Vec::new();
            let status = execute_with_io(
                &[format!("-{signal}"), operand.to_string()],
                &mut std::io::sink(),
                &mut via_builtin,
            )
            .expect("write to a Vec");
            assert_eq!(
                delivered,
                status == 0,
                "{operand}/{signal}: verdict must match the builtin's status"
            );
            assert_eq!(
                stderr, via_builtin,
                "{operand}/{signal}: diagnostics must match the builtin's"
            );
            (delivered, String::from_utf8(stderr).expect("utf-8"))
        };
        // The signal-0 group probes and the current-group pid 0.
        assert_eq!(run("0", 0), (true, String::new()));
        assert_eq!(run("-1", 0), (true, String::new()));
        // A dead pid: kill_error's `(pid) - strerror`.
        let (delivered, text) = run(DEAD, 0);
        assert!(!delivered);
        assert!(
            text.ends_with(&format!("kill: ({DEAD}) - No such process\n")),
            "{text:?}"
        );
        // A trap pseudo-signal number is not a decodable spec here
        // (kill -66 is sh_invalidsig before any delivery).
        let (delivered, text) = run(DEAD, 66);
        assert!(!delivered);
        assert!(
            text.ends_with("kill: 66: invalid signal specification\n"),
            "{text:?}"
        );
        // Outside pid_t: sh_badpid.
        let (delivered, text) = run("99999999999", 15);
        assert!(!delivered);
        assert!(
            text.ends_with("kill: `99999999999': not a pid or valid job spec\n"),
            "{text:?}"
        );
    }

    /// POSIX mode drops DSIG_SIGPREFIX: prefixed spellings fold case for
    /// the rejection too, bare names still decode.
    #[test]
    fn posix_rejects_prefixed_specs_in_any_case() {
        assert!(!sigspec_accepted("sigterm", true));
        assert!(!sigspec_accepted("SigTerm", true));
        assert!(sigspec_accepted("term", true));
        assert!(sigspec_accepted("Term", true));
    }
}
