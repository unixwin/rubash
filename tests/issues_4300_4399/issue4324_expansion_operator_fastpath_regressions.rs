//! rubash#4324 — routed `${…}` operator set-ness short-circuit pins.
//!
//! The routed fragment body (`expand_quoted_parameter_word_mut_routed_body`)
//! gained a fast path that answers the set-ness-decided cases of the
//! `-`/`+`/`=`/`?` operator family on a plain identifier straight from
//! `parameter_operator_value`, skipping the operator-index / replacement /
//! substring / array probes that previously ran (and declined) before the
//! answering arm. Every fast-answered case must stay byte-identical to the
//! arm it mirrors — GNU anchors below are bash 5.x semantics (verified
//! against the local GNU oracle when the pins were written). Every case the
//! fast path declines (unset `-`/`:-`, set `+`/`:+`, unset `=`/`:=`, unset
//! `?`/`:?`) must keep taking the full ladder unchanged.

use std::process::Command;

fn rubash() -> &'static str {
    env!("CARGO_BIN_EXE_rubash")
}

fn out(script: &str) -> String {
    let output = Command::new(rubash())
        .args(["-c", script])
        .output()
        .expect("run rubash");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn out_err(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(rubash())
        .args(["-c", script])
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

// ---- `-` / `:-` set cases (fast-answered) ------------------------------
#[test]
fn colon_dash_set_answers_value() {
    assert_eq!(out("v=hello; echo ${v:-DEF}"), "hello\n");
    assert_eq!(out("v=; echo [${v:-DEF}]"), "[DEF]\n");
    assert_eq!(out("unset v; echo [${v:-DEF}]"), "[DEF]\n");
}

#[test]
fn dash_set_answers_value_including_empty() {
    assert_eq!(out("v=hello; echo ${v-DEF}"), "hello\n");
    // set-but-empty answers the empty value (`-` tests set-ness only).
    assert_eq!(out("v=; echo [${v-DEF}]"), "[]\n");
    assert_eq!(out("unset v; echo [${v-DEF}]"), "[DEF]\n");
}

// ---- `+` / `:+` unset/empty cases (fast-answered) ----------------------
#[test]
fn plus_unset_answers_empty() {
    assert_eq!(out("unset v; echo [${v+ALT}]"), "[]\n");
    assert_eq!(out("v=; echo [${v+ALT}]"), "[ALT]\n"); // ladder (set)
    assert_eq!(out("v=hello; echo [${v+ALT}]"), "[ALT]\n"); // ladder (set)
}

#[test]
fn colon_plus_unset_or_empty_answers_empty() {
    assert_eq!(out("unset v; echo [${v:+ALT}]"), "[]\n");
    assert_eq!(out("v=; echo [${v:+ALT}]"), "[]\n");
    assert_eq!(out("v=hello; echo [${v:+ALT}]"), "[ALT]\n"); // ladder (set)
}

// ---- `=` / `:=` set cases (fast-answered; no assignment) ---------------
#[test]
fn equals_set_answers_without_binding() {
    assert_eq!(out("v=5; echo [${v=SET}] $v"), "[5] 5\n");
    assert_eq!(out("unset v; echo [${v=SET}] $v"), "[SET] SET\n");
    assert_eq!(out("v=5; echo [${v:=SET}] $v"), "[5] 5\n");
    // set-empty `:=` assigns on the ladder (GNU check_nullness).
    assert_eq!(out("v=; echo [${v:=SET}] $v"), "[SET] SET\n");
}

// ---- `?` / `:?` set cases (fast-answered) ------------------------------
#[test]
fn question_set_answers_value() {
    assert_eq!(out("v=5; echo [${v?ERR}]"), "[5]\n");
    // set-but-empty answers under plain `?` (set-ness test only).
    assert_eq!(out("v=; echo [${v?ERR}]"), "[]\n");
}

#[test]
fn colon_question_set_nonempty_answers_value() {
    assert_eq!(out("v=5; echo [${v:?ERR}]"), "[5]\n");
}

#[test]
fn colon_question_set_empty_reports_and_aborts() {
    // `:?` on a set-but-empty variable reports on the ladder (unchanged).
    // GNU anchor: the fatal-class exit remaps to 127 only at the `-c`
    // top-level catch (shell.c:1471 run_one_command, the same contract
    // `expansion_fatal_status` documents).
    let (stdout, stderr, code) = out_err("v=; echo [${v:?msg}]; echo after");
    assert_eq!(stdout, "");
    assert!(stderr.contains("v: msg"), "stderr: {stderr}");
    assert_eq!(code, Some(127));
}

#[test]
fn question_unset_reports_and_aborts() {
    let (stdout, stderr, code) = out_err("echo [${v?msg}]; echo after");
    assert_eq!(stdout, "");
    assert!(stderr.contains("v: msg"), "stderr: {stderr}");
    assert_eq!(code, Some(127));
}

// ---- transforms that must be identical to the arms ----------------------
#[test]
fn dash_default_result_is_dequoted_like_the_arm() {
    // The `-` arm's stored-value result passes shell_safe_value +
    // dequote_stored_parameter_value; the fast path reuses the same
    // transforms, so carrier bytes keep decoding identically.
    assert_eq!(out("v='a  b'; echo \"${v:-DEF}\""), "a  b\n");
    assert_eq!(out("v=x; echo [${v:-\"q q\"}]"), "[x]\n"); // set: no default
}

#[test]
fn dash_unset_alternate_still_expands_on_the_ladder() {
    assert_eq!(
        out("unset v; UNSET_ALT=x; echo [${v:-$UNSET_ALT}]"),
        "[x]\n"
    );
    // GNU anchors for the unquoted/quoted rhs backslash spellings:
    // `echo [${v:-a\ b}]` -> `[a b]`, `echo "${v:-a\ b}"` -> `a\ b`.
    assert_eq!(out("unset v; echo [${v:-a\\ b}]"), "[a b]\n"); // unquoted rhs
    assert_eq!(out("unset v; echo \"${v:-a\\ b}\""), "a\\ b\n"); // quoted rhs
    assert_eq!(out("v=set; echo [${v:-$(echo RUN)}]"), "[set]\n"); // inert alt
}

#[test]
fn nameref_reads_through_the_same_fetch() {
    assert_eq!(out("declare -n r=v; v=hi; echo ${r:-DEF}"), "hi\n");
    assert_eq!(out("declare -n r=v; unset v; echo [${r:-DEF}]"), "[DEF]\n");
}

#[test]
fn assignment_context_keeps_the_same_answers() {
    // The routed body also answers assignment-RHS fragments; pin the
    // `x=${v:-d}` shape both ways.
    assert_eq!(out("v=hello; x=${v:-DEF}; echo $x"), "hello\n");
    assert_eq!(out("unset v; x=${v:-DEF}; echo $x"), "DEF\n");
    assert_eq!(out("unset v; x=${v:=DEF}; echo $x $v"), "DEF DEF\n");
}

#[test]
fn unset_case_under_nounset_stays_silent_for_dash_family() {
    // `-`/`:-`/`+`/`= ` never trip nounset; the fast path must not change
    // the verdicts the pre-scan and the arms produce under `set -u`.
    assert_eq!(out("set -u; unset v; echo [${v:-DEF}]"), "[DEF]\n");
    assert_eq!(out("set -u; unset v; echo [${v+ALT}]"), "[]\n");
    assert_eq!(out("set -u; v=5; echo [${v:-DEF}]"), "[5]\n");
    let (_, stderr, code) = out_err("set -u; echo [${v?}]");
    assert!(stderr.contains("v: parameter"), "stderr: {stderr}");
    assert_eq!(code, Some(127));
}

#[test]
fn positional_and_special_forms_are_untouched() {
    // `@`/`*`/positional operands keep the ladder's list handling.
    assert_eq!(out("set -- a b; echo [${1:-DEF}]"), "[a]\n");
    assert_eq!(out("set -- a b; echo [${@:-X}]"), "[a b]\n");
    assert_eq!(out("set --; echo [${@:-X}]"), "[X]\n");
}

#[test]
fn quoted_and_heredoc_contexts_keep_the_arm_answers() {
    assert_eq!(
        out("v=\"a  b\"; s=\"x${v:-DEF}y\"; echo \"$s\""),
        "xa  by\n"
    );
    let out = out("v=hello; printf '%s\\n' \"$(cat <<EOF\n${v:-DEF}\nEOF\n)\"");
    assert_eq!(out, "hello\n");
}

#[test]
fn substring_and_replacement_spellings_stay_on_the_ladder() {
    // `:` NOT followed by an operator is the substring operator — it was
    // never admitted and must keep answering identically.
    assert_eq!(out("v=hello; echo [${v:1:2}]"), "[el]\n");
    assert_eq!(out("v=hello; echo [${v:1}]"), "[ello]\n");
    assert_eq!(out("v=a/b/c; echo [${v/\\//_}]"), "[a_b/c]\n");
    // Pattern removals keep the #4593 fast path they already had.
    assert_eq!(out("v=hello; echo [${v#h}]"), "[ello]\n");
    assert_eq!(out("v=hello; echo [${v%o}]"), "[hell]\n");
}

#[test]
fn sibling_fragments_in_one_word_keep_left_to_right_answers() {
    // A multi-fragment word is never admitted as a whole; both fragments
    // answer through their usual routes in order.
    assert_eq!(
        out("unset a; v=x; echo [${v:-d}/${a:=e}] [${v:-d}]/[$a]"),
        "[x/e] [x]/[e]\n"
    );
    assert_eq!(
        out("v=x; a=old; echo [${a:-d}/${v:=e}] [$a] [$v]"),
        "[old/x] [old] [x]\n"
    );
}

// ---- purity gate: declined fast-path fetches must stay single-fire ------
#[test]
fn dynamic_names_keep_the_ladder_wholesale() {
    // Live-getter names draw/update on every fetch; the fast path must not
    // probe them (a declined verdict would re-fetch on the ladder and draw
    // twice). Answers stay identical:
    assert_eq!(out("unset RANDOM; echo [${RANDOM+ALT}]"), "[]\n");
    assert_eq!(out("r=${RANDOM+ALT}; echo [$r]"), "[ALT]\n"); // set -> ladder
    assert_eq!(out("unset -v RANDOM; echo [${RANDOM-d}]"), "[d]\n");
    // GNU anchor: `unset -v RANDOM; echo [${RANDOM-d}]` prints `[d]` — the
    // unset mark makes the live getter decline; each read of a LIVE RANDOM
    // still advances the draw stream exactly once (draw values are not
    // pinnable; the ladder owns every one of these fetches).
}

#[test]
fn circular_nameref_warning_prints_exactly_once() {
    // A nameref read can print the circular-name warning; a fast probe plus
    // the ladder's fetch would double it. Namerefs keep the ladder.
    // (GNU anchors the message: `declare -n a=b; declare -n b=a; echo
    // ${a+ALT}` warns `a: circular name reference` once and prints `[]`.)
    let (stdout, stderr, _code) = out_err("declare -n a=b; declare -n b=a; echo [${a+ALT}]");
    assert_eq!(stdout, "[]\n");
    let warnings = stderr.matches("circular name reference").count();
    assert_eq!(warnings, 1, "stderr: {stderr}");
    // `:-` on the same cycle: the fetch declines (unset-equivalent), so the
    // ladder expands the alternate.
    let (stdout, stderr, _code) = out_err("declare -n a=b; declare -n b=a; echo [${a:-ALT}]");
    assert_eq!(stdout, "[ALT]\n");
    let warnings = stderr.matches("circular name reference").count();
    assert_eq!(warnings, 1, "stderr: {stderr}");
}

#[test]
fn lone_assignment_operators_keep_literal_and_glob_cuts_distinct() {
    let script = r#"v=hello
        a=${v#h}; b=${v##he}; c=${v%lo}; d=${v%%x}
        e=${v#h*}; f=${v##h*}; g=${v%?}; h=${#v}
        printf '%s\n' "$a:$b:$c:$d:$e:$f:$g:$h"
        x=${v#h}${v%o}; y=${u:=default}; z=${v:1:2}
        printf '%s\n' "$x:$u:$y:$z""#;
    assert_eq!(
        out(script),
        "ello:llo:hel:hello:ello::hell:5\nellohell:default:default:el\n"
    );
}
