use super::arithmetic_preexpansion_is_identity;
use super::{arith_value_is_plain_decimal, fast_arith_ticket_shape, ARITH_DYNAMIC_CONTEXT_NAMES};
use crate::executor::Executor;

#[test]
fn hot_loop_shapes_are_fast() {
    for expression in [
        "1", "i<200000", "i++", "++i", "i--", "i=0", "i += 1", "a+b*c", "(x)", "i<=n",
    ] {
        assert!(
            arithmetic_preexpansion_is_identity(expression.as_bytes()),
            "{expression} must pass the identity whitelist"
        );
        assert!(
            fast_arith_ticket_shape(expression).is_some(),
            "{expression} must stay fast-eligible"
        );
    }
    assert!(!fast_arith_ticket_shape("i<200000").unwrap().write_possible);
    assert!(!fast_arith_ticket_shape("1").unwrap().write_possible);
    assert!(fast_arith_ticket_shape("i++").unwrap().write_possible);
    assert!(fast_arith_ticket_shape("i=0").unwrap().write_possible);
    assert!(!fast_arith_ticket_shape("1").unwrap().has_identifier);
    assert!(fast_arith_ticket_shape("i++").unwrap().has_identifier);
}

#[test]
fn doubt_falls_through_to_slow() {
    // Dynamic-context names read the skipped snapshot, so the shape
    // gate must reject them even though they pass the identity
    // whitelist.
    for name in ARITH_DYNAMIC_CONTEXT_NAMES {
        let expression = format!("{name}+1");
        assert!(
            arithmetic_preexpansion_is_identity(expression.as_bytes()),
            "{expression} passes identity so the shape gate must reject it"
        );
        assert!(
            fast_arith_ticket_shape(&expression).is_none(),
            "{expression} must take the slow ticket"
        );
    }
    // Internal marker traffic is never fast.
    assert!(fast_arith_ticket_shape("__RUBASH_ARITH_EXP_EXPANDED").is_none());
    // Subscripts and expansions never reach the shape gate: the identity
    // whitelist rejects them first.
    for expression in ["a[1]", "$i"] {
        assert!(
            !arithmetic_preexpansion_is_identity(expression.as_bytes()),
            "{expression} must not pass the identity whitelist"
        );
    }
}

#[test]
fn decimal_values_keep_state_eligible() {
    assert!(arith_value_is_plain_decimal("199999"));
    assert!(arith_value_is_plain_decimal(""));
    assert!(arith_value_is_plain_decimal("   "));
    assert!(arith_value_is_plain_decimal("  +42 "));
    assert!(arith_value_is_plain_decimal("-7"));
    assert!(arith_value_is_plain_decimal("007"));
    assert!(!arith_value_is_plain_decimal("1+2"));
    assert!(!arith_value_is_plain_decimal("BASHPID"));
    assert!(!arith_value_is_plain_decimal("a[1]"));
    assert!(!arith_value_is_plain_decimal("+"));
}

/// Eligibility probe for the contract test below: the production gate
/// also requires the `(( ))` caller (expand), which this test's
/// evaluator is.
fn fast_eligible(executor: &Executor, expression: &str) -> bool {
    arithmetic_preexpansion_is_identity(expression.as_bytes())
        && fast_arith_ticket_shape(expression).is_some()
        && executor.fast_arith_ticket_state_ok(expression)
}

/// Contract: fast-eligible expressions evaluate (value and side-effect
/// mirror) exactly as the slow ticket does. Eligible inputs run the
/// fast ticket inside the evaluator, so any fast/slow divergence in
/// evaluation, nounset, readonly or sync surfaces as a wrong value or
/// a wrong binding here.
#[test]
fn fast_eligible_exprs_evaluate_exactly() {
    let mut executor = Executor::new();
    executor.set_env("i", "5");
    // (expression, expected value, expected `i` binding afterwards)
    let probes: &[(&str, Option<i128>, &str)] = &[
        ("1", Some(1), "5"),
        ("i", Some(5), "5"),
        ("i<200000", Some(1), "5"),
        ("i+1", Some(6), "5"),
        ("i++", Some(5), "6"),
        ("++i", Some(7), "7"),
        ("i=200000", Some(200000), "200000"),
    ];
    for (expression, expected, i_after) in probes {
        assert!(
            fast_eligible(&executor, expression),
            "{expression} must be fast-eligible under decimal bindings"
        );
        assert_eq!(
            executor.eval_arithmetic_command_value(expression),
            *expected,
            "value of {expression}"
        );
        assert_eq!(
            executor.get_env("i"),
            Some(*i_after),
            "binding of i after {expression}"
        );
    }
    // The `let` caller stays on the slow ticket (EXP_EXPANDED) and
    // must agree with the fast `(( ))` result.
    executor.set_env("i", "5");
    assert_eq!(
        executor.eval_arithmetic_command_value_no_expand("i++"),
        Some(5)
    );
    assert_eq!(executor.get_env("i"), Some("6"));
}

#[test]
fn state_gate_falls_back_without_changing_semantics() {
    let mut executor = Executor::new();
    // A non-decimal binding fails the state gate (slow ticket) but
    // evaluates identically: the nested read still resolves.
    executor.set_env("i", "1+2");
    assert!(!fast_eligible(&executor, "i"));
    assert_eq!(executor.eval_arithmetic_command_value("i"), Some(3));
    // Dynamic-context spellings stay slow and stay correct.
    assert!(!fast_eligible(&executor, "BASHPID+1"));
    assert!(executor.eval_arithmetic_command_value("BASHPID+1").unwrap() > 0);
}

#[test]
fn fast_ticket_preserves_nounset() {
    let mut executor = Executor::new();
    executor.set_shell_option("nounset", true);
    // Identifier-free fast expressions skip the nounset scan and pass.
    assert_eq!(executor.eval_arithmetic_command_value("1"), Some(1));
    // Bound identifiers pass with the exact slow check.
    executor.set_env("i", "5");
    assert_eq!(executor.eval_arithmetic_command_value("i"), Some(5));
    // Unbound identifiers trap exactly as on the slow ticket.
    assert_eq!(
        executor.eval_arithmetic_command_value("missing_name_xyz"),
        None
    );
    assert!(executor.shell_state.arithmetic_nounset_error.get());
}
