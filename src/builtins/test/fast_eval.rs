//! Fast-path evaluators for `test` / `[` (`fast_decimal`, `fast_arith_three`, `fast_test_eval`).

use super::*;

/// Whitelist fast path for pure-decimal integer operands (GNU test.c
/// `arithcomp`, test.c:340-396, via `valid_number`, general.c:248-281).
///
/// Accepts only the canonical form: an optional `-` followed by 1..=18
/// ASCII digits with no leading zero (a lone `0`/`-0` is allowed).
/// Everything else — empty, whitespace, `+`, leading zeros (`007`),
/// non-digits, or >=19-digit strings that could overflow i64 — returns
/// `None` so the caller falls back to `valid_number`, which implements
/// the full GNU `strtoimax`-base-10 semantics. Allocation-free single
/// byte pass: skips the `trim` + `String` collect + generic-radix
/// `from_str_radix` that `valid_number` pays twice per comparison.
/// All `Some` results agree with `valid_number` (<=18 digits always fit
/// i64: max 999999999999999999 < 9223372036854775807), and `-0` maps to
/// `0`, equal under every comparison.
///
/// `pub(crate)` so the `[ $VAR -op N ]` expansion fast path
/// (`command_prepare.rs`) can gate on the same canonical shape instead
/// of a second copy (a `$VAR` operand that is not canonical keeps the
/// slow pipeline, where `valid_number` owns the diagnostics).
pub(crate) fn fast_decimal(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let (negative, digits) = match bytes[0] {
        b'-' => (true, &bytes[1..]),
        b'0'..=b'9' => (false, bytes),
        _ => return None,
    };
    if digits.is_empty() || digits.len() > 18 {
        return None;
    }
    if digits.len() > 1 && digits[0] == b'0' {
        return None;
    }
    let mut value: i64 = 0;
    for &b in digits {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value * 10 + i64::from(b - b'0');
    }
    Some(if negative { -value } else { value })
}

/// Integer comparison for the six arithmetic test operators (GNU test.c
/// `arithcomp` switch, test.c:384-393).
pub(super) fn apply_arith_op(op: &str, left: i64, right: i64) -> bool {
    match op {
        "-eq" => left == right,
        "-ne" => left != right,
        "-lt" => left < right,
        "-le" => left <= right,
        "-gt" => left > right,
        // Callers only pass the six whitelisted operators; the remainder
        // is `-ge`.
        _ => left >= right,
    }
}

/// Three-argument arithmetic fast path used by `eval_expr_with_bracket`:
/// `Some` only when `op` is an integer comparison and both sides are
/// canonical pure decimals; `None` (unknown op or non-canonical side)
/// falls through to the full parser with identical semantics.
pub(crate) fn fast_arith_three(left: &str, op: &str, right: &str) -> Option<bool> {
    if !matches!(op, "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge") {
        return None;
    }
    Some(apply_arith_op(
        op,
        fast_decimal(left)?,
        fast_decimal(right)?,
    ))
}

/// Fast 1-stat/1-access file test for plain Unix filesystem paths (no
/// `/dev/`, `/proc/`, E400 escapes, or backslashes); returns `None` to fall
/// back to the full `eval_unary` virtual-path / Windows pipeline.
fn fast_file_unary(
    op: &str,
    operand: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<bool> {
    #[cfg(not(unix))]
    {
        let _ = (op, operand, env_vars);
        None
    }
    #[cfg(unix)]
    {
        if !matches!(
            op,
            "-e" | "-a" | "-f" | "-d" | "-s" | "-h" | "-L" | "-r" | "-w" | "-x"
        ) {
            return None;
        }
        if operand.is_empty() {
            return Some(false);
        }
        if operand.starts_with("/dev/")
            || operand.starts_with("/proc/")
            || operand.contains('\\')
            || operand.as_bytes().contains(&0xee)
        {
            return None;
        }
        let owned_path;
        let path: &std::path::Path = if operand.starts_with('/') {
            std::path::Path::new(operand)
        } else if let Some(pwd) = env_vars.get("PWD") {
            if pwd.contains('\\') || pwd.as_bytes().contains(&0xee) {
                return None;
            }
            owned_path = std::path::Path::new(pwd).join(operand);
            &owned_path
        } else {
            std::path::Path::new(operand)
        };
        Some(match op {
            "-e" | "-a" => fs::metadata(path).is_ok(),
            "-f" => fs::metadata(path).is_ok_and(|m| m.is_file()),
            "-d" => fs::metadata(path).is_ok_and(|m| m.is_dir()),
            "-s" => fs::metadata(path).is_ok_and(|m| m.len() > 0),
            "-h" | "-L" => fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()),
            "-r" | "-w" | "-x" => {
                let flag = match op {
                    "-r" => libc::R_OK,
                    "-w" => libc::W_OK,
                    _ => libc::X_OK,
                };
                test_unix_eaccess_path(path, flag)
            }
            _ => unreachable!(),
        })
    }
}

/// Early dispatch for common 1-3 arg `test` / `[` forms (without trailing `]`)
/// preserving exact GNU `TestParser` precedence; `None` falls back to
/// `TestParser` so all diagnostics, `-t`/`-v`/`-o`/`-R`, virtual paths, and
/// complex expressions remain untouched.
fn is_fast_binary_cmp(op: &str) -> bool {
    matches!(
        op,
        "=" | "==" | "!=" | "<" | ">" | "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge"
    )
}

fn is_fast_plain_operand(word: &str) -> bool {
    !matches!(word, "!" | "(" | ")" | "-a" | "-o")
}

fn eval_fast_binary_cmp(left: &str, op: &str, right: &str) -> Option<bool> {
    match op {
        "=" | "==" => Some(left == right),
        "!=" => Some(left != right),
        "<" => Some(left < right),
        ">" => Some(left > right),
        "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => fast_arith_three(left, op, right),
        _ => None,
    }
}

const ARRAY_VARS: &str = "__RUBASH_ARRAY_VARS";
const ASSOC_VARS: &str = "__RUBASH_ASSOC_VARS";
const UNSET_DYNAMIC_VARS: &str = "__RUBASH_UNSET_DYNAMIC_VARS";

fn is_fast_var_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some((&first, rest)) = bytes.split_first() else {
        return false;
    };
    (first == b'_' || first.is_ascii_alphabetic())
        && rest.iter().all(|&b| b == b'_' || b.is_ascii_alphanumeric())
}

fn is_dynamic_param_name(name: &str) -> bool {
    matches!(
        name,
        "EPOCHSECONDS"
            | "EPOCHREALTIME"
            | "BASH_MONOSECONDS"
            | "SECONDS"
            | "RANDOM"
            | "SRANDOM"
            | "BASHPID"
            | "BASH_SUBSHELL"
            | "BASH_ARGV0"
            | "FUNCNAME"
            | "GROUPS"
            | "LINENO"
            | "BASH_COMMAND"
            | "SHELLOPTS"
            | "BASHOPTS"
            | "PIPESTATUS"
    )
}

/// Fast path for unary `-v` on plain scalar variable names (no subscripts,
/// positional digits, namerefs, or indexed/associative arrays). Returns `None`
/// to fall back to `variable::variable_is_set` for every complex shape.
fn fast_var_set(operand: &str, env_vars: &crate::shell::var_table::VarTable) -> Option<bool> {
    if !is_fast_var_name(operand)
        || env_vars.is_marked(NAMEREF_VARS, operand)
        || env_vars.is_marked(ASSOC_VARS, operand)
        || env_vars.is_marked(ARRAY_VARS, operand)
    {
        return None;
    }
    if env_vars.contains_key(operand) {
        return Some(true);
    }
    Some(is_dynamic_param_name(operand) && !env_vars.is_marked(UNSET_DYNAMIC_VARS, operand))
}

fn eval_fast_unary(
    op: &str,
    operand: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<bool> {
    match op {
        "-z" => Some(operand.is_empty()),
        "-n" => Some(!operand.is_empty()),
        "-v" => fast_var_set(operand, env_vars),
        "-o" => Some(
            crate::builtins::set::is_shell_option(operand)
                && crate::builtins::set::shell_option_enabled(env_vars, operand),
        ),
        "-R" => Some(env_vars.is_marked(NAMEREF_VARS, operand)),
        _ => fast_file_unary(op, operand, env_vars),
    }
}

fn combine_andor(conn: &str, lhs: bool, rhs: bool) -> bool {
    if conn == "-a" {
        lhs && rhs
    } else {
        lhs || rhs
    }
}

pub(crate) fn fast_test_eval(
    args: &[&str],
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<bool> {
    match args {
        [single] => Some(!single.is_empty()),
        [op, operand] => match *op {
            "!" => Some(operand.is_empty()),
            _ => eval_fast_unary(op, operand, env_vars),
        },
        [left, mid, right] => match *mid {
            "=" | "==" => Some(left == right),
            "!=" => Some(left != right),
            "<" => Some(left < right),
            ">" => Some(left > right),
            "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" => fast_arith_three(left, mid, right),
            "-a" => Some(!left.is_empty() && !right.is_empty()),
            "-o" => Some(!left.is_empty() || !right.is_empty()),
            // Check `-nt`/`-ot`/`-ef`? They are binary operators so must NOT
            // fall into the leading `!` / `(` arms below.
            "-nt" | "-ot" | "-ef" => None,
            _ if *left == "!" => match *mid {
                "!" => Some(!right.is_empty()),
                _ => eval_fast_unary(mid, right, env_vars).map(|b| !b),
            },
            _ if *left == "(" && *right == ")" => Some(!mid.is_empty()),
            _ => None,
        },
        [a, b, c, d] => {
            if *a == "!" {
                fast_test_eval(&[*b, *c, *d], env_vars).map(|v| !v)
            } else if *a == "(" && *d == ")" {
                fast_test_eval(&[*b, *c], env_vars)
            } else if matches!(*c, "-a" | "-o")
                && is_fast_plain_operand(b)
                && !is_binary_operator(b)
                && is_fast_plain_operand(d)
            {
                let lhs = eval_fast_unary(a, b, env_vars)?;
                Some(combine_andor(c, lhs, !d.is_empty()))
            } else if matches!(*b, "-a" | "-o")
                && is_fast_plain_operand(a)
                && !is_unary_operator(a)
                && is_fast_plain_operand(d)
            {
                let rhs = eval_fast_unary(c, d, env_vars)?;
                Some(combine_andor(b, !a.is_empty(), rhs))
            } else {
                None
            }
        }
        [a, b, c, d, e] => {
            if *a == "(" && *e == ")" {
                fast_test_eval(&[*b, *c, *d], env_vars)
            } else if matches!(*c, "-a" | "-o")
                && is_fast_plain_operand(b)
                && !is_binary_operator(b)
                && is_fast_plain_operand(e)
            {
                let lhs = eval_fast_unary(a, b, env_vars)?;
                let rhs = eval_fast_unary(d, e, env_vars)?;
                Some(combine_andor(c, lhs, rhs))
            } else if matches!(*d, "-a" | "-o")
                && is_fast_binary_cmp(b)
                && is_fast_plain_operand(a)
                && is_fast_plain_operand(c)
                && is_fast_plain_operand(e)
            {
                let lhs = eval_fast_binary_cmp(a, b, c)?;
                Some(combine_andor(d, lhs, !e.is_empty()))
            } else if matches!(*b, "-a" | "-o")
                && is_fast_plain_operand(a)
                && !is_unary_operator(a)
                && is_fast_binary_cmp(d)
                && is_fast_plain_operand(c)
                && is_fast_plain_operand(e)
            {
                let rhs = eval_fast_binary_cmp(c, d, e)?;
                Some(combine_andor(b, !a.is_empty(), rhs))
            } else {
                None
            }
        }
        [a, b, c, d, e, f] => {
            if matches!(*c, "-a" | "-o")
                && is_fast_plain_operand(b)
                && !is_binary_operator(b)
                && is_fast_binary_cmp(e)
                && is_fast_plain_operand(d)
                && is_fast_plain_operand(f)
            {
                let lhs = eval_fast_unary(a, b, env_vars)?;
                let rhs = eval_fast_binary_cmp(d, e, f)?;
                Some(combine_andor(c, lhs, rhs))
            } else if matches!(*d, "-a" | "-o")
                && is_fast_binary_cmp(b)
                && is_fast_plain_operand(a)
                && is_fast_plain_operand(c)
                && is_fast_plain_operand(f)
            {
                let lhs = eval_fast_binary_cmp(a, b, c)?;
                let rhs = eval_fast_unary(e, f, env_vars)?;
                Some(combine_andor(d, lhs, rhs))
            } else if *a == "!"
                && matches!(*d, "-a" | "-o")
                && is_fast_plain_operand(c)
                && !is_binary_operator(c)
                && is_fast_plain_operand(f)
            {
                let lhs = !eval_fast_unary(b, c, env_vars)?;
                let rhs = eval_fast_unary(e, f, env_vars)?;
                Some(combine_andor(d, lhs, rhs))
            } else if *d == "!"
                && matches!(*c, "-a" | "-o")
                && is_fast_plain_operand(b)
                && !is_binary_operator(b)
                && is_fast_plain_operand(f)
            {
                let lhs = eval_fast_unary(a, b, env_vars)?;
                let rhs = !eval_fast_unary(e, f, env_vars)?;
                Some(combine_andor(c, lhs, rhs))
            } else {
                None
            }
        }
        [a, b, c, d, e, f, g] => {
            if matches!(*d, "-a" | "-o")
                && is_fast_binary_cmp(b)
                && is_fast_binary_cmp(f)
                && is_fast_plain_operand(a)
                && is_fast_plain_operand(c)
                && is_fast_plain_operand(e)
                && is_fast_plain_operand(g)
            {
                let lhs = eval_fast_binary_cmp(a, b, c)?;
                let rhs = eval_fast_binary_cmp(e, f, g)?;
                Some(combine_andor(d, lhs, rhs))
            } else if *a == "!"
                && matches!(*d, "-a" | "-o")
                && is_fast_plain_operand(c)
                && !is_binary_operator(c)
                && is_fast_binary_cmp(f)
                && is_fast_plain_operand(e)
                && is_fast_plain_operand(g)
            {
                let lhs = !eval_fast_unary(b, c, env_vars)?;
                let rhs = eval_fast_binary_cmp(e, f, g)?;
                Some(combine_andor(d, lhs, rhs))
            } else if *e == "!"
                && matches!(*d, "-a" | "-o")
                && is_fast_binary_cmp(b)
                && is_fast_plain_operand(a)
                && is_fast_plain_operand(c)
                && is_fast_plain_operand(g)
            {
                let lhs = eval_fast_binary_cmp(a, b, c)?;
                let rhs = !eval_fast_unary(f, g, env_vars)?;
                Some(combine_andor(d, lhs, rhs))
            } else if *a == "!"
                && matches!(*e, "-a" | "-o")
                && is_fast_binary_cmp(c)
                && is_fast_plain_operand(b)
                && is_fast_plain_operand(d)
                && is_fast_plain_operand(g)
            {
                let lhs = !eval_fast_binary_cmp(b, c, d)?;
                let rhs = eval_fast_unary(f, g, env_vars)?;
                Some(combine_andor(e, lhs, rhs))
            } else {
                None
            }
        }
        _ => None,
    }
}
