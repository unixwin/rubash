//! `exec` with a `<>` entry after another entry: a descriptor the shell
//! opened while checking the list must not take the number a later dup2
//! places on (GNU redir.c:237 do_redirections opens each entry once, in
//! order). Expected output from GNU bash 5.3.20.
#![cfg(unix)]

use std::process::Command;

fn run(tag: &str, script: &str) -> (Option<i32>, String, String) {
    let dir = std::env::temp_dir().join(format!("rubash-exec-parked-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    std::fs::write(dir.join("old"), "OLDCONTENT\n").expect("write old");
    std::fs::write(dir.join("in"), "l1\n").expect("write in");
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", script])
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn output_before_read_write_stays_open() {
    let got = run(
        "out-rw",
        "exec 3>c3 5<>old; echo z >&3; cat c3; read x <&5; echo $x",
    );
    assert_eq!(got, (Some(0), "z\nOLDCONTENT\n".into(), String::new()));
}

#[test]
fn input_before_read_write_stays_open() {
    let got = run("in-rw", "exec 3<in 5<>old; read x <&3; echo $x");
    assert_eq!(got, (Some(0), "l1\n".into(), String::new()));
}

#[test]
fn two_read_write_entries_both_stay_open() {
    let got = run(
        "rw-rw",
        "exec 3<>old 4<>new; read x <&3; echo $x; echo n >&4; cat new",
    );
    assert_eq!(got, (Some(0), "OLDCONTENT\nn\n".into(), String::new()));
}
