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

// ---- modernish posparam.t / posparam_spc.t exact constructions ----
//
// The pins above assert through printf argument passing; the modernish
// suite (the issue's acceptance harness) asserts through `set <expansion>`
// under a null IFS, so the expanded list goes through field splitting
// and the field count is the observable. BUG_PP_1ARG ("quoted "$@"
// inside ${param+...}/${param-...} collapses to one field") is detected
// exactly there: a collapsed expansion yields `n=1|p1=abc def ghi ...`
// instead of one field per parameter.
//
// The suite runs with `set -o posix` (modernish adj/std.sh turns it on
// during init), which is exactly where the pre-#4450 posix shortcut
// collapsed these forms: at 2abb3031f (master before the #4450 merge)
// the posix-mode `set` runs below yield n=1 for posparam.t 008/010 and
// posparam_spc.t 008/009 — reproduced and pinned fail-first. Default
// mode always routed through the segmenter and is pinned as a guard.
// Every expectation below matches GNU bash byte-for-byte (Git Bash
// 5.2.37 script-file differential, corroborated on WSL bash 5.2.21).

/// modernish posparam.t 008 — the BUG_PP_1ARG detector itself: an
/// unquoted `set ${1+"$@"}` under a null IFS keeps one field per
/// parameter, including an element made of control bytes (the suite's
/// `$CTRLs` = U+0001 U+0002 U+0003 U+007F). Collapsed shells yield
/// `n=1|p1=abc def ghi <CTRLs>`.
#[test]
fn set_braced_plus_quoted_at_field_split() {
    expect(
        "set -o posix\nset -- abc \"def ghi\" \"\u{1}\u{2}\u{3}\u{7f}\"\nIFS=\nset ${1+\"$@\"}\nprintf 'n=%s|p1=%s|p2=%s|p3=%s\\n' \"$#\" \"$1\" \"$2\" \"$3\"",
        "n=3|p1=abc|p2=def ghi|p3=\u{1}\u{2}\u{3}\u{7f}\n",
    );
    expect(
        "set -- abc \"def ghi\" \"\u{1}\u{2}\u{3}\u{7f}\"\nIFS=\nset ${1+\"$@\"}\nprintf 'n=%s|p1=%s|p2=%s|p3=%s\\n' \"$#\" \"$1\" \"$2\" \"$3\"",
        "n=3|p1=abc|p2=def ghi|p3=\u{1}\u{2}\u{3}\u{7f}\n",
    );
}

/// modernish posparam.t 009 — the quoted-outer form `set "${1+$@}"`:
/// the inner `$@` is bare (no inner quotes) but the whole word is
/// double-quoted, and it still expands one field per parameter. This
/// shape did not collapse pre-fix even under posix; pinned in the
/// suite's own mode so the observable cannot drift.
#[test]
fn set_quoted_outer_braced_bare_at_field_split() {
    expect(
        "set -o posix\nset -- abc \"def ghi\" \"\u{1}\u{2}\u{3}\u{7f}\"\nIFS=\nset \"${1+$@}\"\nprintf 'n=%s|p1=%s|p2=%s|p3=%s\\n' \"$#\" \"$1\" \"$2\" \"$3\"",
        "n=3|p1=abc|p2=def ghi|p3=\u{1}\u{2}\u{3}\u{7f}\n",
    );
}

/// modernish posparam.t 010 — the `-` form with an unset guard:
/// `set ${novar-"$@"}` under a null IFS keeps three fields. Failed
/// (collapsed, n=1) under posix on the pre-#4450 tree; the default-mode
/// expect pins the route the alternate segmenter always takes.
#[test]
fn set_braced_minus_quoted_at_field_split() {
    expect(
        "set -o posix\nunset -v novar\nset -- abc \"def ghi\" \"\u{1}\u{2}\u{3}\u{7f}\"\nIFS=\nset ${novar-\"$@\"}\nprintf 'n=%s|p1=%s|p2=%s|p3=%s\\n' \"$#\" \"$1\" \"$2\" \"$3\"",
        "n=3|p1=abc|p2=def ghi|p3=\u{1}\u{2}\u{3}\u{7f}\n",
    );
    expect(
        "unset -v novar\nset -- abc \"def ghi\" \"\u{1}\u{2}\u{3}\u{7f}\"\nIFS=\nset ${novar-\"$@\"}\nprintf 'n=%s|p1=%s|p2=%s|p3=%s\\n' \"$#\" \"$1\" \"$2\" \"$3\"",
        "n=3|p1=abc|p2=def ghi|p3=\u{1}\u{2}\u{3}\u{7f}\n",
    );
}

/// modernish posparam_spc.t 008 — posparam.t 008 with leading/trailing
/// spaces in every parameter value: padding is data and must survive
/// into the fields (` abc `, ` def ghi `, ` jkl `). Failed (collapsed)
/// under posix pre-#4450.
#[test]
fn posparam_spc_padded_braced_plus_quoted_at_keeps_padded_fields() {
    expect(
        "set -o posix\nset -- \" abc \" \" def ghi \" \" jkl \"\nIFS=\nset ${1+\"$@\"}\nprintf 'n=%s|p1=%s|p2=%s|p3=%s\\n' \"$#\" \"$1\" \"$2\" \"$3\"",
        "n=3|p1= abc |p2= def ghi |p3= jkl \n",
    );
    expect(
        "set -- \" abc \" \" def ghi \" \" jkl \"\nIFS=\nset ${1+\"$@\"}\nprintf 'n=%s|p1=%s|p2=%s|p3=%s\\n' \"$#\" \"$1\" \"$2\" \"$3\"",
        "n=3|p1= abc |p2= def ghi |p3= jkl \n",
    );
}

/// modernish posparam_spc.t 009 — the padded `-` form with an unset
/// guard parameter. Failed (collapsed) under posix pre-#4450.
#[test]
fn posparam_spc_padded_braced_minus_quoted_at_keeps_padded_fields() {
    expect(
        "set -o posix\nunset -v novar\nset -- \" abc \" \" def ghi \" \" jkl \"\nIFS=\nset ${novar-\"$@\"}\nprintf 'n=%s|p1=%s|p2=%s|p3=%s\\n' \"$#\" \"$1\" \"$2\" \"$3\"",
        "n=3|p1= abc |p2= def ghi |p3= jkl \n",
    );
    expect(
        "unset -v novar\nset -- \" abc \" \" def ghi \" \" jkl \"\nIFS=\nset ${novar-\"$@\"}\nprintf 'n=%s|p1=%s|p2=%s|p3=%s\\n' \"$#\" \"$1\" \"$2\" \"$3\"",
        "n=3|p1= abc |p2= def ghi |p3= jkl \n",
    );
}

/// modernish posparam_spc.t 041 — `set "${1+ foo: $@ bar }"`: unquoted
/// `$@` with literal words on both sides, inside a quoted outer word.
/// The text before `$@` attaches to the first field, the text after
/// attaches to the last, and the middle fields pass through untouched:
/// ` foo:  abc `, ` def ghi `, ` jkl  bar `. Collapsed shells yield a
/// single ` foo:  abc  def ghi  jkl  bar ` field. This shape did not
/// collapse pre-fix even under posix; pinned in the suite's own mode.
#[test]
fn posparam_spc_quoted_alternate_surrounding_words_keep_fields() {
    expect(
        "set -o posix\nset -- \" abc \" \" def ghi \" \" jkl \"\nIFS=\nset \"${1+ foo: $@ bar }\"\nprintf 'n=%s|p1=%s|p2=%s|p3=%s\\n' \"$#\" \"$1\" \"$2\" \"$3\"",
        "n=3|p1= foo:  abc |p2= def ghi |p3= jkl  bar \n",
    );
}

/// modernish posparam.t 058 — the posparam.t 057 heredoc `$*` case
/// under a NON-space IFS (`IFS=@x`): the join character is the first
/// character of IFS, so a null-IFS-correct shell yields
/// `@@one@@thr ee@@@six@@@@ten@@@@`. GNU bash itself space-joins here
/// (modernish BUG_PP_HERE_SP); rubash takes the suite's
/// mustNotHave branch, which is the POSIX-correct behavior — pin the
/// branch rubash takes so a future regression cannot silently flip it.
#[test]
fn heredoc_star_non_space_ifs_joins_on_first_ifs_char() {
    expect(
        "set -- '' '' one '' 'thr ee' '' '' six '' '' '' ten '' '' '' ''\nv=$(IFS=@x; cat <<EOF\n$*\nEOF\n)\nprintf '<%s>\\n' \"$v\"",
        "<@@one@@thr ee@@@six@@@@ten@@@@>\n",
    );
}
