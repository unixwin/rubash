//! rubash#4685 — the interactive match list's line terminator, pinned
//! on the WIRE (what the terminal, or a harness sitting where the
//! terminal sits, actually receives), in both reader loops of
//! `run_interactive_stdin`: the raw-tty loop (a pty) and the cooked loop
//! (stdin not a tty).
//!
//! GNU readline ends every listed line with `rl_crlf()`
//! (lib/readline/complete.c:1594 `rl_display_match_list`, called once
//! before the first line, once after every line; terminal.c:845
//! `rl_crlf` is a bare `\n` on a termios system), and
//! `prepare_terminal_settings` (rltty.c:515) leaves `c_oflag` alone,
//! so the tty's ONLCR supplies the CR: exactly one CR LF per listed
//! line on a pty. rubash joined and wrapped the list with a literal
//! `\r\n`, which ONLCR turned into `\r\r\n`.
//!
//! Expectations are GNU bytes (WSL bash 5.3.20 and 5.2.21 agree),
//! recorded with `--norc`, `PS1=/@`, `TERM=dumb`, one candidate per
//! line (`completion-display-width 0`, as the pins set it):
//!   pty, `f` TAB, COMPREPLY=(a1 b1 c1):      `\r\na1\r\nb1\r\nc1\r\n/@f `
//!   pipe (`--norc -i`, stdin a pipe), same:  `\na1\nb1\nc1\n`
//! The pipe leg is bare LF in GNU too (no tty, no ONLCR). The Windows
//! console has no output post-processing, so the cooked loop keeps the
//! explicit CRLF there; that half of the pin is byte-identical before
//! and after the fix.
//!
//! The rubash#2905 battery's `fio` faces ride the same harness: TAB
//! right after a word-break character. GNU readline keeps two word
//! notions apart here: the COMP_WORDS split reports the break token as
//! the current word on an abutting boundary (`f a=` -> [f a =],
//! COMP_CWORD 2), but the text an insertion REPLACES is
//! lib/readline/complete.c:1137 `_rl_find_completion_word`'s — it scans
//! back to the break character and advances PAST it ("If we are at an
//! unquoted word break, then advance past it"), so the break character
//! is never replaced. The editor replaced the split's token instead:
//! the empty common prefix of an ambiguous attempt DELETED the `=`
//! (`f a=` -> `f a`; GNU repaints `f a=`), and a unique match landed in
//! front of it (`f ax ` where GNU gives `f a=x `). The battery's five
//! `fio` faces (`fio --unlink=`, `--kb_base=`, `--crctest=`, `--debug=`,
//! `--ioengine=` + TAB) timed out on that repaint (30 s each,
//! `<CompletionResult []>`): the suite's conftest matches its re-prompt
//! on the typed command, `fio --unlink=` included. GNU bytes, same
//! recording:
//!   pty, `f a=` TAB, COMPREPLY=(0 1):         `\r\n0\r\n1\r\n/@f a=`
//!   pipe, `f a=<TAB>f` (then run):            `\n0\n1\n` then `LINE=[a=f]`
//!
//! The same battery loses the typed word on a second shape: an
//! ambiguous attempt whose candidates share no prefix with it. GNU
//! edits the line only when the list's lowest common denominator is at
//! least as long as the typed text (lib/readline/complete.c:2163
//! rl_complete_internal, `mlen >= tlen`, with the list shown at once),
//! so `f 42,` + TAB with COMPREPLY=(0 1 2) repaints `f 42,` and lists
//! (`kcov -l 42,` in the suite); the editor replaced the word with the
//! empty denominator and the line read `f `. GNU bytes, same recording:
//!   pty, `f 42,` TAB, COMPREPLY=(0 1 2):      `\r\n0\r\n1\r\n2\r\n/@f 42,`
//!   pipe, `f 42,<TAB>f` (then run):           `\n0\n1\n2\n` then `LINE=[42,f]`

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// An empty readable inputrc file so `$HOME/.inputrc` (e.g.
/// `set disable-completion on`) cannot leak into wire tests.
fn empty_inputrc_path() -> &'static PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let path = std::env::temp_dir().join(format!(
            "rubash_issue4685_empty_inputrc_{}.rc",
            std::process::id()
        ));
        std::fs::write(&path, b"").expect("create empty inputrc temp file");
        path
    })
}

/// `rubash --norc -i` in a bare environment: a fixed prompt, no rc
/// machinery, no inherited width (the pins set the readline display
/// width themselves).
fn rubash_command() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.args(["--norc", "-i"]);
    cmd.env("PS1", "/@")
        .env("TERM", "dumb")
        .env("LC_ALL", "C")
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .env("INPUTRC", empty_inputrc_path())
        .env_remove("COLUMNS")
        .env_remove("LINES");
    cmd
}

/// The list's line terminator on the wire as GNU emits it: bare LF
/// where the receiver does no output processing (a pipe; a POSIX tty
/// whose ONLCR makes it CR LF), CRLF on the Windows console.
fn gnu_list_eol() -> &'static str {
    if cfg!(windows) {
        "\r\n"
    } else {
        "\n"
    }
}

/// Definitions every pin starts from: `f` prints the line it was
/// invoked with, `_f` answers the completion, the list shows on the
/// first TAB with one candidate per line.
const SETUP: &str = "f() { echo \"LINE=[$*]\"; }; bind 'set show-all-if-ambiguous on'; \
     bind 'set completion-display-width 0'\n";

fn occurrences(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() {
        return 0;
    }
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

/// The cooked loop: stdin is a pipe, so the list goes to stderr.
fn cooked_session(script: &str) -> (Vec<u8>, Vec<u8>) {
    let mut child = rubash_command()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash --norc -i on a pipe");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(script.as_bytes())
        .expect("write the session script");
    let out = child.wait_with_output().expect("rubash exits at EOF");
    (out.stdout, out.stderr)
}

/// rubash#4685, cooked loop (every platform): the list is wrapped and
/// joined with the GNU terminator, so a non-tty receiver sees the same
/// bytes GNU bash writes (`\na1\nb1\nc1\n` on a pipe).
#[test]
fn issue4685_cooked_list_lines_use_gnu_terminator() {
    let script = format!("{SETUP}_f() {{ COMPREPLY=(a1 b1 c1); }}; complete -F _f f\nf \tf\n");
    let (_stdout, stderr) = cooked_session(&script);
    let eol = gnu_list_eol();
    let list = format!("{eol}a1{eol}b1{eol}c1{eol}");
    assert!(
        contains(&stderr, list.as_bytes()),
        "stderr {:?} must carry the list {}",
        String::from_utf8_lossy(&stderr),
        String::from_utf8_lossy(list.as_bytes())
    );
    if !cfg!(windows) {
        assert!(
            !stderr.contains(&b'\r'),
            "a pipe has no ONLCR: a literal CR is not a GNU byte: {:?}",
            String::from_utf8_lossy(&stderr)
        );
    }
}

/// rubash#2905 battery, cooked loop (every platform): TAB right after
/// the word-break character lists the candidates and leaves the `=` in
/// the line (GNU: `f a=<TAB>f` runs `f a=f`).
#[test]
fn issue2905_cooked_tab_after_word_break_keeps_the_break_char() {
    let script = format!("{SETUP}_f() {{ COMPREPLY=(0 1); }}; complete -F _f f\nf a=\tf\n");
    let (stdout, stderr) = cooked_session(&script);
    let eol = gnu_list_eol();
    let list = format!("{eol}0{eol}1{eol}");
    assert!(
        contains(&stderr, list.as_bytes()),
        "stderr {:?} must carry the list {}",
        String::from_utf8_lossy(&stderr),
        String::from_utf8_lossy(list.as_bytes())
    );
    assert!(
        contains(&stdout, b"LINE=[a=f]"),
        "the executed line must keep the break character; stdout {:?}",
        String::from_utf8_lossy(&stdout)
    );
}

/// rubash#2905 battery, cooked loop (every platform): an ambiguous
/// attempt lists the candidates and leaves the typed word alone (GNU:
/// `f 42,<TAB>f` runs `f 42,f`).
#[test]
fn issue2905_cooked_ambiguous_list_keeps_the_typed_word() {
    let script = format!("{SETUP}_f() {{ COMPREPLY=(0 1 2); }}; complete -F _f f\nf 42,\tf\n");
    let (stdout, stderr) = cooked_session(&script);
    let eol = gnu_list_eol();
    let list = format!("{eol}0{eol}1{eol}2{eol}");
    assert!(
        contains(&stderr, list.as_bytes()),
        "stderr {:?} must carry the list {}",
        String::from_utf8_lossy(&stderr),
        String::from_utf8_lossy(list.as_bytes())
    );
    assert!(
        contains(&stdout, b"LINE=[42,f]"),
        "the executed line must keep the typed word; stdout {:?}",
        String::from_utf8_lossy(&stdout)
    );
}

/// Byte-wise `contains` without a regex dependency.
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    occurrences(haystack, needle) > 0
}

/// One interactive rubash on a fresh pty (stdin/stdout/stderr on the
/// slave, 24x240 like the bash-completion suite's harness).
#[cfg(unix)]
struct PtySession {
    child: std::process::Child,
    master: std::fs::File,
    out: Vec<u8>,
}

#[cfg(unix)]
impl PtySession {
    fn spawn(mut command: Command) -> PtySession {
        use std::os::unix::io::{AsRawFd, FromRawFd};
        unsafe {
            let mut master = -1;
            let mut slave = -1;
            let rc = libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            assert_eq!(rc, 0, "openpty failed");
            let size = libc::winsize {
                ws_row: 24,
                ws_col: 240,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            libc::ioctl(slave, libc::TIOCSWINSZ, &size);
            let stdin_f = std::fs::File::from_raw_fd(libc::dup(slave));
            let stdout_f = std::fs::File::from_raw_fd(libc::dup(slave));
            let stderr_f = std::fs::File::from_raw_fd(slave);
            let child = command
                .stdin(Stdio::from(stdin_f))
                .stdout(Stdio::from(stdout_f))
                .stderr(Stdio::from(stderr_f))
                .spawn()
                .expect("spawn rubash --norc -i on a pty");
            let master_f = std::fs::File::from_raw_fd(master);
            let flags = libc::fcntl(master_f.as_raw_fd(), libc::F_GETFL);
            libc::fcntl(
                master_f.as_raw_fd(),
                libc::F_SETFL,
                flags | libc::O_NONBLOCK,
            );
            PtySession {
                child,
                master: master_f,
                out: Vec::new(),
            }
        }
    }

    fn read_available(&mut self, buf: &mut [u8]) {
        use std::io::Read;
        loop {
            match self.master.read(buf) {
                Ok(0) => break,
                Ok(n) => self.out.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
        }
    }

    /// Read until the stream has shown `needle` `count` times; false on
    /// the deadline (the caller reports the captured bytes).
    fn expect(&mut self, needle: &[u8], count: usize) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut buf = [0u8; 4096];
        while occurrences(&self.out, needle) < count {
            if std::time::Instant::now() > deadline {
                return false;
            }
            self.read_available(&mut buf);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        true
    }

    /// Let the shell finish reacting to the last keys.
    fn settle(&mut self) {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(600);
        let mut buf = [0u8; 4096];
        while std::time::Instant::now() < end {
            self.read_available(&mut buf);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).expect("write to the pty");
    }

    fn with_completions(completions: &str) -> Self {
        let mut session = PtySession::spawn(rubash_command());
        assert!(session.expect(b"/@", 1), "no prompt: {:?}", session.out);
        session.send(SETUP.as_bytes());
        assert!(
            session.expect(b"/@", 2),
            "no prompt after bind: {:?}",
            session.out
        );
        session.out.clear();
        let setup = format!("_f() {{ COMPREPLY=({completions}); }}; complete -F _f f\r");
        session.send(setup.as_bytes());
        assert!(
            session.expect(b"/@", 1),
            "no prompt after the setup: {:?}",
            session.out
        );
        session.out.clear();
        session
    }

    fn run(keys: &[u8], completions: &str) -> Vec<u8> {
        let mut session = Self::with_completions(completions);
        session.send(keys);
        session.settle();
        session.out.clone()
    }
}

#[cfg(unix)]
impl Drop for PtySession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// rubash#4685, raw-tty loop: on a pty every listed line is CR LF
/// exactly once (GNU: `\r\nperl/\r\nperldoc/\r\n`), never CR CR LF.
#[cfg(unix)]
#[test]
fn issue4685_pty_list_lines_are_crlf_once() {
    let out = PtySession::run(b"f \t", "a1 b1 c1");
    let list = b"\r\na1\r\nb1\r\nc1\r\n";
    assert!(
        contains(&out, list),
        "the list must reach the pty as {list:?} (GNU readline: rl_crlf under ONLCR); got {out:?}"
    );
    assert!(
        !contains(&out, b"\r\r\n"),
        "a literal CR before LF is doubled by the tty's ONLCR (rubash#4685); got {out:?}"
    );
}

/// rubash#2905 battery, raw-tty loop: TAB right after the word-break
/// character lists the candidates and repaints the line with the `=`
/// intact (GNU: `\r\n0\r\n1\r\n/@f a=`).
#[cfg(unix)]
#[test]
fn issue2905_pty_tab_after_word_break_keeps_the_break_char() {
    let out = PtySession::run(b"f a=\t", "0 1");
    assert!(
        contains(&out, b"\r\n0\r\n1\r\n/@f a="),
        "the list must be followed by the unmodified line (GNU: `\\r\\n0\\r\\n1\\r\\n/@f a=`); got {out:?}"
    );
    assert!(
        !contains(&out, b"/@f a\x1b[K"),
        "the word-break character must not be deleted from the edit line; got {out:?}"
    );
}

/// rubash#2905 battery, raw-tty loop: an ambiguous attempt lists the
/// candidates and repaints the typed word intact (GNU:
/// `\r\n0\r\n1\r\n2\r\n/@f 42,`).
#[cfg(unix)]
#[test]
fn issue2905_pty_ambiguous_list_keeps_the_typed_word() {
    let out = PtySession::run(b"f 42,\t", "0 1 2");
    assert!(
        contains(&out, b"\r\n0\r\n1\r\n2\r\n/@f 42,"),
        "the list must be followed by the unmodified line (GNU: `\\r\\n0\\r\\n1\\r\\n2\\r\\n/@f 42,`); got {out:?}"
    );
    assert!(
        !contains(&out, b"/@f \x1b[K"),
        "the typed word must not be replaced by the empty common prefix; got {out:?}"
    );
}

/// bash-completion waits for the rendered line before sending its marker.
/// Ctrl-B must move over the trail both before TAB and after the listing.
/// Inserting at point must also leave that trail visible to the right.
#[cfg(unix)]
#[test]
fn issue4690_pty_completion_at_point_restores_cursor_and_trail() {
    let mut session = PtySession::with_completions("bar foo");
    session.send(b"f foo\x02\x02\x02\t");
    assert!(
        session.expect(b"f foo\x08\x08\x08\r\nbar\r\nfoo\r\n/@f foo\x08\x08\x08", 1),
        "missing at-point redraw: {:?}",
        session.out
    );
    session.send(b"X\r");
    assert!(
        session.expect(b"Xfoo\x08\x08\x08\r\nLINE=[Xfoo]\r\n/@", 1),
        "marker or accepted line lost the trail: {:?}",
        session.out
    );
    session.send(b"echo $?\r");
    assert!(
        session.expect(b"echo $?\r\n0\r\n/@", 1),
        "status probe failed: {:?}",
        session.out
    );
}

/// The first-word and equals-sign cases in #4690 also depend on an
/// uninterrupted prompt, typed prefix and marker after the match list.
#[cfg(unix)]
#[test]
fn issue4690_pty_completion_at_end_accepts_marker_after_listing() {
    for (line, matches) in [
        ("f  s", "sed sh"),
        ("f -T foo ca", "cal cat"),
        ("f -vo AddressFamily=", "any inet"),
        ("f --sort=", "name size"),
    ] {
        let mut session = PtySession::with_completions(matches);
        session.send(format!("{line}\t").as_bytes());
        let redraw = format!("\r\n{}\r\n/@{line}", matches.replace(' ', "\r\n"));
        assert!(
            session.expect(redraw.as_bytes(), 1),
            "missing list: {:?}",
            session.out
        );
        session.send(b"XYZ\r");
        assert!(
            session.expect(b"LINE=[", 1),
            "no command output: {:?}",
            session.out
        );
        assert!(
            contains(&session.out, format!("{redraw}XYZ\r\n").as_bytes()),
            "interrupted marker echo: {:?}",
            session.out
        );
    }
}

/// bash-completion #526. Readline paints a quoted Tab up to the next
/// tab stop, but filename lookup and the accepted argument need the byte.
#[cfg(unix)]
#[test]
fn issue2905_pty_quoted_tab_completes_a_directory() {
    let dir = std::env::temp_dir().join(format!("rubash-quoted-tab-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::create_dir(dir.join("alpha\tbeta")).unwrap();
    let mut command = rubash_command();
    command.current_dir(&dir).env_remove("PWD");
    let mut session = PtySession::spawn(command);
    assert!(session.expect(b"/@", 1));
    // As in bash-completion, the first Tab installs the command's
    // handler. Its compopt must take effect without a second keystroke.
    session.send(
        b"_load() { COMPREPLY=(stale); complete -F _finish \"$1\"; return 124; }; \
          _finish() { compopt -o default; }; complete -D -F _load\r",
    );
    assert!(session.expect(b"/@", 2));
    session.out.clear();
    session.send(b"echo alpha\\\x16\tb\t\r");
    let finished = session.expect(b"/@", 1);
    std::fs::remove_dir(dir.join("alpha\tbeta")).unwrap();
    std::fs::remove_dir(dir).unwrap();
    assert!(finished, "no prompt after completion: {:?}", session.out);
    assert_eq!(session.out, b"echo alpha\\   beta/\r\nalpha\tbeta/\r\n/@");
}

/// Moving back over a literal Tab must undo every displayed column.
#[cfg(unix)]
#[test]
fn issue2905_pty_quoted_tab_cursor_motion() {
    let mut session = PtySession::with_completions("foo");
    session.send(b"echo alpha\\\x16\tb\x02\x02\r");
    assert!(session.expect(b"/@", 1));
    assert_eq!(
        session.out,
        b"echo alpha\\   b\x08\x08\x08\x08\r\nalpha\tb\r\n/@"
    );
}

/// pcomplete.c:1504,1652. Stop immediately on the same registration.
/// A function replacing itself creates a new spec even with identical
/// options. Bound that chain to the initial call and 32 retries.
#[cfg(unix)]
#[test]
fn issue2905_pty_completion_retry_is_bounded() {
    for (replacement, expected) in [("", 1), ("complete -F _retry echo;", 33)] {
        let mut session = PtySession::spawn(rubash_command());
        assert!(session.expect(b"/@", 1));
        let setup = format!(
            "n=0; _retry() {{ ((++n)); COMPREPLY=(stale); {replacement} return 124; }}; \
             complete -F _retry -W unlikely_match echo\r"
        );
        session.send(setup.as_bytes());
        assert!(session.expect(b"/@", 2));
        session.out.clear();
        session.send(b"echo unlikely_\t\r");
        assert!(session.expect(b"\r\n/@", 1), "no prompt: {:?}", session.out);
        assert!(
            contains(&session.out, b"\r\nunlikely_\r\n/@"),
            "{:?}",
            session.out
        );
        session.send(b"echo count=$n\r");
        assert!(
            session.expect(format!("\r\ncount={expected}\r\n/@").as_bytes(), 1),
            "retry count: {:?}",
            session.out
        );
    }
}
