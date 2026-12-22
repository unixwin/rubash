//! rubash#4696 (follow-up to #4518): here-strings and heredocs opened on
//! fd >= 3 (`exec 4<<< ...` / `exec 4<<EOF`) must share their OS read offset
//! with background subshells (`( ... ) &`), process substitutions (`<(...)`),
//! `coproc` children, and dup'd descriptors (`exec 5<&4`), matching GNU's
//! `here_document_to_fd` open-file-description sharing.

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn herestring_and_heredoc_fd4_share_offset_with_bg_and_procsub() {
    let cases = [
        (
            "bg_subshell_cat",
            "exec 4<<< $'1\\n2\\n3'\nread -r a <&4\n( cat <&4 ) & wait\nread -r b <&4; echo \"a=$a b=$b\"",
            "2\n3\na=1 b=\n",
        ),
        (
            "procsub_cat",
            "exec 4<<< $'1\\n2\\n3'\nread -r a <&4\ncat <(cat <&4)\nread -r b <&4; echo \"a=$a b=$b\"",
            "2\n3\na=1 b=\n",
        ),
        (
            "bg_subshell_read_builtin",
            "exec 4<<< $'1\\n2\\n3'\nread -r a <&4\n( read -r x <&4; echo \"x=$x\" ) & wait\nread -r b <&4; echo \"a=$a b=$b\"",
            "x=2\na=1 b=3\n",
        ),
        (
            "heredoc_fd4_bg",
            "exec 4<<EOF\n1\n2\n3\nEOF\nread -r a <&4\n( cat <&4 ) & wait\nread -r b <&4; echo \"a=$a b=$b\"",
            "2\n3\na=1 b=\n",
        ),
        (
            "heredoc_fd4_procsub",
            "exec 4<<EOF\n1\n2\n3\nEOF\nread -r a <&4\ncat <(cat <&4)\nread -r b <&4; echo \"a=$a b=$b\"",
            "2\n3\na=1 b=\n",
        ),
        (
            "bg_subshell_dup5",
            "exec 4<<< $'1\\n2\\n3'\nexec 5<&4\nread -r a <&4\n( cat <&4 ) & wait\nread -r b <&5; echo \"a=$a b=$b\"",
            "2\n3\na=1 b=\n",
        ),
        (
            "procsub_dup5",
            "exec 4<<< $'1\\n2\\n3'\nexec 5<&4\nread -r a <&4\ncat <(cat <&4)\nread -r b <&5; echo \"a=$a b=$b\"",
            "2\n3\na=1 b=\n",
        ),
        (
            "multi_sequential_bg_reads",
            "exec 4<<< $'1\\n2\\n3\\n4'\nread -r a <&4\n( read -r x <&4; echo \"x=$x\" ) & wait\n( read -r y <&4; echo \"y=$y\" ) & wait\nread -r b <&4; echo \"a=$a b=$b\"",
            "x=2\ny=3\na=1 b=4\n",
        ),
    ];

    for (name, script, expected) in cases {
        let out = run_script(script);
        assert!(
            out.status.success(),
            "{name}: status={:?} stderr={:?}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr),
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            expected,
            "{name}: stdout mismatch"
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            "",
            "{name}: unexpected stderr"
        );
    }
}

#[test]
fn herestring_fd4_shares_offset_with_coproc() {
    let script = concat!(
        "exec 4<<< $'1\\n2\\n3'\n",
        "read -r a <&4\n",
        "coproc { cat <&4; }\n",
        "cat <&${COPROC[0]}\n",
        "wait $COPROC_PID\n",
        "read -r b <&4\n",
        "echo \"a=$a b=$b\"\n",
    );
    let out = run_script(script);
    assert!(
        out.status.success(),
        "status={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "2\n3\na=1 b=\n");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

#[test]
fn herestring_fd_prefix_dup_procsub_shares_offset() {
    let out = run_script(
        r#"
exec 4<<< $'a\nb'
: 5<&4 > >(IFS= read -r -u5 x; printf 'child:%s\n' "$x")
wait
IFS= read -r -u4 y
printf 'parent:%s\n' "$y"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "child:a\nparent:b\n");
}

#[test]
fn herestring_fd_promotion_preserves_raw_bytes() {
    let out = run_script(
        r#"
exec 4<<< $'\377X'
{ :; } &
wait
cat <&4
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(out.stdout, b"\xffX\n");
}

#[cfg(unix)]
#[test]
fn herestring_fd_promotion_works_under_restrictive_umask() {
    let out = run_script(
        r#"
umask 0777
exec 4<<< $'a\nb'
(read -r x <&4; printf 'child:%s\n' "$x") &
wait
read -r y <&4
printf 'parent:%s\n' "$y"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "child:a\nparent:b\n");
}

#[test]
fn herestring_fd_subshell_procsub_preserves_shared_offset() {
    let out = run_script(
        r#"
exec 4<<< $'A\nB'
(cat <(true); read -r x <&4; printf 'sub:%s\n' "$x")
read -r y <&4
printf 'parent:%s\n' "$y"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "sub:A\nparent:B\n");
}

#[test]
fn herestring_fd_redirect_save_preserves_promoted_alias() {
    let out = run_script(
        r#"
exec 4<<< $'a\nb'
exec 5<&4
{ { :; } & wait; } 4</dev/null
IFS= read -r -u5 x
IFS= read -r -u4 y
printf 'x=%s y=%s\n' "$x" "$y"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "x=a y=b\n");
}

#[test]
fn herestring_fd_comsub_procsub_preserves_shared_offset() {
    let out = run_script(
        r#"
exec 4<<< $'A
B'
out=$(cat <(true); read -r x <&4; printf '%s' "$x")
read -r y <&4
printf 'comsub:%s parent:%s
' "$out" "$y"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "comsub:A parent:B
"
    );
}

#[test]
fn herestring_fd_comsub_promotion_external_and_close_preserve_parent_offset() {
    let out = run_script(
        r#"
exec 4<<< $'A
B
C'
out=$(cat <(true); read -r x <&4; exec 4<&-; printf '%s' "$x")
read -r y <&4
rest=$(cat <&4)
printf 'comsub:%s parent:%s rest:%s
' "$out" "$y" "$rest"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "comsub:A parent:B rest:C
"
    );
}
