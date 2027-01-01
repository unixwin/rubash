//! Standalone invocation regressions measured against vendored GNU Bash 5.3.20.
use std::io::Write;
use std::process::{Command, Stdio};

const SHELL: &str = env!("CARGO_BIN_EXE_rubash");

fn shell() -> Command {
    let mut cmd = Command::new(SHELL);
    for name in [
        "WINUXSH_ROOT",
        "__RUBASH_SHELL_ROOT",
        "NIU_INVOKED_AS",
        "BASH_ARGV0",
        "SHELLOPTS",
        "BASHOPTS",
        "BASH_ENV",
        "ENV",
        "POSIXLY_CORRECT",
        "HISTFILE",
        "HISTIGNORE",
        "HISTCONTROL",
        "BASHDB_START_FILE",
    ] {
        cmd.env_remove(name);
    }
    cmd.env("LC_ALL", "C");
    cmd
}

fn check(cmd: &mut Command, input: &str, out: &str, err: &str, status: i32) {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8(result.stdout).unwrap(), out);
    assert_eq!(String::from_utf8(result.stderr).unwrap(), err);
    assert_eq!(result.status.code(), Some(status));
}

#[test]
fn f44_dash_disables_both_traces_and_ends_options() {
    check(
        &mut shell(),
        "set -xv\nset -\necho \"$-\"\necho after\n",
        "hBs\nafter\n",
        "set -\n+ set -\n",
        0,
    );
    check(
        shell().args(["-c", "set - -u; echo \"$- $1\""]),
        "",
        "hBc -u\n",
        "",
        0,
    );
}

#[test]
fn a06_plus_is_an_empty_option_word() {
    check(
        shell().args([
            "-c",
            r#"set -- -x '' 'two words'
set +
echo "status=$?"
echo "n=$# flags=$-"
for arg; do printf '<%s>\n' "$arg"; done
set + -u
echo "$# $-"
set + new
echo "$# $1"
set + --
echo "$#""#,
        ]),
        "",
        "status=0\nn=3 flags=hBc\n<-x>\n<>\n<two words>\n3 huBc\n1 new\n0\n",
        "",
        0,
    );
}

#[test]
fn i30_privileged_child_ignores_exported_options() {
    check(
        shell()
            .env("SHELLOPTS", "noglob:nounset")
            .env("BASHOPTS", "nullglob")
            .args(["-p", "-c", "echo \"$-\"; shopt -p nullglob"]),
        "",
        "hpBc\nshopt -u nullglob\n",
        "",
        1,
    );
}

#[test]
fn l07_set_changes_live_shopt_before_bashopts_republication() {
    check(shell().args(["-c", r#"set +o interactive-comments
shopt -p interactive_comments
echo "$SHELLOPTS"
case :$BASHOPTS: in *:interactive_comments:*) echo old;; esac
shopt -s nullglob
case :$BASHOPTS: in *:interactive_comments:*) echo stale;; *) echo refreshed;; esac
set -o interactive-comments
shopt -p interactive_comments"#]), "",
        "shopt -u interactive_comments\nbraceexpand:hashall\nold\nrefreshed\nshopt -s interactive_comments\n","",0);
}

#[test]
fn s39_shopt_writes_republish_shellopts() {
    check(shell().args(["-c", r#"shopt -p interactive_comments
shopt -u interactive_comments
echo "$? $-|$SHELLOPTS"
shopt -qo interactive-comments
echo "$?"
shopt -s interactive_comments
shopt -qo interactive-comments
echo "$? $-|$SHELLOPTS""#]), "",
        "shopt -s interactive_comments\n0 hBc|braceexpand:hashall\n1\n0 hBc|braceexpand:hashall:interactive-comments\n", "", 0);
}

fn listing(args: &[&str], enabled: &[&str]) {
    let names = "allexport braceexpand emacs errexit errtrace functrace hashall histexpand history ignoreeof interactive-comments keyword monitor noclobber noexec noglob nolog notify nounset onecmd physical pipefail posix privileged verbose vi xtrace";
    let mut expected = String::new();
    for name in names.split_whitespace() {
        let on = matches!(name, "braceexpand" | "hashall" | "interactive-comments")
            || enabled.contains(&name);
        if args.last() == Some(&"+o") {
            expected.push_str(&format!("set {}o {name}\n", if on { "-" } else { "+" }));
        } else {
            expected.push_str(&format!("{name:<15}\t{}\n", if on { "on" } else { "off" }));
        }
    }
    // init_noninteractive runs only after the listing.
    expected.push_str("hBs|braceexpand:hashall:interactive-comments\n");
    check(
        shell().args(args),
        "echo \"$-|$SHELLOPTS\"\n",
        &expected,
        "",
        0,
    );
}

#[test]
fn n21_listing_uses_readline_startup_mode() {
    listing(&["-o"], &["emacs"]);
    listing(&["-o", "vi", "-o"], &["vi"]);
    listing(&["--noediting", "-o"], &[]);
}

#[test]
fn n22_recreate_listing_respects_explicit_editor_changes() {
    listing(&["+o"], &["emacs"]);
    listing(&["+o", "emacs", "+o"], &[]);
    listing(&["+o", "vi", "+o"], &["emacs"]);
}

#[test]
fn n07_login_shopt_tracks_invocation() {
    check(
        shell().args(["-O", "login_shell", "-c", "shopt -p login_shell"]),
        "",
        "shopt -u login_shell\n",
        "",
        1,
    );
    check(
        shell().args([
            "--noprofile",
            "-l",
            "+O",
            "login_shell",
            "-c",
            "shopt -p login_shell",
        ]),
        "",
        "shopt -s login_shell\n",
        "",
        0,
    );
}

#[test]
fn n09_missing_starter_resets_extdebug_and_traces() {
    let starter = "/usr/local/share/bashdb/bashdb-main.inc";
    if [starter, "/usr/share/bashdb/bashdb-main.inc"]
        .iter()
        .any(|p| std::path::Path::new(p).exists())
    {
        return;
    }
    check(shell().args(["-O", "extdebug", "-c", "echo \"$-|$SHELLOPTS\"; shopt -p extdebug", "test-shell"]),
        "", "hBc|braceexpand:hashall:interactive-comments\nshopt -u extdebug\n",
        &format!("test-shell: {starter}: No such file or directory\ntest-shell: warning: cannot start debugger; debugging mode disabled\n"), 1);
}

#[test]
fn n32_stdin_expands_before_recording_and_skips_heredoc_bodies() {
    check(&mut shell(), "set -o history\nset -H\nhistory -s 'echo again'\n!!\ncat <<EOF\n!!\nEOF\nset +H +o history\necho \"$-\"\n",
        "again\n!!\nhBs\n", "echo again\n", 0);
}

#[test]
fn e18_source_records_the_winning_path_element() {
    let dir = std::env::temp_dir().join(format!("rubash-e18-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(
        dir.join("bin/t56-source"),
        "echo \"source=${BASH_SOURCE[0]}\"\n",
    )
    .unwrap();
    check(
        shell().current_dir(&dir).env("PATH", "bin").args([
            "-c",
            ". t56-source\nshopt -u sourcepath\n. t56-source\necho \"status=$?\"",
            "t56",
        ]),
        "",
        "source=bin/t56-source\nstatus=1\n",
        "t56: line 3: t56-source: No such file or directory\n",
        0,
    );
    std::fs::remove_dir_all(dir).unwrap();
}
