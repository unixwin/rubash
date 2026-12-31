//! Regressions for rubash#5578: input redirections on `source` / `.` must apply to sourced commands.

use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "rubash_5578_{label}_{}_{}",
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_rubash_with_stdin(args: &[&str], stdin_data: &str) -> (i32, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(stdin_data.as_bytes())
        .unwrap();
    let out = child.wait_with_output().expect("wait rubash");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    )
}

#[test]
fn source_applies_fd0_input_redirections_and_preserves_outer_stdin() {
    let dir = temp_dir("fd0");
    let rd = dir.join("rd.sh");
    let ct = dir.join("ct.sh");
    let in_txt = dir.join("in.txt");
    let main_sh = dir.join("main.sh");

    fs::write(&rd, "read -r x; echo \"got: $x\"\n").unwrap();
    fs::write(&ct, "cat\n").unwrap();
    fs::write(&in_txt, "FILE\n").unwrap();
    fs::write(
        &main_sh,
        format!(
            ". \"{rd}\" <<<s\n\
             source \"{rd}\" < \"{in_txt}\"\n\
             . \"{rd}\" < <(echo ps)\n\
             . \"{rd}\" <<EOF\n\
             HEREDOC\n\
             EOF\n\
             . \"{ct}\" <<<ext\n\
             read -r outer1; echo \"outer1: $outer1\"\n\
             read -r outer2; echo \"outer2: $outer2\"\n",
            rd = rd.display(),
            in_txt = in_txt.display(),
            ct = ct.display(),
        ),
    )
    .unwrap();

    let (code, stdout, stderr) =
        run_rubash_with_stdin(&[main_sh.to_str().unwrap()], "OUTER1\nOUTER2\n");
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        stdout,
        "got: s\n\
         got: FILE\n\
         got: ps\n\
         got: HEREDOC\n\
         ext\n\
         outer1: OUTER1\n\
         outer2: OUTER2\n"
    );
}

#[test]
fn source_applies_numbered_fd_input_redirections() {
    let dir = temp_dir("fd3");
    let rd3 = dir.join("rd3.sh");
    let in_txt = dir.join("in.txt");
    let main_sh = dir.join("main.sh");

    fs::write(&rd3, "read -r x <&3; echo \"fd3: $x\"\n").unwrap();
    fs::write(&in_txt, "FD3FILE\n").unwrap();
    fs::write(
        &main_sh,
        format!(
            ". \"{rd3}\" 3< \"{in_txt}\"\n\
             source \"{rd3}\" 3<<<FD3HS\n",
            rd3 = rd3.display(),
            in_txt = in_txt.display(),
        ),
    )
    .unwrap();

    let (code, stdout, stderr) = run_rubash_with_stdin(&[main_sh.to_str().unwrap()], "");
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "fd3: FD3FILE\nfd3: FD3HS\n");
}
