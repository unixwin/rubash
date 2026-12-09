//! rubash#4441 — two field-boundary losses in the `"$@"`/`"$*"` family.
//!
//! (1) Under `set -o posix`, an unquoted `${param+"$@"}` /
//! `${param-"$@"}` (and the same forms inside a double-quoted outer
//! word) collapsed the positional parameters into ONE space-joined
//! field. GNU bash keeps one field per parameter in posix mode exactly
//! as in default mode (modernish posparam.t 008/010, posparam_spc.t
//! 008): the alternate word `"$@"` is a genuine quoted list, and the
//! Interp-221 rule about quotes inside `${...}` does not turn it into
//! scalar text. rubash's alternate-fragment expander took a posix
//! shortcut for any `"`-wrapped fragment — expanding it as one scalar
//! string in a double-quoted context — without exempting fragments
//! that carry a `$@`/`$*`-class list.
//!
//! (2) An unquoted `$*` (or `$@`) in a here-document body leaked the
//! IFS_GLUE whitespace-protection carrier (U+001C) into the text when
//! an element contained whitespace and IFS was null (modernish
//! posparam.t 057: `onethr\x1c eesixten` for `onethr eesixten`). A
//! heredoc body is final text — no field splitting ever consumes the
//! glue — so the embedded walkers must not mark element whitespace in
//! a here-document context at all.
//!
//! Bash 5.3.20 is the oracle for every expectation below.

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn expect(script: &str, want: &str) {
    let (stdout, stderr, code) = rubash(script);
    assert_eq!(stderr, "", "stderr: {stderr:?} script: {script}");
    assert_eq!(code, Some(0), "script: {script}");
    assert_eq!(stdout, want, "script: {script}");
}

/// (1) The minimal repro: posix mode must not collapse `${1+"$@"}`.
#[test]
fn posix_unquoted_braced_plus_quoted_at_keeps_fields() {
    expect(
        r#"f() { printf 'n=%s\n' "$#"; printf '<%s>\n' "$@"; }; set -o posix; set -- abc "def ghi" "x y"; IFS=; f ${1+"$@"}"#,
        "n=3\n<abc>\n<def ghi>\n<x y>\n",
    );
}

/// (1) The `-` form with an unset guard parameter under posix.
#[test]
fn posix_unquoted_braced_minus_quoted_at_keeps_fields() {
    expect(
        r#"f() { printf 'n=%s\n' "$#"; printf '<%s>\n' "$@"; }; set -o posix; unset -v novar; set -- abc "def ghi" "x y"; IFS=; f ${novar-"$@"}"#,
        "n=3\n<abc>\n<def ghi>\n<x y>\n",
    );
}

/// (1) A double-quoted outer word does not rescue the collapse either:
/// `"${1+"$@"}"` is one field per parameter under posix.
#[test]
fn posix_quoted_outer_braced_quoted_at_keeps_fields() {
    expect(
        r#"set -o posix; set -- abc "def ghi" "x y"; IFS=; printf '<%s>\n' "${1+"$@"}""#,
        "<abc>\n<def ghi>\n<x y>\n",
    );
}

/// (1) Guard: the same construction already worked without posix mode
/// and in the `"${1+$@}"` shape; both must stay field-accurate.
#[test]
fn braced_at_forms_without_posix_stay_field_accurate() {
    expect(
        r#"f() { printf 'n=%s\n' "$#"; printf '<%s>\n' "$@"; }; set -- abc "def ghi" "x y"; IFS=; f ${1+"$@"}"#,
        "n=3\n<abc>\n<def ghi>\n<x y>\n",
    );
    expect(
        r#"f() { printf 'n=%s\n' "$#"; printf '<%s>\n' "$@"; }; set -o posix; set -- abc "def ghi" "x y"; IFS=; f "${1+$@}""#,
        "n=3\n<abc>\n<def ghi>\n<x y>\n",
    );
}

/// (1) Guard: the Interp-221 case the posix shortcut exists for —
/// quotes inside a double-quoted `${...}` word — still expands with
/// the inner quotes treated as literal text.
#[test]
fn posix_interp221_quoted_alternate_still_literal() {
    expect(r#"set -o posix; printf '<%s>\n' "${IFS+'a'}z""#, "<'a'z>\n");
}

/// (2) modernish posparam.t 057 standalone: `$*` in a heredoc under a
/// null IFS joins with no separator and protects nothing — element
/// whitespace is plain data in the final text.
#[test]
fn heredoc_star_empty_ifs_no_glue_leak() {
    expect(
        "set -- '' '' one '' 'thr ee' '' '' six '' '' '' ten '' '' '' ''\nv=$(IFS=; cat <<-EOF\n$*\nEOF\n)\nprintf '<%s>\n' \"$v\"",
        "<onethr eesixten>\n",
    );
}

/// (2) `$@` in a heredoc body: elements join on ' ' under a null IFS
/// (string_list_dollar_at) and carry no protection bytes either.
#[test]
fn heredoc_at_empty_ifs_no_glue_leak() {
    expect(
        "set -- one 'thr ee' six\nv=$(IFS=; cat <<-EOF\n$@\nEOF\n)\nprintf '<%s>\n' \"$v\"",
        "<one thr ee six>\n",
    );
}

/// (2) Guard: a literal U+001C byte in a heredoc body is user data and
/// must survive expansion untouched (it never rides the bare carrier
/// in the walker's own marking).
#[test]
fn heredoc_literal_control_byte_preserved() {
    expect("cat <<-EOF\npre\u{1c}post\nEOF", "pre\u{1c}post\n");
}

/// Bot-found on PR #4450 (adjudicated BOT-RIGHT): a `$@`/`$*` nested
/// inside a command substitution in the alternate is not a list
/// reference of the alternate itself. The posix exemption gate
/// substring-matched `$@` anywhere in the fragment, and the alternate
/// segmenter closed the quoted span at the comsub's inner quote, so
/// the `$@` was list-expanded in the open and expansion died with an
/// EOF error. GNU 5.3.20 yields the single field `AB`.
#[test]
fn posix_comsub_nested_at_in_alternate_stays_scalar() {
    expect(
        r#"set -o posix; set -- A B; printf '<%s>\n' "${u-"$(printf '%s' "$@")"}""#,
        "<AB>\n",
    );
    expect(
        r#"set -o posix; set -- A B; printf '<%s>\n' "${u-"$(printf '%s' "$*")"}""#,
        "<A B>\n",
    );
}

/// The segmenter half of the same flaw pre-exists in default mode (the
/// alternate always routes through the segmenter there): the same
/// construct must yield `AB` without posix mode too.
#[test]
fn comsub_nested_at_in_alternate_stays_scalar_default_mode() {
    expect(
        r#"set -- A B; printf '<%s>\n' "${u-"$(printf '%s' "$@")"}""#,
        "<AB>\n",
    );
}

/// Guards for the hierarchy-aware exemption: list references that are
/// NOT inside a command substitution must still exempt the fragment —
/// a nested braced alternate carrying `$@`, and a `$@` in a nested
/// quoted span of the fragment body.
#[test]
fn posix_non_comsub_list_alternates_stay_exempt() {
    expect(
        r#"set -o posix; set -- A B; printf '<%s>\n' "${u-"${w-$@}"}""#,
        "<A>\n<B>\n",
    );
    expect(
        r#"set -o posix; set -- A B; printf '<%s>\n' "${u-"a "$@" b"}""#,
        "<a A>\n<B b>\n",
    );
}
