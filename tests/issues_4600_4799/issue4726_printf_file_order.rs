//! Refs #4726. Exercise the shell's own 2>&1 with stdout already attached
//! to a file. A shared in-memory writer cannot test descriptor routing.
//! GNU Bash 5.3.20, LC_ALL=C: shell.c:1922 and builtins/printf.def:733,1391.

use std::fs::{self, File};
use std::process::{Command, Stdio};

#[test]
fn file_backed_printf_preserves_diagnostics_and_line_boundaries() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rubash-4726-{}-{nonce}", std::process::id()));
    fs::create_dir(&dir).expect("create fresh test directory");
    let script = dir.join("probe.sh");
    let capture = dir.join("stdout");
    let run = |body: &str| {
        fs::write(&script, body).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_rubash"))
            .current_dir(&dir)
            .args(["--noprofile", "--norc", "probe.sh"])
            .env_remove("BASH_ENV")
            .env_remove("WINUXSH_ROOT")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(File::create(&capture).unwrap())
            .output()
            .expect("run rubash with stdout redirected to a regular file");
        (
            result.status.code(),
            fs::read(&capture).unwrap(),
            result.stderr,
        )
    };
    let merged = run("printf '%d %d\\n' 08 09 2>&1\n");
    let split = run("printf '%d %d\\n' 08 09\n");
    let repeated = run("printf '%d %d\\n' 01 02 08 09 2>&1\n");
    fs::remove_file(script).unwrap();
    fs::remove_file(capture).unwrap();
    fs::remove_dir(dir).unwrap();

    let diagnostics = concat!(
        "probe.sh: line 1: printf: 08: invalid octal number\n",
        "probe.sh: line 1: printf: 09: invalid octal number\n",
    );
    let line = format!("{diagnostics}0 0\n");
    assert_eq!(merged, (Some(1), line.as_bytes().to_vec(), vec![]));
    assert_eq!(
        split,
        (Some(1), b"0 0\n".to_vec(), diagnostics.as_bytes().to_vec())
    );
    assert_eq!(
        repeated,
        (Some(1), format!("1 2\n{line}").into_bytes(), vec![])
    );
}
