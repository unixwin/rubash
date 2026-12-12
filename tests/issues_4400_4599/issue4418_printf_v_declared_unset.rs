//! rubash#4418: `printf -v "name[idx]"` on a `local`-declared unset variable
//! must clear `DECLARED_UNSET_VARS` so `${#name[idx]}` under `set -u` sees the
//! assigned element instead of failing with `unbound variable`.

use std::process::Command;

fn run_rubash(script: &str) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn issue4418_printf_v_indexed_element_visible_to_length_under_nounset() {
    let script = concat!(
        "set -u\n",
        "f() { local w; printf -v \"w[0]\" %s ab; echo \"[${w[0]}] len=${#w[0]}\"; }\n",
        "f\n",
    );
    let (code, stdout, stderr) = run_rubash(script);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "[ab] len=2\n");
}

#[test]
fn issue4418_printf_v_assoc_and_scalar_clear_declared_unset_under_nounset() {
    let script = concat!(
        "set -u\n",
        "f() {\n",
        "  local -A a\n",
        "  printf -v \"a[k]\" %s xyz\n",
        "  local s\n",
        "  printf -v s %s hi\n",
        "  echo \"${a[k]}:${#a[k]}:${s}:${#s}\"\n",
        "}\n",
        "f\n",
    );
    let (code, stdout, stderr) = run_rubash(script);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "xyz:3:hi:2\n");
}
