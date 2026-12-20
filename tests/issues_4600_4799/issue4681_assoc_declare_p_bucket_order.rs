//! rubash#4681: associative array `declare -p` bucket iteration order when
//! converting an existing non-assoc variable via compound/element `declare -A`
//! or `declare -gA` (varenv11.sub).
//!
//! GNU bash `declare.def:810-823` + `arrayfunc.c:111 convert_var_to_assoc`:
//! - Converting an existing global non-assoc variable to an associative array
//!   calls `assoc_create(0)` -> 128 buckets (`[zero]` bucket 123 < `[one]` 127).
//! - Creating a fresh associative array (or a function-local one via
//!   `make_local_assoc_variable`) calls `make_new_assoc_variable` -> 1024
//!   buckets (`[one]` bucket 767 < `[zero]` 891).
//! - Re-declaring an already-associative variable preserves its existing table
//!   size (128 stays 128; 1024 stays 1024).

use std::process::Command;

fn run_rubash(script: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    assert!(
        output.status.success(),
        "rubash failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn issue4681_varenv11_declare_ga_convert_uses_128_buckets() {
    let out = run_rubash(
        r#"
func2() {
    declare -gA foo=([zero]=zero [one]=one)
}
foo=help
func2
declare -p foo
unset foo
func2
declare -p foo
"#,
    );
    assert_eq!(
        out,
        "declare -A foo=([zero]=\"zero\" [one]=\"one\" )\n\
         declare -A foo=([one]=\"one\" [zero]=\"zero\" )\n"
    );
}

#[test]
fn issue4681_declare_a_bucket_count_matrix_matches_gnu() {
    let out = run_rubash(
        r#"
unset foo; foo=help; declare -A foo=([zero]=zero [one]=one); declare -p foo
unset foo; declare -A foo=([zero]=zero [one]=one); declare -p foo
unset foo; declare -A foo; declare -A foo=([zero]=zero [one]=one); declare -p foo
unset foo; foo=help; declare -A foo; declare -A foo=([zero]=zero [one]=one); declare -p foo
unset foo; foo=help; declare -A foo[zero]=zero foo[one]=one; declare -p foo
unset foo; declare foo; declare -A foo=([zero]=zero [one]=one); declare -p foo
unset foo; foo=help; declare -A foo=(); foo[zero]=zero; foo[one]=one; declare -p foo
unset foo; foo=help; f() { local -A foo=([zero]=zero [one]=one); declare -p foo; }; f
unset foo; f() { local foo=help; local -A foo=([zero]=zero [one]=one); declare -p foo; }; f
"#,
    );
    assert_eq!(
        out,
        "declare -A foo=([zero]=\"zero\" [one]=\"one\" )\n\
         declare -A foo=([one]=\"one\" [zero]=\"zero\" )\n\
         declare -A foo=([one]=\"one\" [zero]=\"zero\" )\n\
         declare -A foo=([zero]=\"zero\" [one]=\"one\" )\n\
         declare -A foo=([0]=\"help\" [zero]=\"zero\" [one]=\"one\" )\n\
         declare -A foo=([zero]=\"zero\" [one]=\"one\" )\n\
         declare -A foo=([zero]=\"zero\" [one]=\"one\" )\n\
         declare -A foo=([one]=\"one\" [zero]=\"zero\" )\n\
         declare -A foo=([one]=\"one\" [zero]=\"zero\" )\n"
    );
}
