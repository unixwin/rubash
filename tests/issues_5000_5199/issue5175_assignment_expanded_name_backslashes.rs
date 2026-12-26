//! rubash#5175: regression from #4775 (the mid-word backslash command-word
//! fallback, rule (b)). The fallback also fires on words that are NOT
//! backslash-escaped command names typed at the prompt:
//!
//! 1. Array/assoc element assignments (`a[0]=$x`, `a[1]="$x"`, `a[2]+=$x`,
//!    `m[k]=$x`) stay in `cmd.words` (the parser only separates plain
//!    scalar assignments), so the dispatch-site fallback rewrote the
//!    expanded assignment word and silently dropped the backslashes from
//!    the VALUE. The scalar control `y=$x` was never affected.
//! 2. A command name produced by EXPANSION (`c='ec\ho'; $c hi`) carries
//!    its backslash as data. GNU never re-scans expansion results for
//!    escapes: the literal name `ec\ho` misses everywhere and the command
//!    fails 127. The fallback instead dequoted it to `echo` and ran it.
//!
//! GNU bash 5.3.20 is the oracle for both halves (probe pack
//! case-5175.sh, verified 2026-12-26). All probes are script FILES
//! (never `-c`), per the repo probing discipline.

use std::io::Write;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

fn run_script(script: &str) -> (String, String, Option<i32>) {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut path = std::env::temp_dir();
    path.push(format!("rubash5175_{}_{}.sh", std::process::id(), seq));
    {
        let mut f = std::fs::File::create(&path).expect("create probe");
        f.write_all(script.as_bytes()).expect("write probe");
    }
    let output = Command::new(BIN)
        .arg(&path)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_file(&path);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

/// Symptom 1: every subscripted assignment form must keep the value's
/// backslashes byte-for-byte, exactly like the scalar control.
#[test]
fn issue5175_subscripted_assignment_values_keep_backslashes() {
    let script = r#"x='a\Mic \\srv\d'
a[0]=$x;   echo "${a[0]}"
a[1]="$x"; echo "${a[1]}"
a[2]+=$x;  echo "${a[2]}"
declare -A m; m[k]=$x; echo "${m[k]}"
y=$x; echo "$y"
"#;
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    let line = r"a\Mic \\srv\d";
    let expected = format!("{line}\n{line}\n{line}\n{line}\n{line}\n");
    assert_eq!(stdout, expected, "stderr: {stderr}");
}

/// Symptom 2: a command name that comes from an expansion is data — its
/// backslash is literal, the name misses, and both the unquoted and the
/// double-quoted forms fail 127 without running anything.
#[test]
fn issue5175_expanded_command_name_stays_literal() {
    let script = r#"c='ec\ho'
$c hi;   echo "rc=$?"
"$c" hi; echo "rc=$?"
"#;
    let (stdout, stderr, _code) = run_script(script);
    assert_eq!(stdout, "rc=127\nrc=127\n", "stderr: {stderr}");
    assert!(
        stderr.contains(r"ec\ho"),
        "diagnostic must name the literal expanded name, stderr: {stderr}"
    );
}

/// Boundary guard (the #4775 behavior itself): a command word typed
/// literally with a mid-word backslash in the source still resolves
/// through the dequote fallback.
#[test]
fn issue5175_literal_escaped_command_word_still_resolves() {
    let (stdout, stderr, code) = run_script("ec\\ho L1\n");
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "L1\n", "stderr: {stderr}");
}
