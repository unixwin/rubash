//! expw dossier pins: the word-expansion hot path (rubash vs GNU bash
//! 5.3.20, 2026-12-19).
//!
//! Two families live here:
//!
//! * **Fail-first allocation pins** (`--features alloc-counter`, the
//!   rubash#2812 facility; same harness as
//!   `compat_builtins/readonly_mark_alloc_regressions.rs`). Each pin
//!   measures heap allocations per expanded word — a loop of the shape
//!   minus the same loop over the literal `: x` — and asserts a budget
//!   that the pre-patch tree exceeds and the patched tree meets. The
//!   per-pin comment records both measured values.
//! * **Behaviour pins** (every build): the GNU bash 5.3.20 output for
//!   the shapes each hotspot fix touches, so a fast path can never drift
//!   from the slow path it skips.
//!
//! Hotspot ids (H1..H7) match the dossier's hotspot map.

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn rubash(script: &str) -> (String, String, i32) {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let dir = std::env::temp_dir().join(format!(
        "expw-pins-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let output = Command::new(bin)
        .current_dir(&dir)
        .env("LC_ALL", "C.UTF-8")
        .args(["-c", script])
        .output()
        .expect("run rubash binary");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().unwrap_or(-1),
    )
}

fn stdout_of(script: &str) -> String {
    let (stdout, stderr, status) = rubash(script);
    assert_eq!(status, 0, "script failed: {script}\nstderr: {stderr}");
    stdout
}

// ---------------------------------------------------------------------
// Behaviour pins (all builds). Expected text is GNU bash 5.3.20 output.
// ---------------------------------------------------------------------

/// H1: the word memo is only live inside pipeline stages; words in a
/// stage still expand once, in order, with their side effects.
#[test]
fn h1_pipeline_stage_words_expand_once() {
    assert_eq!(
        stdout_of(r#"n=0; echo "$(echo x)" "$((n+=1))" | cat; echo $n"#),
        "x 1\n0\n"
    );
    assert_eq!(
        stdout_of(r#"v="a b"; f(){ echo "$#:$*"; }; f $v x | cat"#),
        "3:a b x\n"
    );
}

/// H2: `$((` is decided before the arithmetic verdict scan; quoted
/// non-arithmetic words, `$((cmd) ...)` command substitutions and
/// arithmetic errors keep their meaning.
#[test]
fn h2_quoted_arithmetic_verdict() {
    assert_eq!(
        stdout_of(r#"i=4; echo "$((i*2+3))" "$(( (i) ))""#),
        "11 4\n"
    );
    assert_eq!(stdout_of(r#"echo "$((echo hi) 2>&1)""#), "hi\n");
    assert_eq!(
        stdout_of(r#"echo "((1+2))" "x((y" "$""#),
        "((1+2)) x((y $\n"
    );
    let (stdout, stderr, _) = rubash("echo \"$((1+))\"\necho after");
    assert_eq!(stdout, "after\n");
    assert!(
        stderr.contains("arithmetic syntax error"),
        "stderr: {stderr}"
    );
}

/// H3: process-substitution detection on the cooked value is
/// CTLESC-transparent without allocating.
#[test]
fn h3_process_substitution_openers() {
    assert_eq!(stdout_of(r#"cat <(echo a) <(printf "%s\n" b)"#), "a\nb\n");
    assert_eq!(
        stdout_of(r#"echo "<(x)" ">(y)" a\<\(b"#),
        "<(x) >(y) a<(b\n"
    );
    let (_, stderr, status) = rubash(r#"\<\(:\)"#);
    assert_eq!(status, 127, "escaped opener must stay a command name");
    assert!(stderr.contains("<(:)"), "stderr: {stderr}");
}

/// H4: the glob pre-admission skips the fd-list build only for words
/// that cannot be patterns; real patterns, options and transported
/// metacharacters behave as before.
#[test]
fn h4_glob_pre_admission() {
    assert_eq!(
        stdout_of(r#"touch a.txt b.txt c.log; echo *.txt; echo "*.txt"; echo ?.log"#),
        "a.txt b.txt\n*.txt\nc.log\n"
    );
    assert_eq!(
        stdout_of(r#"touch a1 a2; echo a[12]; echo a[3]; echo "a[1]""#),
        "a1 a2\na[3]\na[1]\n"
    );
    assert_eq!(
        stdout_of(r#"touch q1; set -f; echo q*; set +f; echo q*"#),
        "q*\nq1\n"
    );
    assert_eq!(
        stdout_of(r#"shopt -s nullglob; echo none*; echo [x; echo end"#),
        "\n[x\nend\n"
    );
    assert_eq!(
        stdout_of("shopt -s extglob\ntouch ab ac; echo a@(b|c); echo !(a*)"),
        "ab ac\n!(a*)\n"
    );
    assert_eq!(
        stdout_of(r#"touch m1 m2; p="m*"; echo $p "$p""#),
        "m1 m2 m*\n"
    );
    assert_eq!(
        stdout_of(r#"touch s1; echo $'s\x2a' s$'\x2a'; x=$'\x2a'; echo s$x"#),
        "s* s*\ns1\n"
    );
    assert_eq!(
        stdout_of(r#"exec 7>/dev/null; touch g1; echo g*; exec 7>&-"#),
        "g1\n"
    );
    assert_eq!(
        stdout_of("echo alpha beta.gamma a,b x=y"),
        "alpha beta.gamma a,b x=y\n"
    );
}

/// H4: failglob still aborts the command when the gate admits a word.
#[test]
fn h4_failglob_still_fails() {
    let (stdout, stderr, _) = rubash("shopt -s failglob; echo none*\necho after");
    assert_eq!(stdout, "after\n");
    assert!(stderr.contains("no match: none*"), "stderr: {stderr}");
}

/// H5: ASCII fast paths for `${#v}` and `${v:o:l}` agree with the
/// locale paths they skip; non-ASCII and C0 carriers keep the slow path.
#[test]
fn h5_length_and_substring() {
    assert_eq!(stdout_of(r#"v=alpha:beta; echo ${#v} "${#v}""#), "10 10\n");
    assert_eq!(stdout_of(r#"v="ñandú→x"; echo ${#v}"#), "7\n");
    assert_eq!(stdout_of(r#"v="ñandú"; LC_ALL=C; echo ${#v}"#), "7\n");
    assert_eq!(
        stdout_of(
            r#"v=abcdefgh; echo "${v:2:3}" "${v: -3}" "${v:2:-2}" "${v:10}" "[${v:8}]" "${v: -1:1}""#
        ),
        "cde fgh cdef  [] h\n"
    );
    assert_eq!(
        stdout_of(r#"v="αβγδε"; echo "${v:1:2}" "${v: -2}""#),
        "βγ δε\n"
    );
    assert_eq!(
        stdout_of(r#"v=$'\x01ab\x1fcd'; printf "%s" "${v:1:3}" | od -An -tx1; echo ${#v}"#),
        " 61 62 1f\n6\n"
    );
    assert_eq!(
        stdout_of(r#"a=(one two three); echo "${a[1]:1:2}" "${a[@]:1:2}" "${#a[2]}""#),
        "wo two three 5\n"
    );
    assert_eq!(
        stdout_of(r#"set -- abc defg; echo "${1:1}" "${#2}" "${@:2}""#),
        "bc 4 defg\n"
    );
}

/// H6: raw quoting predicates — leading quotes, mixed quoting and
/// word-list sources keep their splitting and field structure.
#[test]
fn h6_quoting_and_word_lists() {
    assert_eq!(
        stdout_of(r#"v="a  b"; echo "x y" 'p  q' a"b  c"d \"e $v"$v""#),
        "x y p  q ab  cd \"e a ba  b\n"
    );
    assert_eq!(
        stdout_of(r#"set -- "" ''; echo $#; f(){ echo $#; }; f "" '' $nothing"#),
        "2\n2\n"
    );
    assert_eq!(
        stdout_of(r#"set -- "a b" c; printf "<%s>" "$@" x"$@"y; echo"#),
        "<a b><c><xa b><cy>\n"
    );
    assert_eq!(
        stdout_of(r#"arr=(x y); declare -n r="arr[@]"; printf "<%s>" "$r"; echo"#),
        "<x><y>\n"
    );
    assert_eq!(
        stdout_of(r#"arr=(u v); ind="arr[@]"; printf "<%s>" "${!ind}"; echo"#),
        "<u><v>\n"
    );
    assert_eq!(
        stdout_of(r#"IFS=:; v=a:b:c; printf "<%s>" $v "$v" "x:y"; echo"#),
        "<a><b><c><a:b:c><x:y>\n"
    );
}

/// H7: memoized `${...}` close scans answer identically across quote and
/// POSIX contexts and across repeated identical texts.
#[test]
fn h7_brace_scan_memo() {
    assert_eq!(
        stdout_of(r#"arr=(a b c d); i=2; echo "${arr[3]}" ${arr[i]} "${arr[$i]}" "${arr[i+1]}""#),
        "d c c d\n"
    );
    assert_eq!(
        stdout_of(r#"v=; echo "${v:-'}'}" "${v:-"}"}" ${v:-\}}"#),
        "'}' } }\n"
    );
    assert_eq!(
        stdout_of(r#"v="a}b"; echo "${v/\}/X}" ${v/\}/Y}"#),
        "aXb aYb\n"
    );
    assert_eq!(
        stdout_of(r#"a=(p q r); i=1; j=i; echo "${a[${!j}]}" "${a[${i}]:0:1}""#),
        "q q\n"
    );
    assert_eq!(stdout_of(r#"set -o posix; v=; echo "${v:-'x'}""#), "'x'\n");
    assert_eq!(
        stdout_of(r#"v=; for q in 1 2; do echo "${v:-"}"}" ${v:-"}"}; done"#),
        "} }\n} }\n"
    );
}

/// H10: quoted literal words (only inert characters inside quotes)
/// expand to their dequoted text as one field, whatever IFS holds;
/// shapes outside the whitelist and `[[` operands keep the general path.
#[test]
fn h10_quoted_literal_words() {
    assert_eq!(
        stdout_of(r#"printf "<%s>" "a b c" 'p  q' a"b c"d "x"'y' "-n" "1,2:3/4%5+6"; echo"#),
        "<a b c><p  q><ab cd><xy><-n><1,2:3/4%5+6>\n"
    );
    assert_eq!(
        stdout_of(r#""echo" "hi there"; 'printf' "%s\n" "x""#),
        "hi there\nx\n"
    );
    assert_eq!(
        stdout_of(r#"IFS=b; printf "<%s>" "abc" a"b"c abc; echo"#),
        "<abc><abc><abc>\n"
    );
    assert_eq!(
        stdout_of(r#"printf "<%s>" "it's" 'a"b'; echo"#),
        "<it's><a\"b>\n"
    );
    assert_eq!(
        stdout_of(r#"printf "<%s>" "" a""b ''; echo; set -- "" "x"; echo $#"#),
        "<><ab><>\n2\n"
    );
    assert_eq!(
        stdout_of(
            r#"[[ "ab" == "ab" ]] && echo y1; [[ ab == "a"b ]] && echo y2; [[ "a b" = "a b" ]] && echo y3"#
        ),
        "y1\ny2\ny3\n"
    );
    assert_eq!(
        stdout_of(
            r#"[ "a b" = "a b" ] && echo t1; test "-n" = "-n" && echo t2; [ "x" ] && echo t3"#
        ),
        "t1\nt2\nt3\n"
    );
    assert_eq!(
        stdout_of(r#"v=1; printf "<%s>" "a b" $v "c d" "${v}"; echo"#),
        "<a b><1><c d><1>\n"
    );
}

// ---------------------------------------------------------------------
// Fail-first allocation pins (--features alloc-counter).
// ---------------------------------------------------------------------

#[cfg(feature = "alloc-counter")]
mod alloc_counter_enabled {
    use super::*;

    const ITERATIONS: u64 = 2000;
    const PRELUDE: &str = "v=alpha:beta:gamma:delta; w=file.tar.gz; arr=(a b c d e f g h); ";

    fn alloc_count_for(script: &str) -> u64 {
        let bin = env!("CARGO_BIN_EXE_rubash");
        let output = Command::new(bin)
            .env("RUBASH_ALLOC_STATS", "1")
            .env("LC_ALL", "C.UTF-8")
            .args(["-c", script])
            .output()
            .expect("run rubash binary");
        assert!(output.status.success(), "rubash failed: {:?}", output);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for tok in stderr.split_whitespace() {
            if let Some(("alloc_count", value)) = tok.split_once('=') {
                if let Ok(n) = value.parse::<u64>() {
                    return n;
                }
            }
        }
        panic!("no alloc_count in stats output: {stderr}");
    }

    /// Heap allocations attributable to one expansion of `body`, net of
    /// the loop and of a literal `: x` command.
    fn allocs_per_word(body: &str) -> f64 {
        let lp = |b: &str| format!("{PRELUDE}for ((i=0;i<{ITERATIONS};i++)); do {b}; done");
        let base = alloc_count_for(&lp(": x"));
        let probe = alloc_count_for(&lp(body));
        probe.saturating_sub(base) as f64 / ITERATIONS as f64
    }

    fn pin(body: &str, budget: f64) {
        let per_word = allocs_per_word(body);
        assert!(
            per_word <= budget,
            "`{body}`: {per_word:.2} allocations per expansion, budget {budget}"
        );
    }

    // Budgets sit between the measured pre-patch and patched values
    // (alloc-counter release builds, 2026-12-19); see the dossier table.

    /// H10 (and H1+H2+H3+H6 under it): quoted literal word.
    #[test]
    fn quoted_literal_word_allocations() {
        pin(r#": "a b c d e f""#, BUDGET_QUOTE_LIT);
    }

    /// H1+H3+H4: unquoted `$v` (field split + glob gate).
    #[test]
    fn unquoted_parameter_word_allocations() {
        pin(": $v", BUDGET_PARAM_PLAIN);
    }

    /// H5: `${v:2:3}` on an ASCII value — no locale resolution.
    #[test]
    fn ascii_substring_allocations() {
        pin(r#": "${v:2:3}""#, BUDGET_SUBSTR);
    }

    /// H5: `${#v}` on an ASCII value.
    #[test]
    fn ascii_length_allocations() {
        pin(r#": "${#v}""#, BUDGET_LENGTH);
    }

    /// H7: `"${arr[3]}"` — one slow brace scan per distinct text.
    #[test]
    fn array_element_allocations() {
        pin(r#": "${arr[3]}""#, BUDGET_ARRAY_ELEM);
    }

    /// H4+H6: three unquoted words.
    #[test]
    fn three_unquoted_words_allocations() {
        pin(": $v $v $v", BUDGET_SPLIT_3);
    }

    /// H2+H6: quoted arithmetic word.
    #[test]
    fn quoted_arithmetic_allocations() {
        pin(r#": "$((i+1))""#, BUDGET_ARITH_DQ);
    }

    /// H10: an all-literal command whose words are quoted literals takes
    /// the literal fast path (no per-word pipeline at all).
    #[test]
    fn quoted_literal_command_allocations() {
        pin(
            r#": "a b c d e f" 'p q' x"y z""#,
            BUDGET_QUOTED_LITERAL_COMMAND,
        );
    }

    // Measured allocations per expansion (pre-patch -> patched):
    const BUDGET_QUOTE_LIT: f64 = 4.0; // 48.00 -> 0.00 (25.00 with H1-H7 only)
    const BUDGET_PARAM_PLAIN: f64 = 20.0; // 29.00 -> 15.00
    const BUDGET_SUBSTR: f64 = 55.0; // 79.01 -> 44.01
    const BUDGET_LENGTH: f64 = 27.0; // 38.01 -> 20.01
    const BUDGET_ARRAY_ELEM: f64 = 40.0; // 81.01 -> 25.02
    const BUDGET_SPLIT_3: f64 = 52.0; // 71.01 -> 41.01
    const BUDGET_ARITH_DQ: f64 = 34.0; // 40.02 -> 29.02
    const BUDGET_QUOTED_LITERAL_COMMAND: f64 = 8.0; // 96.02 -> 2.02
}
