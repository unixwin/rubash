//! rubash#4921: `+=` must not treat a plain scalar whose text is `(...)` as
//! an array or compound assignment; only parser-marked compound words
//! (`W_COMPASSIGN`) enter compound array append, and converting an existing
//! scalar (including `""` or `"(cd /a)"`) on `name+=(...)` preserves it as
//! element 0.

use std::process::Command;

fn run_rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4921_scalar_parenthesized_text_stays_scalar_on_append() {
    let (stdout, stderr, code) = run_rubash(
        r#"
v='(cd /a)'
a='';  a+=$v;     declare -p a
b=$v;  b+='; ls'; declare -p b
c=x;   c+="$v";   declare -p c; echo "$c"
d='(a'; d+=')'; d+=tail; declare -p d
k=(1 2); k+=$v;   declare -p k
declare -A h=([a]=1); h+=$v; declare -p h
export e=$v; export e+=z; declare -p e
f=$v;  f+=(9);    declare -p f
g='';  g+=(1);    declare -p g
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "declare -- a=\"(cd /a)\"\n",
            "declare -- b=\"(cd /a); ls\"\n",
            "declare -- c=\"x(cd /a)\"\n",
            "x(cd /a)\n",
            "declare -- d=\"(a)tail\"\n",
            "declare -a k=([0]=\"1(cd /a)\" [1]=\"2\")\n",
            "declare -A h=([0]=\"(cd /a)\" [a]=\"1\" )\n",
            "declare -x e=\"(cd /a)z\"\n",
            "declare -a f=([0]=\"(cd /a)\" [1]=\"9\")\n",
            "declare -a g=([0]=\"\" [1]=\"1\")\n",
        )
    );
}

#[test]
fn issue4921_declare_local_export_and_integer_array_scalar_append() {
    let (stdout, stderr, code) = run_rubash(
        r#"
v='(cd /a)'
declare x=$v; declare x+=tail; declare -p x
declare y=$v; declare y=newval; declare -p y
fn() { local lx=$v; local lx+=tail; declare -p lx; }; fn
s=$v; declare s+=(9); declare -p s
e=''; declare e+=(1); declare -p e
unset u; u+=(1); declare -p u
declare -a du; du+=(1); declare -p du
declare -ai ia=(10 20); ia+="(1+2)"; declare -p ia
export ex=$v; export ex+=(9); declare -p ex
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "declare -- x=\"(cd /a)tail\"\n",
            "declare -- y=\"newval\"\n",
            "declare -- lx=\"(cd /a)tail\"\n",
            "declare -a s=([0]=\"(cd /a)\" [1]=\"9\")\n",
            "declare -a e=([0]=\"\" [1]=\"1\")\n",
            "declare -a u=([0]=\"1\")\n",
            "declare -a du=([0]=\"1\")\n",
            "declare -ai ia=([0]=\"13\" [1]=\"20\")\n",
            "declare -ax ex=([0]=\"(cd /a)\" [1]=\"9\")\n",
        )
    );
}
