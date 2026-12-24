//! Pattern substitution and case modification with glob patterns: the
//! single-pass matcher must keep GNU leftmost-longest results. Expected bytes
//! are GNU bash 5.3.20 output.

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
fn fixed_width_classes() {
    check(
        r##"s=abcabcabc; echo "${s//[bc]/X} ${s//[bc]a/_} ${s/[!a]?/<&>} ${s//[[:alpha:]][a-b]/(&)} ${s//?/.}""##,
        "aXXaXXaXX ab_b_bc a<bc>abcabc (ab)(ca)b(ca)bc .........\n",
    );
}

#[test]
fn star_segments_are_leftmost_longest() {
    check(
        r##"s=abcabcabc; echo "${s//b*[c]/X}|${s/a*?c/<&>}|${s//[a]*b*[c]/_}|${s//c*c/-}|${s//*[x]/y}|${s//**/z}|${s//?*b/&&}""##,
        "aX|<abcabcabc>|_|ab-|abcabcabc|z|abcabcababcabcabc\n",
    );
}

#[test]
fn negated_class_removal() {
    check(
        r##"v='a-b]c 12'; echo "${v//[![:alpha:]]}|${v//[![:digit:]]}|${v//[![.a.]]}|${v//[^a-c]}|${v//[![:digit:]][[:punct:]]}""##,
        "abc|12|a|abc|c 12\n",
    );
}

#[test]
fn trailing_backslash_and_unclosed_bracket() {
    check(r##"t='[a[b'; echo "${t//[/X} ${t//[a/Y}""##, "XaXb Y[b\n");
}

#[test]
fn nocase_and_patsub_off() {
    check(
        r##"shopt -s nocasematch; s=aAbBcC; echo "${s//[b]/<&>} ${s//a*B/x}"; shopt -u patsub_replacement; echo "${s//[b]/<&>}""##,
        "aA<b><B>cC xcC\naA<&><&>cC\n",
    );
}

#[test]
fn arrays_and_positionals() {
    check(
        r##"a=(abc cab ''); set -- xbx bbb; printf '<%s>' "${a[@]//[b]/&&}" "${@//b?/Q}" "${a[@]^^[ac]}"; echo"##,
        "<abbc><cabb><><xQ><Qb><AbC><CAb><>\n",
    );
}

#[test]
fn control_chars_and_multibyte() {
    check(
        r##"s=$'a\tb\rc\néé'; printf '%s' "${s//[[:space:]]/_}|${s//é?/E}|${s//[!é]}" | od -An -tx1"##,
        " 61 5f 62 5f 63 5f c3 a9 c3 a9 7c 61 09 62 0d 63\n 0a 45 7c c3 a9 c3 a9\n",
    );
}

#[test]
fn byte_locale_units() {
    check(
        r##"LC_ALL=C; s='héllo'; printf '%s' "${s//?/x}|${s//l*o/Z}|${s//[!a-z]}" | od -An -tx1"##,
        " 78 78 78 78 78 78 7c 68 c3 a9 5a 7c 68 6c 6c 6f\n",
    );
}

#[test]
fn case_mod_repeated_characters() {
    check(
        r##"s='abAB abAB éé'; echo "${s^^[a]}|${s^^[!a]}|${s,,[[:upper:]]}|${s~~[bé]}|${s^^@(a|é)}|${s^^?}|${s^^ab}""##,
        "AbAB AbAB éé|aBAB aBAB ÉÉ|abab abab éé|aBAB aBAB ÉÉ|AbAB AbAB ÉÉ|ABAB ABAB ÉÉ|abAB abAB éé\n",
    );
}

// U+E000 decoded from ANSI-C quoting next to an invalid byte is stored as a
// doubled sentinel, which is one match unit.
#[test]
fn literal_sentinel_beside_invalid_byte_is_removed_by_negated_class() {
    check(
        r##"v=$'\356\200\200\377'; a="${v//[^b]}"; set -- $'b\356\200\200\377b'; printf '%s|' "$a" "${@//[^b]}"; echo"##,
        "|bb|\n",
    );
}

#[test]
fn literal_sentinel_beside_invalid_byte_is_in_no_character_class() {
    check(
        r##"v=$'b\356\200\200\377'; for r in "${v//b[[:punct:]]/X}" "${v//[[:punct:]]/X}" "${v/[[:graph:]][[:graph:]]/X}"; do [[ $r == "$v" ]]; echo $?; done"##,
        "0\n0\n0\n",
    );
}
