//! rubash#4924: a child started inside a `while read` loop (via `$(...)` or an
//! inner pipeline) must advance the shared stdin cursor only by the bytes the
//! child actually read, not unconditionally drain the remainder to EOF.
//! Additionally, multiple `$(...)` expansions in the same word must observe
//! earlier siblings' `comsub_stdin_writeback` offset instead of re-reading the
//! same remaining input.

use std::process::Command;

fn run_rubash(script: &str) -> (String, String, Option<i32>) {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let output = Command::new(bin)
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .env("RUBASH_CHILD_BIN", bin)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4924_non_reading_comsub_preserves_loop_stdin() {
    let (stdout, stderr, code) = run_rubash(
        r#"
printf 'a\nb\nc\n' | while read -r l; do
    x=$("$RUBASH_CHILD_BIN" -c 'printf ok')
    printf 'pipe:%s:%s\n' "$l" "$x"
done
while read -r l; do
    x=$("$RUBASH_CHILD_BIN" -c 'printf ok')
    printf 'hs:%s:%s\n' "$l" "$x"
done <<< $'a\nb\nc'
printf 'a\nb\nc\n' | {
    read -r l
    x=$("$RUBASH_CHILD_BIN" -c 'printf ok')
    printf 'brace_head:%s:%s\n' "$l" "$x"
    cat
}
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "pipe:a:ok\n",
            "pipe:b:ok\n",
            "pipe:c:ok\n",
            "hs:a:ok\n",
            "hs:b:ok\n",
            "hs:c:ok\n",
            "brace_head:a:ok\n",
            "b\n",
            "c\n",
        )
    );
}

#[test]
fn issue4924_non_reading_inner_pipeline_preserves_loop_stdin() {
    let (stdout, stderr, code) = run_rubash(
        r#"
printf 'a\nb\nc\n' | while read -r l; do
    "$RUBASH_CHILD_BIN" -c 'printf ok' | cat > /dev/null
    printf 'pipe:%s\n' "$l"
done
while read -r l; do
    "$RUBASH_CHILD_BIN" -c 'printf ok' | cat > /dev/null
    printf 'hs:%s\n' "$l"
done <<< $'a\nb\nc'
while read -r l; do
    "$RUBASH_CHILD_BIN" -c 'printf ok' | cat > /dev/null
    printf 'hd:%s\n' "$l"
done <<'END'
a
b
c
END
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "pipe:a\n", "pipe:b\n", "pipe:c\n", "hs:a\n", "hs:b\n", "hs:c\n", "hd:a\n", "hd:b\n",
            "hd:c\n",
        )
    );
}

#[test]
fn issue4924_same_word_comsubs_share_stdin_cursor() {
    let (stdout, stderr, code) = run_rubash(
        r#"
printf 'a\nb\nc\n' | { read -r l; printf '[%s|%s]\n' "$(cat)" "$(cat)"; }
printf 'a\nb\nc\n' | { read -r l; printf '[%s|%s]\n' "$("$RUBASH_CHILD_BIN" -c 'printf ok')" "$(cat)"; }
exec 0<<< $'a\nb\nc'
while read -r l; do
    x=$("$RUBASH_CHILD_BIN" -c 'printf ok')
    printf 'exec_hs:%s:%s\n' "$l" "$x"
done
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "[b\nc|]\n",
            "[ok|b\nc]\n",
            "exec_hs:a:ok\n",
            "exec_hs:b:ok\n",
            "exec_hs:c:ok\n",
        )
    );
}
