//! Fast-path evaluation of compiled arithmetic expressions and its unit tests.

use super::{
    bash_arith, checked_arithmetic_pow, lookup_or_compile, ArithBinOp, ArithNode, ArithUnaryOp,
    CompiledArithExpr,
};

pub(in crate::executor::arithmetic) fn fmt_i64_stack(value: i64, buf: &mut [u8; 24]) -> &str {
    let mut n = value.unsigned_abs();
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    if value < 0 {
        pos -= 1;
        buf[pos] = b'-';
    }
    // SAFETY: `buf[pos..]` contains only ASCII digits and an optional leading '-'.
    unsafe { std::str::from_utf8_unchecked(&buf[pos..]) }
}

fn eval_compiled_fast_node(
    compiled: &CompiledArithExpr,
    idx: u32,
    vals: &mut [i128; 16],
    dirty: &mut u16,
) -> Option<i128> {
    match &compiled.nodes[idx as usize] {
        ArithNode::Lit(value) => Some(*value),
        ArithNode::Var(var_idx) => Some(vals[*var_idx as usize]),
        ArithNode::Unary { op, operand } => {
            let value = eval_compiled_fast_node(compiled, *operand, vals, dirty)?;
            Some(match op {
                ArithUnaryOp::Plus => value,
                ArithUnaryOp::Neg => bash_arith(-value),
                ArithUnaryOp::LogicalNot => i128::from(value == 0),
                ArithUnaryOp::BitNot => bash_arith(!value),
            })
        }
        ArithNode::PreInc(var_idx) => {
            let vi = *var_idx as usize;
            let nv = bash_arith(vals[vi] + 1);
            vals[vi] = nv;
            *dirty |= 1u16 << vi;
            Some(nv)
        }
        ArithNode::PreDec(var_idx) => {
            let vi = *var_idx as usize;
            let nv = bash_arith(vals[vi] - 1);
            vals[vi] = nv;
            *dirty |= 1u16 << vi;
            Some(nv)
        }
        ArithNode::PostInc(var_idx) => {
            let vi = *var_idx as usize;
            let old = vals[vi];
            vals[vi] = bash_arith(old + 1);
            *dirty |= 1u16 << vi;
            Some(old)
        }
        ArithNode::PostDec(var_idx) => {
            let vi = *var_idx as usize;
            let old = vals[vi];
            vals[vi] = bash_arith(old - 1);
            *dirty |= 1u16 << vi;
            Some(old)
        }
        ArithNode::Binary { op, lhs, rhs } => {
            let l = eval_compiled_fast_node(compiled, *lhs, vals, dirty)?;
            let r = eval_compiled_fast_node(compiled, *rhs, vals, dirty)?;
            Some(match op {
                ArithBinOp::Add => bash_arith(l + r),
                ArithBinOp::Sub => bash_arith(l - r),
                ArithBinOp::Mul => bash_arith(l * r),
                ArithBinOp::BitOr => bash_arith(l | r),
                ArithBinOp::BitXor => bash_arith(l ^ r),
                ArithBinOp::BitAnd => bash_arith(l & r),
                ArithBinOp::Shl => bash_arith((l as i64).wrapping_shl(r as u32) as i128),
                ArithBinOp::Shr => bash_arith((l as i64).wrapping_shr(r as u32) as i128),
                ArithBinOp::Eq => i128::from(l == r),
                ArithBinOp::Ne => i128::from(l != r),
                ArithBinOp::Ge => i128::from(l >= r),
                ArithBinOp::Le => i128::from(l <= r),
                ArithBinOp::Gt => i128::from(l > r),
                ArithBinOp::Lt => i128::from(l < r),
            })
        }
        ArithNode::Div { lhs, rhs, .. } => {
            let l = eval_compiled_fast_node(compiled, *lhs, vals, dirty)?;
            let r = eval_compiled_fast_node(compiled, *rhs, vals, dirty)?;
            if r == 0 {
                return None;
            }
            Some(bash_arith((l as i64).wrapping_div(r as i64) as i128))
        }
        ArithNode::Mod { lhs, rhs, .. } => {
            let l = eval_compiled_fast_node(compiled, *lhs, vals, dirty)?;
            let r = eval_compiled_fast_node(compiled, *rhs, vals, dirty)?;
            if r == 0 {
                return None;
            }
            if l == i128::from(i64::MIN) && r == -1 {
                Some(0)
            } else {
                Some(l % r)
            }
        }
        ArithNode::Pow { lhs, rhs, .. } => {
            let l = eval_compiled_fast_node(compiled, *lhs, vals, dirty)?;
            let r = eval_compiled_fast_node(compiled, *rhs, vals, dirty)?;
            if r < 0 {
                return None;
            }
            checked_arithmetic_pow(l, r)
        }
        ArithNode::LogicalOr { lhs, rhs } => {
            let l = eval_compiled_fast_node(compiled, *lhs, vals, dirty)?;
            if l != 0 {
                return Some(1);
            }
            let r = eval_compiled_fast_node(compiled, *rhs, vals, dirty)?;
            Some(i128::from(r != 0))
        }
        ArithNode::LogicalAnd { lhs, rhs } => {
            let l = eval_compiled_fast_node(compiled, *lhs, vals, dirty)?;
            if l == 0 {
                return Some(0);
            }
            let r = eval_compiled_fast_node(compiled, *rhs, vals, dirty)?;
            Some(i128::from(r != 0))
        }
        ArithNode::Cond {
            cond,
            then_br,
            else_br,
        } => {
            let c = eval_compiled_fast_node(compiled, *cond, vals, dirty)?;
            if c != 0 {
                eval_compiled_fast_node(compiled, *then_br, vals, dirty)
            } else {
                eval_compiled_fast_node(compiled, *else_br, vals, dirty)
            }
        }
        ArithNode::Assign {
            var_idx, op, rhs, ..
        } => {
            let vi = *var_idx as usize;
            let precaptured = if *op != "=" { vals[vi] } else { 0 };
            let r = eval_compiled_fast_node(compiled, *rhs, vals, dirty)?;
            let new_val = match *op {
                "=" => r,
                "+=" => bash_arith(precaptured + r),
                "-=" => bash_arith(precaptured - r),
                "*=" => bash_arith(precaptured * r),
                "<<=" => bash_arith((precaptured as i64).wrapping_shl(r as u32) as i128),
                ">>=" => bash_arith((precaptured as i64).wrapping_shr(r as u32) as i128),
                "&=" => bash_arith(precaptured & r),
                "^=" => bash_arith(precaptured ^ r),
                "|=" => bash_arith(precaptured | r),
                "/=" if r != 0 => bash_arith((precaptured as i64).wrapping_div(r as i64) as i128),
                "%=" if r != 0 => {
                    if precaptured == i128::from(i64::MIN) && r == -1 {
                        0
                    } else {
                        precaptured % r
                    }
                }
                _ => return None,
            };
            vals[vi] = new_val;
            *dirty |= 1u16 << vi;
            Some(new_val)
        }
        ArithNode::Comma { lhs, rhs } => {
            let _ = eval_compiled_fast_node(compiled, *lhs, vals, dirty)?;
            eval_compiled_fast_node(compiled, *rhs, vals, dirty)
        }
    }
}

/// Fast-path evaluation for read-only compiled expressions (no writes) over
/// plain-decimal scalar bindings. Returns `None` on any doubt so the caller
/// falls back to the full parser with zero side effects.
pub(in crate::executor::arithmetic) fn eval_compiled_fast_readonly(
    expression: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<i128> {
    let compiled = lookup_or_compile(expression)?;
    if !compiled.fast_names_safe || compiled.written_mask != 0 {
        return None;
    }
    let mut vals = [0i128; 16];
    for (i, name) in compiled.names.iter().enumerate() {
        let attrs = env_vars.attr_of(name);
        if attrs.nameref || attrs.array || attrs.assoc {
            return None;
        }
        vals[i] = match env_vars.get(name) {
            Some(raw) => crate::executor::arithmetic::arith_parse_cache_plain_load(raw)?,
            None => 0,
        };
    }
    let mut dirty = 0u16;
    eval_compiled_fast_node(&compiled, compiled.root, &mut vals, &mut dirty)
}

/// Fast-path evaluation for general compiled expressions (read-only or
/// mutating) over plain-decimal scalar bindings. Pre-validates every read and
/// written binding before touching any variable so fallback on error or doubt
/// leaves zero partial side effects.
pub(in crate::executor::arithmetic) fn eval_compiled_fast_with_executor(
    executor: &mut crate::executor::Executor,
    expression: &str,
) -> Option<i128> {
    if executor
        .shell_state
        .env_vars
        .shell_option_enabled("allexport")
    {
        return None;
    }
    let compiled = lookup_or_compile(expression)?;
    if !compiled.fast_names_safe {
        return None;
    }
    let mut vals = [0i128; 16];
    for (i, name) in compiled.names.iter().enumerate() {
        let is_written = (compiled.written_mask & (1u16 << i)) != 0;
        let attrs = executor.shell_state.env_vars.attr_of(name);
        if attrs.nameref || attrs.array || attrs.assoc {
            return None;
        }
        if is_written
            && (attrs.readonly
                || attrs.exported
                || attrs.lowercase
                || attrs.uppercase
                || attrs.trace
                || attrs.declared_unset)
        {
            return None;
        }
        match executor.shell_state.env_vars.get(name) {
            Some(raw) => {
                vals[i] = crate::executor::arithmetic::arith_parse_cache_plain_load(raw)?;
            }
            None => {
                // Let the full path handle first-time creation of a written
                // variable so any scope/export/cell initialization runs once;
                // subsequent iterations hit the in-place update fast path.
                if is_written {
                    return None;
                }
                vals[i] = 0;
            }
        }
    }
    let mut dirty = 0u16;
    let result = eval_compiled_fast_node(&compiled, compiled.root, &mut vals, &mut dirty)?;
    if dirty != 0 {
        let mut buf = [0u8; 24];
        if dirty.count_ones() > 1 {
            for (i, name) in compiled.names.iter().enumerate() {
                if (dirty & (1u16 << i)) != 0 {
                    let text = fmt_i64_stack(vals[i] as i64, &mut buf);
                    if !executor.can_bind_marks_free_scalar(name, text) {
                        return None;
                    }
                }
            }
        }
        for (i, name) in compiled.names.iter().enumerate() {
            if (dirty & (1u16 << i)) != 0 {
                let text = fmt_i64_stack(vals[i] as i64, &mut buf);
                if executor.bind_marks_free_scalar(name, text) != Some(true) {
                    return None;
                }
            }
        }
    }
    Some(result)
}

#[cfg(test)]
mod compiled_fastpath_tests {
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
}
