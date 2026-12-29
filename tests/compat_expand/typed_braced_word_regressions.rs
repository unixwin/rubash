//! Whole-word `${name OP literal}` assignments evaluate from a typed form that
//! skips the pre-scan and the walker passes. Expected output is GNU bash
//! 5.3.20's for the same script.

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
fn operators_on_one_plain_value() {
    check(
        "s=abababab; e=; unset u\nf() { x=$1; printf \"[%s]\" \"$x\"; }\nx=${s:-z}; y=${u:-z}; z=${e:-z}; w=${e-z}; echo \"$x $y $z [$w]\"\nx=${s:+z}; y=${u+z}; z=${e:+z}; w=${e+z}; echo \"$x [$y] [$z] $w\"\nx=${#s}; y=${#u}; z=\"${s%b*}\"; w=${s%%b*}; echo \"$x $y $z $w\"\nx=${s#*b}; y=${s##*b}; z=${s/b/X}; w=${s//b/a/c}; echo \"$x [$y] $z $w\"\nx=${s^^}; y=${s^}; z=${x,,}; w=${s^^b}; echo \"$x $y $z $w\"\nx=${s:=q}; y=${s=q}; z=${s:?m}; w=${s?m}; echo \"$x $y $z $w\"\n",
        "abababab z z []\nz [] [] z\n8 0 abababa a\nababab [] aXababab aa/caa/caa/caa/c\nABABABAB Abababab abababab aBaBaBaB\nabababab abababab abababab abababab\n",
    );
}

#[test]
fn elements_and_indirect_names() {
    check(
        "a=(q w e rtyu); declare -A m=([k3]=v3); n=s; s=hello\nx=${a[3]}; y=${#a[3]}; z=${a[9]:-d}; w=${a[3]^^}; echo \"$x $y $z $w\"\nx=${m[k3]}; y=${m[no]-d}; z=${m[k3]/v/V}; w=${#m[k3]}; echo \"$x $y $z $w\"\nx=${!n}; n=none; y=${!n}; echo \"$x [$y]\"\n",
        "rtyu 4 d RTYU\nv3 d V3 2\nhello []\n",
    );
}

#[test]
fn live_names_are_read_once() {
    check(
        "RANDOM=7; a=${#RANDOM}; b=$RANDOM\nRANDOM=7; c=$RANDOM; d=$RANDOM; [ \"$b\" = \"$d\" ] && echo once\nLINENO=40\nx=${LINENO:-z}; y=${#LINENO}; echo \"$x $y\"\n",
        "once\n4 1\n",
    );
}

#[test]
fn state_changes_between_iterations() {
    check(
        "s=abab; a=(one two)\nfor i in 1 2 3 4 5; do\n  x=${s/A/-}; y=${s^^}; echo \"$x $y ${#s}\"\n  case $i in 1) shopt -s nocasematch;; 2) shopt -u nocasematch; s=é日;; 3) declare -n r=s; s=\"~/q\";; 4) unset s;; esac\ndone\nf() { local s=in; x=${s:-z}; y=${a[1]}; echo \"$x $y\"; }; f\nIFS=b; s=ababa; x=${s%a}; y=\"${s#a}\"; echo \"$x\" \"$y\"\n",
        "abab ABAB 4\n-bab ABAB 4\né日 É日 2\n~/q ~/Q 3\n  0\nin two\nabab baba\n",
    );
}

#[test]
fn errors_still_reported() {
    check(
        "s=v; unset u\n(x=${u:?gone}; echo no) 2>&1 | sed \"s/^.*line [0-9]*: //\"; \n(set -u; x=${u}; echo no) 2>&1 | sed \"s/^.*line [0-9]*: //\"\n(set -u; x=${#u}; echo no) 2>&1 | sed \"s/^.*line [0-9]*: //\"\n(n=bad-; x=${!n}; echo no) 2>&1 | sed \"s/^.*line [0-9]*: //\"\nreadonly u; (x=${u:=w}; echo no) 2>&1 | sed \"s/^.*line [0-9]*: //\"\nx=${s:?m}; echo \"$x\"\n",
        "u: gone\nu: unbound variable\nu: unbound variable\nbad-: invalid variable name\nu: readonly variable\nv\n",
    );
}

// `printf -v m` leaves a bare scalar in an associative array; it is key `0`.
#[test]
fn associative_array_written_by_printf_v() {
    check(
        "declare -A m; printf -v m %s qqq\nx=${m[0]}; y=${#m[0]}; z=${m[k]}; w=${m[k]:-d}; echo \"$x $y [$z] $w\"\ndeclare -A n=([k]=v); x=${n[0]}; y=${#n[0]}; echo \"[$x] $y\"\n",
        "qqq 3 [] d\n[] 0\n",
    );
}

#[test]
fn literal_replacement_is_a_substring_scan() {
    check(
        r##"s=abcabc; e=; x=${s//b/X}; y=${s/b/X}; z="${s//bc/}"; w=${s//Z/X}; v=${e//b/X}; echo "$x $y $z $w [$v]"
shopt -s nocasematch; x=${s//B/X}; y="${s/C/_}"; echo "$x $y"; shopt -u nocasematch
s=aaa; x=${s//aa/b}; y=${s//a/aa}; s='a%b#c'; z=${s//%/=}; w=${s//#/=}; echo "$x $y $z $w""##,
        r##"aXcaXc aXcabc aa abcabc []
aXcaXc ab_abc
ba aaaaaa a=b#c a%b=c
"##,
    );
}

// `${!r}` on a nameref is the name it refers to, not a second indirection.
#[test]
fn nameref_operands_name_their_target() {
    check(
        r##"t=hello; hello=deep; declare -n r=t q=r; v=r
x=${!r}; y="${!q}"; z=${!v}; echo "$x $y $z ${!r}"
x=${r@A}; y="${r@Q}"; z=${#q}; w=${r%lo}; echo "$x $y $z $w"
f() { local -n l=$1; x=${!l}; y=${l#h}; echo "$x $y"; }; f t
declare -n u=unset_target; x=${u:-d}; y=${!u}; echo "$x $y"
"##,
        r##"t t hello t
t='hello' 'hello' 5 hel
t ello
d unset_target
"##,
    );
}
