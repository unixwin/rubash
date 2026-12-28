use super::{eval_compiled_fast_readonly, eval_compiled_fast_with_executor, fmt_i64_stack};
use crate::executor::arithmetic::checked_arithmetic_pow;
use crate::executor::Executor;

fn exec_script(script: &str) -> Executor {
    let tokens = crate::lexer::tokenize(script);
    let ast = crate::parser::parse(&tokens);
    let mut exec = Executor::new();
    exec.execute_ast(&ast).ok();
    exec
}

#[test]
fn fmt_i64_stack_handles_boundaries() {
    let mut buf = [0u8; 24];
    assert_eq!(fmt_i64_stack(0, &mut buf), "0");
    assert_eq!(fmt_i64_stack(1, &mut buf), "1");
    assert_eq!(fmt_i64_stack(-1, &mut buf), "-1");
    assert_eq!(fmt_i64_stack(i64::MAX, &mut buf), i64::MAX.to_string());
    assert_eq!(fmt_i64_stack(i64::MIN, &mut buf), i64::MIN.to_string());
}

#[test]
fn binary_pow_matches_wrapping_i64() {
    assert_eq!(checked_arithmetic_pow(0, 0), Some(1));
    assert_eq!(checked_arithmetic_pow(2, 0), Some(1));
    assert_eq!(checked_arithmetic_pow(2, 10), Some(1024));
    assert_eq!(checked_arithmetic_pow(-2, 3), Some(-8));
    assert_eq!(checked_arithmetic_pow(-2, 4), Some(16));
    assert_eq!(checked_arithmetic_pow(2, 63), Some(i128::from(i64::MIN)));
    assert_eq!(checked_arithmetic_pow(2, 64), Some(0));
    assert_eq!(
        checked_arithmetic_pow(3, 10_000),
        Some(i128::from(3i64.wrapping_pow(10_000)))
    );
    assert_eq!(checked_arithmetic_pow(2, -1), None);
}

#[test]
fn fast_compiled_evaluates_mul_add_ternary_pow_and_bitshift() {
    let mut exec = exec_script("s=10; i=7");
    assert_eq!(
        eval_compiled_fast_readonly("s + i * 3 + 1", &exec.shell_state.env_vars),
        Some(32)
    );
    assert_eq!(
        eval_compiled_fast_readonly("(i % 2 == 0) ? i : -i", &exec.shell_state.env_vars),
        Some(-7)
    );
    assert_eq!(
        eval_compiled_fast_with_executor(&mut exec, "s += i * 3 + 1"),
        Some(32)
    );
    assert_eq!(exec.get_env("s"), Some("32"));
    assert_eq!(
        eval_compiled_fast_with_executor(&mut exec, "s ^= (i << 3) | (i >> 1)"),
        Some(32 ^ ((7 << 3) | (7 >> 1)))
    );
    assert_eq!(
        eval_compiled_fast_with_executor(&mut exec, "s = 2 ** 10"),
        Some(1024)
    );
    assert_eq!(exec.get_env("s"), Some("1024"));
}

#[test]
fn fast_compiled_declines_doubtful_or_error_cases() {
    let mut exec = exec_script("readonly r=5; x=010; s=1");
    assert_eq!(eval_compiled_fast_with_executor(&mut exec, "r += 1"), None);
    assert_eq!(
        eval_compiled_fast_with_executor(&mut exec, "s = x + 1"),
        None
    );
    assert_eq!(
        eval_compiled_fast_with_executor(&mut exec, "s = 1 / 0"),
        None
    );
    assert_eq!(
        eval_compiled_fast_with_executor(&mut exec, "s = 2 ** -1"),
        None
    );
    // Unchanged after declined evaluations.
    assert_eq!(exec.get_env("r"), Some("5"));
    assert_eq!(exec.get_env("s"), Some("1"));
}

#[test]
fn fast_compiled_declines_histcmd_and_avoids_partial_multi_var_commits() {
    let mut exec = exec_script("x=1; IGNOREEOF=1");
    assert_eq!(
        eval_compiled_fast_readonly("HISTCMD + 0", &exec.shell_state.env_vars),
        None
    );
    assert_eq!(
        eval_compiled_fast_with_executor(&mut exec, "x = HISTCMD + 0"),
        None
    );
    assert_eq!(exec.get_env("x"), Some("1"));

    // Refusal on a second dirty variable must not leave the first committed.
    let exec = exec_script("x=1; IGNOREEOF=1; ((x++, IGNOREEOF++))");
    assert_eq!(exec.get_env("x"), Some("2"));
    assert_eq!(exec.get_env("IGNOREEOF"), Some("2"));

    // Integer i64::MIN wraparound refusal on `b` must not double-increment `a`.
    let exec = exec_script("a=1; declare -i b=9223372036854775807; ((a++, b++))");
    assert_eq!(exec.get_env("a"), Some("2"));
    assert_eq!(exec.get_env("b"), Some("-9223372036854775808"));

    // Capcase variable refusal on `cap` must not double-increment `a`.
    let exec = exec_script("a=1; declare -c cap=1; ((a++, cap++))");
    assert_eq!(exec.get_env("a"), Some("2"));
    assert_eq!(exec.get_env("cap"), Some("2"));
}
