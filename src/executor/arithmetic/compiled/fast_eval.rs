//! Fast-path evaluation of compiled arithmetic expressions and its unit tests.

use super::{
    bash_arith, checked_arithmetic_pow, lookup_or_compile, lookup_or_compile_noting_miss,
    ArithBinOp, ArithNode, ArithUnaryOp, CompiledArithExpr,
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
    eval_compiled_readonly_with(expression, |name| {
        let attrs = env_vars.attr_of(name);
        if attrs.nameref || attrs.array || attrs.assoc {
            return None;
        }
        match env_vars.get(name) {
            Some(raw) => crate::executor::arithmetic::arith_parse_cache_plain_load(raw),
            None => Some(0),
        }
    })
}

/// Share the cached AST and write check, but let each caller enforce its
/// own binding rules (including session lookup for conditional operands).
pub(in crate::executor::arithmetic) fn eval_compiled_readonly_with(
    expression: &str,
    load: impl Fn(&str) -> Option<i128>,
) -> Option<i128> {
    let compiled = lookup_or_compile(expression)?;
    if !compiled.fast_names_safe || compiled.written_mask != 0 {
        return None;
    }
    let mut vals = [0i128; 16];
    for (i, name) in compiled.names.iter().enumerate() {
        vals[i] = load(name)?;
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
    let (compiled, first) = lookup_or_compile_noting_miss(expression)?;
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
    // This route answers before the evaluator that fills the parse cache, so
    // a shape the cache specializes is handed to it from here.
    if first {
        crate::executor::arithmetic::arith_parse_cache_admit(expression, true);
    }
    Some(result)
}

#[cfg(test)]
#[path = "fast_eval_tests.rs"]
mod compiled_fastpath_tests;
