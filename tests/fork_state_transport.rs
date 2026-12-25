//! State handed to a fork-shaped respawn (`&`, `>(...)`, `<(...)`, coproc).

use std::process::Command;

fn run(script: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("WINUXSH_ROOT")
        .env_remove("__RUBASH_SHELL_ROOT")
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// An attribute list past one environment entry crosses in the state file;
/// the child must still apply it.
#[test]
fn attributes_survive_a_large_attribute_list() {
    let out = run(r#"
for ((i = 0; i < 3000; i++)); do declare -i "n_$i=1"; declare -r "r_$i=1"; done
{ declare -p n_1 r_1; n_1=2+3; echo "$n_1"; } & wait
"#);
    assert_eq!(out, "declare -i n_1=\"1\"\ndeclare -r r_1=\"1\"\n5\n");
}
