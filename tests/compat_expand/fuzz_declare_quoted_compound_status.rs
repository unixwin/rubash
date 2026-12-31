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
( trap 'echo "b ${b-unset}"' EXIT; $d -a a='([1+]=1)' b=2; echo in )
echo "$d $?"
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
        "declare 1\nb unset\ndeclare 1\ntypeset 1\nb unset\ntypeset 1\nreadonly 1\nb unset\nreadonly 1\nexport 1\nb unset\nexport 1\nnext 1 unset\ndeclare -a c=([0]=\"x\")\nnext 1 unset\ndeclare -a g=()\nnext 1 unset\ndeclare -A h=()\nnext 1 unset\nnext 1\n"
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

#[test]
fn quoted_compound_nounset_error_exits_noninteractive_shell() {
    let cases = [
        "set -u; declare -a g='([0]=$((RUBASH_REVIEW_MISSING)) [1]=y)'\necho AFTER\n",
        "set -u; declare -a g='([RUBASH_REVIEW_MISSING]=1)'\necho AFTER\n",
        "set -u; declare -A h='([$((RUBASH_REVIEW_MISSING))]=1)'\necho AFTER\n",
        "set -u; f(){ local -a g='([0]=$((RUBASH_REVIEW_MISSING)))'; echo IN; }; f\necho AFTER\n",
        "set -u; readonly -a g='([0]=$((RUBASH_REVIEW_MISSING)))'\necho AFTER\n",
        "set -u; export -a g='([0]=$((RUBASH_REVIEW_MISSING)))'\necho AFTER\n",
    ];
    for (idx, script) in cases.iter().enumerate() {
        let out_c = rubash(&["-c", script]);
        assert_eq!(out_c.status.code(), Some(127), "case {idx} (-c)");
        assert_eq!(
            String::from_utf8_lossy(&out_c.stdout),
            "",
            "case {idx} (-c) stdout must not reach AFTER"
        );
        assert!(
            String::from_utf8_lossy(&out_c.stderr).contains("unbound variable"),
            "case {idx} (-c) stderr={:?}",
            String::from_utf8_lossy(&out_c.stderr)
        );

        let path = std::env::temp_dir().join(format!(
            "rubash-dst-nounset-{}-{idx}.sh",
            std::process::id()
        ));
        std::fs::write(&path, script).expect("write script");
        let out_f = rubash(&[path.to_str().expect("utf-8 path")]);
        let _ = std::fs::remove_file(&path);
        assert_eq!(out_f.status.code(), Some(1), "case {idx} (script)");
        assert_eq!(
            String::from_utf8_lossy(&out_f.stdout),
            "",
            "case {idx} (script) stdout must not reach AFTER"
        );
    }
}

#[test]
fn quoted_compound_nounset_preserves_completed_prefix_operands() {
    let cases = [
        (
            "set -u; trap 'declare -p p a b 2>/dev/null' EXIT; declare -a p=1 a='([0]=ok [RUBASH_REVIEW_MISSING]=x)' b=2",
            "declare -a p=([0]=\"1\")\ndeclare -a a=([0]=\"ok\")\n",
        ),
        (
            "set -u; trap 'declare -p p a b 2>/dev/null' EXIT; declare -a p=1 a='([0]=$((RUBASH_REVIEW_MISSING)))' b=2",
            "declare -a p=([0]=\"1\")\ndeclare -a a=()\n",
        ),
    ];
    for (idx, (script, expected_stdout)) in cases.iter().enumerate() {
        let out = rubash(&["-c", script]);
        assert_eq!(out.status.code(), Some(127), "case {idx}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            *expected_stdout,
            "case {idx} stdout"
        );
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("unbound variable"),
            "case {idx} stderr={:?}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn quoted_compound_nounset_syncs_posix_and_wins_over_oob_prefix() {
    let posix_script = r#"set -u; trap 'set -o | grep "^posix[[:space:]]"' EXIT; declare -a POSIXLY_CORRECT=1 a='([RUBASH_REVIEW_MISSING]=x)'"#;
    let out = rubash(&["-c", posix_script]);
    assert_eq!(out.status.code(), Some(127));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("posix") && stdout.contains("on"),
        "expected posix mode on before fatal nounset exit, stdout={stdout:?}"
    );

    for builtin in ["declare", "export", "readonly"] {
        let script = format!(
            "set -u
{builtin} -a p='([-5]=1)' a='([RUBASH_REVIEW_MISSING]=x)'
echo AFTER
"
        );
        let out = rubash(&["-c", &script]);
        assert_eq!(out.status.code(), Some(127), "{builtin} oob+nounset");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "",
            "{builtin} must not reach AFTER"
        );
    }
}
