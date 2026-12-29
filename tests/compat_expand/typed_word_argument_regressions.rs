//! Argument words, concatenations and assignments made of literal text and
//! typed `${...}` references skip the walker. Expected output is GNU bash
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
fn argument_words_split_glob_and_vanish() {
    check(
        "cd \"$(mktemp -d)\"; touch a.rs b.rs\np() { printf \"<%s>\" \"$@\"; echo \" $#\"; }\ns=abababab; w=\"hello world\"; g=\"*.rs\"; e=; unset u\np ${s%b*} ${#s} ${s^^} ${s:-z} x${s}y$s ${s:2:3} ${s:6} ${s:20}t\np \"${s%b*}-$s\" \"a ${w}*\" \"${e}\" \"${u:-d}\" \"$g\"\np ${w#h} ${g%x} ${e:-z} ${e} ${u} ${w:0:5} ${w:2}\np a$w$g ${s/a/*} ${s:+a?c}\nIFS=b; p ${s#a} ${s:-z} x$s \"${s}\"\n",
        "<abababa><8><ABABABAB><abababab><xababababyabababab><aba><ab><t> 8\n<abababa-abababab><a hello world*><><d><*.rs> 5\n<ello><world><a.rs><b.rs><z><hello><llo><world> 8\n<ahello><world*.rs><*bababab><a?c> 4\n<><a><a><a><a><a><a><a><xa><a><a><a><abababab> 13\n",
    );
}

#[test]
fn concatenated_assignments() {
    check(
        "s=ab/cd; t=\"x y\"; unset u\nx=a${s}b$s; y=\"$s-${s%/*}\"; z=$s:${#t}; w=\"${t} ${u}|${s##*/}\"; echo \"$x|$y|$z|$w\"\ns=a$s; s=a$s; echo \"$s\"\nq=$s$(echo -) r=$q$s; echo \"$q $r\"\nn=1 m=a$n o=$m$n; echo \"$m $o\"\ndeclare d=\"v=$t\"; echo \"$d\"\n",
        "aab/cdbab/cd|ab/cd-ab|ab/cd:3|x y |cd\naaab/cd\naaab/cd- aaab/cd-aaab/cd\na1 a11\nv=x y\n",
    );
}

#[test]
fn computed_names_are_not_taken_as_stored() {
    // SECONDS counts whole wall-clock seconds. Even a short probe can
    // cross a tick between assignment and either expansion.
    check(
        r#"p() { [ "$1" = "$2" ] && echo same || echo differs; }
RANDOM=3; a=${RANDOM}; RANDOM=3; b=$RANDOM; p $a $b
RANDOM=3; c=x${RANDOM}y; p $c x${b}y
SECONDS=100; x=a${SECONDS}; case $x in a100|a101) echo same;; esac; case "${SECONDS:-z}" in 100|101) echo v${SECONDS:0:2};; esac
p ${BASHPID:-z} $BASHPID; (y=$BASHPID; p ${BASHPID} $y)
e=$EPOCHSECONDS; f=t${EPOCHSECONDS:0:5}; p $f t${e:0:5}
echo ${LINENO} a${LINENO}b "${LINENO}"
"#,
        "same\nsame\nsame\nv10\nsame\nsame\nsame\n7 a7b 7\n",
    );
}

#[test]
fn a_multibyte_name_tail_is_a_bad_substitution() {
    check(
        "s=abc\necho x${sé}\necho \"a $?\"\n: \"x${s中}y\"\necho \"b $?\"\nprintf '%s\\n' x${s[0]é}\necho \"c $?\"\ny=x${sé}\necho \"d $? $s\"\n",
        "a 1\nb 1\nc 1\nd 1 abc\n",
    );
}
