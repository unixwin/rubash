//! `stty` console-mode builtin (niubash#282).
//!
//! GNU bash runs stty as an external command; on Windows there is no
//! termios — the console mode API is the equivalent surface. This engine
//! builtin maps the mode operands TUI scripts actually use onto
//! GetConsoleMode/SetConsoleMode on stdin's console handle:
//!
//! - `raw`      — per-character unreflected input: LINE_INPUT, ECHO_INPUT
//!   and PROCESSED_INPUT cleared (GNU raw turns off icanon,
//!   echo and isig; PROCESSED_INPUT is the isig carrier).
//! - `-raw` / `cooked` / `sane` — the canonical set restored: PROCESSED,
//!   LINE and ECHO set, everything else untouched.
//! - `echo` / `-echo` — ECHO_INPUT bit. The console couples ECHO to LINE
//!   (SetConsoleMode rejects ECHO without LINE), so `echo` on
//!   a raw terminal also restores LINE — the closest honest
//!   mapping of `stty echo`.
//! - `icanon` / `-icanon` — LINE_INPUT; `isig` / `-isig` —
//!   PROCESSED_INPUT (the same carriers `raw`/`sane` use,
//!   matching the WinuxCmd applet's effective-setting set).
//! - `size`     — `rows cols` from the console screen buffer window.
//! - `cols` / `columns` / `rows` — the single geometry value (GNU query
//!   operands, served from the same screen-buffer query so the faces
//!   never disagree); followed by a number they are the window-size
//!   SETTING (`stty rows 40 cols 120`, GNU stty.c:1216-1234
//!   set_window_size): the console screen buffer is grown and the window
//!   resized so a following `stty size` reflects it.
//! - `speed`    — Windows: the nominal `38400` the bundled applet reports
//!   (the console has no baud rate; WinuxCmd #1430 family). Unix: the
//!   real cfgetospeed rate.
//! - a bare decimal operand is a baud setting (GNU stty.c:2178
//!   string_to_baud over the gnulib speed table): real
//!   cfsetispeed/cfsetospeed on Unix, accepted-and-ignored on Windows
//!   (the WinuxCmd model — validated for GNU compatibility so serial
//!   scripts do not break).
//! - `-a` / `--all`, and bare `stty` with no operands — the full
//!   human-readable dump in the WinuxCmd stty.cpp shape (owner-approved,
//!   real-console verified): GNU-default control characters (the console
//!   has no c_cc model), flag lines driven by the stdin console mode,
//!   real CONOUT$ geometry (the one substitution for the applet's
//!   hardcoded `rows 50; columns 120`). The Unix face fills the same
//!   line layout from real termios state.
//! - `-g` / `--save` — Unix: GNU gfmt (stty.c:2103 display_recoverable —
//!   `iflag:oflag:cflag:lflag` plus every c_cc word, lowercase hex).
//!   Windows, best-effort honest: one lowercase hex field holding the
//!   stdin console mode DWORD — the actual console state, NOT GNU's
//!   termios gfmt (there is no c_cc model to print), and there is no
//!   recover_mode reader on Windows, so `stty $(stty -g)` is not yet a
//!   restore face there.
//!
//! Parsing follows GNU main() (stty.c:1287): the option tokens `-a`/`-g`
//! (long forms `--all`/`--save`) are extracted from any position before
//! `--`, settings apply left to right, the two output styles are
//! mutually exclusive (stty.c:1379) and refuse setting operands
//! (stty.c:1385) with the GNU wording, and the operand list is validated
//! by a checking pass BEFORE the terminal is touched (stty.c:1392
//! apply_settings(checking=true)) — so `stty bogus < /dev/null` reports
//! the operand while `stty rows 40 < /dev/null` and `stty -a <
//! /dev/null` reach the ioctl diagnostic (probed byte-for-byte on WSL
//! GNU coreutils stty 9.11, LC_ALL=C).
//!
//! Documented divergences: the dump layout is the WinuxCmd subset (fixed
//! line breaks, no dynamic width wrapping, GNU-default c_cc values on
//! Windows, the `sane -icanon` summary line) rather than GNU
//! display_all's wrapped full tables — bare `stty` prints that dump too,
//! where GNU prints the changed-from-sane format; bare `rows`/`cols` are
//! queries here (GNU demands an argument); `-F`/`--file` has no face;
//! `ispeed`/`ospeed`/`min`/`time`/`line`/control-character operands and
//! the gfmt restore (`stty $(stty -g)`) are not admitted (invalid
//! argument) on either face; diagnostics keep the established one-error
//! wording, with GNU's `Try 'stty --help'` hint after invalid argument
//! and no hint after invalid integer (both probed). On macOS the baud
//! table stops at 38400: Darwin's libc provides no B57600+ constants,
//! so higher bare-decimal rates are invalid arguments there; the
//! Linux-only termios names with no Darwin counterpart (`swtch`,
//! `iuclc`, `olcuc`) are omitted from the dump there, and `line`
//! prints 0 (Darwin termios has no c_line field).
//!
//! The mode persists on the console handle after the builtin returns, so a
//! menu script's `stty raw -echo` stays in force for every later `read` —
//! and the read builtin's own mode guards save/restore AROUND it, so they
//! never clobber the script's chosen mode (niubash#280's per-read guards
//! capture the mode at read entry).
//!
//! On Unix the same operand set maps onto termios on stdin (`raw` clears
//! ICANON/ECHO/ISIG; `cooked`/`sane`/`-raw` restore them), `size`
//! reports `rows cols` via TIOCGWINSZ, and `rows N`/`cols N` store
//! through TIOCSWINSZ (GNU coreutils stty behavior).

use crate::builtins::uname::IdentityToolOutput;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

/// GNU diagnostics, byte-for-byte as coreutils 9.11 emits them under
/// LC_ALL=C on a non-terminal stdin (probed on WSL):
/// - error(): `stty: 'standard input': Inappropriate ioctl for device`
/// - error()+usage(): `invalid argument 'X'` plus the `Try` hint
/// - xnumtoumax(): `invalid integer argument: 'X'` with no hint
/// - the two option-style refusals (stty.c:1379-1388), the first with
///   its embedded newline before `mutually exclusive`.
const ENOTTY_DIAGNOSTIC: &str = "stty: 'standard input': Inappropriate ioctl for device\n";
const TRY_HELP_HINT: &str = "Try 'stty --help' for more information.\n";

fn invalid_argument_diagnostic(token: &str) -> String {
    format!("stty: invalid argument '{token}'\n{TRY_HELP_HINT}")
}

fn invalid_integer_diagnostic(token: &str) -> String {
    format!("stty: invalid integer argument: '{token}'\n")
}

fn diagnostic_output(message: &str) -> IdentityToolOutput {
    IdentityToolOutput {
        status: 1,
        stdout: Vec::new(),
        stderr: message.as_bytes().to_vec(),
    }
}

fn enotty_output() -> IdentityToolOutput {
    diagnostic_output(ENOTTY_DIAGNOSTIC)
}

/// One recognized-or-rejected setting operand, after the option tokens
/// have been extracted (GNU stty.c:1101 apply_settings walks the same
/// grammar; the window-size setting keeps its value token unparsed until
/// the apply pass, exactly where GNU runs integer_arg — stty.c:1220
/// `if (checking) continue;` skips it, so a bad value still reaches the
/// ioctl diagnostic first on a non-terminal).
#[derive(Clone)]
enum Setting {
    Raw,
    Cooked,
    Sane,
    Echo(bool),
    Icanon(bool),
    Isig(bool),
    Size,
    Speed,
    /// `rows`/`cols`/`columns`. None = the bare query form rubash serves
    /// (a documented extension; GNU demands a value). Some(token) = the
    /// GNU window-size setting; the token is parsed at apply time.
    Rows(Option<String>),
    Cols(Option<String>),
    /// Bare decimal operand naming a gnulib speed-table baud.
    // Unix-only consumer: set_baud_unix applies the rate through termios.
    #[cfg_attr(not(unix), allow(dead_code))]
    Baud(u32),
    /// No checking rule admits this token; reported verbatim by the
    /// checking pass (stty.c:1274).
    Invalid(String),
}

/// An invocation after option extraction: the two output-style flags plus
/// the settings, in order.
struct Invocation {
    all: bool,
    save: bool,
    settings: Vec<Setting>,
}

/// Parse `args` the way GNU main() does (stty.c:1287): a first getopt
/// sweep extracts `-a`/`-g` (long `--all`/`--save`) from ANY position,
/// clearing them out so the settings pass never sees them (stty.c:1374);
/// after `--` nothing is an option. The remaining tokens are settings,
/// left to right; a `rows`/`cols`/`columns` token consumes the next
/// token as its value unconditionally (stty.c:1105 check_argument).
fn parse_invocation(args: &[String]) -> Invocation {
    let mut all = false;
    let mut save = false;
    let mut end_of_options = false;
    let mut rest: Vec<&String> = Vec::new();
    for arg in args {
        if end_of_options {
            rest.push(arg);
            continue;
        }
        match arg.as_str() {
            "--" => end_of_options = true,
            "-a" | "--all" => all = true,
            "-g" | "--save" => save = true,
            _ => rest.push(arg),
        }
    }
    let mut settings = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let arg = rest[i].as_str();
        match arg {
            "raw" => settings.push(Setting::Raw),
            "-raw" | "cooked" => settings.push(Setting::Cooked),
            "sane" => settings.push(Setting::Sane),
            "echo" => settings.push(Setting::Echo(true)),
            "-echo" => settings.push(Setting::Echo(false)),
            "icanon" => settings.push(Setting::Icanon(true)),
            "-icanon" => settings.push(Setting::Icanon(false)),
            "isig" => settings.push(Setting::Isig(true)),
            "-isig" => settings.push(Setting::Isig(false)),
            "size" => settings.push(Setting::Size),
            "speed" => settings.push(Setting::Speed),
            "rows" | "cols" | "columns" => {
                let value = rest.get(i + 1).map(|s| (*s).clone());
                if value.is_some() {
                    i += 1;
                }
                if arg == "rows" {
                    settings.push(Setting::Rows(value));
                } else {
                    settings.push(Setting::Cols(value));
                }
            }
            other => match baud_value(other) {
                Some(baud) => settings.push(Setting::Baud(baud)),
                None => settings.push(Setting::Invalid(other.to_string())),
            },
        }
        i += 1;
    }
    Invocation {
        all,
        save,
        settings,
    }
}

/// GNU string_to_baud (stty.c:2178) over the gnulib speed table; `134.5`
/// maps to B134 exactly as the table does.
fn baud_value(token: &str) -> Option<u32> {
    Some(match token {
        "0" => 0,
        "50" => 50,
        "75" => 75,
        "110" => 110,
        "134" | "134.5" => 134,
        "150" => 150,
        "200" => 200,
        "300" => 300,
        "600" => 600,
        "1200" => 1200,
        "1800" => 1800,
        "2400" => 2400,
        "4800" => 4800,
        "9600" => 9600,
        "19200" => 19200,
        "38400" => 38400,
        "57600" => 57600,
        "115200" => 115200,
        "230400" => 230400,
        "460800" => 460800,
        "500000" => 500000,
        "576000" => 576000,
        "921600" => 921600,
        "1000000" => 1000000,
        "1152000" => 1152000,
        "1500000" => 1500000,
        "2000000" => 2000000,
        "2500000" => 2500000,
        "3000000" => 3000000,
        "3500000" => 3500000,
        "4000000" => 4000000,
        _ => return None,
    })
}

/// GNU integer_arg (stty.c:2326 xnumtoumax, base 0, max INT_MAX): leading
/// whitespace and `+` allowed, `0x` hex / leading-`0` octal / decimal,
/// negatives and overflow rejected — `stty: invalid integer argument`.
fn integer_arg(token: &str) -> Option<u32> {
    let token = token.trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    let unsigned = match token.strip_prefix('-') {
        Some(_) => return None,
        None => token.strip_prefix('+').unwrap_or(token),
    };
    if unsigned.is_empty() {
        return None;
    }
    let (digits, radix) = if let Some(hex) = unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0X"))
    {
        (hex, 16)
    } else if unsigned.len() > 1 && unsigned.starts_with('0') {
        (&unsigned[1..], 8)
    } else {
        (unsigned, 10)
    };
    if digits.is_empty() || !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    let value = u64::from_str_radix(digits, radix).ok()?;
    if value > i32::MAX as u64 {
        return None;
    }
    Some(value as u32)
}

/// stty(1). Options and settings may appear in any order; the first
/// failure (bad operand, bad value, or a non-terminal stdin) stops with
/// status 1.
pub fn execute_stty(args: &[String]) -> IdentityToolOutput {
    let invocation = parse_invocation(args);
    // GNU stty.c:1379: the output styles are mutually exclusive.
    if invocation.all && invocation.save {
        return diagnostic_output(
            "stty: the options for verbose and stty-readable output styles are\nmutually exclusive\n",
        );
    }
    // GNU stty.c:1385: an output style refuses setting operands.
    if (invocation.all || invocation.save) && !invocation.settings.is_empty() {
        return diagnostic_output("stty: when specifying an output style, modes may not be set\n");
    }
    // GNU stty.c:1392: the checking pass validates every operand BEFORE
    // the terminal is touched, so an unknown operand is reported even
    // when stdin is a pipe while a well-formed one falls through to the
    // ioctl diagnostic.
    for setting in &invocation.settings {
        if let Setting::Invalid(token) = setting {
            return diagnostic_output(&invalid_argument_diagnostic(token));
        }
    }
    #[cfg(windows)]
    {
        windows::stty_windows(&invocation)
    }
    #[cfg(unix)]
    {
        unix::stty_unix(&invocation)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = invocation;
        IdentityToolOutput {
            status: 0,
            stdout: Vec::new(),
            stderr: Vec::new(),
        }
    }
}
