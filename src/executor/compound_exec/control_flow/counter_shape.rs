use crate::executor::*;

/// Which spelling a canonical while-counter condition uses. The spelling
/// decides which runtime dispatch-shadowing gates admission must apply:
/// `[[ ]]` and `(( ))` are compound forms, while `[`/`test` are builtins a
/// function, alias, or `enable -n` can redirect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WhileCounterTestKind {
    Arithmetic,
    Conditional,
    TestBracket { unquoted_var: bool },
    TestBuiltin { unquoted_var: bool },
}

/// The right side of a canonical counter comparison. Decimal literals fold
/// at parse time; a plain variable is read once during admission and then
/// proved immutable for the skipped iterations because the body whitelist
/// contains no write to anything except the counter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CounterBoundOperand {
    Literal(i64),
    Variable(String),
}

/// Canonical while-counter shape after both the syntax and runtime gates:
/// `while <var test bound>; do <exactly one +1 increment>; done`. The fast
/// forwarder leaves the counter at the value of its LAST successful test,
/// then lets the ordinary slow loop execute that final iteration and the
/// failing test. Intermediate iterations carry no user code, so their only
/// observable product is the counter value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WhileCounterFastShape {
    pub(super) var: String,
    pub(super) initial: i64,
    pub(super) final_prebody: i64,
    pub(super) test_kind: WhileCounterTestKind,
    pub(super) uses_colon: bool,
}

fn counter_numeric_operator(operator: &str, is_until: bool) -> Option<bool> {
    if is_until {
        match operator {
            "-ge" => Some(false),
            "-gt" => Some(true),
            _ => None,
        }
    } else {
        match operator {
            "-lt" => Some(false),
            "-le" => Some(true),
            _ => None,
        }
    }
}

fn counter_plain_var_operand(operand: &str, allow_bare: bool) -> Option<String> {
    let name = if let Some(name) = operand.strip_prefix('$') {
        // A quoted `"$name"` keeps the lexer's PARAM_NAME_END_MARKER at the
        // quote boundary. The marker is transport metadata, not name text:
        // expansion drops it before the test argv is built, and the value it
        // protects is the same one scalar read this whitelist admits. Only a
        // single terminal marker is canonical; a marker anywhere else is
        // doubt and falls through the shell-name rejection below.
        name.strip_suffix(crate::executor::markers::PARAM_NAME_END_MARKER)
            .unwrap_or(name)
    } else if allow_bare {
        operand
    } else {
        return None;
    };
    if is_shell_name(name) && !name.starts_with('$') {
        Some(name.to_string())
    } else {
        None
    }
}

/// Parse a counter bound as either canonical decimal text or one plain
/// variable reference. `allow_bare` is true for arithmetic contexts
/// (`(( i < n ))`, `[[ $i -lt n ]]`), where a bare name is an arithmetic
/// variable read, and false for test/[ argv, where only `$n` expands.
fn counter_bound_operand(raw: &str, allow_bare: bool) -> Option<CounterBoundOperand> {
    let trimmed = raw.trim();
    if let Some(value) = crate::executor::arithmetic::arith_counter_canonical_decimal(trimmed) {
        return Some(CounterBoundOperand::Literal(value));
    }
    let name = if let Some(name) = trimmed.strip_prefix('$') {
        name.strip_suffix(crate::executor::markers::PARAM_NAME_END_MARKER)
            .unwrap_or(name)
    } else if allow_bare {
        trimmed
    } else {
        return None;
    };
    if is_shell_name(name) && !name.starts_with('$') {
        Some(CounterBoundOperand::Variable(name.to_string()))
    } else {
        None
    }
}

/// Strict arithmetic comparison shape: `name < bound` / `name <= bound`
/// for `while`, or their dual stop conditions `name >= bound` / `name > bound`
/// for `until`, where the bound is ASCII decimal text or one plain arithmetic
/// variable. This is a whitelist parser, not a lexer shortcut: every byte
/// outside shell-name characters, decimal digits, blanks, the comparison
/// angle and `=` rejects the shape before the split.
fn counter_parse_arith_compare(
    expression: &str,
    is_until: bool,
) -> Option<(String, bool, CounterBoundOperand)> {
    let (angle_byte, angle_char) = if is_until { (b'>', '>') } else { (b'<', '<') };
    let trimmed = expression.trim();
    if trimmed.is_empty()
        || !trimmed.bytes().all(|byte| {
            byte == angle_byte
                || matches!(
                    byte,
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b' ' | b'\t' | b'='
                )
        })
        || trimmed.bytes().filter(|byte| *byte == angle_byte).count() != 1
    {
        return None;
    }
    let (left_raw, right_with_op) = trimmed.split_once(angle_char)?;
    let (has_eq, right_raw) = if let Some(right) = right_with_op.strip_prefix('=') {
        (true, right)
    } else {
        (false, right_with_op)
    };
    if right_raw.contains([angle_char, '=']) {
        return None;
    }
    let var = left_raw.trim();
    if var.is_empty() || !is_shell_name(var) {
        return None;
    }
    let bound = counter_bound_operand(right_raw, true)?;
    // `while`: `<` -> exclusive (bound-1), `<=` -> inclusive (bound).
    // `until`: `>=` -> continues while `<` (bound-1), `>` -> continues while `<=` (bound).
    let inclusive = if is_until { !has_eq } else { has_eq };
    Some((var.to_string(), inclusive, bound))
}

/// Exactly `name++` (GNU expr.c's old-value post-increment), with optional
/// blanks around the operator. Everything else stays slow.
fn counter_parse_postinc(expression: &str, var: &str) -> bool {
    let Some(base) = expression.trim().strip_suffix("++") else {
        return false;
    };
    base.trim_end() == var
}

/// Exactly `name+1` inside an arithmetic expansion, with optional blanks.
/// Signed, octal-looking, chained and expression-valued forms are doubt.
fn counter_parse_add_one(expression: &str, var: &str) -> bool {
    let trimmed = expression.trim();
    if trimmed.matches('+').count() != 1 || trimmed.contains("++") || trimmed.contains("+=") {
        return false;
    }
    let Some((left, right)) = trimmed.split_once('+') else {
        return false;
    };
    left.trim() == var && right.trim() == "1"
}

/// Channels and wrappers whose per-command handling the fast-forwarded
/// iterations do not run. This predicate intentionally excludes the
/// payload alternatives (`arithmetic_command`, `conditional_command`, ...);
/// each shape-specific admission below allows exactly its own payload and
/// rejects the others explicitly.
fn counter_command_channels_empty(command: &CommandNode) -> bool {
    command.process_substitutions.is_empty()
        && command.extglob_patterns.is_empty()
        && command.pathname_patterns.is_empty()
        && command.redirects.is_empty()
        && command.redirect_in.is_none()
        && command.redirect_out.is_none()
        && command.append.is_none()
        && command.redirect_err.is_none()
        && command.redirect_err_append.is_none()
        && command.heredoc.is_none()
        && command.heredoc_body.is_none()
        && command.heredoc_delimiter.is_none()
        && command.heredoc_redirects.is_empty()
        && command.here_string.is_none()
        && command.here_string_carrier.is_none()
        && command.pipe.is_none()
        && !command.background
        && command.and_or.is_none()
        && !command.inverted
        && !command.subshell
        && !command.subshell_end
        && command.pipeline_command.is_none()
        && command.and_or_list.is_none()
        && command.time_command.is_none()
        && command.background_command.is_none()
        && command.inverted_command.is_none()
}

fn counter_compound_payloads_empty(command: &CommandNode) -> bool {
    command.for_command.is_none()
        && command.arithmetic_command.is_none()
        && command.if_command.is_none()
        && command.loop_command.is_none()
        && command.conditional_command.is_none()
        && command.subshell_command.is_none()
        && command.case_command.is_none()
        && command.select_command.is_none()
        && command.function_command.is_none()
        && command.brace_group.is_none()
        && command.coproc_command.is_none()
}

/// Exactly one assignment-only command `name=$((name+1))` (spacing inside
/// the arithmetic word may vary). The raw-RHS alignment check keeps
/// synthetic or carrier-bearing nodes on the slow path; quoted forms that
/// survived lexer quote removal still admit through the expanded value.
fn counter_assignment_increment(command: &CommandNode, var: &str) -> bool {
    if !(command.words.is_empty()
        && command.assignments.len() == 1
        && (command.assignment_raws.is_empty()
            || (command.assignment_raws.len() == 1
                && command.assignment_raws[0] == command.assignments[0].1))
        && command.compound_assignments.is_empty()
        && command.array_element_assignments.is_empty()
        && counter_command_channels_empty(command)
        && counter_compound_payloads_empty(command))
    {
        return false;
    }
    let (name, value) = &command.assignments[0];
    if name != var {
        return false;
    }
    let Some(inner) = value
        .strip_prefix("$((")
        .and_then(|rest| rest.strip_suffix("))"))
    else {
        return false;
    };
    counter_parse_add_one(inner, var)
}

fn counter_conditional_command_is_pure(command: &CommandNode) -> bool {
    command.conditional_command.is_some()
        && command.assignments.is_empty()
        && command.assignment_raws.is_empty()
        && command.compound_assignments.is_empty()
        && command.array_element_assignments.is_empty()
        && counter_command_channels_empty(command)
        && command.for_command.is_none()
        && command.arithmetic_command.is_none()
        && command.if_command.is_none()
        && command.loop_command.is_none()
        && command.subshell_command.is_none()
        && command.case_command.is_none()
        && command.select_command.is_none()
        && command.function_command.is_none()
        && command.brace_group.is_none()
        && command.coproc_command.is_none()
}

/// Parse one canonical counter condition command. `Some` carries the loop
/// variable, whether the test is inclusive, its canonical bound and the
/// dispatch spelling; `None` is doubt and the caller keeps the slow loop.
pub(super) fn counter_condition_shape(
    command: &CommandNode,
    is_until: bool,
) -> Option<(String, bool, CounterBoundOperand, WhileCounterTestKind)> {
    if let Some(arithmetic) = &command.arithmetic_command {
        if !crate::executor::command_prepare::arithmetic_command_is_bare(command)
            || command.conditional_command.is_some()
        {
            return None;
        }
        let (var, inclusive, bound) =
            counter_parse_arith_compare(&arithmetic.expression, is_until)?;
        return Some((var, inclusive, bound, WhileCounterTestKind::Arithmetic));
    }
    if let Some(conditional) = &command.conditional_command {
        if !counter_conditional_command_is_pure(command) {
            return None;
        }
        let args: &[String] = if conditional.args.last().map(String::as_str) == Some("]]") {
            &conditional.args[..conditional.args.len() - 1]
        } else {
            &conditional.args
        };
        let [left, operator, right] = args else {
            return None;
        };
        let inclusive = counter_numeric_operator(operator, is_until)?;
        let var = counter_plain_var_operand(left, true)?;
        let bound = counter_bound_operand(right, true)?;
        return Some((var, inclusive, bound, WhileCounterTestKind::Conditional));
    }

    let word = command.words.first().map(String::as_str)?;
    if !matches!(word, "[" | "test")
        || !crate::executor::command_execute::hot_test_command_is_fast(command)
        || !counter_compound_payloads_empty(command)
    {
        return None;
    }
    let (bracket, operands) = if word == "[" {
        if command.words.last().map(String::as_str) != Some("]") {
            return None;
        }
        (true, &command.words[1..command.words.len() - 1])
    } else {
        (false, &command.words[1..])
    };
    let [left, operator, right] = operands else {
        return None;
    };
    if command.word_metadata.len() != command.words.len()
        || command
            .word_metadata
            .iter()
            .any(|meta| !meta.process_substitutions.is_empty())
    {
        return None;
    }
    let word_is_plain_literal = |w: &str, meta: &crate::parser::WordMetadata| -> bool {
        if meta.raw == w {
            return true;
        }
        let raw = meta.raw.as_bytes();
        raw.len() == w.len() + 2
            && ((raw.first() == Some(&b'"') && raw.last() == Some(&b'"'))
                || (raw.first() == Some(&b'\'') && raw.last() == Some(&b'\'')))
            && &meta.raw[1..meta.raw.len() - 1] == w
    };
    let word_var_unquoted = |w: &str, meta: &crate::parser::WordMetadata| -> Option<bool> {
        if let Some(inner) = w.strip_suffix(crate::executor::markers::PARAM_NAME_END_MARKER) {
            let raw = meta.raw.as_bytes();
            if raw.first() == Some(&b'"')
                && raw.last() == Some(&b'"')
                && raw.len() == inner.len() + 2
                && &meta.raw[1..meta.raw.len() - 1] == inner
            {
                return Some(false);
            }
            return None;
        }
        if meta.raw == w {
            Some(true)
        } else {
            None
        }
    };
    if !word_is_plain_literal(&command.words[0], &command.word_metadata[0])
        || !word_is_plain_literal(operator, &command.word_metadata[2])
        || (bracket && !word_is_plain_literal(&command.words[4], &command.word_metadata[4]))
    {
        return None;
    }
    let inclusive = counter_numeric_operator(operator, is_until)?;
    // Unlike [[ ]]'s arithmetic operands, test/[ argv are strings: a bare
    // `i` is the letter i and fails integer conversion, so only the `$i`
    // spelling is canonical here.
    let var = counter_plain_var_operand(left, false)?;
    let left_unquoted = word_var_unquoted(left, &command.word_metadata[1])?;
    let bound = counter_bound_operand(right, false)?;
    let right_unquoted = match &bound {
        CounterBoundOperand::Literal(_) => {
            if !word_is_plain_literal(right, &command.word_metadata[3]) {
                return None;
            }
            false
        }
        CounterBoundOperand::Variable(_) => word_var_unquoted(right, &command.word_metadata[3])?,
    };
    let unquoted_var = left_unquoted || right_unquoted;
    Some((
        var,
        inclusive,
        bound,
        if bracket {
            WhileCounterTestKind::TestBracket { unquoted_var }
        } else {
            WhileCounterTestKind::TestBuiltin { unquoted_var }
        },
    ))
}

/// Body whitelist: any number of bare `:` commands plus EXACTLY one net
/// +1 write to the counter, either `((name++))` or `name=$((name+1))`.
/// The final iteration is executed by the slow loop, so command ordering,
/// final status, `_` and line stamps need no replication here; intermediate
/// iterations differ only in the deterministic counter value.
pub(super) fn counter_body_shape(body: &[CommandNode], var: &str) -> Option<bool> {
    let mut increments = 0usize;
    let mut uses_colon = false;
    for command in body {
        if crate::executor::command_prepare::bare_colon_command_is_fast(command)
            && counter_compound_payloads_empty(command)
        {
            uses_colon = true;
            continue;
        }
        if let Some(arithmetic) = &command.arithmetic_command {
            if !crate::executor::command_prepare::arithmetic_command_is_bare(command)
                || command.conditional_command.is_some()
                || !counter_parse_postinc(&arithmetic.expression, var)
            {
                return None;
            }
            increments += 1;
            continue;
        }
        if counter_assignment_increment(command, var) {
            increments += 1;
            continue;
        }
        return None;
    }
    (increments == 1).then_some(uses_colon)
}
