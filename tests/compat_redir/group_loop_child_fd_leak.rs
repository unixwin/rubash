//! A child started from a loop (or nested compound) inside a redirected
//! `{ ...; }` must not inherit the outer group's undo-save descriptors
//! (GNU's save descriptors are close-on-exec), so `{var}` allocation in
//! the child still starts at fd 10 (rubash#5593).
#![cfg(unix)]

use std::process::Command;

fn run(tag: &str, script: &str) -> (Option<i32>, String, String) {
    let dir =
        std::env::temp_dir().join(format!("rubash-group-loop-fd-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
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
fn child_in_for_loop_inside_redirected_group_starts_var_fd_at_10() {
    let got = run(
        "for-1redir",
        r#"c='exec {v}<<<x; echo "v=$v"'; { for i in 1; do "$BASH" -c "$c"; done; } > out; cat out"#,
    );
    assert_eq!(got, (Some(0), "v=10\n".into(), String::new()));
}

#[test]
fn child_in_for_loop_inside_two_redirect_group_starts_var_fd_at_10() {
    let got = run(
        "for-2redir",
        r#"c='exec {v}<<<x; echo "v=$v"'; { for i in 1; do "$BASH" -c "$c"; done; } > out 2>&1; cat out"#,
    );
    assert_eq!(got, (Some(0), "v=10\n".into(), String::new()));
}

#[test]
fn child_in_while_loop_inside_redirected_group_starts_var_fd_at_10() {
    let got = run(
        "while-1redir",
        r#"c='exec {v}<<<x; echo "v=$v"'; { i=0; while [ "$i" -eq 0 ]; do i=1; "$BASH" -c "$c"; done; } > out; cat out"#,
    );
    assert_eq!(got, (Some(0), "v=10\n".into(), String::new()));
}

#[test]
fn child_after_inner_loop_inside_redirected_group_starts_var_fd_at_10() {
    let got = run(
        "after-loop",
        r#"c='exec {v}<<<x; echo "v=$v"'; { for i in 1; do :; done; "$BASH" -c "$c"; } > out; cat out"#,
    );
    assert_eq!(got, (Some(0), "v=10\n".into(), String::new()));
}

#[test]
fn child_in_nested_redirected_groups_starts_var_fd_at_10() {
    let got = run(
        "nested-groups",
        r#"c='exec {v}<<<x; echo "v=$v"'; { { "$BASH" -c "$c"; } > inner; } > outer; cat inner"#,
    );
    assert_eq!(got, (Some(0), "v=10\n".into(), String::new()));
}
