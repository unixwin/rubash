//! rubash#4690 — programmable completion hooks must preserve GNU's bounded
//! status-124 retry and must publish functions defined by the hook before the
//! static action candidates are assembled.

use rubash::executor::Executor;
use rubash::lexer::tokenize;
use rubash::parser::parse;

fn run_script(executor: &mut Executor, script: &str) {
    let result = executor.execute_ast(&parse(&tokenize(script)));
    assert!(result.is_ok(), "script failed: {script:?} -> {result:?}");
}

#[test]
fn completion_function_status_124_retries_once_and_keeps_second_reply() {
    let mut executor = Executor::new();
    run_script(
        &mut executor,
        r#"
        RETRY_COUNT=0
        _retry() {
            RETRY_COUNT=$((RETRY_COUNT + 1))
            if ((RETRY_COUNT == 1)); then return 124; fi
            COMPREPLY=(ready)
        }
        complete -F _retry retrycmd
        "#,
    );

    let line = "retrycmd r";
    assert_eq!(executor.complete_line(line, line.len()), vec!["ready"]);
    assert_eq!(executor.get_env("RETRY_COUNT"), Some("2"));
}

#[test]
fn completion_function_status_124_is_bounded_when_repeated() {
    let mut executor = Executor::new();
    run_script(
        &mut executor,
        r#"
        RETRY_COUNT=0
        _retry() {
            RETRY_COUNT=$((RETRY_COUNT + 1))
            return 124
        }
        complete -F _retry retrycmd
        "#,
    );

    let line = "retrycmd r";
    assert!(executor.complete_line(line, line.len()).is_empty());
    assert_eq!(executor.get_env("RETRY_COUNT"), Some("2"));
}

#[test]
fn completion_hook_definitions_are_visible_to_function_action_candidates() {
    let mut executor = Executor::new();
    run_script(
        &mut executor,
        r#"
        _hook() { created_completion_function() { :; }; }
        complete -I -A function -F _hook
        "#,
    );

    let candidates = executor.complete_line("created", 7);
    assert!(
        candidates
            .iter()
            .any(|candidate| candidate == "created_completion_function"),
        "function defined by completion hook is missing: {candidates:?}"
    );
}
