//! `${v#pat}` / `${v%pat}` and their longest forms with plain glob patterns,
//! cut by the segment matcher. Expected bytes are GNU bash 5.3.20 output.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env("LC_ALL", "C.UTF-8")
        .args(["-c", script])
        .output()
        .expect("run rubash");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "{script}"
    );
    assert_eq!(output.status.code(), Some(0), "{script}");
}

#[test]
fn every_operator_with_classes() {
    check(
        r##"v='ab:cd;ef:gh'; echo "${v#*[:;]}|${v##*[:;]}|${v%[:;]*}|${v%%[:;]*}|${v#??}|${v%[!g]?}""##,
        "cd;ef:gh|gh|ab:cd;ef|ab|:cd;ef:gh|ab:cd;ef:gh\n",
    );
}

#[test]
fn several_stars() {
    check(
        r##"v=abcabcabc; echo "${v#*b*b}|${v##*b*b}|${v%c*c*}|${v%%c*c*}|${v#a*c}|${v##a*[c]}|${v%b*}|${v%%[b]*c}|${v##**a**}|${v#x*}|${v%*x}""##,
        "cabc|c|abcab|ab|abcabc||abcabca|a||abcabcabc|abcabcabc\n",
    );
}

#[test]
fn control_characters_and_newlines() {
    check(
        r##"N=$'\n' S=$'\001'; v="aa${N}b${S}c"; printf '%s|' "${v%%$N*}" "${v#*$N}" "${v%%$S*}" "${v#*$S}" "${v##*[[:cntrl:]]}" | od -An -tx1"##,
        " 61 61 7c 62 01 63 7c 61 61 0a 62 7c 63 7c 63 7c\n",
    );
}

#[test]
fn non_ascii_utf8() {
    check(
        r##"v='é:日本:ß'; echo "${v%%:*}|${v#*:}|${v%Q}|${v##*[:]}|${v%?}|${v#??}""##,
        "é|日本:ß|é:日本:ß|ß|é:日本:|日本:ß\n",
    );
}

#[test]
fn byte_locale_cuts_between_bytes() {
    check(
        r##"LC_ALL=C; v='héllo:日'; printf '%s|' "${v#h?}" "${v%?}" "${v%%:*}" "${v##*[!a-z]}" "${v#*é}" | od -An -tx1"##,
        " a9 6c 6c 6f 3a e6 97 a5 7c 68 c3 a9 6c 6c 6f 3a\n e6 97 7c 68 c3 a9 6c 6c 6f 7c 7c 6c 6c 6f 3a e6\n 97 a5 7c\n",
    );
}

#[test]
fn byte_locale_private_use_pattern() {
    check(
        r##"LC_ALL=C; v=$'a\356\200\200b'; printf '%s|' "${v%%$'\356\200\200'*}" "${v#*$'\356\200\200'}" "${v%$'\356\200\200'}" | od -An -tx1"##,
        " 61 7c 62 7c 61 ee 80 80 62 7c\n",
    );
}

#[test]
fn arrays_positionals_and_backslash() {
    check(
        r##"a=(a.b.c x.y ''); set -- p/q/r s; printf '<%s>' "${a[@]%%[.]*}" "${a[@]##*.}" "${@#*/}" "${@%/*}"; v='a\b\'; p='\'; echo " ${v%$p} ${v%%[\\]*} ${v#*\\}""##,
        "<a><x><><c><y><><q/r><s><p/q><s> a\\b a b\\\n",
    );
}

// Removals decided from one end of the value, without decoding the rest.
#[test]
fn one_end_removals_and_character_loop() {
    check(
        r##"v='aé:b/c*d'; o=; while [ -n "$v" ]; do o="$o<${v%"${v#?}"}>"; v=${v#?}; done; echo "$o"; printf -v p '%*s' 90 ''; p=${p// /é}; w=/$p:$p/; echo "${#w} ${w#*[/:]}|${w##*[/:]}|${w%[/:]*}|${w%%[:]*}" | cksum; u=$'x\356\200\200y'; printf '%s|' "${u%?}" "${u%??}" "${u#??}" "${u#*[y]}" | od -An -tx1"##,
        "<a><é><:><b></><c><*><d>\n2013811783 913\n 78 ee 80 80 7c 78 7c 79 7c 7c\n",
    );
}
