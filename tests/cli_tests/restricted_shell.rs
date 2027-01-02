//! GNU Bash 5.3.20, flags.c:133-134 and builtins/shopt.def:750.
//! The enforcement flag and the shopt are independent shell state.

use std::fs;

fn check(script: &str, expected: &str, status: i32) {
    let output = crate::rubash_command()
        .env_remove("BASH_ENV")
        .env_remove("BASHOPTS")
        .env_remove("SHELLOPTS")
        .args(["-c", script])
        .output()
        .unwrap();
    assert_eq!(output.stderr, b"", "{script}");
    assert_eq!(output.stdout, expected.as_bytes(), "{script}");
    assert_eq!(output.status.code(), Some(status), "{script}");
}

#[test]
fn runtime_flag_does_not_change_queries_or_refresh_the_shopt() {
    check(
        r#"set -r
shopt -s nullglob
shopt -q restricted_shell
echo "$- $?"
case :$BASHOPTS: in *:restricted_shell:*) echo leaked;; esac
shopt -p restricted_shell"#,
        "hrBc 1\nshopt -u restricted_shell\n",
        1,
    );
}

#[test]
fn first_explicit_write_wins_for_both_modes() {
    for mode in ["-s", "-u"] {
        let write = format!("shopt {mode} restricted_shell");
        check(
            &format!("set -r; {write}; shopt -p restricted_shell"),
            "shopt -s restricted_shell\n",
            0,
        );
        check(
            &format!("{write}; set -r; shopt -u restricted_shell; shopt -p restricted_shell"),
            "shopt -u restricted_shell\n",
            1,
        );
    }
}

#[test]
fn subshell_inherits_saved_state_and_isolates_its_own_writes() {
    check(
        "(shopt -u restricted_shell); set -r; shopt -u restricted_shell; shopt -p restricted_shell",
        "shopt -s restricted_shell\n",
        0,
    );
    check(
        r#"shopt -s restricted_shell
(set -r; shopt -s restricted_shell; shopt -p restricted_shell)
echo "$-""#,
        "shopt -u restricted_shell\nhBc\n",
        0,
    );
}

#[test]
fn local_dash_keeps_the_first_write_and_the_live_restriction() {
    check(
        r#"f() { local -; shopt -s restricted_shell; set -r; }
f
shopt -u restricted_shell
echo "$-"
shopt -p restricted_shell"#,
        "hrBc\nshopt -u restricted_shell\n",
        1,
    );
}

// GNU shell.c:682-744 main. A first write during startup sees the
// cleared flag. Its saved value cannot cancel enforcement in the body.
#[test]
fn bash_env_runs_before_cd_and_readonly_restrictions() {
    let dir = std::env::temp_dir().join(format!("rubash-restricted-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("startup.sh"),
        "echo \"$-\"; shopt -p restricted_shell; PATH=$PATH; cd .; echo cd=$?; shopt -u restricted_shell\n",
    )
    .unwrap();
    fs::write(
        dir.join("case.sh"),
        "echo \"$-\"; shopt -s restricted_shell; shopt -p restricted_shell\nPATH=x\ncd .\n",
    )
    .unwrap();
    for (flags, saved) in [
        (&["-r"][..], "-u"),
        (&["--restricted"][..], "-u"),
        // shell.c:576 run_shopt_alist precedes clearing the live flag.
        (&["-O", "restricted_shell", "-r"][..], "-s"),
        (&["-r", "+O", "restricted_shell"][..], "-s"),
    ] {
        let output = crate::rubash_command()
            .current_dir(&dir)
            .env("BASH_ENV", "startup.sh")
            .env_remove("BASHOPTS")
            .env_remove("SHELLOPTS")
            .args(flags)
            .arg("case.sh")
            .output()
            .unwrap();
        assert_eq!(
            output.stdout,
            format!("hB\nshopt -s restricted_shell\ncd=0\nhrB\nshopt {saved} restricted_shell\n")
                .as_bytes()
        );
        assert_eq!(
            output.stderr,
            b"case.sh: line 2: PATH: readonly variable\ncase.sh: line 3: cd: restricted\n"
        );
        assert_eq!(output.status.code(), Some(1));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn plus_r_cannot_cancel_a_pending_restriction() {
    let output = crate::rubash_command()
        .args(["-r", "+r", "-c", "echo unexpected"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("+r: invalid option"));
}

#[test]
fn stdin_startup_sees_s_before_r() {
    use std::process::Stdio;

    let dir = std::env::temp_dir().join(format!("rubash-restricted-stdin-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("startup.sh"), "echo \"$-\"; cd .\n").unwrap();
    fs::write(dir.join("stdin.sh"), "echo \"$-\"; cd .\n").unwrap();
    let output = crate::rubash_command()
        .current_dir(&dir)
        .env("BASH_ENV", "startup.sh")
        .env_remove("SHELLOPTS")
        .args(["-s", "-r"])
        .stdin(Stdio::from(fs::File::open(dir.join("stdin.sh")).unwrap()))
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(output.stdout, b"hBs\nhrBs\n");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr)
            .matches("cd: restricted")
            .count(),
        1
    );
}
