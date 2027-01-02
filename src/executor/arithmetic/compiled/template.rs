//! Compiled pure-arithmetic template extraction and cached evaluation.

use super::*;

/// A read the template cannot hold as a plain name.
#[derive(Clone, Debug)]
pub(in crate::executor) enum PureLeaf {
    /// `$x`, `${x}`
    Scalar(String),
    /// `$1`
    Positional(usize),
    /// `$#`
    Count,
    /// `${#x}`
    Length(String),
    /// `a[i]`, `${a[i]}`
    Element(String, PureSubscript),
    /// `${a[k]}`, `${a[k]:-7}`: the only form that reads an associative array.
    Braced(String, PureSubscript, Option<i64>),
    /// `${#a[i]}`
    ElementLength(String, PureSubscript),
}

#[derive(Clone, Debug)]
pub(in crate::executor) enum PureSubscript {
    Literal(i64),
    /// A bare word: a variable for an indexed array, the key itself for an
    /// associative one.
    Name(String),
    /// `$k`
    Var(String),
    /// `"$k"`, for associative arrays only.
    Quoted(String),
    /// `i%3`, `i&3`: names, numbers and operators, no expansion or nested
    /// subscript.
    Expr(String),
}

/// Placeholder operand for leaf N; a body spelling it is refused.
const LEAF_PREFIX: &str = "__rb_leaf";

/// A body compiled with each leaf replaced by a placeholder operand.
#[derive(Debug)]
pub(in crate::executor) struct ArithTemplate {
    compiled: CompiledArithExpr,
    /// The leaf, and whether `+` or `-` precedes it.
    leaves: Vec<(PureLeaf, bool)>,
}

impl ArithTemplate {
    /// Every leaf is read first: GNU expands them all before parsing, so one
    /// in an untaken branch still has to be a number. A bare name is read
    /// only when reached.
    pub(in crate::executor) fn eval(
        &self,
        leaf: &dyn Fn(&PureLeaf, bool) -> Option<i64>,
        var: &dyn Fn(&str) -> Option<i64>,
    ) -> Option<i128> {
        let mut values = Vec::with_capacity(self.leaves.len());
        for (read, after_sign) in &self.leaves {
            values.push(leaf(read, *after_sign)?);
        }
        self.node(self.compiled.root, &values, var)
    }

    /// The read-only subset of `eval_compiled_node`; `None` for a write or
    /// for anything that would be diagnosed.
    fn node(&self, idx: u32, values: &[i64], var: &dyn Fn(&str) -> Option<i64>) -> Option<i128> {
        Some(match &self.compiled.nodes[idx as usize] {
            ArithNode::Lit(value) => *value,
            ArithNode::Var(index) => {
                let name = &self.compiled.names[*index as usize];
                i128::from(match name.strip_prefix(LEAF_PREFIX) {
                    Some(number) => *values.get(number.parse::<usize>().ok()?)?,
                    None => var(name)?,
                })
            }
            ArithNode::Unary { op, operand } => {
                let value = self.node(*operand, values, var)?;
                match op {
                    ArithUnaryOp::Plus => value,
                    ArithUnaryOp::Neg => bash_arith(-value),
                    ArithUnaryOp::LogicalNot => i128::from(value == 0),
                    ArithUnaryOp::BitNot => bash_arith(!value),
                }
            }
            ArithNode::Binary { op, lhs, rhs } => {
                let l = self.node(*lhs, values, var)?;
                let r = self.node(*rhs, values, var)?;
                binary_value(op, l, r)
            }
            ArithNode::Div { lhs, rhs, .. } => {
                let l = self.node(*lhs, values, var)?;
                let r = self.node(*rhs, values, var)?;
                if r == 0 {
                    return None;
                }
                bash_arith((l as i64).wrapping_div(r as i64) as i128)
            }
            ArithNode::Mod { lhs, rhs, .. } => {
                let l = self.node(*lhs, values, var)?;
                let r = self.node(*rhs, values, var)?;
                if r == 0 {
                    return None;
                }
                if l == i128::from(i64::MIN) && r == -1 {
                    0
                } else {
                    l % r
                }
            }
            ArithNode::Pow { lhs, rhs, .. } => {
                let l = self.node(*lhs, values, var)?;
                let r = self.node(*rhs, values, var)?;
                if r < 0 {
                    return None;
                }
                checked_arithmetic_pow(l, r)?
            }
            ArithNode::LogicalOr { lhs, rhs } => {
                i128::from(self.node(*lhs, values, var)? != 0 || self.node(*rhs, values, var)? != 0)
            }
            ArithNode::LogicalAnd { lhs, rhs } => {
                i128::from(self.node(*lhs, values, var)? != 0 && self.node(*rhs, values, var)? != 0)
            }
            ArithNode::Cond {
                cond,
                then_br,
                else_br,
            } => {
                let branch = if self.node(*cond, values, var)? != 0 {
                    then_br
                } else {
                    else_br
                };
                self.node(*branch, values, var)?
            }
            ArithNode::Comma { lhs, rhs } => {
                self.node(*lhs, values, var)?;
                self.node(*rhs, values, var)?
            }
            ArithNode::PreInc(_)
            | ArithNode::PreDec(_)
            | ArithNode::PostInc(_)
            | ArithNode::PostDec(_)
            | ArithNode::Assign { .. } => return None,
        })
    }
}

/// Bytes that would join a neighbouring expansion's text into one token.
fn joins_leaf(byte: u8) -> bool {
    is_shell_name_char_byte(byte) || matches!(byte, b'$' | b'#' | b'@' | b'}' | b'{' | b'[' | b']')
}

fn name_end(bytes: &[u8], at: usize) -> Option<usize> {
    if !bytes.get(at).copied().is_some_and(is_shell_name_start_byte) {
        return None;
    }
    let mut end = at + 1;
    while bytes.get(end).copied().is_some_and(is_shell_name_char_byte) {
        end += 1;
    }
    Some(end)
}

/// `[i]` at `at`: a decimal literal, `name`, `$name`, or a flat expression.
fn subscript_at(body: &str, at: usize) -> Option<(PureSubscript, usize)> {
    let close = at + body[at..].find(']')?;
    let inner = &body[at + 1..close];
    let bytes = inner.as_bytes();
    let subscript = if !bytes.is_empty() && bytes.iter().all(u8::is_ascii_digit) {
        if bytes.len() > 9 || (bytes.len() > 1 && bytes[0] == b'0') {
            return None;
        }
        PureSubscript::Literal(inner.parse().ok()?)
    } else {
        let whole = |name: &str| name_end(name.as_bytes(), 0) == Some(name.len());
        let quoted = inner
            .strip_prefix("\"$")
            .and_then(|rest| rest.strip_suffix('"'));
        if whole(inner) {
            PureSubscript::Name(inner.to_owned())
        } else if let Some(name) = inner.strip_prefix('$').filter(|name| whole(name)) {
            PureSubscript::Var(name.to_owned())
        } else if let Some(name) = quoted.filter(|name| whole(name)) {
            PureSubscript::Quoted(name.to_owned())
        } else if bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"_+-*/%&|^ ()".contains(b))
        {
            PureSubscript::Expr(inner.to_owned())
        } else {
            return None;
        }
    };
    Some((subscript, close + 1))
}

/// An optional `:-7` at `at`, and where it ends.
fn literal_default(body: &str, at: usize) -> Option<(Option<i64>, usize)> {
    let Some(rest) = body[at..].strip_prefix(":-") else {
        return Some((None, at));
    };
    let text = &rest[..rest.find('}')?];
    let digits = text.strip_prefix('-').unwrap_or(text).as_bytes();
    let canonical = !digits.is_empty()
        && digits.len() <= 18
        && digits.iter().all(u8::is_ascii_digit)
        && (digits.len() == 1 || digits[0] != b'0')
        && text != "-0";
    if !canonical {
        return None;
    }
    Some((Some(text.parse().ok()?), at + 2 + text.len()))
}

/// The expansion starting at the `$` at `at`, and where it ends.
fn dollar_leaf(body: &str, at: usize) -> Option<(PureLeaf, usize)> {
    let bytes = body.as_bytes();
    match bytes.get(at + 1)? {
        b'#' => Some((PureLeaf::Count, at + 2)),
        digit @ b'1'..=b'9' => Some((PureLeaf::Positional(usize::from(digit - b'0')), at + 2)),
        b'{' => {
            let length = bytes.get(at + 2) == Some(&b'#');
            let start = at + 2 + usize::from(length);
            let end = name_end(bytes, start)?;
            let name = body[start..end].to_owned();
            let (leaf, end) = if bytes.get(end) == Some(&b'[') {
                let (subscript, end) = subscript_at(body, end)?;
                if length {
                    (PureLeaf::ElementLength(name, subscript), end)
                } else {
                    let (default, end) = literal_default(body, end)?;
                    (PureLeaf::Braced(name, subscript, default), end)
                }
            } else if length {
                (PureLeaf::Length(name), end)
            } else {
                (PureLeaf::Scalar(name), end)
            };
            (bytes.get(end) == Some(&b'}')).then_some((leaf, end + 1))
        }
        _ => {
            let end = name_end(bytes, at + 1)?;
            Some((PureLeaf::Scalar(body[at + 1..end].to_owned()), end))
        }
    }
}

fn compile_template(body: &str) -> Option<ArithTemplate> {
    let bytes = body.as_bytes();
    if body.contains("__RUBASH_") || body.contains(LEAF_PREFIX) {
        return None;
    }
    let mut text = String::with_capacity(body.len() + 16);
    let mut leaves: Vec<(PureLeaf, bool)> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        let before = at.checked_sub(1).map(|i| bytes[i]);
        let (leaf, end) = if byte == b'$' {
            let (leaf, end) = dollar_leaf(body, at)?;
            if before.is_some_and(joins_leaf) || bytes.get(end).copied().is_some_and(joins_leaf) {
                return None;
            }
            (leaf, end)
        } else if is_shell_name_start_byte(byte)
            && !before.is_some_and(|b| is_shell_name_char_byte(b) || b == b'#')
        {
            let end = name_end(bytes, at)?;
            if bytes.get(end) != Some(&b'[') {
                text.push_str(&body[at..end]);
                at = end;
                continue;
            }
            let (subscript, next) = subscript_at(body, end)?;
            // `a[i]++` and `a[i]=v` parse as writes to the placeholder,
            // which are refused below.
            (PureLeaf::Element(body[at..end].to_owned(), subscript), next)
        } else {
            // Quotes, backslashes, substitutions and braces are not ours.
            if !(byte.is_ascii_alphanumeric() || b"_+-*/%<>=!&|^~?:,() \t\n#".contains(&byte)) {
                return None;
            }
            text.push(char::from(byte));
            at += 1;
            continue;
        };
        let after_sign = matches!(text.trim_end().as_bytes().last(), Some(&b'+') | Some(&b'-'));
        text.push_str(LEAF_PREFIX);
        text.push_str(&leaves.len().to_string());
        leaves.push((leaf, after_sign));
        at = end;
    }
    let compiled = compile_arith_expr(&text)?;
    // Refuse writes at compile time: in an untaken branch `eval` never
    // reaches them, and `0 && $x++` must still be GNU's syntax error.
    let writes = compiled.nodes.iter().any(|node| {
        matches!(
            node,
            ArithNode::PreInc(_)
                | ArithNode::PreDec(_)
                | ArithNode::PostInc(_)
                | ArithNode::PostDec(_)
                | ArithNode::Assign { .. }
        )
    });
    (!writes).then_some(ArithTemplate { compiled, leaves })
}

pub(in crate::executor::arithmetic) fn lookup_or_compile_template(
    body: &str,
) -> Option<Rc<ArithTemplate>> {
    ARITH_COMPILE_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(hit) = cache.templates.get(body) {
            return hit.clone();
        }
        let template = compile_template(body).map(Rc::new);
        if cache.templates.len() >= ARITH_COMPILE_CACHE_MAX_ENTRIES {
            cache.templates.clear();
        }
        cache.templates.insert(body.to_string(), template.clone());
        template
    })
}
