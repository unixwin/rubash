//! rubash#4793: `>>` append redirections must open handles with `GENERIC_WRITE`
//! (including `FILE_WRITE_DATA`) and seek disk files to EOF on Windows so
//! MSYS2/Git Bash children do not reject the inherited handle with
//! `EBADF` (`Bad file descriptor`), while still appending rather than
//! overwriting existing content.

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn issue4793_append_preserves_existing_content_across_redirection_forms() {
    let dir = std::env::temp_dir().join(format!("rubash-issue4793-cross-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    std::fs::write(dir.join("o"), "seed\n").expect("seed file");

    let dir_shell = dir.to_string_lossy().replace('\\', "/");
    let script = format!(
        r#"
cd "{dir_shell}" || exit 99
echo line1 >> o; r1=$?
echo line2 >> o 2>&1; r2=$?
{{ echo line3; echo line4; }} >> o; r3=$?
(exec >> o; echo line5); r4=$?
echo line6 >> o & wait $!; r5=$?
printf 'rcs:%s,%s,%s,%s,%s\n' "$r1" "$r2" "$r3" "$r4" "$r5"
"#
    );
    let out = run_script(&script);
    assert!(
        out.status.success(),
        "script failed: status={:?} stdout={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "rcs:0,0,0,0,0\n");
    let body = std::fs::read_to_string(dir.join("o")).expect("read o");
    assert_eq!(
        body.replace("\r\n", "\n"),
        "seed\nline1\nline2\nline3\nline4\nline5\nline6\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn issue4793_msys_children_can_write_to_append_redirections() {
    let git_bash = std::path::Path::new(r"C:\Program Files\Git\bin\bash.exe");
    let git_echo = std::path::Path::new(r"C:\Program Files\Git\usr\bin\echo.exe");
    if !git_bash.is_file() || !git_echo.is_file() {
        return;
    }

    let dir = std::env::temp_dir().join(format!("rubash-issue4793-msys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    std::fs::write(dir.join("o"), "seed\n").expect("seed file");

    let dir_shell = dir.to_string_lossy().replace('\\', "/");
    let script = format!(
        r#"
cd "{dir_shell}" || exit 99
G="C:/Program Files/Git/bin/bash.exe"
E="C:/Program Files/Git/usr/bin/echo.exe"
"$G" -c 'echo direct' >> o; r1=$?
"$G" -c 'echo merged' >> o 2>&1; r2=$?
"$E" usr-echo >> o; r3=$?
"$G" -c 'echo via-pipe' | cat >> o; r4=$?
(exec >> o; "$G" -c 'echo via-exec'); r5=$?
{{ "$G" -c 'echo via-group'; }} >> o; r6=$?
"$G" -c 'echo via-bg' >> o & wait $!; r7=$?
"$G" -c 'echo to-null' >> /dev/null; r8=$?
printf 'rcs:%s,%s,%s,%s,%s,%s,%s,%s\n' "$r1" "$r2" "$r3" "$r4" "$r5" "$r6" "$r7" "$r8"
"#
    );
    let out = run_script(&script);
    assert!(
        out.status.success(),
        "script failed: status={:?} stdout={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "rcs:0,0,0,0,0,0,0,0\n",
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr),
    );
    let body = std::fs::read_to_string(dir.join("o")).expect("read o");
    assert_eq!(
        body.replace("\r\n", "\n"),
        "seed\ndirect\nmerged\nusr-echo\nvia-pipe\nvia-exec\nvia-group\nvia-bg\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
