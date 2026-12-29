//! rubash#4572 / PR #4594 rework pins — the two captain rework
//! items left over from #4594, verified still open on main
//! (e3658d29) on 2026-12-17:
//!
//! 1. Zero-alias admission skip (rubash#4572). The combined
//!    admission in the executor walk (src/executor/ast_exec.rs)
//!    evaluates the whole alias-introduced probe family
//!    (compound_source, inversion, time, function, brace_group,
//!    subshell, for, select, case, coproc, heredoc) in one pass:
//!    with ZERO defined aliases every probe's admission collapses
//!    to a raw-first-word marker test, so the per-command probe
//!    bodies are skipped unless the first word is one of the nine
//!    markers (`!`, `(`, `{`, `function`, `time`, `case`,
//!    `coproc`, `select`, `for`). `execute_simple_if`
//!    (src/builtins/source/simple_if.rs) has the matching early
//!    return: aliases empty and first word not `if` / `elif` /
//!    `__RUBASH_PARSE_ERROR__` -> None, and a wordless command
//!    (redirect-only) takes that same path. The production code
//!    landed with #4594 but no pin covered the skip.
//!
//!    Why these pins are contract pins, not gate pins: every
//!    probe in the family keys on alias resolution
//!    (`alias_parser_source` returns None for an unknown word,
//!    `expand_aliases` is the identity), so with an empty alias
//!    table the probes are inert BY CONSTRUCTION and the skip
//!    has no black-box surface. Verified by mutation on
//!    2026-12-17: dropping `time` from the marker list, forcing
//!    the admission false, forcing it true, and dropping `if`
//!    from simple_if's set each changed NO observable behavior
//!    across 26 shapes x {file, -c, source, eval, stdin}
//!    (outputs identical to the unmutated build and to GNU).
//!    What CAN regress observably is the contract itself —
//!    the shapes below must behave exactly as GNU bash with
//!    zero aliases defined (expected outputs diffed against
//!    GNU on 2026-12-17) — and the alias boundary the family
//!    exists for: the `al for` stitch fires only when the
//!    alias is actually defined (last two cells).
//!
//! 2. Idle-line job-link expiry (PR #4594). The idle early
//!    return in `refresh_background_jobs_impl`
//!    (src/executor/job_builtins/mod.rs) checked six queues but
//!    not `job_table.completed_job_pids`. A jobspec link
//!    retained by a mid-list retirement (here the `jobs`
//!    builtin's own cleanup) is itself pending state: the
//!    line-advanced `cleanup_dead_jobs` round whose head clears
//!    it (src/jobs/table/lifecycle.rs, cleanup_dead_jobs_impl) only runs
//!    when the refresh does not bail out. On a pure idle line —
//!    nothing pending except the link — the refresh returned
//!    early, the link never expired, and a later `wait %1`
//!    answered the saved status where GNU answers 127 "no such
//!    job" (the notified row is deleted by the intervening
//!    read_command cleanup rounds, jobs.c:1303). The
//!    rubash#2777 pins cover an intervening line that itself
//!    runs a reap/cleanup round; the cells here are the pure
//!    idle line, which ran no round at all before the fix.
//!    Fail-first on e3658d29: both cells printed W=0 where the
//!    oracle prints W=127.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash4594-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

fn run_rubash(script: &str, cwd: &Path) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(cwd)
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

/// One zero-alias shape: exact stdout + clean exit. stderr is
/// asserted only where the shape is diagnostic-free by design
/// (`time` reports to stderr, `select` prints its menu there).
fn assert_shape(tag: &str, script: &str, expected_stdout: &str) {
    let dir = tempdir(tag);
    let (stdout, _stderr, code) = run_rubash(script, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "{tag}: exit code");
    assert_eq!(stdout, expected_stdout, "{tag}: stdout");
}

// ---------------------------------------------------------------
// Item 1 — the nine marker shapes with zero aliases defined.

#[test]
fn issue4572_alias_empty_inversion_marker_still_runs() {
    assert_shape(
        "inv",
        "! false\necho rc1=$?\n! true\necho rc2=$?\n",
        "rc1=0\nrc2=1\n",
    );
}

#[test]
fn issue4572_alias_empty_subshell_marker_still_runs() {
    assert_shape(
        "subshell",
        "(echo sub)\n(x=5)\necho ${x:-unset}\n",
        "sub\nunset\n",
    );
}

#[test]
fn issue4572_alias_empty_brace_group_marker_still_runs() {
    assert_shape(
        "brace",
        "{ echo a; echo b; }\n{ x=5; }\necho x=$x\n",
        "a\nb\nx=5\n",
    );
}

#[test]
fn issue4572_alias_empty_function_marker_still_runs() {
    assert_shape(
        "function",
        "function f { echo hi; }\nf\nfunction g () { echo yo; }\ng\n",
        "hi\nyo\n",
    );
}

#[test]
fn issue4572_alias_empty_time_marker_still_runs() {
    assert_shape("time", "time echo hi\n", "hi\n");
}

#[test]
fn issue4572_alias_empty_case_marker_still_runs() {
    assert_shape(
        "case",
        "case foo in\nfoo) echo match;;\n*) echo no;;\nesac\n",
        "match\n",
    );
}

#[test]
fn issue4572_alias_empty_coproc_marker_still_runs() {
    assert_shape(
        "coproc",
        "coproc cat\necho hi >&${COPROC[1]}\nread -u ${COPROC[0]} line\necho got=$line\n",
        "got=hi\n",
    );
}

#[test]
fn issue4572_alias_empty_select_marker_still_runs() {
    assert_shape(
        "select",
        "select x in a b; do echo got=$x; break; done <<< 1\n",
        "got=a\n",
    );
}

#[test]
fn issue4572_alias_empty_for_marker_still_runs() {
    assert_shape(
        "for",
        "for i in 1 2 3; do echo n=$i; done\n",
        "n=1\nn=2\nn=3\n",
    );
}

/// simple_if's own gate: a plain `if`/`elif` chain is admitted
/// by its marker set even with zero aliases, and a non-`if`
/// first word must not be swallowed by it.
#[test]
fn issue4572_alias_empty_simple_if_still_runs() {
    assert_shape(
        "simple-if",
        "if true; then echo yes; fi\n\
         if false; then echo a; else echo b; fi\n\
         x=2\n\
         if [ $x -eq 1 ]; then echo one; elif [ $x -eq 2 ]; then echo two; else echo other; fi\n",
        "yes\nb\ntwo\n",
    );
}

/// The wordless-command path: a redirect-only command has no
/// first word, so both early returns see `None` — the chain
/// must keep working around it (ast_exec keeps the for/select
/// chain for empty-words commands; simple_if returns None).
#[test]
fn issue4572_alias_empty_wordless_command_keeps_chain() {
    assert_shape(
        "wordless",
        "> created.txt\n\
         if true; then echo yes; fi\n\
         test -f created.txt && echo exists\n\
         > created2.txt\n\
         for i in 7; do echo n=$i; done\n\
         test -f created2.txt && echo exists2\n",
        "yes\nexists\nn=7\nexists2\n",
    );
}

/// The alias boundary itself (upstream alias7.sub): with zero
/// aliases defined, `al for ...` is a plain syntax error near
/// `do' — exactly GNU's verdict — because no alias expansion
/// can expose the `for`. The stitch must not fire.
#[test]
fn issue4572_alias_empty_al_for_is_syntax_error_like_gnu() {
    let dir = tempdir("al-none");
    let (stdout, stderr, code) =
        run_rubash("al for i in 1 2; do echo n=$i; done\necho rc=$?\n", &dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        code,
        Some(2),
        "syntax error exit: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stderr.contains("syntax error near unexpected token `do'"),
        "GNU's diagnostic:\nstderr={stderr}"
    );
    assert!(
        !stdout.contains("n="),
        "no loop may be stitched without the alias:\nstdout={stdout}"
    );
}

/// Positive control: with `al` defined as an empty alias (and
/// alias expansion on), the same text stitches into a loop —
/// the family's real trigger, unchanged by the skip.
#[test]
fn issue4572_alias_defined_al_for_stitches_loop() {
    assert_shape(
        "al-def",
        "shopt -s expand_aliases\nalias al=''\nal for i in 1 2; do echo n=$i; done\necho rc=$?\n",
        "n=1\nn=2\nrc=0\n",
    );
}

// ---------------------------------------------------------------
// Item 2 — a pure idle line expires the retained jobspec link.

/// The `jobs` listing retires the Done job and retains the
/// jobspec link (mid-list retirement, rubash#2777). Two pure
/// idle lines follow; nothing is pending at their boundaries
/// except the link itself, so only the refresh's line-advanced
/// cleanup round can expire it. GNU: the wait answers 127.
#[test]
fn issue4594_idle_lines_expire_retired_job_link() {
    let dir = tempdir("idle2");
    let (stdout, stderr, _code) = run_rubash(
        "sleep 0.2 &\nsleep 0.5\njobs\necho A\necho B\nwait %1\necho W=$?\n",
        &dir,
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        stdout.contains("Done"),
        "the listing reports the finished job:\nstdout={stdout}\nstderr={stderr}"
    );
    assert!(
        stdout.contains("W=127"),
        "idle lines expire the link: W must be 127:\nstdout={stdout}\nstderr={stderr}"
    );
    assert!(
        !stdout.contains("W=0"),
        "the stale link must not answer the wait:\nstdout={stdout}\nstderr={stderr}"
    );
    assert!(
        stderr.contains("no such job"),
        "GNU's diagnostic for the expired spec:\nstderr={stderr}"
    );
}

/// Same shape with a single idle line: one line-advanced
/// cleanup round is enough to expire the link.
#[test]
fn issue4594_single_idle_line_expires_retired_job_link() {
    let dir = tempdir("idle1");
    let (stdout, stderr, _code) = run_rubash(
        "sleep 0.2 &\nsleep 0.5\njobs\necho A\nwait %1\necho W=$?\n",
        &dir,
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        stdout.contains("W=127"),
        "one idle line expires the link: W must be 127:\nstdout={stdout}\nstderr={stderr}"
    );
    assert!(
        !stdout.contains("W=0"),
        "the stale link must not answer the wait:\nstdout={stdout}\nstderr={stderr}"
    );
}
