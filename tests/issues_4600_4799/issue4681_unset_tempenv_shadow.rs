//! Regression tests for rubash#4681: `unset` on an active temporary-assignment
//! (`tempenv`) shadow pops only that tempenv binding, revealing the underlying
//! binding (outer local, outer tempenv, or global) without corrupting outer
//! local scopes or letting command-exit restore clobber later writes.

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
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

#[test]
fn issue4681_unset_inside_tempenv_prefixed_function_reveals_underlying_binding() {
    let stdout = run_rubash(
        r#"
a=bcde
f() { unset a; echo "f:<$a>"; }
a=4 f
echo "global:<$a>"

b=bcde
fb() { unset b; echo "fb1:<$b>"; unset b; echo "fb2:<${b-UNSET}>"; }
b=4 fb
echo "b_global:<${b-UNSET}>"

c=bcde
fc() { unset c; echo "fc1:<$c>"; c=99; echo "fc2:<$c>"; }
c=4 fc
declare -p c

unset d
fd() { unset d; d=99; }
d=4 fd
declare -p d

e=bcde
fe() { unset e; export e=99; }
e=4 fe
declare -p e

g=bcde
fg() { unset g; echo "fg:<$g>"; }
g=1 g=4 fg
echo "g_global:<$g>"
"#,
    );
    assert_eq!(
        stdout,
        concat!(
            "f:<bcde>\n",
            "global:<bcde>\n",
            "fb1:<bcde>\n",
            "fb2:<UNSET>\n",
            "b_global:<UNSET>\n",
            "fc1:<bcde>\n",
            "fc2:<99>\n",
            "declare -- c=\"99\"\n",
            "declare -- d=\"99\"\n",
            "declare -x e=\"99\"\n",
            "fg:<bcde>\n",
            "g_global:<bcde>\n",
        )
    );
}

#[test]
fn issue4681_unset_tempenv_with_nested_locals_and_nested_tempenv_preserves_outer_scopes() {
    let stdout = run_rubash(
        r#"
a=global0
f2() { unset a; echo "f2:<$a>"; }
f1() { local a=1; a=4 f2; echo "f1:<$a>"; }
f1
echo "global_a:<$a>"

b=bcde
fb2() { unset b; echo "fb2:<$b>"; }
fb1() { b=5 fb2; echo "fb1:<$b>"; }
b=4 fb1
echo "global_b:<$b>"

c=bcde
fc() { local c=2; unset c; echo "fc1:<${c-UNSET}>"; unset c; echo "fc2:<${c-UNSET}>"; }
c=4 fc
echo "global_c:<$c>"
"#,
    );
    assert_eq!(
        stdout,
        concat!(
            "f2:<1>\n",
            "f1:<1>\n",
            "global_a:<global0>\n",
            "fb2:<4>\n",
            "fb1:<4>\n",
            "global_b:<bcde>\n",
            "fc1:<UNSET>\n",
            "fc2:<UNSET>\n",
            "global_c:<bcde>\n",
        )
    );
}

#[test]
fn issue4681_unset_tempenv_prefix_on_unset_localvar_unset_and_posix_mode() {
    let stdout = run_rubash(
        r#"
a=bcde
a=4 unset a
echo "top:<${a-UNSET}>"

b=bcde
fb() { b=4 unset b; echo "fb:<${b-UNSET}>"; }
fb
echo "global_b:<${b-UNSET}>"

shopt -s localvar_unset
c=bcde
fc() { unset c; echo "fc:<${c-UNSET}>"; }
c=4 fc
echo "global_c:<${c-UNSET}>"

set -o posix
d=bcde
fd() { unset d; echo "fd:<${d-UNSET}>"; }
d=4 fd
echo "global_d:<${d-UNSET}>"
"#,
    );
    assert_eq!(
        stdout,
        concat!(
            "top:<bcde>\n",
            "fb:<bcde>\n",
            "global_b:<bcde>\n",
            "fc:<bcde>\n",
            "global_c:<bcde>\n",
            "fd:<bcde>\n",
            "global_d:<bcde>\n",
        )
    );
}
