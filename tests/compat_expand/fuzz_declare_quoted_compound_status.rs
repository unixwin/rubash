//! An arithmetic error in a declaration builtin's compound operand jumps
//! DISCARD (GNU arrayfunc.c:1356 array_expand_index, eval.c:111): status 1,
//! the rest of the list and the later operands are dropped. Expectations
//! are GNU bash 5.3.20 output.

use std::process::Command;

fn rubash(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(args)
        .env_remove("BASH_ENV")
        .output()
        .expect("run rubash")
}

#[test]
fn quoted_compound_error_discards_the_list_with_status_1() {
    let script = r#"
for d in declare typeset readonly export; do
( $d -a a='([1/0]=1)'; echo in ); echo "$d $?"
( $d -a a='([1+]=1)' b=2; echo in )
echo "$d $? ${b-unset}"
done
declare -a c='([0]=x [1/0]=1 [2]=y)' o=2; echo same
echo "next $? ${o-unset}"; declare -p c
declare -a g='([0]=$((1/0)) [1]=y)' o=2; echo same
echo "next $? ${o-unset}"; declare -p g
declare -A h='(k $((1/0)))' o=2; echo same
echo "next $? ${o-unset}"; declare -p h
declare 'e[1/0]=x' o=2; echo same
echo "next $? ${o-unset}"
f(){ local -a a='([1/0]=1)'; echo in; }; f; echo same
echo "next $?"
f
"#;
    let path = std::env::temp_dir().join(format!("rubash-dst-{}.sh", std::process::id()));
    std::fs::write(&path, script.trim_start()).expect("write script");
    let output = rubash(&[path.to_str().expect("utf-8 path")]);
    let _ = std::fs::remove_file(&path);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("bad array subscript"), "stderr={stderr:?}");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "declare 1\ndeclare 1 unset\ntypeset 1\ntypeset 1 unset\nreadonly 1\nreadonly 1 unset\nexport 1\nexport 1 unset\nnext 1 unset\ndeclare -a c=([0]=\"x\")\nnext 1 unset\ndeclare -a g=()\nnext 1 unset\ndeclare -A h=()\nnext 1 unset\nnext 1\n"
    );
}

#[test]
fn quoted_compound_error_under_c_exits_1() {
    for builtin in ["declare", "typeset", "readonly", "export"] {
        for body in ["([1/0]=1)", "([1+]=1)", "([$((1/0))]=1)"] {
            let script = format!("{builtin} -a a='{body}'");
            assert_eq!(rubash(&["-c", &script]).status.code(), Some(1), "{script}");
        }
    }
}
