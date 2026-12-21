//! Issue rubash#4924 regression: an external child started inside a `while read`
//! loop or `{ ...; }` group reading from a pipe (`FUNCTION_STDIN`) or
//! here-string (`FdReadEndpoint::Text`) — whether inside `$(...)` or as stage 0
//! of a pipeline — must only advance the shared fd-0 cursor by the bytes the
//! child actually read, never draining the rest of the loop's input when the
//! child reads nothing.
//!
//! Also verifies sequential command substitutions in the same word expansion
//! (`echo $(reader) $(reader)`) observe the first substitution's consumption
//! rather than replaying the same unread tail.

use std::process::{Command, Stdio};

fn run_rubash(script: &str) -> (Option<i32>, String, String) {
    let rubash_bin = env!("CARGO_BIN_EXE_rubash");
    let output = Command::new(rubash_bin)
        .arg("-c")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("RUBASH_TEST_BIN", rubash_bin)
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .output()
        .expect("run rubash");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n"),
    )
}

#[test]
fn issue4924_non_reading_external_in_comsub_and_pipeline_preserves_loop_stdin() {
    let script = r#"
p() { printf 'a\nb\nc\n'; }

# 1. Single external command in $(...) inside piped while-read loop
out1=$(p | while read -r l; do x=$("$RUBASH_TEST_BIN" -c 'echo ok'); printf '%s ' "$l"; done)
printf '1:%s\n' "$out1"

# 2. Non-reading external as stage 0 of a pipeline inside piped while-read loop
out2=$(p | while read -r l; do "$RUBASH_TEST_BIN" -c 'echo ok' | "$RUBASH_TEST_BIN" -c 'while IFS= read -r _; do :; done'; printf '%s ' "$l"; done)
printf '2:%s\n' "$out2"

# 3. Single external command in $(...) inside here-string while-read loop
out3=$(while read -r l; do x=$("$RUBASH_TEST_BIN" -c 'echo ok'); printf '%s ' "$l"; done <<< $'a\nb\nc')
printf '3:%s\n' "$out3"

# 4. Non-reading external in $(...) inside piped group before remaining reads
out4=$(p | { read -r l; x=$("$RUBASH_TEST_BIN" -c 'echo ok'); while read -r r; do printf '%s ' "$r"; done; })
printf '4:%s\n' "$out4"

# 5. Non-reading external as stage 0 of a pipeline inside here-string while-read loop
out5=$(while read -r l; do "$RUBASH_TEST_BIN" -c 'echo ok' | "$RUBASH_TEST_BIN" -c 'while IFS= read -r _; do :; done'; printf '%s ' "$l"; done <<< $'a\nb\nc')
printf '5:%s\n' "$out5"

# 6. Non-reading external with stderr redirect as stage 0 of a pipeline
out6=$(p | while read -r l; do "$RUBASH_TEST_BIN" -c 'echo ok' 2>/dev/null | "$RUBASH_TEST_BIN" -c 'while IFS= read -r _; do :; done'; printf '%s ' "$l"; done)
printf '6:%s\n' "$out6"
"#;
    let (code, stdout, stderr) = run_rubash(script);
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(
        stdout,
        "1:a b c \n2:a b c \n3:a b c \n4:b c \n5:a b c \n6:a b c \n"
    );
}

#[test]
fn issue4924_sequential_comsubs_in_same_word_expansion_do_not_replay_stdin() {
    let script = r#"
p() { printf 'a\nb\nc\n'; }

# Two single-external comsubs in one command: second must see EOF after first drains
out1=$(p | {
    read -r l
    printf '%s|%s\n' \
        "$("$RUBASH_TEST_BIN" -c 'while IFS= read -r x; do printf "%s," "$x"; done')" \
        "$("$RUBASH_TEST_BIN" -c 'while IFS= read -r x; do printf "%s," "$x"; done')"
})
printf '1:%s\n' "$out1"

# Single-external comsub followed by multi-command subshell comsub
out2=$(p | {
    read -r l
    printf '%s|%s\n' \
        "$("$RUBASH_TEST_BIN" -c 'while IFS= read -r x; do printf "%s," "$x"; done')" \
        "$("$RUBASH_TEST_BIN" -c 'while IFS= read -r x; do printf "%s," "$x"; done'; :)"
})
printf '2:%s\n' "$out2"

# Multi-command subshell comsub followed by single-external comsub
out3=$(p | {
    read -r l
    printf '%s|%s\n' \
        "$("$RUBASH_TEST_BIN" -c 'while IFS= read -r x; do printf "%s," "$x"; done'; :)" \
        "$("$RUBASH_TEST_BIN" -c 'while IFS= read -r x; do printf "%s," "$x"; done')"
})
printf '3:%s\n' "$out3"
"#;
    let (code, stdout, stderr) = run_rubash(script);
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(stdout, "1:b,c,|\n2:b,c,|\n3:b,c,|\n");
}
