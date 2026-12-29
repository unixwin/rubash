//! `${name@X}` on a plain scalar evaluates from the typed form. Expected
//! output is GNU bash 5.3.20's for the same script.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "stdout of {script}"
    );
}

#[test]
fn every_operator_on_plain_values() {
    check(
        "s='hello World'\nfor o in Q E P A a K k u U L; do eval \"x=\\${s@$o}; echo \\\"$o[$x][\\${s@$o}]\\\"\"; done\ns=\"it's a*b?\"\nfor o in Q E P A a K k u U L; do eval \"x=\\${s@$o}; echo \\\"$o[$x][\\${s@$o}]\\\"\"; done\ns=\nfor o in Q E P A a K k u U L; do eval \"x=\\${s@$o}; echo \\\"$o[$x][\\${s@$o}]\\\"\"; done\nunset s\nfor o in Q E P A a K k u U L; do eval \"x=\\${s@$o}; echo \\\"$o[$x][\\${s@$o}]\\\"\"; done\n",
        "Q[]['hello World']\nE['hello World'][hello World]\nP[hello World][hello World]\nA[hello World][s='hello World']\na[s='hello World'][]\nK[]['hello World']\nk['hello World']['hello World']\nu['hello World'][Hello World]\nU[Hello World][HELLO WORLD]\nL[HELLO WORLD][hello world]\nQ[hello world]['it'\\''s a*b?']\nE['it'\\''s a*b?'][it's a*b?]\nP[it's a*b?][it's a*b?]\nA[it's a*b?][s='it'\\''s a*b?']\na[s='it'\\''s a*b?'][]\nK[]['it'\\''s a*b?']\nk['it'\\''s a*b?']['it'\\''s a*b?']\nu['it'\\''s a*b?'][It's a*b?]\nU[It's a*b?][IT'S A*B?]\nL[IT'S A*B?][it's a*b?]\nQ[it's a*b?]['']\nE[''][]\nP[][]\nA[][s='']\na[s=''][]\nK[]['']\nk['']['']\nu[''][]\nU[][]\nL[][]\nQ[][]\nE[][]\nP[][]\nA[][]\na[][]\nK[][]\nk[][]\nu[][]\nU[][]\nL[][]\n",
    );
}

#[test]
fn every_operator_on_multibyte_and_control_values() {
    check(
        "s='héllo ß'\nfor o in Q E P A a K k u U L; do eval \"x=\\${s@$o}; echo \\\"$o[$x][\\${s@$o}]\\\"\"; done\ns=$'a\\nb\\tc'\nfor o in Q E P A a K k u U L; do eval \"x=\\${s@$o}; echo \\\"$o[$x][\\${s@$o}]\\\"\"; done\ns=$'a\\001b'; printf '%s|' \"${s@Q}\" \"${s@A}\" \"${s@u}\"; echo\ns='a\\tb'; echo \"${s@E}\" \"${s@Q}\"\nLC_ALL=C; s=$'\\xffzé'; printf '%s|' \"${s@Q}\" \"${s@U}\" \"${s@A}\" | od -An -tx1\n",
        "Q[]['héllo ß']\nE['héllo ß'][héllo ß]\nP[héllo ß][héllo ß]\nA[héllo ß][s='héllo ß']\na[s='héllo ß'][]\nK[]['héllo ß']\nk['héllo ß']['héllo ß']\nu['héllo ß'][Héllo ß]\nU[Héllo ß][HÉLLO ß]\nL[HÉLLO ß][héllo ß]\nQ[héllo ß][$'a\\nb\\tc']\nE[$'a\\nb\\tc'][a\nb\tc]\nP[a\nb\tc][a\nb\tc]\nA[a\nb\tc][s=$'a\\nb\\tc']\na[s=$'a\\nb\\tc'][]\nK[][$'a\\nb\\tc']\nk[$'a\\nb\\tc'][$'a\\nb\\tc']\nu[$'a\\nb\\tc'][A\nb\tc]\nU[A\nb\tc][A\nB\tC]\nL[A\nB\tC][a\nb\tc]\n$'a\\001b'|s=$'a\\001b'|A\x01b|\na\tb 'a\\tb'\n 24 27 5c 33 37 37 7a 5c 33 30 33 5c 32 35 31 27\n 7c ff 5a c3 a9 7c 73 3d 24 27 5c 33 37 37 7a 5c\n 33 30 33 5c 32 35 31 27 7c\n",
    );
}

#[test]
fn attributes_and_references() {
    check(
        "declare -i n=5; declare -u up=ab; declare -lx low=CD; declare -r ro=r; declare -t tr=t\nfor v in n up low ro tr; do eval \"echo \\\"\\${$v@a} \\${$v@A} \\${$v@K}\\\"\"; done\ndeclare -i du; echo \"[${du@a}][${du@A}][${du@Q}]\"\ndeclare -n ref=up; echo \"${ref@a} ${ref@A} ${ref@Q}\"\nf() { local s=in; echo \"${s@Q}\"; }; s=out; f; echo \"${s@A}\"\n",
        "i declare -i n='5' '5'\nu declare -u up='AB' 'AB'\nxl declare -xl low='cd' 'cd'\nr declare -r ro='r' 'r'\nt declare -t tr='t' 't'\n[i][declare -i du][]\nu declare -u up='AB' 'AB'\n'in'\ns='out'\n",
    );
}

#[test]
fn prompt_values_that_run_code_run_it_once() {
    check(
        "i=0; s='$((i++))x'; x=${s@P}; echo \"$x $i\"; echo \"${s@P}\" $i\np='${z:=set}'; x=${p@P}; echo \"$x\"\nc='$(echo err >&2)y'; { x=${c@P}; } 2>&1; echo \"$x\"\n",
        "0x 1\n1x 2\nset\nerr\ny\n",
    );
}

#[test]
fn unbound_and_invalid() {
    check(
        "(set -u; x=${nope@Q}; echo no) 2>&1 | sed 's/^.*line [0-9]*: //'\n(set -u; x=${nope@a}; echo \"a[$x]\") 2>&1 | sed 's/^.*line [0-9]*: //'\ns=v; (x=${s@Z}; echo no) 2>&1 | sed 's/^.*line [0-9]*: //'\n(echo \"${s@QQ}\"; echo no) 2>&1 | sed 's/^.*line [0-9]*: //'\n",
        "nope: unbound variable\nnope: unbound variable\n${s@Z}: bad substitution\n${s@QQ}: bad substitution\n",
    );
}
