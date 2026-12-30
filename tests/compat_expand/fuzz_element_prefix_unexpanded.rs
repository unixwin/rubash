//! `name[sub]=value` in front of a command is rejected as written: GNU
//! variables.c:3536 assign_in_env checks the name before it expands anything.
//! `export`/`readonly` name the word up to the `=` after the subscript
//! (setattr.def:203, general.c:480). Expectations are GNU bash 5.3.20 output.

use std::process::Command;

fn run(script: &str) -> (String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script, "sh"])
        .output()
        .expect("run rubash");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (text(&output.stdout), text(&output.stderr))
}

/// The subjects of the `not a valid identifier` lines, one per line.
fn subjects(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .map(|line| line.split_once('`').map_or(line, |(_, rest)| rest))
        .map(|rest| rest.split("': not a valid").next().unwrap_or(rest))
        .collect()
}

#[test]
fn rejected_prefix_is_not_expanded() {
    for (script, stdout, names) in [
        (
            "i=1; a[$((i+=1))]=x true; echo $i",
            "1\n",
            vec!["a[$((i+=1))]"],
        ),
        (
            "a[0]=$(echo RAN >&2) echo ok; a[${n:=5}]=x echo \"[$n]\"",
            "ok\n[]\n",
            vec!["a[0]", "a[${n:=5}]"],
        ),
        (
            "c='echo p'; i=1; a[i+=1]=x a[$((i+=1))]+=y $c hi; echo $i",
            "p hi\n1\n",
            vec!["a[i+=1]", "a[$((i+=1))]"],
        ),
        ("set -u; a[$nope]=x echo on", "on\n", vec!["a[$nope]"]),
        (
            "declare -A h; h[a=b]=x echo A; h[\"k 1\"]=x echo B",
            "A\nB\n",
            vec!["h[a=b]", "h[\"k 1\"]"],
        ),
    ] {
        let (out, err) = run(script);
        assert_eq!(out, stdout, "{script}\n{err}");
        assert_eq!(subjects(&err), names, "{script}");
    }
}

#[test]
fn assignment_after_a_rejected_prefix_is_not_split() {
    let (out, err) =
        run("v='x  y'; a[0]=5 b=$v c='$HOME' d=\"p q\" eval 'echo \"$b|$c|$d\"'; echo \"[$b]\"");
    assert_eq!(out, "x  y|$HOME|p q\n[]\n", "{err}");
    assert_eq!(subjects(&err), ["a[0]"]);
}

#[test]
fn statement_words_after_an_element_assignment_are_not_split() {
    let (out, err) = run(
        "x='1  2'; t[1]=6 y=$x z=$(echo p q) t[2]=$x y+=$x; echo \"$?|${t[1]}|$y|$z|${t[2]}\"\n\
         set -- 'p  q' r; IFS=,; t[1]=1 y=$@ z=$*; echo \"$y|$z\"",
    );
    let expected = "0|6|1  21  2|p q|1  2\np  q r|p  q,r\n";
    assert_eq!((out.as_str(), err.as_str()), (expected, ""));
}

#[test]
fn prefix_is_a_real_assignment_when_no_command_is_left() {
    let (out, err) = run("i=1; b=2 a[$((i+=1))]=x c=3 $nope; echo \"$i $b$c ${!a[@]} ${a[2]}\"");
    assert_eq!((out.as_str(), err.as_str()), ("2 23 2 x\n", ""));
}

#[test]
fn other_rejections_name_the_word_as_written() {
    let (out, err) = run("export a[i+=1]=x v=1 'a[k]]=x'; readonly a[i==1]+=x; echo $v");
    assert_eq!(out, "1\n");
    assert_eq!(subjects(&err), ["a[i+=1]", "a[k]]=x", "a[i==1]"]);
    let (_, err) = run("declare -A h; h[a=b]=(1)");
    assert!(
        err.ends_with(": h[a=b]: cannot assign list to array member\n"),
        "{err}"
    );
}
