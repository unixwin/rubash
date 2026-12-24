//! Compound array writes from field-split words take a direct path when no
//! later pass can act on a field, and a one-element `unset` edits the array in
//! place. Expected output is GNU bash 5.3.20's for the same script.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr, "", "stderr of {script}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "stdout of {script}"
    );
}

#[test]
fn field_split_compound_writes() {
    check(
        r#"s='ab  é x=1 /a/b.c a,b'; b=($s); declare -p b; b+=($s); echo ${#b[@]}; IFS=:; t='p::q r:'; b=($t); declare -p b; IFS=; b=($s); declare -p b; unset IFS; e=; b=($e); declare -p b"#,
        "declare -a b=([0]=\"ab\" [1]=\"é\" [2]=\"x=1\" [3]=\"/a/b.c\" [4]=\"a,b\")\n10\ndeclare -a b=([0]=\"p\" [1]=\"\" [2]=\"q r\")\ndeclare -a b=([0]=\"ab  é x=1 /a/b.c a,b\")\ndeclare -a b=()\n",
    );
}

#[test]
fn field_split_fields_needing_later_passes() {
    check(
        r#"s='{a,b} "q" a\b $v ` x'; b=($s); declare -p b; set -f; t='* ? [0]=z'; b=($t); declare -p b; set +f; shopt -s nullglob; t='zz* k'; b=($t); declare -p b"#,
        "declare -a b=([0]=\"{a,b}\" [1]=\"\\\"q\\\"\" [2]=\"a\\\\b\" [3]=\"\\$v\" [4]=\"\\`\" [5]=\"x\")\ndeclare -a b=([0]=\"*\" [1]=\"?\" [2]=\"[0]=z\")\ndeclare -a b=([0]=\"k\")\n",
    );
}

#[test]
fn field_split_compound_attributes() {
    check(
        r#"s='ab Cd 1+2'; declare -au u=($s); declare -al l=($s); declare -ai n=(); s='3 1+2'; n+=($s); declare -p u l n; f(){ local -a a=($s); declare -p a; }; f"#,
        "declare -au u=([0]=\"AB\" [1]=\"CD\" [2]=\"1+2\")\ndeclare -al l=([0]=\"ab\" [1]=\"cd\" [2]=\"1+2\")\ndeclare -ai n=([0]=\"3\" [1]=\"3\")\ndeclare -a a=([0]=\"3\" [1]=\"1+2\")\n",
    );
}

#[test]
fn indexed_unset_in_place() {
    check(
        r#"a=(w0 w1 w2 w3 w4); unset 'a[-1]'; declare -p a; unset 'a[0]'; declare -p a; unset 'a[2]'; declare -p a; a[${#a[@]}]=z; unset "a[-1]"; declare -p a; echo ${#a[@]}; unset 'a[1]' 'a[3]'; declare -p a; a[7]=n; declare -p a"#,
        "declare -a a=([0]=\"w0\" [1]=\"w1\" [2]=\"w2\" [3]=\"w3\")\ndeclare -a a=([1]=\"w1\" [2]=\"w2\" [3]=\"w3\")\ndeclare -a a=([1]=\"w1\" [3]=\"w3\")\ndeclare -a a=([1]=\"w1\" [2]=\"z\")\n2\ndeclare -a a=([2]=\"z\")\ndeclare -a a=([2]=\"z\" [7]=\"n\")\n",
    );
}

#[test]
fn indexed_unset_after_overwrites() {
    check(
        r#"a=(x y z); a[1]=Y; a[1]=YY; unset 'a[2]'; declare -p a; unset 'a[1]'; declare -p a; a=(p '[2]="r"' r); unset 'a[2]'; declare -p a; unset 'a[9]'; declare -p a"#,
        "declare -a a=([0]=\"x\" [1]=\"YY\")\ndeclare -a a=([0]=\"x\")\ndeclare -a a=([0]=\"p\" [1]=\"[2]=\\\"r\\\"\")\ndeclare -a a=([0]=\"p\" [1]=\"[2]=\\\"r\\\"\")\n",
    );
}

#[test]
fn assoc_unset_in_place() {
    check(
        r#"declare -A m; m[k]=1; m['a b']='x [k]=1 y'; m[z]=3; unset 'm[z]'; echo ${#m[@]} "${m[k]}" "${m[a b]}"; unset 'm[k]'; echo ${#m[@]} "${m[a b]}"; declare -p m; unset 'm[a b]'; declare -p m"#,
        "2 1 x [k]=1 y\n1 x [k]=1 y\ndeclare -A m=([\"a b\"]=\"x [k]=1 y\" )\ndeclare -A m=()\n",
    );
}

#[test]
fn assoc_unset_after_overwrites() {
    check(
        r#"declare -A m; m[k]=1; m[k]=2; m[z]=3; unset 'm[z]'; echo "${#m[@]}:${m[k]}"; declare -p m"#,
        "1:2\ndeclare -A m=([k]=\"2\" )\n",
    );
}
