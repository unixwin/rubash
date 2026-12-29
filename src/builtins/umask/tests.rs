use super::*;
use crate::executor::builtin_diag::{Diag, Prolog};

/// Restores the process umask on drop. The `umask <mode>` builtin
/// changes the REAL process mask (GNU behavior); lib tests share one
/// process, so every test that sets a mask must restore the entry
/// mask or later file-creating tests inherit a restrictive umask
/// and fail with EACCES.
struct UmaskGuard {
    #[cfg_attr(not(unix), allow(dead_code))]
    saved: u32,
}
impl UmaskGuard {
    fn take() -> Self {
        // SAFETY: read-restore dance, same as production code.
        #[cfg(unix)]
        let saved = unsafe {
            let mask = libc::umask(0);
            libc::umask(mask);
            mask as u32
        };
        #[cfg(not(unix))]
        let saved = 0o022;
        UmaskGuard { saved }
    }
}
#[cfg(unix)]
impl Drop for UmaskGuard {
    fn drop(&mut self) {
        unsafe {
            libc::umask(self.saved as libc::mode_t);
        }
    }
}

/// A `Diag` over the test stderr sink, plus the prolog its
/// flushed diagnostics render under (`"rubash: "`), so the
/// existing stderr assertions stay valid.
fn diag_for<'a>(sink: &'a mut Vec<u8>) -> (Diag<'a>, Prolog) {
    let prolog = Prolog {
        interactive: false,
        shell_basename: "rubash".to_string(),
        error_name: "rubash".to_string(),
        script_file: None,
        line: None,
    };
    (
        Diag::new(
            crate::executor::builtin_table::builtin_table_row("umask").unwrap(),
            sink,
        ),
        prolog,
    )
}

fn run_args(
    args: &[String],
    env: &mut VarTable,
    stdout: &mut Vec<u8>,
    stderr: &mut Vec<u8>,
) -> i32 {
    let row = crate::executor::builtin_table::builtin_table_row("umask").unwrap();
    let (mut diag, prolog) = diag_for(stderr);
    let status = execute_with_io(row, args, env, &mut diag, stdout).unwrap();
    diag.flush_with(|| prolog);
    status
}

fn run(mode: &str, initial: &str) -> (i32, String, String) {
    let _guard = UmaskGuard::take();
    let mut env = VarTable::from(HashMap::from([(
        String::from("__RUBASH_UMASK"),
        initial.to_string(),
    )]));
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    // GNU: flags must precede the mode operand (rubash#1381: trailing
    // flags after the mode are ignored, not parsed).
    let status = run_args(
        &["-S".to_string(), mode.to_string()],
        &mut env,
        &mut stdout,
        &mut stderr,
    );
    (
        status,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

#[test]
fn symbolic_mode_accepts_who_copy_specifications() {
    // GNU umask.def parses u/g/o as copy specifications: the referenced
    // class's INITIAL permissions are assigned (expanded to all classes,
    // then masked by who).  Initial mask 022 -> allowed u=rwx,g=rx,o=rx.
    for (mode, expected) in [
        ("o=u", "u=rwx,g=rx,o=rwx"),
        ("g=u", "u=rwx,g=rwx,o=rx"),
        ("g+u", "u=rwx,g=rwx,o=rx"),
        ("o+g", "u=rwx,g=rx,o=rx"),
        ("u+g,g+o,o-rw", "u=rwx,g=rx,o=x"),
        ("g+u,o+rwx-u", "u=rwx,g=rwx,o="),
    ] {
        let (status, stdout, stderr) = run(mode, "022");
        assert_eq!(status, EXECUTION_SUCCESS, "mode {mode}");
        assert!(stderr.is_empty(), "mode {mode}: {stderr:?}");
        assert_eq!(stdout, format!("{expected}\n"), "mode {mode}");
    }
}

#[test]
fn symbolic_mode_accepts_multiple_operators_per_clause() {
    // A following + - or = continues the same who with a fresh perm set
    // (umask.def "goto start_op" continuation).
    for (mode, expected) in [
        ("u=r+w", "u=rw,g=rx,o=rx"),
        ("u=r-w", "u=r,g=rx,o=rx"),
        ("u+w=r+x", "u=rx,g=rx,o=rx"),
        ("u=r+w=x", "u=x,g=rx,o=rx"),
        ("u=rwx,u-w", "u=rx,g=rx,o=rx"),
        ("u=xwr", "u=rwx,g=rx,o=rx"),
        ("+xwr", "u=rwx,g=rwx,o=rwx"),
        ("+xr", "u=rwx,g=rx,o=rx"),
    ] {
        let (status, stdout, stderr) = run(mode, "022");
        assert_eq!(status, EXECUTION_SUCCESS, "mode {mode}");
        assert!(stderr.is_empty(), "mode {mode}: {stderr:?}");
        assert_eq!(stdout, format!("{expected}\n"), "mode {mode}");
    }
}

#[test]
fn symbolic_mode_accepts_chmod_style_characters_as_noops() {
    // X acts as x only when the initial bits include execute; s/t bits
    // are accepted but masked away by who for umask.  Initial mask 022
    // already allows execute, so these all leave the mask unchanged.
    for mode in ["a+X", "g+X", "o+X", "+X", "u+s", "u+t"] {
        let (status, stdout, stderr) = run(mode, "022");
        assert_eq!(status, EXECUTION_SUCCESS, "mode {mode}");
        assert!(stderr.is_empty(), "mode {mode}: {stderr:?}");
        assert_eq!(stdout, "u=rwx,g=rx,o=rx\n", "mode {mode}");
    }
}

#[test]
fn symbolic_mode_empty_action_clears_who_for_equals() {
    for (mode, expected) in [("u=", "u=,g=rx,o=rx"), ("u==r", "u=r,g=rx,o=rx")] {
        let (status, stdout, _stderr) = run(mode, "022");
        assert_eq!(status, EXECUTION_SUCCESS, "mode {mode}");
        assert_eq!(stdout, format!("{expected}\n"), "mode {mode}");
    }
}

#[test]
fn symbolic_mode_requires_an_operator() {
    for mode in ["u", "g", "a", "u,g=o"] {
        let (status, stdout, stderr) = run(mode, "022");
        assert_eq!(status, EXECUTION_FAILURE);
        assert!(stdout.is_empty());
        assert!(stderr.contains("invalid symbolic mode operator"));
    }
}

#[test]
fn extra_operands_first_wins_and_bare_double_dash_ends_options() {
    // rubash#1292: GNU getopt semantics — the first mode operand wins
    // (extras are ignored), and a bare `--` is end-of-options, not an
    // invalid option.
    let _guard = UmaskGuard::take();
    let mut env = VarTable::from(HashMap::from([(
        String::from("__RUBASH_UMASK"),
        "000".to_string(),
    )]));
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let status = run_args(
        &["022".to_string(), "033".to_string()],
        &mut env,
        &mut stdout,
        &mut stderr,
    );
    assert_eq!(status, EXECUTION_SUCCESS);
    assert_eq!(env.get("__RUBASH_UMASK").map(String::as_str), Some("0022"));

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let status = run_args(
        &["--".to_string(), "027".to_string()],
        &mut env,
        &mut stdout,
        &mut stderr,
    );
    assert_eq!(status, EXECUTION_SUCCESS);
    assert!(stderr.is_empty());
    assert_eq!(env.get("__RUBASH_UMASK").map(String::as_str), Some("0027"));

    // Bare `--` alone: no mode, prints the current mask, rc 0.
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let status = run_args(&["--".to_string()], &mut env, &mut stdout, &mut stderr);
    assert_eq!(status, EXECUTION_SUCCESS);
    assert_eq!(String::from_utf8(stdout).unwrap(), "0027\n");
}

#[test]
fn invalid_option_is_usage_error() {
    let mut env = VarTable::default();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let status = run_args(&["-Z".to_string()], &mut env, &mut stdout, &mut stderr);
    assert_eq!(status, 2);
    assert_eq!(
        String::from_utf8(stderr).unwrap(),
        "rubash: umask: -Z: invalid option\numask: usage: umask [-p] [-S] [mode]\n"
    );
}

#[test]
fn invalid_modes_keep_bash_error_categories() {
    let mut env = VarTable::default();
    for (mode, expected) in [
        ("09", "rubash: umask: 09: octal number out of range\n"),
        (
            "g=p",
            "rubash: umask: `p': invalid symbolic mode character\n",
        ),
        (
            "u:rwx",
            "rubash: umask: `:': invalid symbolic mode operator\n",
        ),
    ] {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let status = run_args(&[mode.to_string()], &mut env, &mut stdout, &mut stderr);
        assert_eq!(status, EXECUTION_FAILURE);
        assert_eq!(String::from_utf8(stderr).unwrap(), expected);
    }
}
