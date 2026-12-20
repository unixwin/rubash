use super::*;

// ---------------------------------------------------------------------
// Unix termios face
// ---------------------------------------------------------------------

#[cfg(unix)]
pub(super) fn stty_unix(invocation: &Invocation) -> IdentityToolOutput {
    let mut out = IdentityToolOutput {
        status: 0,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    // GNU coreutils stty behavior (not bash source): a non-terminal
    // standard input fails every operand form, including bare `stty` and
    // `stty size`, with this diagnostic and status 1. isatty(0) is the
    // probe; no ioctl is needed for the diagnostic itself.
    if unsafe { libc::isatty(0) } != 1 {
        return enotty_output();
    }

    // Display faces (GNU main stty.c:1413: -a, -g and the bare
    // invocation all display; our bare face shows the -a dump, where GNU
    // shows the changed-from-sane format — documented above).
    if invocation.save {
        return match display_recoverable_unix(&mut out.stdout) {
            Ok(()) => out,
            Err(()) => enotty_output(),
        };
    }
    if invocation.all || invocation.settings.is_empty() {
        return match display_all_unix(&mut out.stdout) {
            Ok(()) => out,
            Err(()) => enotty_output(),
        };
    }

    for setting in &invocation.settings {
        let outcome = match setting {
            Setting::Raw => set_termios_lflag_bits(!(libc::ICANON | libc::ECHO | libc::ISIG)),
            Setting::Cooked | Setting::Sane => {
                set_termios_lflag_bits_add(libc::ICANON | libc::ECHO | libc::ISIG)
            }
            Setting::Echo(true) => set_termios_lflag_bits_add(libc::ECHO),
            Setting::Echo(false) => set_termios_lflag_bits(!libc::ECHO),
            Setting::Icanon(true) => set_termios_lflag_bits_add(libc::ICANON),
            Setting::Icanon(false) => set_termios_lflag_bits(!libc::ICANON),
            Setting::Isig(true) => set_termios_lflag_bits_add(libc::ISIG),
            Setting::Isig(false) => set_termios_lflag_bits(!libc::ISIG),
            Setting::Size => stty_size_unix(&mut out.stdout),
            Setting::Speed => stty_speed_unix(&mut out.stdout),
            Setting::Rows(None) => stty_dimension_unix(&mut out.stdout, true),
            Setting::Cols(None) => stty_dimension_unix(&mut out.stdout, false),
            Setting::Rows(Some(token)) => match integer_arg(token) {
                Some(rows) => set_window_size_unix(Some(rows), None),
                None => return diagnostic_output(&invalid_integer_diagnostic(token)),
            },
            Setting::Cols(Some(token)) => match integer_arg(token) {
                Some(cols) => set_window_size_unix(None, Some(cols)),
                None => return diagnostic_output(&invalid_integer_diagnostic(token)),
            },
            Setting::Baud(value) => set_baud_unix(*value),
            Setting::Invalid(_) => Ok(()), // unreachable: checking pass ran
        };
        if outcome.is_err() {
            return enotty_output();
        }
    }
    out
}

#[cfg(unix)]
fn current_termios() -> Result<libc::termios, ()> {
    let mut term: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(0, &mut term) } != 0 {
        return Err(());
    }
    Ok(term)
}

#[cfg(unix)]
fn set_termios_lflag_bits(keep_mask: libc::tcflag_t) -> Result<(), ()> {
    let mut term = current_termios()?;
    term.c_lflag &= keep_mask;
    if unsafe { libc::tcsetattr(0, libc::TCSANOW, &term) } != 0 {
        return Err(());
    }
    Ok(())
}

#[cfg(unix)]
fn set_termios_lflag_bits_add(set_mask: libc::tcflag_t) -> Result<(), ()> {
    let mut term = current_termios()?;
    term.c_lflag |= set_mask;
    if unsafe { libc::tcsetattr(0, libc::TCSANOW, &term) } != 0 {
        return Err(());
    }
    Ok(())
}

/// GNU set_speed (stty.c:1717) for the bare-decimal baud setting: real
/// cfsetispeed/cfsetospeed over the termios on stdin.
#[cfg(unix)]
fn set_baud_unix(value: u32) -> Result<(), ()> {
    let baud = baud_to_const(value)?;
    let mut term = current_termios()?;
    if unsafe { libc::cfsetispeed(&mut term, baud) } != 0
        || unsafe { libc::cfsetospeed(&mut term, baud) } != 0
    {
        return Err(());
    }
    if unsafe { libc::tcsetattr(0, libc::TCSANOW, &term) } != 0 {
        return Err(());
    }
    Ok(())
}

/// Map a numeric baud to the Bxxx speed_t constant (the gnulib speed
/// table's right-hand column).
#[cfg(unix)]
fn baud_to_const(value: u32) -> Result<libc::speed_t, ()> {
    match value {
        0 => Ok(libc::B0),
        50 => Ok(libc::B50),
        75 => Ok(libc::B75),
        110 => Ok(libc::B110),
        134 => Ok(libc::B134),
        150 => Ok(libc::B150),
        200 => Ok(libc::B200),
        300 => Ok(libc::B300),
        600 => Ok(libc::B600),
        1200 => Ok(libc::B1200),
        1800 => Ok(libc::B1800),
        2400 => Ok(libc::B2400),
        4800 => Ok(libc::B4800),
        9600 => Ok(libc::B9600),
        19200 => Ok(libc::B19200),
        38400 => Ok(libc::B38400),
        // The extended Bxxx constants (B57600 and up) exist in the
        // Linux/Android libc only — Darwin's libc stops at B38400, so
        // higher bare-decimal rates are invalid arguments there
        // (documented divergence, module header).
        #[cfg(any(target_os = "linux", target_os = "android"))]
        57600 => Ok(libc::B57600),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        115200 => Ok(libc::B115200),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        230400 => Ok(libc::B230400),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        460800 => Ok(libc::B460800),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        500000 => Ok(libc::B500000),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        576000 => Ok(libc::B576000),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        921600 => Ok(libc::B921600),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        1000000 => Ok(libc::B1000000),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        1152000 => Ok(libc::B1152000),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        1500000 => Ok(libc::B1500000),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        2000000 => Ok(libc::B2000000),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        2500000 => Ok(libc::B2500000),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        3000000 => Ok(libc::B3000000),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        3500000 => Ok(libc::B3500000),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        4000000 => Ok(libc::B4000000),
        _ => Err(()),
    }
}

/// Decode a cfget[io]speed constant back to the numeric baud
/// (GNU baud_to_value): on Linux the Bxxx constants are the encoded
/// speed_t values, so the reverse table is the same list.
#[cfg(unix)]
fn baud_from_const(baud: libc::speed_t) -> Option<u32> {
    Some(match baud {
        libc::B0 => 0,
        libc::B50 => 50,
        libc::B75 => 75,
        libc::B110 => 110,
        libc::B134 => 134,
        libc::B150 => 150,
        libc::B200 => 200,
        libc::B300 => 300,
        libc::B600 => 600,
        libc::B1200 => 1200,
        libc::B1800 => 1800,
        libc::B2400 => 2400,
        libc::B4800 => 4800,
        libc::B9600 => 9600,
        libc::B19200 => 19200,
        libc::B38400 => 38400,
        // Extended constants: Linux/Android libc only (see baud_to_const).
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B57600 => 57600,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B115200 => 115200,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B230400 => 230400,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B460800 => 460800,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B500000 => 500000,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B576000 => 576000,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B921600 => 921600,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B1000000 => 1000000,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B1152000 => 1152000,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B1500000 => 1500000,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B2000000 => 2000000,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B2500000 => 2500000,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B3000000 => 3000000,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B3500000 => 3500000,
        #[cfg(any(target_os = "linux", target_os = "android"))]
        libc::B4000000 => 4000000,
        _ => return None,
    })
}

#[cfg(unix)]
fn terminal_winsize() -> Result<libc::winsize, ()> {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    if unsafe { libc::ioctl(0, libc::TIOCGWINSZ as _, &mut ws) } != 0 {
        return Err(());
    }
    Ok(ws)
}

/// GNU set_window_size (stty.c:1751): TIOCSWINSZ patching only the
/// dimension(s) given.
#[cfg(unix)]
fn set_window_size_unix(rows: Option<u32>, cols: Option<u32>) -> Result<(), ()> {
    let mut ws = terminal_winsize()?;
    if let Some(rows) = rows {
        ws.ws_row = rows as u16;
    }
    if let Some(cols) = cols {
        ws.ws_col = cols as u16;
    }
    if unsafe { libc::ioctl(0, libc::TIOCSWINSZ as _, &ws) } != 0 {
        return Err(());
    }
    Ok(())
}

#[cfg(unix)]
fn stty_size_unix(stdout: &mut Vec<u8>) -> Result<(), ()> {
    let ws = terminal_winsize()?;
    stdout.extend_from_slice(format!("{} {}\n", ws.ws_row, ws.ws_col).as_bytes());
    Ok(())
}

/// GNU display_speed non-fancy (stty.c:2088): the decoded cfgetospeed
/// rate, one number.
#[cfg(unix)]
fn stty_speed_unix(stdout: &mut Vec<u8>) -> Result<(), ()> {
    let term = current_termios()?;
    let speed = unsafe { libc::cfgetospeed(&term) };
    let value = baud_from_const(speed).ok_or(())?;
    stdout.extend_from_slice(format!("{value}\n").as_bytes());
    Ok(())
}

#[cfg(unix)]
fn stty_dimension_unix(stdout: &mut Vec<u8>, rows: bool) -> Result<(), ()> {
    let ws = terminal_winsize()?;
    let value = if rows { ws.ws_row } else { ws.ws_col };
    stdout.extend_from_slice(format!("{value}\n").as_bytes());
    Ok(())
}

/// GNU visible() (stty.c): `<undef>` for the disable value, `^X` below
/// 0x20, `^?` for 0x7f, `M-` prefix above 0x7f, the character itself
/// otherwise.
#[cfg(unix)]
fn visible_cc(cc: u8) -> String {
    if cc == libc::_POSIX_VDISABLE {
        return "<undef>".to_string();
    }
    let mut out = String::new();
    let mut ch = cc;
    if ch >= 0x80 {
        out.push_str("M-");
        ch -= 0x80;
    }
    if ch < 0x20 {
        out.push('^');
        // ch < 0x20 here, so ch + 0x40 lands in 0x40..=0x5F: ASCII by
        // construction, never a UTF-8 continuation byte.
        out.push(char::from(ch + 0x40));
    } else if ch == 0x7f {
        out.push_str("^?");
    } else {
        // The >= 0x80 band was stripped above and the branches exclude
        // < 0x20 and 0x7F, so ch is in 0x20..=0x7E: ASCII printable.
        out.push(char::from(ch));
    }
    out
}

#[cfg(unix)]
fn cc_value(term: &libc::termios, offset: u32) -> String {
    visible_cc(term.c_cc[offset as usize])
}

/// Render ` name` / ` -name` entries for one flag word, WinuxCmd line
/// style (leading space per entry).
#[cfg(unix)]
fn flag_line(entries: &[(&str, libc::tcflag_t, libc::tcflag_t)], word: libc::tcflag_t) -> String {
    let mut line = String::new();
    for (name, mask, bits) in entries {
        let on = (word & mask) == *bits;
        line.push(' ');
        if !on {
            line.push('-');
        }
        line.push_str(name);
    }
    line
}

/// `-a` / bare `stty`, Unix face: the WinuxCmd line layout (the same
/// shape the Windows face prints) filled from real termios state — real
/// c_cc control characters, cfgetospeed, TIOCGWINSZ geometry and the
/// iflag/oflag/lflag bits.
#[cfg(unix)]
fn display_all_unix(stdout: &mut Vec<u8>) -> Result<(), ()> {
    let term = current_termios()?;
    let ws = terminal_winsize()?;
    let speed = unsafe { libc::cfgetospeed(&term) };
    let ispeed = unsafe { libc::cfgetispeed(&term) };

    // Control characters (GNU control_info order). VSWTC is a
    // Linux/Android c_cc index only — Darwin termios has no swtch
    // slot, so the row is omitted there.
    let controls = [
        ("intr", libc::VINTR as u32),
        ("quit", libc::VQUIT as u32),
        ("erase", libc::VERASE as u32),
        ("kill", libc::VKILL as u32),
        ("eof", libc::VEOF as u32),
        ("eol", libc::VEOL as u32),
        ("eol2", libc::VEOL2 as u32),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        ("swtch", libc::VSWTC as u32),
        ("start", libc::VSTART as u32),
        ("stop", libc::VSTOP as u32),
        ("susp", libc::VSUSP as u32),
        ("rprnt", libc::VREPRINT as u32),
        ("werase", libc::VWERASE as u32),
        ("lnext", libc::VLNEXT as u32),
        ("discard", libc::VDISCARD as u32),
    ];
    let control_line: String = controls
        .iter()
        .map(|(name, offset)| format!("{name} = {};", cc_value(&term, *offset)))
        .collect::<Vec<_>>()
        .join(" ");
    stdout.extend_from_slice(control_line.as_bytes());
    stdout.push(b'\n');
    stdout.extend_from_slice(
        format!(
            "min = {}; time = {};\n",
            term.c_cc[libc::VMIN],
            term.c_cc[libc::VTIME]
        )
        .as_bytes(),
    );
    // Speed line: GNU display_speed fancy wording (equal or zero input
    // speed collapses to one `speed`), real geometry and line discipline.
    let speed_text = if ispeed == 0 || ispeed == speed {
        format!("speed {} baud;", baud_from_const(speed).unwrap_or(0))
    } else {
        format!(
            "ispeed {} baud; ospeed {} baud;",
            baud_from_const(ispeed).unwrap_or(0),
            baud_from_const(speed).unwrap_or(0)
        )
    };
    // Darwin termios has no c_line field; the line discipline is 0
    // there (the honest constant, as on the Windows face).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let line_discipline = term.c_line;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let line_discipline = 0;
    stdout.extend_from_slice(
        format!(
            "{speed_text} rows {}; columns {}; line = {};\n",
            ws.ws_row, ws.ws_col, line_discipline
        )
        .as_bytes(),
    );

    // Input flags, WinuxCmd line order. IUCLC is a Linux/Android
    // iflag only — Darwin termios has no such bit, row omitted there.
    let input = [
        ("ignbrk", libc::IGNBRK, libc::IGNBRK),
        ("brkint", libc::BRKINT, libc::BRKINT),
        ("parmrk", libc::PARMRK, libc::PARMRK),
        ("istrip", libc::ISTRIP, libc::ISTRIP),
        ("inlcr", libc::INLCR, libc::INLCR),
        ("igncr", libc::IGNCR, libc::IGNCR),
        ("icrnl", libc::ICRNL, libc::ICRNL),
        ("ixon", libc::IXON, libc::IXON),
        ("ixoff", libc::IXOFF, libc::IXOFF),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        ("iuclc", libc::IUCLC, libc::IUCLC),
        ("ixany", libc::IXANY, libc::IXANY),
        ("imaxbel", libc::IMAXBEL, libc::IMAXBEL),
    ];
    let mut input_line = flag_line(&input, term.c_iflag);
    input_line.push_str(if term.c_iflag & libc::IUTF8 != 0 {
        " iutf8\n"
    } else {
        " -iutf8\n"
    });
    stdout.extend_from_slice(input_line.as_bytes());
    // Output flags; the delay masks are fixed at 0 like the applet.
    // OLCUC is a Linux/Android oflag only — row omitted on Darwin.
    let output = [
        ("opost", libc::OPOST, libc::OPOST),
        #[cfg(any(target_os = "linux", target_os = "android"))]
        ("olcuc", libc::OLCUC, libc::OLCUC),
        ("ocrnl", libc::OCRNL, libc::OCRNL),
        ("onlcr", libc::ONLCR, libc::ONLCR),
        ("onocr", libc::ONOCR, libc::ONOCR),
        ("onlret", libc::ONLRET, libc::ONLRET),
        ("ofill", libc::OFILL, libc::OFILL),
        ("ofdel", libc::OFDEL, libc::OFDEL),
    ];
    let mut output_line = flag_line(&output, term.c_oflag);
    output_line.push_str(" nl0 cr0 tab0 bs0 vt0 ff0\n");
    stdout.extend_from_slice(output_line.as_bytes());
    // Local flags (icanon is reported on the summary line, like the
    // applet's `sane -icanon`).
    let local: [(&str, libc::tcflag_t, libc::tcflag_t); 11] = [
        ("echo", libc::ECHO, libc::ECHO),
        ("echoe", libc::ECHOE, libc::ECHOE),
        ("echok", libc::ECHOK, libc::ECHOK),
        ("echonl", libc::ECHONL, libc::ECHONL),
        ("noflsh", libc::NOFLSH, libc::NOFLSH),
        ("tostop", libc::TOSTOP, libc::TOSTOP),
        ("echoctl", libc::ECHOCTL, libc::ECHOCTL),
        ("echoprt", libc::ECHOPRT, libc::ECHOPRT),
        ("echoke", libc::ECHOKE, libc::ECHOKE),
        ("flusho", libc::FLUSHO, libc::FLUSHO),
        ("extproc", libc::EXTPROC, libc::EXTPROC),
    ];
    let mut local_line = flag_line(&local, term.c_lflag);
    local_line.push('\n');
    stdout.extend_from_slice(local_line.as_bytes());
    let summary: &[u8] = if term.c_lflag & libc::ICANON != 0 {
        b"sane icanon\n"
    } else {
        b"sane -icanon\n"
    };
    stdout.extend_from_slice(summary);
    Ok(())
}

/// `-g`, Unix face: GNU display_recoverable (stty.c:2103) — lowercase
/// hex `iflag:oflag:cflag:lflag` plus every c_cc word.
#[cfg(unix)]
fn display_recoverable_unix(stdout: &mut Vec<u8>) -> Result<(), ()> {
    let term = current_termios()?;
    let mut line = format!(
        "{:x}:{:x}:{:x}:{:x}",
        term.c_iflag, term.c_oflag, term.c_cflag, term.c_lflag
    );
    for cc in term.c_cc {
        line.push_str(&format!(":{cc:x}"));
    }
    line.push('\n');
    stdout.extend_from_slice(line.as_bytes());
    Ok(())
}
