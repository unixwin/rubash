// Pre-existing dead import removed for the CI -D warnings gate; the
// tests below reach the impl via `crate::` paths only.
use crate::executor::Executor;
use crate::lexer::tokenize;
use crate::parser::parse;

fn seed(executor: &mut Executor, script: &str) {
    let ast = parse(&tokenize(script));
    executor.execute_ast(&ast).ok();
}

// GNU anchors: eval.c:305 execute_prompt_command — string runs once,
// indexed array runs each non-empty element in order (eval.c:294-299),
// associative arrays are refused (eval.c:324-325), unset runs nothing
// (eval.c:314-316).
#[test]
fn prompt_command_string_runs_once() {
    let mut executor = Executor::new();
    executor.set_env("PROMPT_COMMAND", "__pc_ran=1");
    assert_eq!(executor.execute_prompt_command(), Some(0));
    assert_eq!(executor.get_env("__pc_ran"), Some("1"));
}

#[test]
fn prompt_command_indexed_array_runs_each_nonempty_element() {
    let mut executor = Executor::new();
    seed(
        &mut executor,
        "PROMPT_COMMAND=([0]='__pc_a=1' [1]='' [2]='__pc_b=2')",
    );
    assert_eq!(executor.execute_prompt_command(), Some(0));
    assert_eq!(executor.get_env("__pc_a"), Some("1"));
    assert_eq!(executor.get_env("__pc_b"), Some("2"));
}

// rubash#430: eval.c:286-307 execute_array_command runs each non-empty
// element through its OWN execute_variable_command — nothing an element
// evaluates (a failing status, or a `break` whose loop jump GNU reports
// as "only meaningful in a `for', `while', or `until' loop") stops the
// remaining elements. The old shell-level `for ... eval` runner let the
// element's `break` break the runner loop itself, silently dropping the
// rest of the array.

#[test]
fn prompt_command_failing_element_does_not_abort_remaining() {
    let mut executor = Executor::new();
    seed(
        &mut executor,
        "PROMPT_COMMAND=([0]='false' [1]='__pc_b=1' [2]='false')",
    );
    // The last element's status is the reported one, and the middle
    // element still ran.
    assert_eq!(executor.execute_prompt_command(), Some(1));
    assert_eq!(executor.get_env("__pc_b"), Some("1"));
}

#[test]
fn prompt_command_break_element_does_not_abort_remaining() {
    let mut executor = Executor::new();
    seed(&mut executor, "PROMPT_COMMAND=([0]='break' [1]='__pc_b=1')");
    assert_eq!(executor.execute_prompt_command(), Some(0));
    assert_eq!(executor.get_env("__pc_b"), Some("1"));
}

#[test]
fn prompt_command_sparse_array_runs_in_index_order() {
    let mut executor = Executor::new();
    seed(
        &mut executor,
        "PROMPT_COMMAND=([0]='__pc_log=A' [7]='__pc_log=\"$__pc_log B\"')",
    );
    assert_eq!(executor.execute_prompt_command(), Some(0));
    assert_eq!(executor.get_env("__pc_log"), Some("A B"));
}

#[test]
fn prompt_command_associative_array_is_noop() {
    let mut executor = Executor::new();
    seed(&mut executor, "declare -A PROMPT_COMMAND=([x]='__pc_a=1')");
    // eval.c:324-325 refuses associative arrays: nothing runs, and the
    // documented contract returns None ("nothing ran") — the old shell
    // runner returned its own 0 because the case arm still executed.
    assert_eq!(executor.execute_prompt_command(), None);
    assert_eq!(executor.get_env("__pc_a"), None);
}

#[test]
fn prompt_command_unset_runs_nothing() {
    let mut executor = Executor::new();
    assert_eq!(executor.execute_prompt_command(), None);
    executor.set_env("PROMPT_COMMAND", "   ");
    assert_eq!(executor.execute_prompt_command(), None);
}

// rubash#433: evalstring.c:396-403 catches an EXITPROG/ERREXIT jump at
// parse_and_execute's own setjmp and :618-619 RE-RAISES jump_to_top_level
// — the jump continues out of execute_variable_command (parse.y:3007)
// into the reader's top level, ending the shell. eval.c:291-301
// execute_array_command's loop is unwound by the same longjmp, so
// elements after an `exit` element never run (verified WSL GNU 5.3.0
// piped-`-i`: PC=([0]='echo A' [1]='exit' [2]='echo C') prints only A,
// rc 0). parse.y:3013/3021 execute_variable_command brackets the run
// with save_parser_state/restore_parser_state — last_command_exit_value
// and PIPESTATUS snapshot at parse.y:7248/:7250, restored at
// :7313/:7315 on every NORMAL return (verified: after PC='false' the
// next typed command sees the pre-PC $?), and the restore is skipped
// when the jump unwinds (verified: PC='exit 5' -> rc 5).

#[test]
fn prompt_command_exit_rearms_jump_and_sets_status() {
    let mut executor = Executor::new();
    executor.set_env("PROMPT_COMMAND", "exit 3");
    assert_eq!(executor.execute_prompt_command(), Some(3));
    assert!(executor.exit_jump_pending.get());
    assert_eq!(executor.last_exit_code(), 3);
    // The nohist marker must not leak past an exiting run either.
    assert_eq!(executor.get_env(Executor::PROMPT_COMMAND_NOHIST), None);
}

#[test]
fn prompt_command_exit_element_stops_remaining_elements() {
    let mut executor = Executor::new();
    seed(
        &mut executor,
        "PROMPT_COMMAND=([0]='__pc_a=1' [1]='exit 7' [2]='__pc_c=1')",
    );
    assert_eq!(executor.execute_prompt_command(), Some(7));
    assert_eq!(executor.get_env("__pc_a"), Some("1"));
    // The longjmp unwound execute_array_command: the later element never
    // ran and the jump is armed for the reader.
    assert_eq!(executor.get_env("__pc_c"), None);
    assert!(executor.exit_jump_pending.get());
    assert_eq!(executor.last_exit_code(), 7);
}

#[test]
fn prompt_command_failing_status_rolls_back_exit_code_and_pipestatus() {
    let mut executor = Executor::new();
    seed(&mut executor, "true");
    assert_eq!(executor.last_exit_code(), 0);
    executor.set_env("PROMPT_COMMAND", "false");
    // The run's own last status is still reported (rubash#430 contract).
    assert_eq!(executor.execute_prompt_command(), Some(1));
    // parse.y:7313/:7315 restore: $? and PIPESTATUS keep the pre-PC
    // values, and NO exit jump is armed — the shell must prompt again.
    assert_eq!(executor.last_exit_code(), 0);
    assert_eq!(executor.shell_state.pipestatus, vec![(0, 0)]);
    assert!(!executor.exit_jump_pending.get());
}

#[test]
fn prompt_command_errexit_break_propagates_jump() {
    // evalstring.c:387-393: ERREXIT joins EXITPROG in the re-raise.
    // Verified WSL GNU 5.3.0 piped-`-i`: PROMPT_COMMAND='set -e; false'
    // ends the shell rc 1 before the next line is read.
    let mut executor = Executor::new();
    seed(&mut executor, "PROMPT_COMMAND='set -e; false'");
    assert_eq!(executor.execute_prompt_command(), Some(1));
    assert!(executor.exit_jump_pending.get());
    assert_eq!(executor.last_exit_code(), 1);
}

// wt90/themehang: eval.c:305 -> execute_variable_command ->
// parse_and_execute runs the runner in the CURRENT shell environment
// and never records it (it is not a readline line). The grouped
// driver's fresh-SessionHistory swap + self-record appended the whole
// runner into $HISTFILE on every prompt (via a theme's `history -a`)
// and dropped the commands typed since the last prompt.

#[test]
fn prompt_command_keeps_live_session_and_records_nothing() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let mut executor = Executor::new();
    let session = Rc::new(RefCell::new(crate::history::SessionHistory::new()));
    session
        .borrow_mut()
        .record("echo USER1", "", "", None, true);
    executor.set_session_history(Some(session.clone()));
    executor.set_env("PROMPT_COMMAND", "__pc_ran=1");
    assert_eq!(executor.execute_prompt_command(), Some(0));
    assert_eq!(executor.get_env("__pc_ran"), Some("1"));
    let shell = session.borrow();
    assert_eq!(shell.entries, vec!["echo USER1".to_string()]);
    assert_eq!(shell.lines_this_session, 1);
}

#[test]
fn prompt_command_history_a_flushes_user_lines_not_runner() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let dir = std::env::temp_dir().join(format!("wt90-pc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let histfile = dir.join("hist.txt");
    std::fs::write(&histfile, "echo seed\n").unwrap();
    let histpath = histfile.to_string_lossy().to_string();

    let mut executor = Executor::new();
    let session = Rc::new(RefCell::new(crate::history::SessionHistory::new()));
    session
        .borrow_mut()
        .record("echo USER2", "", "", None, true);
    executor.set_session_history(Some(session.clone()));
    executor.set_env("PROMPT_COMMAND", "history -a");
    executor.set_env("HISTFILE", &histpath);
    executor.set_env("HISTCONTROL", "auto");
    assert_eq!(executor.execute_prompt_command(), Some(0));
    let file = std::fs::read_to_string(&histfile).unwrap();
    assert!(
        file.contains("echo USER2"),
        "the user's line must be flushed: {file:?}"
    );
    assert!(
        !file.contains("PROMPT_COMMAND"),
        "the runner text must never reach the file: {file:?}"
    );
    assert!(!file.contains("__rubash_pc"), "runner leak: {file:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn prompt_command_save_reload_cycle_matches_gnu() {
    // The bash-it theme shape per prompt: history -a && history -c &&
    // history -r on the LIVE session (HISTCONTROL=auto branch of
    // _bash-it-history-auto-load). The user line is written exactly
    // once, the reload restores the file, and nothing compounds.
    use std::cell::RefCell;
    use std::rc::Rc;

    let dir = std::env::temp_dir().join(format!("wt90-srl-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let histfile = dir.join("hist.txt");
    std::fs::write(&histfile, "echo seed\n").unwrap();
    let histpath = histfile.to_string_lossy().to_string();

    let mut executor = Executor::new();
    let session = Rc::new(RefCell::new(crate::history::SessionHistory::new()));
    executor.set_session_history(Some(session.clone()));
    executor.set_env("PROMPT_COMMAND", "history -a && history -c && history -r");
    executor.set_env("HISTFILE", &histpath);
    executor.set_env("HISTCONTROL", "auto");

    // Two prompts with one command between them (the loop shape).
    assert_eq!(executor.execute_prompt_command(), Some(0));
    session
        .borrow_mut()
        .record("echo USER3", "", "", None, true);
    assert_eq!(executor.execute_prompt_command(), Some(0));
    assert_eq!(executor.execute_prompt_command(), Some(0));

    let file = std::fs::read_to_string(&histfile).unwrap();
    assert_eq!(
        file.matches("echo USER3").count(),
        1,
        "the user line must be written exactly once: {file:?}"
    );
    assert!(
        !file.contains("PROMPT_COMMAND") && !file.contains("__rubash_pc"),
        "runner leak: {file:?}"
    );
    let shell = session.borrow();
    assert!(
        shell.entries.iter().any(|e| e == "echo USER3"),
        "the reload must restore the user line into the live list: {:?}",
        shell.entries
    );
    assert!(!shell.entries.iter().any(|e| e.contains("__rubash_pc")));
    let _ = std::fs::remove_dir_all(&dir);
}
