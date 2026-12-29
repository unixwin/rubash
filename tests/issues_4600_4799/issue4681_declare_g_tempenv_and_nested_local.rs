//! Regression tests for rubash#4681: `declare -g` under tempenv prefixes and
//! nested function locals must update the true global binding without
//! clobbering the visible tempenv or intermediate local cells.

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
fn issue4681_declare_g_inside_tempenv_prefixed_function_updates_global() {
    let stdout = run_rubash(
        r#"
a=bcde
f() { declare -g a=3; echo "f:$a"; }
a=4 f
echo "global:<$a>"

unset u
fu() { declare -g u=3; echo "fu:$u"; }
u=4 fu
echo "u_global:<${u-UNSET}>"

b=10
fb() { declare -gi b+=5; echo "fb:$b"; }
b=4 fb
echo "b_global:<$b>"

c=10
fc() { declare -g -i c; echo "fc:$c"; }
c=4 fc
declare -p c

d=bcde
fd() { declare -ga d=(x y); echo "fd:$d"; }
d=4 fd
declare -p d

e=bcde
fe() { declare -gA e=([k]=v); echo "fe:$e"; }
e=4 fe
declare -p e
"#,
    );
    assert_eq!(
        stdout,
        concat!(
            "f:4\n",
            "global:<3>\n",
            "fu:4\n",
            "u_global:<3>\n",
            "fb:4\n",
            "b_global:<15>\n",
            "fc:4\n",
            "declare -i c=\"10\"\n",
            "fd:4\n",
            "declare -a d=([0]=\"x\" [1]=\"y\")\n",
            "fe:4\n",
            "declare -A e=([k]=\"v\" )\n",
        )
    );
}

#[test]
fn issue4681_declare_g_nested_tempenv_and_print_preserve_visible_cell() {
    let stdout = run_rubash(
        r#"
a=bcde
f2() { declare -g a=3; echo "f2:$a"; }
f1() { a=5 f2; echo "f1:$a"; }
a=4 f1
echo "nested_global:<$a>"

p=bcde
fp() { declare -g -p p; }
p=4 fp

t=bcde
t=4 declare -g t=3
echo "top_global:<$t>"

r=bcde
fr() { declare -gr r=3; echo "fr:$r"; }
r=4 fr
declare -p r

x=bcde
fx() { declare -gx x=3; echo "fx:$x"; }
x=4 fx
declare -p x
"#,
    );
    assert_eq!(
        stdout,
        concat!(
            "f2:5\n",
            "f1:4\n",
            "nested_global:<3>\n",
            "declare -x p=\"4\"\n",
            "top_global:<3>\n",
            "fr:4\n",
            "declare -r r=\"3\"\n",
            "fx:4\n",
            "declare -x x=\"3\"\n",
        )
    );
}

#[test]
fn issue4681_declare_g_nested_locals_and_tempenv_local_update_outermost_global() {
    let stdout = run_rubash(
        r#"
a=global0
f3() { local a=3; declare -g a=99; echo "f3:$a"; }
f2() { local a=2; f3; echo "f2:$a"; }
f1() { local a=1; f2; echo "f1:$a"; }
f1
echo "nested_local_global:<$a>"

b=global0
fb() { local b=2; declare -g b=3; echo "fb:$b"; }
b=4 fb
echo "tempenv_local_global:<$b>"

c=global0
fc2() { declare -g c=3; echo "fc2:$c"; }
fc1() { local c=1; c=4 fc2; echo "fc1:$c"; }
fc1
echo "local_tempenv_global:<$c>"

set -o posix
p=bcde
fposix() { declare -g p=3; echo "fposix:$p"; }
p=4 fposix
echo "posix_global:<$p>"
"#,
    );
    assert_eq!(
        stdout,
        concat!(
            "f3:3\n",
            "f2:2\n",
            "f1:1\n",
            "nested_local_global:<99>\n",
            "fb:2\n",
            "tempenv_local_global:<3>\n",
            "fc2:4\n",
            "fc1:1\n",
            "local_tempenv_global:<3>\n",
            "fposix:4\n",
            "posix_global:<3>\n",
        )
    );
}
