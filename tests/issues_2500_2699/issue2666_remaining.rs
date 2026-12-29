//! GNU 5.3.20 reductions from complete.tests and new-exp9.sub.
use std::process::Command;

fn check(name: &str, script: &str, expected: &str) {
    let path = std::env::temp_dir().join(format!("rubash-2666-{name}-{}.sh", std::process::id()));
    std::fs::write(&path, script).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .arg(&path)
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
}

#[test]
fn external_help_is_available_but_not_a_shell_completion() {
    check(
        "help",
        "compgen -A helptopic en\ncompgen -b en\ncompgen -A enabled en\nhelp env >/dev/null\n",
        "enable\nenable\nenable\n",
    );
}

#[test]
fn raw_eval_preserves_the_escaped_dollar_until_reparse() {
    check(
        "eval",
        r#"
a=([0]=A [4]=B)
set -- a
eval L=(\"\${!${1}[@]}\")
printf '<%s>\n' "${L[@]}"
unset L
eval "L=(\"\${!${1}[@]}\")"
printf '<%s>\n' "${L[@]}"
unset L
eval L=("\${!${1}[@]}")
printf '<%s>\n' "${L[@]}"
"#,
        "<0>\n<4>\n<0>\n<4>\n<0>\n<4>\n",
    );
}
