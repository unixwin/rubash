//! rubash#4842: direct and indirect parameter transforms (`@Q`, `@U`, `@u`,
//! `@L`, `@E`, `@P`, `@K`, `@k`, `@A`, `@a`) on special parameters (`#`, `?`,
//! `-`, `$`, `!`) and indirect positional targets (`0`, `1`, ...).

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn direct_special_parameter_transforms_match_gnu() {
    let out = run_script(
        r#"
set -- a b c
printf 'hash:%s|%s|%s|%s|%s|%s|%s
' "${#@Q}" "${#@U}" "${#@E}" "${#@K}" "${#@k}" "${#@A}" "${#@a}"
false
printf 'qmark:%s|%s|%s|%s|%s|%s
' "${?@Q}" "${?@U}" "${?@E}" "${?@K}" "${?@A}" "${?@a}"
flags="$-"
printf 'flags:%s|%s|%s|%s
' "${-@Q}" "${-@U}" "${-@L}" "${-@E}"
pid="$$"
test "${$@Q}" = "'$pid'" && echo "pid_q=ok"
test "${$@U}" = "$pid" && echo "pid_u=ok"
test "${$@E}" = "$pid" && echo "pid_e=ok"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0], "hash:'3'|3|3|'3'|'3'||");
    assert_eq!(lines[1], "qmark:'1'|1|1|'1'||");
    // `$-` contains letters (e.g. hBc); verify @Q wraps in single quotes and @U/@L fold case.
    let flags_parts: Vec<&str> = lines[2]
        .strip_prefix("flags:")
        .expect("flags prefix")
        .split('|')
        .collect();
    assert_eq!(flags_parts.len(), 4);
    assert!(
        flags_parts[0].starts_with('\'') && flags_parts[0].ends_with('\''),
        "expected quoted flags, got {:?}",
        flags_parts[0]
    );
    let raw_flags = flags_parts[3];
    assert!(!raw_flags.is_empty());
    assert_eq!(flags_parts[0], format!("'{raw_flags}'"));
    assert_eq!(flags_parts[1], raw_flags.to_ascii_uppercase());
    assert_eq!(flags_parts[2], raw_flags.to_ascii_lowercase());
    assert_eq!(lines[3], "pid_q=ok");
    assert_eq!(lines[4], "pid_u=ok");
    assert_eq!(lines[5], "pid_e=ok");
}

#[test]
fn indirect_special_and_positional_transforms_match_gnu() {
    let out = run_script(
        r#"
set -- "a b" "c"
ref='#'
printf 'ind_hash:%s|%s|%s|%s|%s|%s
' "${!ref@Q}" "${!ref@U}" "${!ref@E}" "${!ref@K}" "${!ref@A}" "${!ref@a}"
ref='?'
false
printf 'ind_qmark:%s|%s|%s|%s|%s|%s
' "${!ref@Q}" "${!ref@U}" "${!ref@E}" "${!ref@K}" "${!ref@A}" "${!ref@a}"
ref='-'
flags="$-"
printf 'ind_flags:%s|%s|%s|%s
' "${!ref@Q}" "${!ref@U}" "${!ref@L}" "${!ref@E}"
ref='$'
pid="$$"
test "${!ref@Q}" = "'$pid'" && echo "ind_pid_q=ok"
test "${!ref@U}" = "$pid" && echo "ind_pid_u=ok"
ref='!'
printf 'ind_bang_unset:%s|%s|%s
' "${!ref@Q}" "${!ref@U}" "${!ref@K}"
true &
bg=$!
wait "$bg"
test "${!ref@Q}" = "'$bg'" && echo "ind_bang_q=ok"
test "${!ref@U}" = "$bg" && echo "ind_bang_u=ok"
ref='1'
printf 'ind_pos1:%s|%s|%s
' "${!ref@Q}" "${!ref@U}" "${!ref@K}"
set -- '#' '?' '-' '$'
printf 'pos_ind:%s|%s
' "${!1@Q}" "${!2@Q}"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0], "ind_hash:'2'|2|2|'2'||");
    assert_eq!(lines[1], "ind_qmark:'1'|1|1|'1'||");
    let flags_parts: Vec<&str> = lines[2]
        .strip_prefix("ind_flags:")
        .expect("ind_flags prefix")
        .split('|')
        .collect();
    assert_eq!(flags_parts.len(), 4);
    let raw_flags = flags_parts[3];
    assert!(!raw_flags.is_empty());
    assert_eq!(flags_parts[0], format!("'{raw_flags}'"));
    assert_eq!(flags_parts[1], raw_flags.to_ascii_uppercase());
    assert_eq!(flags_parts[2], raw_flags.to_ascii_lowercase());
    assert_eq!(lines[3], "ind_pid_q=ok");
    assert_eq!(lines[4], "ind_pid_u=ok");
    assert_eq!(lines[5], "ind_bang_unset:||");
    assert_eq!(lines[6], "ind_bang_q=ok");
    assert_eq!(lines[7], "ind_bang_u=ok");
    assert_eq!(lines[8], "ind_pos1:'a b'|A B|'a b'");
    assert_eq!(lines[9], "pos_ind:'4'|'0'");
}

#[test]
fn direct_bang_transform_remains_bad_substitution() {
    let out = run_script(r#"echo "${!@Q}""#);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("bad substitution"),
        "expected bad substitution, got stderr={stderr:?}"
    );
}
