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
fn dossier_width_digits_beyond_usize_overflow() {
    // decodeint/ckd_mul overflow on the PF path: EOVERFLOW, rc 1, no output.
    let (status, events, _) = run_logged(&["%99999999999999999999999s|\\n", "a"]);
    assert_eq!(status, EXECUTION_FAILURE);
    let text = merged(&events);
    assert!(
        text.ends_with("printf: Value too large for defined data type\n"),
        "{text:?}"
    );
    assert!(stdout_writes(&events).is_empty());
}

#[test]
fn dossier_precision_digits_beyond_usize_overflow() {
    let (status, events, _) = run_logged(&["%.99999999999999999999999s|\\n", "abc"]);
    assert_eq!(status, EXECUTION_FAILURE);
    assert!(merged(&events).ends_with("printf: Value too large for defined data type\n"));
}

#[test]
fn dossier_printstr_width_beyond_usize_reports_erange_and_continues() {
    let (status, events, _) = run_logged(&["%99999999999999999999999b|\\n", "a"]);
    assert_eq!(status, EXECUTION_FAILURE);
    let text = merged(&events);
    assert!(
        text.ends_with("printf: 99999999999999999999999: Numerical result out of range\na|\n"),
        "{text:?}"
    );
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
