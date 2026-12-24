use super::expression::{
    assignment_op_start_in, parse_comma_with, parse_conditional_tail_with, parse_conditional_with,
    parse_logical_and_with,
};
use super::{ArithBackend, ArithBinOp, ArithLValue, ArithUnaryOp, ConditionalArithParser};
use crate::executor::arithmetic::{assignment_operator_at, bash_arith, checked_arithmetic_pow};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const ARITH_COMPILE_CACHE_MAX_ENTRIES: usize = 256;
const MAX_COMPILE_DEPTH: usize = 256;

thread_local! {
    /// Bounded LRU compiled-form cache for general arithmetic expressions
    /// (rubash#2826). Keyed by the preprocessed expression text
    /// (`normalized`), which is a pure function of the compiled AST.
    /// Evaluation always runs fresh against current variable bindings.
    static ARITH_COMPILE_CACHE: RefCell<ArithCompileCache> =
        RefCell::new(ArithCompileCache::default());
}

#[derive(Default)]
struct ArithCompileCache {
    entries: HashMap<String, (Rc<CompiledArithExpr>, u64)>,
    clock: u64,
}

impl ArithCompileCache {
    fn get(&mut self, key: &str) -> Option<Rc<CompiledArithExpr>> {
        let (compiled, last_used) = self.entries.get_mut(key)?;
        *last_used = self.clock;
        self.clock = self.clock.wrapping_add(1);
        Some(Rc::clone(compiled))
    }

    fn insert(&mut self, key: String, compiled: Rc<CompiledArithExpr>) {
        if !self.entries.contains_key(&key) && self.entries.len() >= ARITH_COMPILE_CACHE_MAX_ENTRIES
        {
            if let Some(evict_key) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, ts))| *ts)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&evict_key);
            }
        }
        self.entries.insert(key, (compiled, self.clock));
        self.clock = self.clock.wrapping_add(1);
    }
}

#[derive(Clone, Debug)]
enum ArithNode {
    Lit(i128),
    Var(u32),
    Unary {
        op: ArithUnaryOp,
        operand: u32,
    },
    PreInc(u32),
    PreDec(u32),
    PostInc(u32),
    PostDec(u32),
    Binary {
        op: ArithBinOp,
        lhs: u32,
        rhs: u32,
    },
    Div {
        lhs: u32,
        rhs: u32,
        rhs_start: usize,
    },
    Mod {
        lhs: u32,
        rhs: u32,
        rhs_start: usize,
    },
    Pow {
        lhs: u32,
        rhs: u32,
        exp_tok: usize,
    },
    LogicalOr {
        lhs: u32,
        rhs: u32,
    },
    LogicalAnd {
        lhs: u32,
        rhs: u32,
    },
    Cond {
        cond: u32,
        then_br: u32,
        else_br: u32,
    },
    Assign {
        var_idx: u32,
        op: &'static str,
        rhs: u32,
        rhs_start: usize,
    },
    Comma {
        lhs: u32,
        rhs: u32,
    },
}

#[derive(Debug)]
pub(in crate::executor::arithmetic) struct CompiledArithExpr {
    nodes: Vec<ArithNode>,
    names: Vec<String>,
    root: u32,
    /// Bitmask of `names` indices written by `Assign` / `PreInc` / `PreDec` /
    /// `PostInc` / `PostDec` (only valid when `names.len() <= 16`).
    written_mask: u16,
    /// True iff `names.len() <= 16` and no name is a dynamic, locale-family, or
    /// special side-effect shell variable.
    fast_names_safe: bool,
}

fn fast_compiled_name_safe(name: &str) -> bool {
    !crate::executor::arithmetic::arith_parse_cache_is_dynamic(name)
        && !crate::locale::is_locale_family_name(name)
        && !matches!(
            name,
            "POSIXLY_CORRECT"
                | "OPTIND"
                | "PATH"
                | "BASH_COMPAT"
                | "BASH_XTRACEFD"
                | "BASH_ARGV0"
                | "GLOBIGNORE"
                | "HISTCMD"
                | "IGNOREEOF"
                | "ignoreeof"
        )
}

#[inline]
fn is_shell_name_start_byte(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphabetic()
}

#[inline]
fn is_shell_name_char_byte(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric()
}

fn expr_admissible_for_compile(input: &[u8]) -> bool {
    !input.is_empty()
        && input
            .iter()
            .all(|&b| b.is_ascii() && !matches!(b, b'[' | b']' | b'$' | b'\'' | b'"' | b'\\'))
}

pub(in crate::executor::arithmetic) fn lookup_or_compile(
    normalized: &str,
) -> Option<Rc<CompiledArithExpr>> {
    if let Some(hit) = ARITH_COMPILE_CACHE.with(|cache| cache.borrow_mut().get(normalized)) {
        return Some(hit);
    }
    let compiled = Rc::new(compile_arith_expr(normalized)?);
    ARITH_COMPILE_CACHE.with(|cache| {
        cache
            .borrow_mut()
            .insert(normalized.to_string(), Rc::clone(&compiled));
    });
    Some(compiled)
}

fn compile_arith_expr(expression: &str) -> Option<CompiledArithExpr> {
    let input = expression.as_bytes();
    if !expr_admissible_for_compile(input) {
        return None;
    }
    let mut compiler = AstCompiler {
        input,
        pos: 0,
        last_tok_start: 0,
        last_tok_operand: false,
        depth: 0,
        nodes: Vec::with_capacity(16),
        names: Vec::with_capacity(4),
    };
    let root = parse_comma_with(&mut compiler)?;
    compiler.skip_ws();
    if compiler.pos != compiler.input.len() {
        return None;
    }
    let mut written_mask: u16 = 0;
    let fast_names_safe = compiler.names.len() <= 16
        && compiler
            .names
            .iter()
            .all(|name| fast_compiled_name_safe(name));
    if fast_names_safe {
        for node in &compiler.nodes {
            match node {
                ArithNode::Assign { var_idx, .. }
                | ArithNode::PreInc(var_idx)
                | ArithNode::PreDec(var_idx)
                | ArithNode::PostInc(var_idx)
                | ArithNode::PostDec(var_idx) => {
                    written_mask |= 1u16 << *var_idx;
                }
                _ => {}
            }
        }
    }
    Some(CompiledArithExpr {
        nodes: compiler.nodes,
        names: compiler.names,
        root,
        written_mask,
        fast_names_safe,
    })
}

struct AstCompiler<'a> {
    input: &'a [u8],
    pos: usize,
    last_tok_start: usize,
    last_tok_operand: bool,
    depth: usize,
    nodes: Vec<ArithNode>,
    names: Vec<String>,
}

impl AstCompiler<'_> {
    fn push(&mut self, node: ArithNode) -> Option<u32> {
        let idx = u32::try_from(self.nodes.len()).ok()?;
        self.nodes.push(node);
        Some(idx)
    }

    fn intern_name(&mut self, name: &str) -> Option<u32> {
        if let Some(pos) = self.names.iter().position(|existing| existing == name) {
            return u32::try_from(pos).ok();
        }
        let idx = u32::try_from(self.names.len()).ok()?;
        self.names.push(name.to_owned());
        Some(idx)
    }

    fn parse_scalar_name(&mut self) -> Option<u32> {
        self.skip_ws();
        let start = self.pos;
        let first = self.peek()?;
        if !is_shell_name_start_byte(first) {
            return None;
        }
        self.pos += 1;
        while self.peek().is_some_and(is_shell_name_char_byte) {
            self.pos += 1;
        }
        // Admissible expressions contain no `[` / `]`; if one ever appeared,
        // decline compilation cleanly.
        if self.peek() == Some(b'[') {
            return None;
        }
        let name = std::str::from_utf8(&self.input[start..self.pos]).ok()?;
        self.intern_name(name)
    }
}

impl ArithBackend for AstCompiler<'_> {
    type Val = u32;

    fn input(&self) -> &[u8] {
        self.input
    }

    fn pos(&self) -> usize {
        self.pos
    }

    fn set_pos(&mut self, pos: usize) {
        self.pos = pos;
    }

    fn last_tok_start(&self) -> usize {
        self.last_tok_start
    }

    fn last_tok_operand(&self) -> bool {
        self.last_tok_operand
    }

    fn note_op(&mut self, start: usize) {
        self.last_tok_start = start;
        self.last_tok_operand = false;
    }

    fn note_operand(&mut self, start: usize) {
        self.last_tok_start = start;
        self.last_tok_operand = true;
    }

    fn fail(&mut self, _msg: &str, _tok_start: usize) -> Option<u32> {
        None
    }

    fn fail_display(&mut self, _msg: &str, _tok_start: usize, _display_end: usize) -> Option<u32> {
        None
    }

    fn fail_operand_expected(&mut self) -> Option<u32> {
        None
    }

    fn fail_invalid_operator(&mut self) -> Option<u32> {
        None
    }

    fn enter_depth(&mut self) -> bool {
        if self.depth >= MAX_COMPILE_DEPTH {
            return false;
        }
        self.depth += 1;
        true
    }

    fn leave_depth(&mut self) {
        self.depth -= 1;
    }

    fn lit(&mut self, value: i128) -> Option<u32> {
        self.push(ArithNode::Lit(value))
    }

    fn unary(&mut self, op: ArithUnaryOp, operand: u32) -> Option<u32> {
        self.push(ArithNode::Unary { op, operand })
    }

    fn binary(&mut self, op: ArithBinOp, lhs: u32, rhs: u32) -> Option<u32> {
        self.push(ArithNode::Binary { op, lhs, rhs })
    }

    fn div(&mut self, lhs: u32, rhs: u32, rhs_start: usize) -> Option<u32> {
        self.push(ArithNode::Div {
            lhs,
            rhs,
            rhs_start,
        })
    }

    fn rem(&mut self, lhs: u32, rhs: u32, rhs_start: usize) -> Option<u32> {
        self.push(ArithNode::Mod {
            lhs,
            rhs,
            rhs_start,
        })
    }

    fn pow(&mut self, lhs: u32, rhs: u32, exp_tok: usize) -> Option<u32> {
        self.push(ArithNode::Pow { lhs, rhs, exp_tok })
    }

    fn comma(&mut self, lhs: u32, rhs: u32) -> Option<u32> {
        self.push(ArithNode::Comma { lhs, rhs })
    }

    fn eval_logical_or(&mut self, lhs: u32) -> Option<u32> {
        let rhs = parse_logical_and_with(self)?;
        self.push(ArithNode::LogicalOr { lhs, rhs })
    }

    fn eval_logical_and(&mut self, lhs: u32) -> Option<u32> {
        let rhs = parse_conditional_tail_with(self)?;
        self.push(ArithNode::LogicalAnd { lhs, rhs })
    }

    fn eval_conditional(&mut self, cond: u32) -> Option<u32> {
        let then_br = parse_comma_with(self)?;
        self.skip_ws();
        if self.peek() != Some(b':') {
            return None;
        }
        self.note_op(self.pos);
        self.pos += 1;
        self.skip_ws();
        if self.pos >= self.input.len() {
            return None;
        }
        if assignment_op_start_in(self.input, self.pos).is_some() {
            return None;
        }
        let else_br = parse_conditional_with(self)?;
        self.push(ArithNode::Cond {
            cond,
            then_br,
            else_br,
        })
    }

    fn try_parse_assignment(&mut self) -> Option<Option<u32>> {
        if assignment_op_start_in(self.input, self.pos).is_none() {
            return Some(None);
        }
        let var_idx = self.parse_scalar_name()?;
        self.skip_ws();
        let op_start = self.pos;
        let Some(op) = assignment_operator_at(self.input, self.pos) else {
            return Some(None);
        };
        self.pos += op.len();
        self.note_op(op_start);
        self.skip_ws();
        let rhs_start = self.pos;
        let rhs = super::expression::parse_assignment_with(self)?;
        self.push(ArithNode::Assign {
            var_idx,
            op,
            rhs,
            rhs_start,
        })
        .map(Some)
    }

    fn try_parse_pre_incdec(&mut self, delta: i128) -> Option<Option<u32>> {
        let op_start = self.pos;
        self.pos += 2;
        if let Some(var_idx) = self.parse_scalar_name() {
            self.note_op(op_start);
            let node = if delta > 0 {
                ArithNode::PreInc(var_idx)
            } else {
                ArithNode::PreDec(var_idx)
            };
            let id = self.push(node)?;
            if !super::factor::post_incdec_after_preincdec_with(self) {
                return None;
            }
            return Some(Some(id));
        }
        self.pos = op_start;
        Some(None)
    }

    fn parse_variable_factor(&mut self) -> Option<u32> {
        let tok_start = self.pos;
        let var_idx = self.parse_scalar_name()?;
        self.skip_ws();
        if self.input[self.pos..].starts_with(b"++") {
            self.pos += 2;
            self.note_operand(tok_start);
            return self.push(ArithNode::PostInc(var_idx));
        }
        if self.input[self.pos..].starts_with(b"--") {
            self.pos += 2;
            self.note_operand(tok_start);
            return self.push(ArithNode::PostDec(var_idx));
        }
        self.note_operand(tok_start);
        self.push(ArithNode::Var(var_idx))
    }
}

impl ConditionalArithParser<'_> {
    pub(in crate::executor::arithmetic) fn eval_compiled(
        &mut self,
        compiled: &CompiledArithExpr,
    ) -> Option<i128> {
        self.eval_compiled_node(compiled, compiled.root)
    }

    fn scalar_lvalue(&self, compiled: &CompiledArithExpr, var_idx: u32) -> ArithLValue {
        let name = &compiled.names[var_idx as usize];
        let resolved = self.resolved_lvalue_name(name);
        ArithLValue::Scalar {
            name: resolved,
            written: name.clone(),
        }
    }

    fn eval_compiled_node(&mut self, compiled: &CompiledArithExpr, idx: u32) -> Option<i128> {
        match &compiled.nodes[idx as usize] {
            ArithNode::Lit(value) => Some(*value),
            ArithNode::Var(var_idx) => {
                let name = &compiled.names[*var_idx as usize];
                let value = if self.noeval > 0 {
                    Some(0)
                } else if !self.env_vars.attr_of(name).nameref {
                    self.variable_value(name)
                } else {
                    let lvalue = self.scalar_lvalue(compiled, *var_idx);
                    self.lvalue_value(&lvalue)
                };
                if value.is_none() && self.error.is_none() {
                    self.fail_operand_expected();
                }
                value
            }
            ArithNode::Unary { op, operand } => {
                let value = self.eval_compiled_node(compiled, *operand)?;
                Some(match op {
                    ArithUnaryOp::Plus => value,
                    ArithUnaryOp::Neg => bash_arith(-value),
                    ArithUnaryOp::LogicalNot => i128::from(value == 0),
                    ArithUnaryOp::BitNot => bash_arith(!value),
                })
            }
            ArithNode::PreInc(var_idx) => {
                let lvalue = self.scalar_lvalue(compiled, *var_idx);
                self.update_lvalue(&lvalue, 1, true)
            }
            ArithNode::PreDec(var_idx) => {
                let lvalue = self.scalar_lvalue(compiled, *var_idx);
                self.update_lvalue(&lvalue, -1, true)
            }
            ArithNode::PostInc(var_idx) => {
                let lvalue = self.scalar_lvalue(compiled, *var_idx);
                self.update_lvalue(&lvalue, 1, false)
            }
            ArithNode::PostDec(var_idx) => {
                let lvalue = self.scalar_lvalue(compiled, *var_idx);
                self.update_lvalue(&lvalue, -1, false)
            }
            ArithNode::Binary { op, lhs, rhs } => {
                let l = self.eval_compiled_node(compiled, *lhs)?;
                let r = self.eval_compiled_node(compiled, *rhs)?;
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
            ArithNode::Div {
                lhs,
                rhs,
                rhs_start,
            } => {
                let l = self.eval_compiled_node(compiled, *lhs)?;
                let mut r = self.eval_compiled_node(compiled, *rhs)?;
                if r == 0 {
                    if self.noeval == 0 {
                        return self.fail("division by 0", *rhs_start);
                    }
                    r = 1;
                }
                Some(bash_arith((l as i64).wrapping_div(r as i64) as i128))
            }
            ArithNode::Mod {
                lhs,
                rhs,
                rhs_start,
            } => {
                let l = self.eval_compiled_node(compiled, *lhs)?;
                let mut r = self.eval_compiled_node(compiled, *rhs)?;
                if r == 0 {
                    if self.noeval == 0 {
                        return self.fail("division by 0", *rhs_start);
                    }
                    r = 1;
                }
                if l == i128::from(i64::MIN) && r == -1 {
                    Some(0)
                } else {
                    Some(l % r)
                }
            }
            ArithNode::Pow { lhs, rhs, exp_tok } => {
                let l = self.eval_compiled_node(compiled, *lhs)?;
                let r = self.eval_compiled_node(compiled, *rhs)?;
                if r < 0 {
                    if self.noeval == 0 {
                        return self.fail("exponent less than 0", *exp_tok);
                    }
                    return Some(1);
                }
                checked_arithmetic_pow(l, r)
            }
            ArithNode::LogicalOr { lhs, rhs } => {
                let l = self.eval_compiled_node(compiled, *lhs)?;
                if l != 0 {
                    return Some(1);
                }
                let r = self.eval_compiled_node(compiled, *rhs)?;
                Some(i128::from(r != 0))
            }
            ArithNode::LogicalAnd { lhs, rhs } => {
                let l = self.eval_compiled_node(compiled, *lhs)?;
                if l == 0 {
                    return Some(0);
                }
                let r = self.eval_compiled_node(compiled, *rhs)?;
                Some(i128::from(r != 0))
            }
            ArithNode::Cond {
                cond,
                then_br,
                else_br,
            } => {
                let c = self.eval_compiled_node(compiled, *cond)?;
                if c != 0 {
                    self.eval_compiled_node(compiled, *then_br)
                } else {
                    self.eval_compiled_node(compiled, *else_br)
                }
            }
            ArithNode::Assign {
                var_idx,
                op,
                rhs,
                rhs_start,
            } => {
                let lvalue = self.scalar_lvalue(compiled, *var_idx);
                let precaptured = if *op != "=" {
                    Some(self.lvalue_value(&lvalue)?)
                } else {
                    None
                };
                let r = self.eval_compiled_node(compiled, *rhs)?;
                if matches!(*op, "/=" | "%=") && r == 0 && self.noeval == 0 {
                    return self.fail("division by 0", *rhs_start);
                }
                self.assign_lvalue_precaptured(&lvalue, op, r, precaptured)
            }
            ArithNode::Comma { lhs, rhs } => {
                let _ = self.eval_compiled_node(compiled, *lhs)?;
                self.eval_compiled_node(compiled, *rhs)
            }
        }
    }
}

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
