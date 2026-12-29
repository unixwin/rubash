//! Fail-first pins for the redirection fast lanes (redir dossier, cluster
//! "redir"): per-command redirection overhead against GNU bash 5.3.20.
//!
//! Three changes are pinned here:
//!
//! - P1 `apply_dynamic_fd_var_redirects` returns early for a list with no
//!   `{var}` entry. The ordered `{var}` walk used to run its verdict-only
//!   probes over EVERY redirection of EVERY simple command, which (a)
//!   opened each file target one extra time (and created-then-unlinked a
//!   new output target), and (b) expanded the redirect words before the
//!   command's xtrace line was printed. GNU 5.3.20 expands a redirect word
//!   only inside do_redirections (redir.c:298 redirection_expand, called
//!   from do_redirection_internal at redir.c:932, opened once by
//!   redir_open at redir.c:949), which execute_builtin_or_function runs at
//!   execute_cmd.c:5606, after xtrace_print_word_list at execute_cmd.c:4649.
//! - P2 the redirect-target memo keys are built without `core::fmt`
//!   (byte-identical keys; unit-pinned in redirect_target.rs).
//! - P3 `heredoc_error_command_runs_in_main_shell` skips `expand_word` for
//!   an expansion-inert literal command word (unit-pinned in
//!   command_execute.rs; a debug_assert checks identity on every call).
//!
//! Fail-first status on master 335bd269 (measured, see the dossier):
//! the two xtrace tests and the five strace open-count tests fail (the
//! strace tests skip, and so pass vacuously, where strace is missing);
//! the five alloc-counter pins fail under `--features alloc-counter`. The guard tests pass on
//! both trees: they hold the semantics the fast lane must not move.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn rubash() -> &'static str {
    env!("CARGO_BIN_EXE_rubash")
}

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rubash-redir-fast-lanes-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn run_in(dir: &Path, script: &str) -> Output {
    Command::new(rubash())
        .current_dir(dir)
        .args(["-c", script])
        .output()
        .expect("run rubash")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn literal_stdout_keeps_open_order_and_expansion_effects() {
    let dir = scratch_dir("literal-stdout");
    let out = run_in(
        &dir,
        r#"word=hello
           echo "$word" >out
           printf world >>out
           set -C
           echo lost >out
           echo "refused=$?"
           set +C
           n=0
           echo hi >f$((++n)) 2>&1
           echo "expanded=$n"
           printf ok >new >missing/file >later"#,
    );
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stdout, b"refused=1\nexpanded=1\n");
    assert!(text(&out.stderr).contains("out"));
    assert!(text(&out.stderr).contains("missing/file"));
    assert_eq!(std::fs::read(dir.join("out")).unwrap(), b"hello\nworld");
    assert_eq!(std::fs::read(dir.join("f1")).unwrap(), b"hi\n");
    assert_eq!(std::fs::metadata(dir.join("new")).unwrap().len(), 0);
    assert!(!dir.join("later").exists());
}

// ---------------------------------------------------------------------
// Fail-first: xtrace order (GNU execute_cmd.c:4649 before :5606)
// ---------------------------------------------------------------------

#[test]
fn xtrace_traces_command_before_expanding_redirect_word() {
    // GNU 5.3.20: "+ :\n++ echo /dev/null\n+ set +x\n".
    // master 335bd269: "++ echo /dev/null\n+ :\n+ set +x\n" (the {var}
    // walk expanded the word ahead of the trace).
    let dir = scratch_dir("xtrace");
    let out = run_in(&dir, r#"set -x; : > "$(echo /dev/null)"; set +x"#);
    assert!(out.status.success(), "status: {:?}", out.status);
    assert_eq!(text(&out.stdout), "");
    assert_eq!(text(&out.stderr), "+ :\n++ echo /dev/null\n+ set +x\n");
}

#[test]
fn xtrace_traces_builtin_with_words_before_redirect_word() {
    let dir = scratch_dir("xtrace-words");
    let out = run_in(&dir, r#"set -x; echo hi > "$(echo f1)"; set +x; cat f1"#);
    assert!(out.status.success(), "status: {:?}", out.status);
    assert_eq!(text(&out.stdout), "hi\n");
    assert_eq!(text(&out.stderr), "+ echo hi\n++ echo f1\n+ set +x\n");
}

// ---------------------------------------------------------------------
// Fail-first: open counts (strace-observed, Linux only, skipped when
// strace is not installed). GNU opens each target exactly once
// (redir.c:949 -> redir_open redir.c:725); the remaining extra open after P1 is the
// dispatch pregate (builtin_redirects.rs pregate_redirect_open_check),
// documented as follow-up F1 in the dossier.
// ---------------------------------------------------------------------

#[cfg(target_os = "linux")]
fn strace_available() -> bool {
    Command::new("strace")
        .arg("-V")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn traced_path_calls(dir: &Path, script: &str, file_name: &str) -> (usize, usize) {
    let trace = dir.join("strace.out");
    let status = Command::new("strace")
        .current_dir(dir)
        .args(["-f", "-qq", "-e", "trace=open,openat,unlink,unlinkat", "-o"])
        .arg(&trace)
        .arg(rubash())
        .args(["-c", script])
        .status()
        .expect("run strace");
    assert!(status.success(), "traced script failed: {status:?}");
    let log = std::fs::read_to_string(&trace).expect("read strace log");
    // Match the file name whether it was opened relative ("name") or
    // absolute (".../name").
    let relative = format!("\"{file_name}\"");
    let absolute = format!("/{file_name}\"");
    let names_target = |l: &str| l.contains(&relative) || l.contains(&absolute);
    let opens = log
        .lines()
        .filter(|l| (l.contains("open(") || l.contains("openat(")) && names_target(l))
        .count();
    let unlinks = log
        .lines()
        .filter(|l| l.contains("unlink") && names_target(l))
        .count();
    (opens, unlinks)
}

#[cfg(target_os = "linux")]
#[test]
fn output_redirect_to_new_file_opens_at_most_twice() {
    if !strace_available() {
        eprintln!("skipped: strace not installed");
        return;
    }
    // master 335bd269: 3 opens + 2 unlinks; GNU: 1 open, 0 unlinks.
    let dir = scratch_dir("open-out");
    let (opens, unlinks) = traced_path_calls(&dir, "echo x > newout", "newout");
    assert!(opens <= 2, "opens of newout: {opens}");
    assert!(unlinks <= 1, "unlinks of newout: {unlinks}");
    assert_eq!(std::fs::read_to_string(dir.join("newout")).unwrap(), "x\n");
}

#[cfg(target_os = "linux")]
#[test]
fn append_redirect_opens_at_most_twice() {
    if !strace_available() {
        eprintln!("skipped: strace not installed");
        return;
    }
    // master 335bd269: 3 opens; GNU: 1.
    let dir = scratch_dir("open-app");
    std::fs::write(dir.join("app"), "a\n").unwrap();
    let (opens, unlinks) = traced_path_calls(&dir, "echo b >> app", "app");
    assert!(opens <= 2, "opens of app: {opens}");
    assert_eq!(unlinks, 0);
    assert_eq!(std::fs::read_to_string(dir.join("app")).unwrap(), "a\nb\n");
}

#[cfg(target_os = "linux")]
#[test]
fn input_redirect_opens_at_most_three_times() {
    if !strace_available() {
        eprintln!("skipped: strace not installed");
        return;
    }
    // `: < inp` — master 335bd269: 4 opens; patch: 3; GNU: 1.
    // `read -r l < inp` — master: 5 opens; patch: 4; GNU: 1.
    let dir = scratch_dir("open-in");
    std::fs::write(dir.join("inp"), "hello\n").unwrap();
    let (opens, _) = traced_path_calls(&dir, ": < inp", "inp");
    assert!(opens <= 3, "opens of inp for `: < inp`: {opens}");
    let (opens, _) = traced_path_calls(&dir, "read -r l < inp; echo \"$l\" > got", "inp");
    assert!(opens <= 4, "opens of inp for `read < inp`: {opens}");
    assert_eq!(std::fs::read_to_string(dir.join("got")).unwrap(), "hello\n");
}

#[cfg(target_os = "linux")]
#[test]
fn external_command_output_redirect_opens_exactly_once() {
    if !strace_available() {
        eprintln!("skipped: strace not installed");
        return;
    }
    // GNU parity after P1: the disk command's own walk is the only open.
    // master 335bd269: 2 opens + 1 unlink.
    let dir = scratch_dir("open-ext");
    let (opens, unlinks) = traced_path_calls(&dir, "/bin/echo ext > newout", "newout");
    assert_eq!((opens, unlinks), (1, 0), "opens/unlinks of newout");
    assert_eq!(
        std::fs::read_to_string(dir.join("newout")).unwrap(),
        "ext\n"
    );
}

#[cfg(target_os = "linux")]
#[test]
fn function_output_redirect_never_unlinks_its_target() {
    if !strace_available() {
        eprintln!("skipped: strace not installed");
        return;
    }
    // master 335bd269: 3 opens + 1 unlink; patch: 2 opens, 0 unlinks.
    let dir = scratch_dir("open-fn");
    let (opens, unlinks) = traced_path_calls(&dir, "f(){ echo f; }; f > newout", "newout");
    assert!(opens <= 2, "opens of newout: {opens}");
    assert_eq!(unlinks, 0, "unlinks of newout");
    assert_eq!(std::fs::read_to_string(dir.join("newout")).unwrap(), "f\n");
}

// ---------------------------------------------------------------------
// Guards: semantics the fast lane must keep (pass on master and patch;
// every expected value is GNU bash 5.3.20 output).
// ---------------------------------------------------------------------

#[test]
fn redirect_word_side_effect_runs_exactly_once() {
    let dir = scratch_dir("once");
    let out = run_in(&dir, r#"i=0; : > "x$((i++))"; echo "i=$i"; ls x*"#);
    assert_eq!(text(&out.stdout), "i=1\nx0\n");
}

#[test]
fn fd_var_after_failing_entry_is_not_bound() {
    let dir = scratch_dir("fdvar-after");
    let out = run_in(
        &dir,
        r#": < /missing-redir-pin {v}>/dev/null; echo "st=$? v=${v-unset}""#,
    );
    assert_eq!(text(&out.stdout), "st=1 v=unset\n");
    assert!(text(&out.stderr).contains("/missing-redir-pin: No such file or directory"));
}

/// A subshell relocates a duplicate of every open descriptor below 256
/// (redir.c:965 F_DUPFD). Searching for each slot from the ceiling down
/// made N descriptors cost about N * N system calls. Ten times the
/// descriptors may cost about ten times as much, not that squared; the bound
/// is a ratio within one process, so host speed cancels. Fastest of three
/// samples each. Measured in a debug build: 14x to 17x before, 2x after.
#[cfg(target_os = "linux")]
#[test]
fn subshell_cost_does_not_multiply_descriptors_by_table_slots() {
    let dir = scratch_dir("subshell-fd-cost");
    let out = run_in(
        &dir,
        r#"
open() { local i=$1; while ((i<$2)); do eval "exec $i</dev/null" || exit 1; ((i+=1)); done; }
fastest() {
    best=999999999
    for sample in 1 2 3; do
        a=${EPOCHREALTIME/[.,]/}; i=0
        while ((i<20)); do ( : ); ((i+=1)); done
        t=$((${EPOCHREALTIME/[.,]/}-a)); ((t<best)) && best=$t
    done
}
open 20 44; fastest; few=$best
open 44 260; fastest; echo "$few $best"
"#,
    );
    assert!(
        out.status.success(),
        "fixture setup failed: status={:?} stderr={:?}",
        out.status.code(),
        text(&out.stderr)
    );
    let stdout = text(&out.stdout);
    let times: Vec<u64> = stdout
        .split_whitespace()
        .map(|word| word.parse().expect("microseconds"))
        .collect();
    assert_eq!(times.len(), 2, "{stdout:?} {:?}", text(&out.stderr));
    assert!(
        times[1] < 10 * times[0],
        "20 subshells took {} us with 24 descriptors and {} us with 240",
        times[0],
        times[1]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fd_var_before_failing_entry_stays_bound() {
    let dir = scratch_dir("fdvar-before");
    let out = run_in(
        &dir,
        r#": {v}>/dev/null < /missing-redir-pin; echo "st=$? set=${v+yes}""#,
    );
    assert_eq!(text(&out.stdout), "st=1 set=yes\n");
}

#[test]
fn fd_var_lists_still_take_the_full_walk() {
    let dir = scratch_dir("fdvar-walk");
    let out = run_in(
        &dir,
        r#"exec {fd}>out; echo via >&$fd; exec {fd}>&-; cat out; [[ $fd -ge 10 ]] && echo ok"#,
    );
    assert_eq!(text(&out.stdout), "via\nok\n");
}

#[test]
fn new_output_target_survives_a_later_failing_entry() {
    // GNU's ordered walk leaves the creation behind (redir.c:254-262
    // returns at the failing entry after earlier opens already ran).
    let dir = scratch_dir("later-fail");
    let out = run_in(&dir, r#": > new1 < /missing-redir-pin; echo "st=$?"; ls"#);
    assert_eq!(text(&out.stdout), "st=1\nnew1\n");
}

#[test]
fn noclobber_refuses_second_write_and_keeps_first() {
    let dir = scratch_dir("noclobber");
    let out = run_in(
        &dir,
        r#"set -C; echo a > f; echo b > f; echo "st=$?"; cat f"#,
    );
    assert_eq!(text(&out.stdout), "st=1\na\n");
    assert!(text(&out.stderr).contains("f: cannot overwrite existing file"));
}

#[test]
fn umask_without_owner_write_still_writes_new_file_once() {
    let dir = scratch_dir("umask");
    let out = run_in(
        &dir,
        r#"umask 277; echo hi > ro_new; echo "st=$?"; cat ro_new"#,
    );
    assert_eq!(text(&out.stdout), "st=0\nhi\n");
    assert_eq!(text(&out.stderr), "");
}

// GNU applies a function's call list and definition list by opening each
// entry once (redir.c:790 do_redirection_internal). A second open fails on a
// file the umask created without owner-write.
#[cfg(unix)]
#[test]
fn function_redirect_target_without_owner_write_is_written() {
    let dir = scratch_dir("fn-umask");
    let out = run_in(
        &dir,
        r#"umask 222
f() { echo out; echo err >&2; }
d() { echo def; } >d1
f >o1 2>e1; echo "call=$?"
f &>c1; echo "both=$?"
d; echo "def=$?"
cat o1 e1 c1 d1"#,
    );
    assert_eq!(text(&out.stderr), "");
    assert_eq!(
        text(&out.stdout),
        "call=0\nboth=0\ndef=0\nout\nerr\nout\nerr\ndef\n"
    );
}

// The body runs on the descriptors its caller bound, so a command that writes
// nothing must not open the target again and bring back an unlinked name.
#[cfg(unix)]
#[test]
fn function_body_builtins_do_not_recreate_an_unlinked_target() {
    for body in [":", "true", "[ x ]", "[[ x ]]"] {
        for redirect in [">gone", "2>gone", "&>gone", ">>gone"] {
            let dir = scratch_dir("fn-unlinked");
            let script = format!("f() {{ rm gone; {body}; }}; f {redirect}; echo *");
            let out = run_in(&dir, &script);
            assert_eq!(text(&out.stdout), "*\n", "{script}");
            assert_eq!(text(&out.stderr), "", "{script}");
        }
    }
}

// The bind adopts the file, so the noclobber record of its creation must not
// survive to excuse the next command.
#[cfg(unix)]
#[test]
fn function_redirect_leaves_noclobber_armed_for_the_next_command() {
    let dir = scratch_dir("fn-noclobber");
    let out = run_in(
        &dir,
        r#"set -C; f() { echo a; }; f >new; { echo b; } >new; echo "st=$?"; cat new"#,
    );
    assert_eq!(text(&out.stdout), "st=1\na\n");
    assert!(text(&out.stderr).contains("new: cannot overwrite existing file"));
}

// GNU binds a function call's redirects on the descriptors once, around the
// body (execute_cmd.c:5606 do_redirections), and runs the body as stored. No
// body command may open the target again, so an unlinked name stays gone.
#[cfg(unix)]
#[test]
fn function_body_never_reopens_the_call_redirect() {
    for body in [
        ":", "[[ x ]]", "x=1", "cd .", "eval :", "{ :; }", "x=$(:)", ": & wait",
    ] {
        let dir = scratch_dir("fn-reopen");
        let script = format!("f() {{ rm gone; {body}; }}; f >gone; echo *");
        let out = run_in(&dir, &script);
        assert_eq!(text(&out.stdout), "*\n", "{script}");
        assert_eq!(text(&out.stderr), "", "{script}");
    }
}

// A background job and the shell share the call's open file description, so
// neither may write from an offset of its own.
#[cfg(unix)]
#[test]
fn function_redirect_keeps_background_output() {
    let dir = scratch_dir("fn-background");
    let out = run_in(&dir, "f() { echo a & wait; echo b; }; f >o; cat o");
    assert_eq!(text(&out.stdout), "a\nb\n");
}

// GNU forks the job from the shell as redirected (execute_cmd.c:2837), so it
// writes to the bound device, not to the shell's own stdout.
#[cfg(target_os = "linux")]
#[test]
fn background_job_writes_to_a_bound_full_device() {
    let dir = scratch_dir("bg-full");
    for script in [
        "f() { /bin/echo bg & wait; }; f >/dev/full",
        "{ /bin/echo bg & wait; } >/dev/full",
    ] {
        let out = run_in(&dir, script);
        assert_eq!(text(&out.stdout), "", "{script}");
        assert!(
            text(&out.stderr).contains("No space left on device"),
            "{script}: {}",
            text(&out.stderr)
        );
    }
}

// The call's redirects are undone on return (redir.c:1399 undo records), even
// when `exec` replaced a descriptor they had bound.
#[cfg(unix)]
#[test]
fn function_return_undoes_an_exec_in_its_body() {
    let dir = scratch_dir("fn-exec");
    for script in [
        "f() { exec >x; echo in; }; f >&o; echo after; cat x",
        "f() { eval 'exec >x'; echo in; }; f 2>/dev/null >&o; echo after; cat x",
    ] {
        let out = run_in(&dir, script);
        assert_eq!(text(&out.stdout), "after\nin\n", "{script}");
    }
}

// redir.c:790 do_redirection_internal opens the alias; a descriptor the shell
// has not opened does not exist, whatever the process holds under its number.
#[cfg(target_os = "linux")]
#[test]
fn append_to_an_unopened_fd_alias_fails() {
    let dir = scratch_dir("fd-alias");
    for script in [
        "f() { echo body; } >>/dev/fd/3; f >o; echo rc=$?; cat o",
        "{ echo body; } >>/dev/fd/3; echo rc=$?",
        "f() { echo body; } &>>/dev/fd/3; f >o; echo rc=$?; cat o",
    ] {
        let out = run_in(&dir, script);
        assert_eq!(text(&out.stdout), "rc=1\n", "{script}");
        assert!(
            text(&out.stderr).ends_with(": /dev/fd/3: No such file or directory\n"),
            "{script}: {}",
            text(&out.stderr)
        );
    }
}

// redir.c:832 r_err_and_out opens an alias like any other target, so
// noclobber protects the file behind it.
#[cfg(target_os = "linux")]
#[test]
fn combined_redirect_to_an_alias_honours_noclobber() {
    let dir = scratch_dir("alias-noclobber");
    let out = run_in(
        &dir,
        "exec 2>e; set -C; { echo a; } &>/dev/stderr; echo rc=$?; cat e",
    );
    let stdout = text(&out.stdout);
    assert!(stdout.starts_with("rc=1\n"), "{stdout}");
    assert!(stdout.contains("/dev/stderr: cannot overwrite existing file"));
}

// execute_cmd.c:5522 applies an external command's redirects in the forked
// child, so a move there leaves the shell's own descriptor open.
#[cfg(unix)]
#[test]
fn external_command_move_keeps_the_shell_descriptor() {
    let dir = scratch_dir("external-move");
    let out = run_in(&dir, "exec 5>o; rm -f x 3>&5-; echo hi >&5; cat o");
    assert_eq!(text(&out.stdout), "hi\n");
    assert_eq!(text(&out.stderr), "");
}

// execute_cmd.c:5606 applies a builtin's redirects once. A second pass over
// `3>&1-` finds the source already closed.
#[cfg(unix)]
#[test]
fn eval_applies_a_descriptor_move_once() {
    let dir = scratch_dir("eval-move");
    let out = run_in(&dir, "{ eval 'echo b >&3' 3>&1-; } >o; cat o");
    assert_eq!(text(&out.stdout), "b\n");
    assert_eq!(text(&out.stderr), "");
}

// builtins/common.c:320 sh_chkwrite names the builtin whichever scope bound
// the descriptor.
#[cfg(target_os = "linux")]
#[test]
fn failed_write_names_the_builtin_under_every_scope() {
    let dir = scratch_dir("fn-full");
    for script in [
        "f() { echo x; }; f >/dev/full",
        "f() { echo x; } >/dev/full; f",
        "{ echo x; } >/dev/full",
        "exec >/dev/full; echo x",
    ] {
        let out = run_in(&dir, script);
        assert_eq!(out.status.code(), Some(1), "{script}");
        assert!(
            text(&out.stderr).ends_with("echo: write error: No space left on device\n"),
            "{script}: {}",
            text(&out.stderr)
        );
    }
}

#[test]
fn tempenv_stays_invisible_to_redirect_words() {
    let dir = scratch_dir("tempenv");
    let out = run_in(&dir, r#"a=9; a=1 echo hi > "f$a"; ls f*"#);
    assert_eq!(text(&out.stdout), "f9\n");
}

#[test]
fn nounset_redirect_word_classifies_command_word_like_gnu() {
    // P3 guard: the literal fast lane must classify exactly like the
    // expand_word path (builtin/function: fatal; disk/disabled: contained).
    let cases = [
        ("set -u; echo x > $nope; echo after", "", false),
        ("set -u; /bin/echo x > $nope; echo after", "after\n", true),
        (
            "enable -n echo; set -u; echo x > $nope; echo after",
            "after\n",
            true,
        ),
        ("set -u; command echo x > $nope; echo after", "", false),
        (
            "set -u; command /bin/echo x > $nope; echo after",
            "after\n",
            true,
        ),
        ("f(){ :; }; set -u; f > $nope; echo after", "", false),
    ];
    for (script, stdout, success) in cases {
        let dir = scratch_dir("nounset");
        let path = dir.join("c.sh");
        std::fs::write(&path, format!("{script}\n")).unwrap();
        let out = Command::new(rubash())
            .current_dir(&dir)
            .arg(&path)
            .output()
            .expect("run rubash");
        assert_eq!(text(&out.stdout), stdout, "{script}");
        assert_eq!(out.status.success(), success, "{script}: {:?}", out.status);
        assert!(
            text(&out.stderr).contains("nope: unbound variable"),
            "{script}"
        );
    }
}

// ---------------------------------------------------------------------
// Fail-first under `--features alloc-counter` (rubash#2812 facility).
// Per-iteration allocation counts over a 1000-iteration loop, net of a
// `:` loop, master 335bd269 / patch, measured on rustc stable 2026-12:
//                            release (non-LTO)   debug (cargo test)
//   `: >/dev/null`               169 / 138           175 / 154
//   `echo x >/dev/null`          212 / 178           218 / 196
//   `read -r l < FILE`           244 / 201           252 / 231
//   `echo x >/dev/null 2>&1`     377 / 311           383 / 329
//   `f >/dev/null` (function)    437 / 391           448 / 422
// The debug patch column is higher because P3's debug_assert re-runs
// expand_word to check the fast lane. Each bound sits between the
// largest patch value and the smallest master value of both profiles.
// Counts are deterministic for one toolchain; re-measure the table
// above if a toolchain bump moves them.
// ---------------------------------------------------------------------

#[cfg(not(feature = "alloc-counter"))]
#[test]
fn redirect_alloc_pins_present_in_default_build() {
    let dir = scratch_dir("alloc-presence");
    let out = run_in(
        &dir,
        "for ((i=0;i<3;i++)); do : >/dev/null; echo x >/dev/null 2>&1; done; echo ok",
    );
    assert_eq!(text(&out.stdout), "ok\n");
}

#[cfg(feature = "alloc-counter")]
mod alloc_counter_enabled {
    use super::*;

    fn alloc_count_for(dir: &Path, script: &str) -> u64 {
        let stats = dir.join("alloc.stats");
        let output = Command::new(rubash())
            .current_dir(dir)
            .env("RUBASH_ALLOC_STATS", &stats)
            .args(["-c", script])
            .output()
            .expect("run rubash binary");
        assert!(output.status.success(), "rubash failed: {output:?}");
        let line = std::fs::read_to_string(&stats).expect("read alloc stats");
        for tok in line.split_whitespace() {
            if let Some(("alloc_count", v)) = tok.split_once('=') {
                return v.parse().expect("alloc_count value");
            }
        }
        panic!("no alloc_count in stats: {line}");
    }

    fn per_iteration(body: &str) -> u64 {
        let dir = scratch_dir("alloc");
        std::fs::write(dir.join("inp"), "hello\n").unwrap();
        let prelude = "f(){ :; }; ";
        let base = alloc_count_for(
            &dir,
            &format!("{prelude}for ((i=0;i<1000;i++)); do :; done"),
        );
        let probe = alloc_count_for(
            &dir,
            &format!("{prelude}for ((i=0;i<1000;i++)); do {body}; done"),
        );
        probe.saturating_sub(base) / 1000
    }

    #[test]
    fn null_command_redirect_allocations() {
        let n = per_iteration(": >/dev/null");
        assert!(n <= 162, "`: >/dev/null` allocs/iter = {n} (master 169)");
    }

    #[test]
    fn builtin_output_redirect_allocations() {
        let n = per_iteration("echo x >/dev/null");
        assert!(
            n <= 204,
            "`echo x >/dev/null` allocs/iter = {n} (master 212)"
        );
    }

    #[test]
    fn single_literal_stdout_does_not_clone_the_command_again() {
        for (body, limit) in [
            ("echo x >/dev/null", 155),
            ("printf hello >/dev/null", 175),
            (r#"echo "$i" >/dev/null"#, 170),
        ] {
            let n = per_iteration(body);
            assert!(n <= limit, "{body}: {n} allocations per iteration");
        }
    }

    #[test]
    fn builtin_input_redirect_allocations() {
        let n = per_iteration("read -r l < inp");
        assert!(n <= 238, "`read -r l < inp` allocs/iter = {n} (master 244)");
    }

    #[test]
    fn dup_redirect_allocations() {
        let n = per_iteration("echo x >/dev/null 2>&1");
        assert!(
            n <= 353,
            "`echo x >/dev/null 2>&1` allocs/iter = {n} (master 377)"
        );
    }

    #[test]
    fn function_redirect_allocations() {
        let n = per_iteration("f >/dev/null");
        assert!(n <= 430, "`f >/dev/null` allocs/iter = {n} (master 437)");
    }
}

// ---------------------------------------------------------------------
// The builtin gate open and the dynamic-fd search
// ---------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn echo_and_printf_write_through_a_dangling_symlink() {
    // GNU 5.3.20 opens the link once (redir.c redir_open), creating its
    // target. The gate open used to "undo its creation" by unlinking the
    // link itself.
    let dir = scratch_dir("dangling-link");
    let out = run_in(
        &dir,
        "ln -s t1 l1; echo hi >l1; printf bye >>l1; cat t1; [ -L l1 ] && echo link\n\
         ln -s t2 l2; printf x >l2; cat t2; [ -L l2 ] && echo link2",
    );
    assert_eq!(text(&out.stderr), "");
    assert_eq!(text(&out.stdout), "hi\nbyelink\nxlink2\n");
    assert!(out.status.success(), "status: {:?}", out.status);
}

#[test]
fn echo_under_noclobber_keeps_refusing_an_existing_file() {
    // GNU 5.3.20: the first write creates, the second is refused.
    let dir = scratch_dir("gate-noclobber");
    let out = run_in(
        &dir,
        "set -C; echo a >n; echo $?; echo b >n 2>/dev/null; echo $?; cat n",
    );
    assert_eq!(text(&out.stdout), "0\n1\na\n");
}

#[test]
fn dynamic_fd_takes_the_lowest_free_slot_of_the_walk() {
    // GNU 5.3.20: `10 11 12 11`, then 10 for the slot the same list
    // closed, then 14 past the numbered bind.
    let dir = scratch_dir("lowest-free");
    let out = run_in(
        &dir,
        "for i in 1 2 3; do exec {v}</dev/null; echo $v; done\n\
         exec 11<&-; exec {w}</dev/null; echo $w\n\
         exec 10>f10; true 10>&- {x}>g; echo $x\n\
         exec 13>f13 {y}</dev/null; echo $y",
    );
    assert_eq!(text(&out.stderr), "");
    assert_eq!(text(&out.stdout), "10\n11\n12\n11\n10\n14\n");
}

#[test]
fn input_redirect_is_opened_once_before_later_words_expand() {
    // GNU 5.3.20 holds the descriptor from the first open (redir.c
    // do_redirections -> redir_open), so a later word that removes the
    // file does not fail the list.
    let dir = scratch_dir("input-once");
    let out = run_in(
        &dir,
        "echo a >in; true <in >$(rm -f in; echo out); echo $?; ls\n\
         echo c >in; command : <in >$(mv in moved; echo out2); echo $?",
    );
    assert_eq!(text(&out.stderr), "");
    assert_eq!(text(&out.stdout), "0\nout\n0\n");
}

#[test]
fn dynamic_fd_allocation_reuses_holes_up_to_the_soft_limit() {
    // GNU 5.3.20: the lowest free number at or above 10, holes first,
    // and the allocation fails once every number below the limit is
    // taken.
    let dir = scratch_dir("fd-holes");
    let out = run_in(
        &dir,
        "ulimit -n 64\n\
         for ((i=0;i<40;i++)); do exec {v}</dev/null; done; echo $v\n\
         exec 20<&- 21<&- 35<&-\n\
         for i in 1 2 3 4; do exec {w}</dev/null; echo $w; done\n\
         exec 51>f 52>&1 53>&51\n\
         exec {w}</dev/null; echo $w; exec {w}>&51; echo $w\n\
         ulimit -n 58\n\
         for ((i=0;i<20;i++)); do unset w; exec {w}</dev/null || break; done; echo $i ${w-unset}",
    );
    assert_eq!(text(&out.stdout), "49\n20\n21\n35\n50\n54\n55\n2 unset\n");
}

#[cfg(unix)]
#[test]
fn compound_output_redirect_is_opened_once() {
    // GNU 5.3.20 opens each entry once (redir.c do_redirections ->
    // redir_open), so a target the umask leaves without owner write is
    // still writable through that open.
    let dir = scratch_dir("compound-once");
    let out = run_in(
        &dir,
        "umask 222\n\
         for x in 1 2; do echo for$x; done >n1\n\
         if :; then echo if; fi >n2\n\
         while read -r l; do echo $l; done <<<w >n3\n\
         until false; do echo u; break; done 2>n4 >n5\n\
         exec 3>n6; echo three >&3; exec 3>&-\n\
         cat n1 n2 n3 n5 n6",
    );
    assert_eq!(text(&out.stderr), "");
    assert_eq!(text(&out.stdout), "for1\nfor2\nif\nw\nu\nthree\n");
}

#[cfg(unix)]
#[test]
fn exec_walk_keeps_the_saves_a_redirect_can_read() {
    // GNU 5.3.20 registers the undo save before the dup2 (redir.c
    // add_undo_redirect), so an entry can name the save of its own
    // redirector, and a later entry of the list can name an earlier one.
    let dir = scratch_dir("exec-saves");
    let out = run_in(
        &dir,
        "exec 1>&10; echo self-save\n\
         exec 9>seed; exec 9>o1 1>&10; echo later-entry\n\
         exec 1>&2 2>&1; cat seed o1",
    );
    assert_eq!(text(&out.stdout), "self-save\n");
    assert!(text(&out.stderr).ends_with("10: Bad file descriptor\nlater-entry\n"));
}

#[cfg(unix)]
#[test]
fn exec_without_saves_leaves_earlier_descriptors_in_place() {
    // GNU 5.3.20: each persistent redirect replaces only its own number.
    let dir = scratch_dir("exec-keep");
    let out = run_in(
        &dir,
        "exec 4<>rw4\n\
         exec >>out; echo o\n\
         exec 3>>log\n\
         echo y3 >&3\n\
         echo y4 >&4\n\
         exec 3>&-\n\
         cat log rw4 out >&2\n\
         exec >&- >|\"a b\"\n\
         echo to-ab; exec 4>&-; cat \"a b\" >&2",
    );
    assert_eq!(text(&out.stdout), "");
    assert_eq!(text(&out.stderr), "y3\ny4\no\nto-ab\n");
}

#[cfg(unix)]
#[test]
fn exec_output_through_a_dangling_symlink_keeps_the_link() {
    // GNU 5.3.20 opens the target once and follows the link: the file it
    // names gets the output and the link stays a link.
    let dir = scratch_dir("exec-dangling");
    let out = run_in(
        &dir,
        "ln -s nowhere l; exec >l; echo via; exec >&2; test -L l && cat nowhere",
    );
    assert_eq!(text(&out.stderr), "via\n");
}

#[cfg(unix)]
#[test]
fn external_child_keeps_descriptor_numbers_under_a_low_limit() {
    // GNU 5.3.20 descriptors are real ones, so a child inherits each at
    // its own number however little room `ulimit -n` leaves above them.
    let dir = scratch_dir("low-limit-pins");
    let out = run_in(
        &dir,
        "ulimit -n 13\n\
         exec 12>>hi\n\
         /bin/bash -c 'echo to-12 >&12'\n\
         exec 10>>lo\n\
         /bin/bash -c 'echo to-10 >&10; echo again-12 >&12'\n\
         cat lo hi",
    );
    assert_eq!(text(&out.stderr), "");
    assert_eq!(text(&out.stdout), "to-10\nto-12\nagain-12\n");
}
