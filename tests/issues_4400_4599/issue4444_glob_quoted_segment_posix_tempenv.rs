//! rubash#4444 — two divergences found by the modernish capability
//! suite (builtin.t 029 and cap/BUG_ALIASPOSX.t, item 031):
//!
//! 1. Pathname expansion was suppressed for a whole WORD whenever
//!    the raw word contained any quoted segment and the parser had
//!    recorded no literal pattern (`raw_word_suppresses_pathname_
//!    expansion`). GNU suppresses per CHARACTER: in
//!    `"$dir"/$pat` only the quoted characters are literal, and a
//!    pattern arriving from an unquoted expansion in the same word
//!    still globs. modernish's countfiles() builds exactly this
//!    shape, so `command set --` received the literal pattern and
//!    029 reported a wrong $#.
//!
//! 2. A temporary (prefix) bind of POSIXLY_CORRECT ran the
//!    posix_initialize walk on the restore side too, resetting the
//!    derived options (expand_aliases to the interactive default,
//!    shift_verbose off, the sticky-on options on). GNU's temporary
//!    environment reinstalls the saved state whole: the episode is
//!    transparent for the five posix_vars options, while the plain
//!    bind/unbind funnels (direct assignment, unset, `local`,
//!    `set -o posix`) keep the walk semantics. This is the old
//!    bash 4.2-5.0 BUG_ALIASPOSX, fixed in GNU by 5.3.20 — the
//!    oracle for every expectation below.

use std::process::Command;

fn run(script: &str, cwd: Option<&std::path::Path>) -> (String, String, Option<i32>) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.arg("-c").arg(script).env("LC_ALL", "C.UTF-8");
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let output = cmd.output().expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn expect(script: &str, want: &str) {
    let (stdout, stderr, code) = run(script, None);
    assert_eq!(stderr, "", "stderr: {stderr:?} script: {script}");
    assert_eq!(code, Some(0), "script: {script}");
    assert_eq!(stdout, want, "script: {script}");
}

fn glob_fixture() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash_issue4444_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create glob fixture");
    for name in ["a.mm", "b.mm", "c.txt"] {
        std::fs::write(dir.join(name), "").expect("write glob fixture");
    }
    dir
}

fn expect_in_fixture(script: &str, want: &str) {
    let dir = glob_fixture();
    let (stdout, stderr, code) = run(script, Some(&dir));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(stderr, "", "stderr: {stderr:?} script: {script}");
    assert_eq!(code, Some(0), "script: {script}");
    assert_eq!(stdout, want, "script: {script}");
}

/// The modernish countfiles shape: quoted directory variable, slash,
/// pattern from an unquoted variable expansion.
#[test]
fn quoted_dir_variable_pattern_globs() {
    expect_in_fixture(
        r#"D=.; pat='*.mm'; set -- "$D"/$pat; printf '%s %s\n' "$#" "$1""#,
        "2 ./a.mm\n",
    );
}

/// Pattern supplied by an unquoted command substitution after a
/// quoted segment.
#[test]
fn quoted_dir_cmdsubst_pattern_globs() {
    expect_in_fixture(
        r#"D=.; set -- "$D"/$(echo '*.mm'); printf '%s\n' "$#""#,
        "2\n",
    );
}

/// Pattern supplied by a parameter-expansion default after a quoted
/// segment.
#[test]
fn quoted_dir_param_default_pattern_globs() {
    expect_in_fixture(
        r#"D=.; set -- "$D"/${undef:-*.mm}; printf '%s\n' "$#""#,
        "2\n",
    );
}

/// Old-style substitution in the same position.
#[test]
fn quoted_dir_backtick_pattern_globs() {
    expect_in_fixture(
        "D=.; set -- \"$D\"/`echo '*.mm'`; printf '%s\\n' \"$#\"",
        "2\n",
    );
}

/// The quoted segment may also sit mid-word (here: the slash).
#[test]
fn mid_word_quoted_segment_pattern_globs() {
    expect_in_fixture(
        r#"D=.; pat='*.mm'; set -- $D"/"$pat; printf '%s\n' "$#""#,
        "2\n",
    );
}

/// Control: a fully quoted pattern stays literal even with matches
/// in the working directory.
#[test]
fn fully_quoted_pattern_stays_literal() {
    expect_in_fixture(
        r#"pat='*.mm'; set -- "$pat"; printf '%s %s\n' "$#" "$1""#,
        "1 *.mm\n",
    );
}

/// Control: quoted directory AND quoted pattern in one word.
#[test]
fn quoted_dir_and_pattern_stay_literal() {
    expect_in_fixture(
        r#"D=.; pat='*.mm'; set -- "$D/$pat"; printf '%s %s\n' "$#" "$1""#,
        "1 ./*.mm\n",
    );
}

/// Control: single-quoted pattern with an empty unquoted expansion
/// appended — no unquoted pattern characters, no glob.
#[test]
fn sq_pattern_with_empty_expansion_stays_literal() {
    expect_in_fixture(r#"set -- '*.mm'$e; printf '%s %s\n' "$#" "$1""#, "1 *.mm\n");
}

/// CodeRabbit follow-up on the admission clause: a pattern arriving
/// from a QUOTED expansion's VALUE is quoted data in GNU (the result
/// of `"$q"` is spliced through add_quoted_string), so an unquoted
/// expansion elsewhere in the word must not expose it to the glob
/// pass — `"$q"$e` stays ONE literal argument even with matches in
/// the working directory.
#[test]
fn quoted_value_pattern_with_empty_expansion_stays_literal() {
    expect_in_fixture(
        r#"q='*.mm'; e=; set -- "$q"$e; printf '%s %s\n' "$#" "$1""#,
        "1 *.mm\n",
    );
}

/// Same, with a non-empty unquoted expansion appended: the merged
/// word `*.mmX` is still one literal argument (the fixture carries
/// a `z.mmX` the pattern would match if it ever went live).
#[test]
fn quoted_value_pattern_with_unquoted_expansion_stays_literal() {
    let dir = std::env::temp_dir().join(format!("rubash_issue4444_qv_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create qv fixture");
    for name in ["a.mm", "z.mmX"] {
        std::fs::write(dir.join(name), "").expect("write qv fixture");
    }
    let (stdout, stderr, code) = run(
        r#"q='*.mm'; e=X; set -- "$q"$e; printf '%s %s\n' "$#" "$1""#,
        Some(&dir),
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(stderr, "", "stderr: {stderr:?}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "1 *.mmX\n");
}

/// Same, with the quoted site a command substitution: its result is
/// quoted data too.
#[test]
fn quoted_comsub_pattern_with_empty_expansion_stays_literal() {
    expect_in_fixture(
        r#"e=; set -- "$(echo '*.mm')"$e; printf '%s %s\n' "$#" "$1""#,
        "1 *.mm\n",
    );
}

/// Control: a pattern from an expansion that matches nothing leaves
/// the word untouched (nullglob off).
#[test]
fn expansion_pattern_without_match_stays_literal() {
    expect_in_fixture(
        r#"D=.; pat='*.zzz'; set -- "$D"/$pat; printf '%s %s\n' "$#" "$1""#,
        "1 ./*.zzz\n",
    );
}

/// Guard for the bounded carve-out: a quoted default inside an
/// unquoted `${...}` is literal in GNU even though the expansion
/// itself is unquoted — quoted spans inside the body keep the
/// whole-word suppression. (The bare `${undef:-'*.mm'}` word never
/// enters this predicate — raw_word_is_quoted skips brace bodies
/// by design — and globs on master too; that is a separate,
/// pre-existing expansion-stage divergence.)
#[test]
fn quoted_default_inside_expansion_stays_literal() {
    expect_in_fixture(
        r#"D=.; set -- "$D"/${undef:-'*.mm'}; printf '%s %s\n' "$#" "$1""#,
        "1 ./*.mm\n",
    );
}

/// The BUG_ALIASPOSX construction itself: aliases must still expand
/// in an eval after a temporary POSIXLY_CORRECT prefix assignment.
#[test]
fn temp_posixly_correct_keeps_alias_expansion() {
    expect(
        "shopt -s expand_aliases; alias hi='echo ALIAS_OK'; POSIXLY_CORRECT=y command :; eval hi",
        "ALIAS_OK\n",
    );
}

/// The whole derived-option set is restored to its pre-command
/// values by a temporary POSIXLY_CORRECT episode.
#[test]
fn temp_posixly_correct_restores_derived_options() {
    expect(
        "shopt -s expand_aliases; shopt -u interactive_comments; shopt -s shift_verbose; \
         POSIXLY_CORRECT=y command :; shopt expand_aliases interactive_comments shift_verbose; echo END",
        "expand_aliases      \ton\ninteractive_comments\toff\nshift_verbose       \ton\nEND\n",
    );
}

/// During the temporary command, posix mode and the derived options
/// really are on (the walk fires on the bind side).
#[test]
fn temp_posixly_correct_enables_posix_during_command() {
    expect(
        "shopt -u expand_aliases; \
         f() { case :$SHELLOPTS: in *:posix:*) echo MODE_ON;; *) echo MODE_OFF;; esac; \
               shopt -q expand_aliases && echo EA_ON || echo EA_OFF; }; \
         POSIXLY_CORRECT=y f; \
         case :$SHELLOPTS: in *:posix:*) echo AFTER_ON;; *) echo AFTER_OFF;; esac",
        "MODE_ON\nEA_ON\nAFTER_OFF\n",
    );
}

/// Guard: the non-temporary funnels keep the GNU walk semantics —
/// an explicit `set -o posix` / `set +o posix` round trip still
/// resets expand_aliases to the interactive default (oracle P4).
#[test]
fn set_o_posix_round_trip_still_resets_expand_aliases() {
    expect(
        "shopt -s expand_aliases; set -o posix; set +o posix; \
         shopt -q expand_aliases && echo EA_ON || echo EA_OFF",
        "EA_OFF\n",
    );
}

/// Guard: a function-local POSIXLY_CORRECT episode also keeps the
/// walk semantics (oracle P22).
#[test]
fn local_posixly_correct_still_resets_expand_aliases() {
    expect(
        "f() { local POSIXLY_CORRECT=y; }; shopt -s expand_aliases; f; \
         shopt -q expand_aliases && echo EA_ON || echo EA_OFF",
        "EA_OFF\n",
    );
}

/// Bot-found gap in the scalar fix (rubash#4452 review): the LIST form
/// `"$@"` merges its elements through
/// command_substitution_values.rs, which applied IFS protection but
/// no glob protection — a quoted element lost its literal status when
/// an unquoted suffix made the merged word glob-active. GNU and
/// master keep every element literal; only the suffix may glob.
#[test]
fn quoted_list_element_with_empty_suffix_stays_literal() {
    expect_in_fixture(
        r#"set -- '*.mm'; e=; set -- "$@"$e; printf 'argc=%s\n' "$#"; printf '<%s>\n' "$@""#,
        "argc=1\n<*.mm>\n",
    );
}

/// Multi-element lists: EVERY element keeps its protection, not just
/// the first/last junction elements.
#[test]
fn quoted_list_elements_multi_stay_literal() {
    expect_in_fixture(
        r#"set -- '*.mm' 'c*' 'zzz'; e=; set -- "$@"$e; printf 'argc=%s\n' "$#"; printf '<%s>\n' "$@""#,
        "argc=3\n<*.mm>\n<c*>\n<zzz>\n",
    );
}

/// The unquoted suffix itself must NOT be protected by the merge: its
/// pattern characters stay live (here they simply find no match, so
/// the merged word survives whole and dequoted).
#[test]
fn quoted_list_element_unquoted_suffix_still_globs() {
    expect_in_fixture(
        r#"set -- '*.mm'; pat='c*'; set -- "$@"$pat; printf 'argc=%s\n' "$#"; printf '<%s>\n' "$@""#,
        "argc=1\n<*.mmc*>\n",
    );
}

/// The array list form `"${arr[@]}"` shares the merge path and the
/// same protection duty.
#[test]
fn quoted_array_elements_with_empty_suffix_stay_literal() {
    expect_in_fixture(
        r#"arr=('*.mm' 'c*'); e=; set -- "${arr[@]}"$e; printf 'argc=%s\n' "$#"; printf '<%s>\n' "$@""#,
        "argc=2\n<*.mm>\n<c*>\n",
    );
}

/// Bot-found panic (rubash#4452 review): an empty unquoted segment
/// before a braced expansion whose default carries nested quotes made
/// the raw braced-span scanner overshoot the word end, and the
/// caller's slice panicked (range end 14 > len 13). GNU prints `a`.
#[test]
fn braced_default_after_empty_unquoted_segment_no_panic() {
    expect(r#"e=; unset x; printf '%s\n' $e"${x:-"a"}""#, "a\n");
}

/// The scanner's slice over the braced body must see the body's real
/// end: a metacharacter inside the quoted default is quoted data and
/// keeps the whole word literal.
#[test]
fn braced_quoted_default_glob_char_stays_literal() {
    expect_in_fixture(r#"e=; unset x; printf '%s\n' $e"${x:-*}""#, "*\n");
}

/// After a correctly scanned braced span, an unquoted glob suffix in
/// the same word still expands against the quoted default's result.
#[test]
fn braced_quoted_default_then_glob_suffix() {
    expect_in_fixture(r#"unset x; printf '<%s>\n' "${x:-"a"}"*.mm"#, "<a.mm>\n");
}
