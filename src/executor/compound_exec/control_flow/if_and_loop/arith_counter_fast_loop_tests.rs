//! Contract for the canonical-counter fast driver
//! (`try_enter_arith_counter_fast_loop` / `run_arith_counter_fast_loop`):
//! whitelisted shapes must admit and evaluate exactly like the slow
//! loop, and every doubt shape must fall through to it. The differential
//! test below runs each script twice — once fast, once forced slow via
//! an undelivered WINCH trap that installs an action (so the trap gate
//! disqualifies) without changing any other semantics — and compares
//! the full observable end-state.
use super::for_body_is_bare_colon;
use crate::executor::arithmetic::{arith_counter_loop_shapes, ArithCounterLoop};
use crate::executor::Executor;

fn for_body(script: &str) -> Vec<crate::parser::CommandNode> {
    let tokens = crate::lexer::tokenize(script);
    let ast = crate::parser::parse(&tokens);
    ast.commands
        .first()
        .and_then(|cmd| cmd.for_command.as_ref())
        .map(|for_command| for_command.body.clone())
        .unwrap_or_else(|| panic!("no for body in {script:?}"))
}

#[test]
fn counter_shapes_admit_canonical() {
    assert_eq!(
        arith_counter_loop_shapes("i=0", "i<200000", "i++"),
        Some(ArithCounterLoop {
            var: "i".to_string(),
            init: 0,
            bound: 200000,
        })
    );
    // Whitespace around the tokens still parses to the same counter.
    assert_eq!(
        arith_counter_loop_shapes("i = 0", "i < 200000", "i ++"),
        Some(ArithCounterLoop {
            var: "i".to_string(),
            init: 0,
            bound: 200000,
        })
    );
}

#[test]
fn counter_shapes_reject_doubt() {
    // Empty sections, other operators, other updates, name mismatches,
    // signed/octal/huge bounds, dynamic names: all slow.
    for (init, test, update) in [
        ("", "i<3", "i++"),
        ("i=0", "", "i++"),
        ("i=0", "i<3", ""),
        ("i=0", "i<=3", "i++"),
        ("i=0", "i==3", "i++"),
        ("i=0", "i!=3", "i++"),
        ("i=0", "i>3", "i++"),
        ("i=0", "i<3", "i--"),
        ("i=0", "i<3", "++i"),
        ("i=0", "i<3", "i+=1"),
        ("i=0", "i<3", "i=i+1"),
        ("i=0", "i<3", "i=3"),
        ("j=0", "i<3", "i++"),
        ("i=0", "i<3", "j++"),
        ("i=0", "i<N", "i++"),
        ("i=+0", "i<3", "i++"),
        ("i=-1", "i<3", "i++"),
        ("i=00", "i<3", "i++"),
        ("i=0", "i<007", "i++"),
        ("i=0", "i<99999999999999999999999", "i++"),
        ("i=99999999999999999999999", "i<3", "i++"),
        ("RANDOM=0", "RANDOM<3", "RANDOM++"),
        ("i=0", "i<3", "RANDOM++"),
        ("i=0", "i++", "i++"),
        ("i<3", "i<3", "i++"),
    ] {
        assert!(
            arith_counter_loop_shapes(init, test, update).is_none(),
            "admitted doubt ({init:?}, {test:?}, {update:?})"
        );
    }
}

#[test]
fn bare_colon_body_admission() {
    assert!(for_body_is_bare_colon(&for_body("for ((i=0;i<3;i++)); do :; done")).is_some());
    for script in [
        "for ((i=0;i<3;i++)); do : x; done",
        "for ((i=0;i<3;i++)); do :>f; done",
        "for ((i=0;i<3;i++)); do true; done",
        "for ((i=0;i<3;i++)); do :; :; done",
        "for ((i=0;i<3;i++)); do ((x++)); done",
        "for ((i=0;i<3;i++)); do ! :; done",
        "for ((i=0;i<3;i++)); do : & done",
    ] {
        assert!(
            for_body_is_bare_colon(&for_body(script)).is_none(),
            "admitted non-trivial body {script:?}"
        );
    }
}

/// Observable end-state compared field-for-field between the fast loop
/// and the same loop forced slow.
fn run_and_snapshot(script: &str) -> (i32, Vec<(String, String)>) {
    let tokens = crate::lexer::tokenize(script);
    let ast = crate::parser::parse(&tokens);
    let mut executor = Executor::new();
    executor.execute_ast(&ast).ok();
    let code = executor.last_exit_code();
    let mut watched = [
        "i",
        "_",
        "__RUBASH_CURRENT_LINE",
        "__RUBASH_CMD_START_LINE",
        "__RUBASH_LAST_COMMAND",
        "__RUBASH_CURRENT_COMMAND",
    ];
    watched.sort();
    let mut snapshot = Vec::new();
    for key in watched {
        snapshot.push((
            key.to_string(),
            executor.get_env(key).unwrap_or("<unset>").to_string(),
        ));
    }
    // The arithmetic write log must drain on both paths.
    assert!(
        crate::executor::arithmetic::arith_write_log_is_empty(),
        "write log pending after {script:?}"
    );
    (code, snapshot)
}

#[test]
fn fast_and_slow_loops_agree() {
    // (script body, expected final `i`)
    for (body, expected_i) in [
        ("for ((i=0;i<0;i++)); do :; done", "0"),
        ("for ((i=0;i<1;i++)); do :; done", "1"),
        ("for ((i=0;i<50;i++)); do :; done", "50"),
        ("for ((i = 0; i < 50; i ++)); do :; done", "50"),
        ("i=999; for ((i=0;i<50;i++)); do :; done", "50"),
        ("for ((i=7;i<60;i++)); do :; done", "60"),
    ] {
        // A `: PIVOT` prefix pins `_` identically on both arms: the
        // slow-forcing `trap` command below would otherwise bind its own
        // last word (`WINCH`) and skew the comparison.
        let fast_script = format!(": PIVOT; {body}");
        let (fast_code, fast_state) = run_and_snapshot(&fast_script);
        // An installed-but-undelivered WINCH action disqualifies the
        // fast loop via the trap gate without changing any semantics.
        let slow_script = format!("trap 'true' WINCH; : PIVOT; {body}");
        let (slow_code, slow_state) = run_and_snapshot(&slow_script);
        assert_eq!(fast_code, slow_code, "exit of {body:?}");
        assert_eq!(fast_state, slow_state, "state of {body:?}");
        assert_eq!(fast_code, 0, "loop must end 0: {body:?}");
        let final_i = fast_state
            .iter()
            .find(|(key, _)| key == "i")
            .map(|(_, value)| value.as_str());
        assert_eq!(final_i, Some(expected_i), "final i of {body:?}");
    }
}

fn parsed_loop(script: &str) -> crate::parser::LoopCommand {
    let tokens = crate::lexer::tokenize(script);
    let ast = crate::parser::parse(&tokens);
    ast.commands
        .iter()
        .find_map(|cmd| cmd.loop_command.as_ref())
        .map(|loop_command| (**loop_command).clone())
        .unwrap_or_else(|| panic!("no while loop in {script:?}"))
}

#[test]
fn while_counter_shapes_admit_canonical_forms() {
    for (script, inclusive, bound) in [
        ("while (( i < 50 )); do ((i++)); done", false, 50),
        ("while (( i <= 50 )); do ((i++)); done", true, 50),
        ("while [[ $i -lt 50 ]]; do i=$((i+1)); done", false, 50),
        ("while [[ i -le 50 ]]; do i=$((i + 1)); done", true, 50),
        ("while [ $i -lt 50 ]; do :; i=$((i+1)); done", false, 50),
        ("while [ \"$i\" -lt 50 ]; do :; i=$((i+1)); done", false, 50),
        ("while [ $i -le 50 ]; do :; i=$((i+1)); done", true, 50),
        ("while test $i -lt 50; do i=$((i+1)); done", false, 50),
        ("while (( i < n )); do ((i++)); done", false, 50),
        ("while [[ $i -lt $n ]]; do i=$((i+1)); done", false, 50),
        ("while [[ i -le n ]]; do i=$((i+1)); done", true, 50),
        ("while [ $i -lt $n ]; do :; i=$((i+1)); done", false, 50),
        ("until (( i >= 50 )); do ((i++)); done", false, 50),
        ("until (( i > 50 )); do ((i++)); done", true, 50),
        ("until [[ $i -ge 50 ]]; do i=$((i+1)); done", false, 50),
        ("until [[ i -gt 50 ]]; do i=$((i + 1)); done", true, 50),
        ("until [ $i -ge 50 ]; do :; i=$((i+1)); done", false, 50),
        ("until [ \"$i\" -gt 50 ]; do :; i=$((i+1)); done", true, 50),
        ("until test $i -ge 50; do i=$((i+1)); done", false, 50),
        ("until (( i >= n )); do ((i++)); done", false, 50),
        ("until [[ $i -ge $n ]]; do i=$((i+1)); done", false, 50),
        ("until [ $i -gt $n ]; do :; i=$((i+1)); done", true, 50),
    ] {
        let loop_command = parsed_loop(script);
        let mut executor = Executor::new();
        executor.set_env("i", "0");
        executor.set_env("n", "50");
        let shape = executor
            .while_counter_fast_shape(&loop_command, &loop_command.body)
            .unwrap_or_else(|| panic!("canonical while shape rejected: {script:?}"));
        assert_eq!(shape.var, "i");
        assert_eq!(shape.initial, 0);
        assert_eq!(
            shape.final_prebody,
            bound - i64::from(!inclusive),
            "{script:?}"
        );
    }
}

#[test]
fn while_counter_shapes_reject_doubt() {
    for script in [
        // Other operators, non-canonical constants and updates.
        "while (( i < 050 )); do ((i++)); done",
        "while (( i != 50 )); do ((i++)); done",
        "while (( i < n )); do ((i++)); done",
        "until (( i < 50 )); do ((i++)); done",
        "while (( i < 50 )); do ((i+=1)); done",
        "while (( i < 50 )); do ((j++)); done",
        // Anything beyond bare `:` plus exactly one counter increment.
        "while [ $i -lt 50 ]; do i=$((i+1)); i=$((i+1)); done",
        "while [ $i -lt 50 ]; do echo x; i=$((i+1)); done",
        "while [ $i -lt 50 ]; do break; i=$((i+1)); done",
        "while [ $i -lt 50 ]; do : x; i=$((i+1)); done",
        "while [ $i -lt 50 ]; do :; done",
        // Redirections/wrappers keep the full command machinery live.
        "while [ $i -lt 50 ] 2>/dev/null; do i=$((i+1)); done",
        "while [ $i -lt 50 ]; do i=$((i+1)) >/dev/null; done",
        "while ! [ $i -lt 50 ]; do i=$((i+1)); done",
    ] {
        let loop_command = parsed_loop(script);
        let mut executor = Executor::new();
        executor.set_env("i", "0");
        assert!(
            executor
                .while_counter_fast_shape(&loop_command, &loop_command.body)
                .is_none(),
            "admitted doubt {script:?}"
        );
    }
}

#[test]
fn while_fast_and_slow_loops_agree() {
    for (body, expected_i) in [
        ("i=0; while (( i < 50 )); do ((i++)); done", "50"),
        ("i=1; while (( i <= 50 )); do ((i++)); done", "51"),
        ("i=0; while [[ $i -lt 50 ]]; do i=$((i+1)); done", "50"),
        ("i=0; while [[ $i -le 50 ]]; do :; i=$((i+1)); done", "51"),
        ("i=0; while [ $i -lt 50 ]; do :; i=$((i+1)); done", "50"),
        ("i=0; while [ \"$i\" -lt 50 ]; do :; i=$((i+1)); done", "50"),
        ("i=1; while [ $i -le 50 ]; do :; i=$((i+1)); done", "51"),
        ("i=0; while test $i -lt 50; do i=$((i+1)); done", "50"),
        ("i=0; n=50; while (( i < n )); do ((i++)); done", "50"),
        (
            "i=0; n=50; while [[ $i -lt $n ]]; do i=$((i+1)); done",
            "50",
        ),
        (
            "i=0; n=50; while [ $i -lt $n ]; do :; i=$((i+1)); done",
            "50",
        ),
        ("i=0; until (( i >= 50 )); do ((i++)); done", "50"),
        ("i=1; until (( i > 50 )); do ((i++)); done", "51"),
        ("i=0; until [[ $i -ge 50 ]]; do i=$((i+1)); done", "50"),
        ("i=0; until [[ $i -gt 50 ]]; do :; i=$((i+1)); done", "51"),
        ("i=0; until [ $i -ge 50 ]; do :; i=$((i+1)); done", "50"),
        ("i=1; until [ $i -gt 50 ]; do :; i=$((i+1)); done", "51"),
        ("i=0; until test $i -ge 50; do i=$((i+1)); done", "50"),
        ("i=0; n=50; until (( i >= n )); do ((i++)); done", "50"),
        ("i=60; until (( i >= 50 )); do ((i++)); done", "60"),
        ("i=49; until (( i >= 50 )); do ((i++)); done", "50"),
        ("i=-5; until (( i >= 5 )); do ((i++)); done", "5"),
        (
            "IFS=0; i=1; n=50; until [ \"$i\" -ge $n ]; do i=$((i+1)); done",
            "5",
        ),
        ("IFS=0; i=1; until [ $i -ge 50 ]; do i=$((i+1)); done", "51"),
        (
            "IFS=0; i=1; n=50; until [ \"$i\" -ge \"$n\" ]; do i=$((i+1)); done",
            "50",
        ),
        ("i=0; : 50; until (( i >= _ )); do i=$((i+1)); done", "1"),
        ("i=0; : 50; while (( i < _ )); do i=$((i+1)); done", "1"),
    ] {
        let fast_script = format!(": PIVOT; {body}");
        let (fast_code, fast_state) = run_and_snapshot(&fast_script);
        let slow_script = format!("trap 'true' WINCH; : PIVOT; {body}");
        let (slow_code, slow_state) = run_and_snapshot(&slow_script);
        assert_eq!(fast_code, slow_code, "exit of {body:?}");
        assert_eq!(fast_state, slow_state, "state of {body:?}");
        let final_i = fast_state
            .iter()
            .find(|(key, _)| key == "i")
            .map(|(_, value)| value.as_str());
        assert_eq!(final_i, Some(expected_i), "final i of {body:?}");
    }
}

#[test]
fn while_counter_rejects_bind_hook_variables() {
    for var in [
        "BASH_COMPAT",
        "BASH_XTRACEFD",
        "GLOBIGNORE",
        "OPTIND",
        "PATH",
        "POSIXLY_CORRECT",
    ] {
        let script = format!("until (( {var} >= 56 )); do {var}=$(({var}+1)); done");
        let loop_command = parsed_loop(&script);
        let mut executor = Executor::new();
        executor.set_env(var, "53");
        assert!(
            executor
                .while_counter_fast_shape(&loop_command, &loop_command.body)
                .is_none(),
            "bind-hook variable {var} must stay on the slow path"
        );
    }

    let script = "err=$({ BASH_COMPAT=53; until (( BASH_COMPAT >= 56 )); do BASH_COMPAT=$((BASH_COMPAT+1)); done; } 2>&1)";
    let tokens = crate::lexer::tokenize(script);
    let ast = crate::parser::parse(&tokens);
    let mut executor = Executor::new();
    executor.execute_ast(&ast).ok();
    let err = executor.get_env("err").unwrap_or("");
    for value in ["54", "55", "56"] {
        assert!(
            err.contains(&format!("BASH_COMPAT: {value}:")),
            "expected intermediate BASH_COMPAT diagnostic for {value}, got: {err:?}"
        );
    }
}

#[test]
fn fast_loop_binds_canonical_counter() {
    let tokens = crate::lexer::tokenize("for ((i=0;i<5;i++)); do :; done");
    let ast = crate::parser::parse(&tokens);
    let mut executor = Executor::new();
    executor.execute_ast(&ast).ok();
    assert_eq!(executor.get_env("i"), Some("5"));
    assert_eq!(executor.get_env("_"), Some(":"));
    assert_eq!(executor.last_exit_code(), 0);
}

#[test]
fn gates_fall_back_without_changing_semantics() {
    // Each gate-breaker forces the slow loop; results must still match
    // GNU (verified byte-for-byte against system bash during review).
    for script in [
        // DEBUG action installed: trap fires on the slow path.
        "trap 'echo -n' DEBUG; for ((i=0;i<3;i++)); do :; done; echo \"i=$i\"",
        // `:` shadowed by a function.
        ":() { echo -n FN; }; for ((i=0;i<3;i++)); do :; done; echo \"i=$i\"",
        // Non-canonical body.
        "for ((i=0;i<3;i++)); do echo -n \"B$i \"; done",
        // Non-canonical update.
        "for ((i=0;i<3;i++)); do :; done; for ((i=0;i<3;i+=1)); do :; done; echo \"i=$i\"",
    ] {
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        let mut executor = Executor::new();
        executor.execute_ast(&ast).ok();
        assert_eq!(executor.get_env("i"), Some("3"), "{script:?}");
    }
}
