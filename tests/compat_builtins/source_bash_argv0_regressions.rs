//! Regressions for rubash#5579: `source` / `.` must not overwrite or restore `BASH_ARGV0`.

use std::fs;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "rubash_5579_{label}_{}_{}",
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_rubash(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(args)
        .env_remove("BASH_ARGV0")
        .output()
        .expect("run rubash");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
    )
}

#[test]
fn source_preserves_assigned_and_unset_bash_argv0_across_calls() {
    let dir = temp_dir("script");
    let show = dir.join("show.sh");
    let set = dir.join("set.sh");
    let outer = dir.join("outer.sh");
    let main_sh = dir.join("main.sh");

    fs::write(
        &show,
        "echo \"in show: 0=$0 BASH_ARGV0=${BASH_ARGV0-<unset>}\"\n",
    )
    .unwrap();
    fs::write(
        &set,
        "BASH_ARGV0=inner\necho \"in set: 0=$0 BASH_ARGV0=${BASH_ARGV0-<unset>}\"\n",
    )
    .unwrap();
    fs::write(&outer, format!(". \"{}\"\n", show.display())).unwrap();
    fs::write(
        &main_sh,
        format!(
            "BASH_ARGV0=new\n\
             echo \"before: 0=$0 BASH_ARGV0=${{BASH_ARGV0-<unset>}}\"\n\
             . \"{show}\"\n\
             . \"{outer}\"\n\
             echo \"after: 0=$0 BASH_ARGV0=${{BASH_ARGV0-<unset>}}\"\n\
             . \"{set}\"\n\
             echo \"after set: 0=$0 BASH_ARGV0=${{BASH_ARGV0-<unset>}}\"\n\
             unset BASH_ARGV0\n\
             . \"{show}\"\n\
             echo \"after unset+show: 0=$0 BASH_ARGV0=${{BASH_ARGV0-<unset>}}\"\n",
            show = show.display(),
            outer = outer.display(),
            set = set.display(),
        ),
    )
    .unwrap();

    let (code, stdout, stderr) = run_rubash(&[main_sh.to_str().unwrap()]);
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(
        stdout,
        "before: 0=new BASH_ARGV0=new\n\
         in show: 0=new BASH_ARGV0=new\n\
         in show: 0=new BASH_ARGV0=new\n\
         after: 0=new BASH_ARGV0=new\n\
         in set: 0=inner BASH_ARGV0=inner\n\
         after set: 0=inner BASH_ARGV0=inner\n\
         in show: 0=inner BASH_ARGV0=<unset>\n\
         after unset+show: 0=inner BASH_ARGV0=<unset>\n"
    );
}

#[test]
fn source_in_dash_c_preserves_assigned_bash_argv0() {
    let dir = temp_dir("dash_c");
    let show = dir.join("show.sh");
    fs::write(
        &show,
        "echo \"in show: 0=$0 BASH_ARGV0=${BASH_ARGV0-<unset>}\"\n",
    )
    .unwrap();

    let script = format!("BASH_ARGV0=new; . \"{}\"", show.display());
    let (code, stdout, stderr) = run_rubash(&["-c", &script, "orig"]);
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout, "in show: 0=new BASH_ARGV0=new\n");
}
