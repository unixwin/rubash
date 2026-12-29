//! Fail-first pins from the printf performance dossier: each test fails on
//! the pre-patch builtin and passes with it. Expected values are GNU bash
//! 5.3.20 (built from the third_party/bash pin, LC_ALL=C.UTF-8).

use super::*;
use std::cell::RefCell;
use std::rc::Rc;

/// One (fd, bytes) entry per write call.
type WriteEvents = Vec<(u8, Vec<u8>)>;

/// A stdout/stderr pair sharing one event log: (fd, bytes) per write call.
#[derive(Clone, Default)]
struct EventLog(Rc<RefCell<WriteEvents>>);

struct LogWriter {
    fd: u8,
    log: EventLog,
}

impl std::io::Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.log.0.borrow_mut().push((self.fd, buf.to_vec()));
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn run_logged(args: &[&str]) -> (i32, Vec<(u8, Vec<u8>)>, crate::shell::var_table::VarTable) {
    let mut env_vars = crate::shell::var_table::VarTable::default();
    let log = EventLog::default();
    let mut stdout = LogWriter {
        fd: 1,
        log: log.clone(),
    };
    let mut stderr = LogWriter {
        fd: 2,
        log: log.clone(),
    };
    let status = execute_with_io(
        args.iter().copied(),
        &mut env_vars,
        &mut stdout,
        &mut stderr,
    )
    .unwrap();
    let events = log.0.borrow().clone();
    (status, events, env_vars)
}

/// stdout write calls only (writeln! of a diagnostic may split in two).
fn stdout_writes(events: &[(u8, Vec<u8>)]) -> Vec<Vec<u8>> {
    events
        .iter()
        .filter(|(fd, _)| *fd == 1)
        .map(|(_, bytes)| bytes.clone())
        .collect()
}

/// The merged stream as a reader of `2>&1` would see it.
fn merged(events: &[(u8, Vec<u8>)]) -> String {
    let bytes: Vec<u8> = events.iter().flat_map(|(_, b)| b.clone()).collect();
    String::from_utf8(bytes).unwrap()
}

#[test]
fn dossier_no_newline_cycling_writes_in_stdio_blocks() {
    // GNU (upstream configure, bash malloc): line-buffered stdout with
    // the 2016-byte LBUF_BUFSIZE buffer -> seven 2016-byte writes and a
    // final 888 for 5000 x "ab," (15000 bytes). Pre-patch: one write per
    // format pass (5000 writes).
    let mut args = vec!["%s,"];
    args.extend(std::iter::repeat_n("ab", 5000));
    let (status, events, _) = run_logged(&args);
    assert_eq!(status, EXECUTION_SUCCESS);
    let sizes: Vec<usize> = stdout_writes(&events).iter().map(Vec::len).collect();
    let mut expected = vec![2016; 7];
    expected.push(888);
    assert_eq!(sizes, expected);
}

#[test]
fn dossier_multiline_literal_flushes_per_line() {
    // GNU putchar on a line-buffered stream flushes at every newline:
    // `printf 'a\nb\nc'` is write("a\n"), write("b\n"), write("c").
    let (_, events, _) = run_logged(&["a\\nb\\nc"]);
    assert_eq!(
        stdout_writes(&events),
        vec![b"a\n".to_vec(), b"b\n".to_vec(), b"c".to_vec()]
    );
}

#[test]
fn dossier_diagnostic_precedes_unflushed_text() {
    // `printf '%d,' 5 bad 7 2>&1` under bash 5.3.20: the diagnostic,
    // then `5,0,7,` (nothing was flushed before the diagnostic).
    let (status, events, _) = run_logged(&["%d,", "5", "bad", "7"]);
    assert_eq!(status, EXECUTION_FAILURE);
    let text = merged(&events);
    assert!(
        text.ends_with("printf: bad: invalid number\n5,0,7,"),
        "{text:?}"
    );
}

#[test]
fn dossier_fatal_diagnostic_precedes_pending_text() {
    // `printf 'abc%z'`: the error, then `abc` at PRETURN's fflush.
    let (status, events, _) = run_logged(&["abc%z"]);
    assert_eq!(status, EXECUTION_FAILURE);
    let text = merged(&events);
    assert!(
        text.ends_with("`%z': missing format character\nabc"),
        "{text:?}"
    );
}

#[test]
fn dossier_percent_n_counts_bytes() {
    // printf.def PC/PF add bytes to `tw`: `é` is two bytes in UTF-8.
    let (_, _, env_vars) = run_logged(&["é%n|", "count"]);
    assert_eq!(env_vars.get("count").map(String::as_str), Some("2"));
}

#[test]
fn dossier_percent_n_resets_every_pass() {
    // printf.def:368 `tw = 0' at the top of each pass.
    let (_, _, env_vars) = run_logged(&["%s%n\\n", "ab", "x", "cd", "y"]);
    assert_eq!(env_vars.get("x").map(String::as_str), Some("2"));
    assert_eq!(env_vars.get("y").map(String::as_str), Some("2"));
}

#[test]
fn dossier_rescan_conversion_error_does_not_stop() {
    // printf.def:609-614 rescans inside the same loop: a conversion
    // error in the rescanned text is an ordinary conversion error.
    let (status, events, _) = run_logged(&["%(%d)Y|after\\n", "zz"]);
    assert_eq!(status, EXECUTION_FAILURE);
    let out: Vec<u8> = stdout_writes(&events).concat();
    assert_eq!(out, b"%(0)Y|after\n");
}

#[test]
fn dossier_rescan_continues_into_following_format_text() {
    // `%()%d|`: the rescan of `()%` runs straight on into `d|`.
    let (status, events, _) = run_logged(&["%()%d|\\n", "5"]);
    assert_eq!(status, EXECUTION_SUCCESS);
    assert_eq!(stdout_writes(&events).concat(), b"%()5|\n");
}

#[test]
fn dossier_percent_n_inside_rescan_counts_the_whole_pass() {
    // `%(%n)Y|%s%n`: the first %n sees the `%(` already written (2).
    let (_, _, env_vars) = run_logged(&["%(%n)Y|%s%n\\n", "a", "b", "c"]);
    assert_eq!(env_vars.get("a").map(String::as_str), Some("2"));
    assert_eq!(env_vars.get("c").map(String::as_str), Some("6"));
}

#[test]
fn repeated_directives_keep_width_precision_and_errors_local() {
    let fmt = "<%+0*.*d|%#08x|%#.0o>\\n";
    let (rc, out, err, _) = run(&[fmt, "-7", "3", "5", "255", "0", "7", "-1", "-42", "0", "1"]);
    assert_eq!(rc, 0);
    assert!(err.is_empty());
    assert_eq!(out, "<+005   |0x0000ff|0>\n<-000042|00000000|01>\n");
    assert_eq!(run(&[fmt, "oops", "-1", "1", "2", "3"]).0, 1);
    let (rc, out, err, _) = run(&[fmt, "5", "0", "0", "1", "8"]);
    assert_eq!(rc, 0);
    assert!(err.is_empty());
    assert_eq!(out, "<    +|0x000001|010>\n");
}

#[test]
fn integer_padding_across_inline_capacity_preserves_prefixes() {
    let (rc, out, err, _) = run(&["%#070X|%+065d|%#.65o", "255", "42", "8"]);
    assert_eq!(rc, 0);
    assert!(err.is_empty());
    assert_eq!(
        out,
        format!(
            "0X{}FF|+{}42|{}10",
            "0".repeat(66),
            "0".repeat(62),
            "0".repeat(63)
        )
    );
}

#[test]
fn format_unicode_escapes_observe_each_invocations_locale() {
    let mut vars = crate::shell::var_table::VarTable::default();
    for (locale, expected) in [("C", r"\u00E9"), ("C.UTF-8", "é"), ("C", r"\u00E9")] {
        vars.insert("LC_ALL".to_owned(), locale.to_owned());
        let mut out = Vec::new();
        let mut err = Vec::new();
        let rc = execute_with_io([r"\u00e9"], &mut vars, &mut out, &mut err).unwrap();
        assert_eq!(rc, 0);
        assert!(err.is_empty());
        assert_eq!(out, expected.as_bytes());
    }
}

#[test]
fn pending_bytes_cross_pass_and_full_buffer_after_newline() {
    let block = "a".repeat(STDIO_BUFSIZ);
    let (rc, events, _) = run_logged(&["%s", "a\nb", "c\n", &block, "\nd"]);
    assert_eq!(rc, 0);
    assert_eq!(
        stdout_writes(&events),
        [
            b"a\n".to_vec(),
            b"bc\n".to_vec(),
            block.into_bytes(),
            b"\n".to_vec(),
            b"d".to_vec(),
        ]
    );
}

#[test]
fn percent_b_continues_at_the_first_unconsumed_byte() {
    let (rc, out, err) = run_bytes(&["[%b]", r"a\t\x41\0101b\", r"\\", r"z\cignored"]);
    assert_eq!(rc, 0);
    assert_eq!(out, b"[a\tAAb\\][\\][z");
    assert!(err.is_empty());
    let (rc, out, err, vars) = run(&["-v", "word", "", "extra"]);
    assert_eq!(rc, 0);
    assert!(out.is_empty() && err.is_empty());
    assert_eq!(vars.get("word").map(String::as_str), Some(""));
}
