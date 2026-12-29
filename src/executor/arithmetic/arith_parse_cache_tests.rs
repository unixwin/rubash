use super::{arith_parse_cache_parse, arith_parse_cache_try_admit, ArithParseCacheKind};
use crate::executor::Executor;

#[test]
fn only_cached_shapes_admit() {
    assert!(arith_parse_cache_try_admit("i<200000").is_some());
    assert!(arith_parse_cache_try_admit("i++").is_some());
    assert!(arith_parse_cache_try_admit("i ++").is_some());
    assert!(arith_parse_cache_try_admit("++i").is_some());
    assert!(arith_parse_cache_try_admit("i--").is_some());
    assert!(arith_parse_cache_try_admit("--i").is_some());
    assert!(arith_parse_cache_try_admit("x<=1").is_some());
    assert!(arith_parse_cache_try_admit("i>0").is_some());
    assert!(arith_parse_cache_try_admit("i>=1").is_some());
    assert!(arith_parse_cache_try_admit("x+=i").is_some());
    assert!(arith_parse_cache_try_admit("x+=1").is_some());
    assert!(arith_parse_cache_try_admit("x += i").is_some());
    assert!(arith_parse_cache_try_admit("i+1").is_some());
    assert!(arith_parse_cache_try_admit("i + 1").is_some());
    // Everything else is doubt -> slow path, no store.
    for expression in [
        "i<=n",
        "i<<2",
        "i==n",
        "i=0",
        "x==i",
        "x!=i",
        "x+=RANDOM",
        "RANDOM+=1",
        "x+=08",
        "x+=010",
        "x+=1+2",
        "x+=i*2",
        "i+01",
        "i+010",
        "i+1+2",
        "i++ +1",
        "RANDOM+1",
        "i+170141183460469231731687303715884105728",
        "x+=--1",
        "x+=-1",
        "a?b:c",
        "a,b",
        "a/b",
        "a%b",
        "a**2",
        "a&&b",
        "a||b",
        "RANDOM<10",
        "RANDOM++",
        "x+=170141183460469231731687303715884105728",
        "i<N ",
    ] {
        if expression == "i<N " {
            // Trailing blank still parses as CmpLT over a name bound —
            // the state gate (not admission) decides; admission holds.
            continue;
        }
        assert!(
            arith_parse_cache_try_admit(expression).is_none(),
            "{expression} must not admit"
        );
    }
}

#[test]
fn cached_shapes_evaluate_like_slow() {
    let mut executor = Executor::new();
    executor.set_env("i", "5");
    // First evaluation misses (stores), the rest hit the closures.
    for _ in 0..3 {
        assert_eq!(executor.eval_arithmetic_command_value("i<10"), Some(1));
        assert_eq!(executor.eval_arithmetic_command_value("i<3"), Some(0));
        assert_eq!(executor.eval_arithmetic_command_value("i++"), Some(5));
        executor.set_env("i", "5");
    }
    assert_eq!(executor.get_env("i"), Some("5"));
    for _ in 0..3 {
        assert_eq!(executor.eval_arithmetic_command_value("i+1"), Some(6));
    }
    // Octal-valued loads and expression-valued loads fall back to slow
    // without changing the outcome.
    executor.set_env("i", "010");
    assert_eq!(executor.eval_arithmetic_command_value("i<20"), Some(1));
    executor.set_env("i", "1+2");
    assert_eq!(executor.eval_arithmetic_command_value("i<10"), Some(1));
    assert_eq!(executor.eval_arithmetic_command_value("i++"), Some(3));
    assert_eq!(executor.get_env("i"), Some("4"));
}

#[test]
fn add_assign_evaluates_to_new_value() {
    let mut executor = Executor::new();
    executor.set_env("x", "5");
    executor.set_env("i", "3");
    // First evaluation misses (stores), the rest hit the closure.
    // Unlike PostInc (old value), AddAssign returns the NEW value.
    for _ in 0..3 {
        executor.set_env("x", "5");
        assert_eq!(executor.eval_arithmetic_command_value("x+=i"), Some(8));
        assert_eq!(executor.get_env("x"), Some("8"));
        executor.set_env("x", "5");
        assert_eq!(executor.eval_arithmetic_command_value("x+=1"), Some(6));
        assert_eq!(executor.get_env("x"), Some("6"));
    }
    // Doubtful loads fall back to slow without changing the outcome.
    executor.set_env("x", "010");
    assert_eq!(executor.eval_arithmetic_command_value("x+=i"), Some(11));
    executor.set_env("x", "1+2");
    executor.set_env("i", "3");
    assert_eq!(executor.eval_arithmetic_command_value("x+=i"), Some(6));
}

#[test]
fn cached_entries_of_one_shape_coexist_and_unset_names_decline() {
    let mut executor = Executor::new();
    executor.set_env("i", "0");
    executor.set_env("n", "0");
    for _ in 0..3 {
        executor.eval_arithmetic_command_value("i++");
        executor.eval_arithmetic_command_value("n++");
    }
    for expression in ["i++", "n++"] {
        let env_vars = &mut executor.shell_state.env_vars;
        let hit = super::arith_parse_cache_exec_cached(expression, true, env_vars);
        assert!(matches!(hit, Some((Some(3), true))), "{expression}");
    }
    executor.shell_state.env_vars.remove("n");
    let env_vars = &mut executor.shell_state.env_vars;
    let miss = super::arith_parse_cache_exec_cached("n++", true, env_vars);
    assert!(matches!(miss, Some((None, true))));
}

#[test]
fn plain_assignment_shapes() {
    assert_eq!(
        super::split_plain_assignment(" v = i%7 "),
        Some(("v", "=", " i%7 "))
    );
    assert_eq!(
        super::split_plain_assignment("x<<=2"),
        Some(("x", "<<=", "2"))
    );
    for expression in [
        "v==1",
        "V=1",
        "RANDOM=1",
        "histchars=1",
        "__x=1",
        "1=2",
        "v=1,w",
        "a[0]=1",
        "v<=1",
        "v!=1",
        "$v=1",
        "v++",
    ] {
        assert_eq!(
            super::split_plain_assignment(expression),
            None,
            "{expression}"
        );
    }
}

#[test]
fn cache_keys_keep_raw_text_and_flag() {
    // `i<10` vs `i < 10` are distinct raw keys sharing one slot: each
    // miss re-parses slowly and correctly, hits stay exact.
    let mut executor = Executor::new();
    executor.set_env("i", "5");
    assert_eq!(executor.eval_arithmetic_command_value("i<10"), Some(1));
    assert_eq!(executor.eval_arithmetic_command_value("i < 10"), Some(1));
    assert_eq!(executor.eval_arithmetic_command_value("i<10"), Some(1));
    let _ = arith_parse_cache_parse("i<10");
    assert!(matches!(
        arith_parse_cache_parse("i<10"),
        Some((
            ArithParseCacheKind::Cmp {
                op: super::ArithCounterCmp::Lt,
                ..
            },
            _
        ))
    ));
}
