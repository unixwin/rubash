//! Conditional/test expression evaluation for the executor.
//!
//! Handles `[[ ... ]]` compound commands and the `test` / `[` builtins,
//! including pattern matching, regex matching, file tests, and numeric
//! comparisons.

use std::collections::BTreeMap;

use super::{
    is_marked_var, is_shell_name_char, is_shell_name_start, mark_env_name,
    parse_helpers::decode_ansi_c_escapes, ExecuteError, Executor, ARRAY_VARS, NAMEREF_VARS,
};
use crate::executor::arithmetic::{
    assoc_skip_substitution, assoc_subscript_end, eval_mutable_arith_value_with_random_flags,
};
use crate::executor::arrays::{format_indexed_array_storage, sync_typed_indexed_array};
use crate::parser::QuoteKind;

mod args;
mod extglob;
pub(crate) mod pattern;
mod regex;

use args::{
    conditional_effective_len, conditional_logical_index, conditional_outer_parentheses,
    conditional_pattern_or_string_matches, conditional_regex_operands, is_conditional_file_binary,
    is_conditional_file_unary, is_conditional_numeric_op, needs_extglob_reassembly,
    reassemble_extglob_args, restore_numeric_decimal_regex_escapes,
};

pub(super) use args::simple_grep_pattern_matches;
pub(crate) use extglob::extglob_case_pattern_matches;
#[allow(unused_imports)]
pub(in crate::executor) use extglob::extglob_case_pattern_matches_nocase;
pub(in crate::executor) use extglob::extglob_case_pattern_matches_nocase_with_word_chars;
pub(crate) use extglob::extglob_case_pattern_matches_with_word_chars;
pub(in crate::executor) use extglob::literal_extglob_widths;
use regex::*;

thread_local! {
    static CONDITIONAL_ARG_RAWS: std::cell::RefCell<Vec<Vec<(String, String)>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

struct ConditionalArgRawsGuard;

impl ConditionalArgRawsGuard {
    fn push(entries: Vec<(String, String)>) -> Self {
        CONDITIONAL_ARG_RAWS.with(|stack| stack.borrow_mut().push(entries));
        Self
    }
}

impl Drop for ConditionalArgRawsGuard {
    fn drop(&mut self) {
        CONDITIONAL_ARG_RAWS.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

impl Executor {
    fn conditional_arg_raw(&self, word: &str) -> Option<String> {
        CONDITIONAL_ARG_RAWS.with(|stack| {
            stack.borrow().last().and_then(|entries| {
                entries
                    .iter()
                    .find(|(arg, _)| arg == word)
                    .map(|(_, raw)| raw.clone())
            })
        })
    }
}
pub(in crate::executor) use pattern::{
    case_bracket_expression_matches_with_case, case_pattern_matches, case_pattern_matches_nocase,
    case_pattern_matches_nocase_with_word_chars, case_pattern_matches_with_word_chars,
};

pub(crate) fn shell_pattern_matches(pattern: &str, word: &str) -> bool {
    case_pattern_matches(pattern, word)
}

impl Executor {
    pub(super) fn execute_conditional_command(
        &mut self,
        command: &crate::parser::ConditionalCommand,
    ) -> i32 {
        let numeric = match command.args.as_slice() {
            [left, op, right, end] if end == "]]" && is_conditional_numeric_op(op) => {
                Some((left, op, right))
            }
            [left, op, right] if is_conditional_numeric_op(op) => Some((left, op, right)),
            _ => None,
        };
        if let Some((left, op, right)) = numeric {
            if let Some(status) = self.try_fast_numeric_status(left, op, right) {
                return status;
            }
        }
        let has_procsubs = command
            .arg_metadata
            .iter()
            .any(|metadata| !metadata.process_substitutions.is_empty());
        if !has_procsubs
            && !self.xtrace_enabled()
            && self.conditional_procsub_span_targets.is_empty()
            && self.conditional_expansion_error_status.get().is_none()
            && !self.conditional_expansion_fatal.get()
        {
            if let Some(status) = self.try_fast_plain_conditional_command(command) {
                return status;
            }
        }
        // rubash#1915: publish the procsub spans the parser recorded
        // for this conditional's operands so the nounset scan points
        // below mask exactly those spans before judging a word (see
        // Executor::conditional_procsub_span_targets). Save/restore:
        // a conditional evaluated inside an operand's command
        // substitution on this same executor (eval/source frames)
        // nests inside the outer conditional's table.
        let span_targets: Vec<(String, Vec<String>)> = if has_procsubs {
            command
                .args
                .iter()
                .zip(&command.arg_metadata)
                .filter_map(|(arg, metadata)| {
                    if metadata.process_substitutions.is_empty() {
                        None
                    } else {
                        Some((
                            arg.clone(),
                            metadata
                                .process_substitutions
                                .iter()
                                .map(|substitution| substitution.target.clone())
                                .collect(),
                        ))
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let raw_entries: Vec<(String, String)> = command
            .args
            .iter()
            .zip(&command.arg_metadata)
            .filter(|&(_arg, metadata)| !metadata.raw.is_empty())
            .map(|(arg, metadata)| (arg.clone(), metadata.raw.clone()))
            .collect();
        let _raw_guard = ConditionalArgRawsGuard::push(raw_entries);
        let saved_span_targets =
            std::mem::replace(&mut self.conditional_procsub_span_targets, span_targets);
        let status = if let Some(status) =
            self.conditional_status_with_metadata(&command.args, &command.arg_metadata)
        {
            status
        } else {
            self.execute_conditional(&command.args)
        };
        self.conditional_procsub_span_targets = saved_span_targets;
        status
    }

    /// Zero-allocation resolver for a plain ASCII literal or a plain set
    /// scalar `$NAME` (or `"$NAME"` carrying a single trailing
    /// `PARAM_NAME_END_MARKER`) inside `[[ ... ]]`. Returns `None` for any
    /// dynamic, array, associative, nameref, declared-unset, unset,
    /// control-bearing, or complex word so the full conditional evaluator
    /// handles it unchanged.
    fn cond_fast_plain_word<'a>(&'a self, word: &'a str) -> Option<&'a str> {
        if word.is_empty() {
            return Some("");
        }
        if let Some(rest) = word.strip_prefix('$') {
            let name = rest
                .strip_suffix(crate::executor::markers::PARAM_NAME_END_MARKER)
                .unwrap_or(rest);
            let bytes = name.as_bytes();
            if bytes.is_empty()
                || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
                || !bytes[1..]
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
            {
                return None;
            }
            if matches!(
                name,
                "SECONDS"
                    | "EPOCHSECONDS"
                    | "EPOCHREALTIME"
                    | "BASH_MONOSECONDS"
                    | "RANDOM"
                    | "SRANDOM"
                    | "BASHPID"
                    | "BASH_SUBSHELL"
                    | "BASH_ARGV0"
                    | "FUNCNAME"
                    | "BASH_SOURCE"
                    | "GROUPS"
                    | "LINENO"
                    | "BASH_COMMAND"
                    | "SHELLOPTS"
                    | "BASHOPTS"
                    | "PIPESTATUS"
                    | "HISTCMD"
                    | "BASH_LINENO"
                    | "BASH_ARGC"
                    | "BASH_ARGV"
                    | "BASH_REMATCH"
                    | "DIRSTACK"
                    | "UID"
                    | "EUID"
                    | "PPID"
                    | "SHLVL"
                    | "PWD"
                    | "OLDPWD"
                    | "IFS"
                    | "OPTIND"
                    | "OPTARG"
            ) {
                return None;
            }
            let env = &self.shell_state.env_vars;
            let attrs = env.attr_of(name);
            if attrs.nameref || attrs.array || attrs.assoc || attrs.declared_unset {
                return None;
            }
            let value = env.get(name)?;
            if value.bytes().all(|b| (0x20..0x7f).contains(&b)) {
                return Some(value);
            }
            return None;
        }
        if word.bytes().all(|b| {
            (0x20..0x7f).contains(&b) && !matches!(b, b'$' | b'`' | b'\\' | b'~' | b'\'' | b'"')
        }) {
            return Some(word);
        }
        None
    }

    /// Zero-allocation fast path for simple leaf `[[ -n w ]]`, `[[ -z w ]]`,
    /// and unquoted `[[ lhs ==/=/!= rhs ]]` when operands are plain ASCII
    /// literals or plain set scalar `$NAME` variables, skipping `raw_entries`
    /// cloning, `CONDITIONAL_ARG_RAWS` push/pop, and multi-pass scans.
    fn try_fast_plain_conditional_command(
        &self,
        command: &crate::parser::ConditionalCommand,
    ) -> Option<i32> {
        let args = command.args.as_slice();
        let trimmed = match args.last().map(String::as_str) {
            Some("]]") => &args[..args.len() - 1],
            _ => args,
        };
        match trimmed {
            [op, operand] if op == "-n" || op == "-z" => {
                let value = self.cond_fast_plain_word(operand)?;
                let is_empty = value.is_empty();
                Some(if op == "-n" {
                    i32::from(is_empty)
                } else {
                    i32::from(!is_empty)
                })
            }
            [left, op, right] if matches!(op.as_str(), "=" | "==" | "!=") && left != "!" => {
                let rhs_unquoted = command.arg_metadata.get(2).is_none_or(|m| {
                    !m.raw.contains('\'') && !m.raw.contains('"') && !m.raw.contains('\\')
                });
                if !rhs_unquoted {
                    return None;
                }
                let lval = self.cond_fast_plain_word(left)?;
                let rval = self.cond_fast_plain_word(right)?;
                let extglob =
                    crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extglob")
                        || contains_extglob_pattern(rval);
                if extglob {
                    return None;
                }
                let nocasematch = crate::builtins::shopt::option_enabled(
                    &self.shell_state.env_vars,
                    "nocasematch",
                );
                let matched = conditional_pattern_or_string_matches(lval, rval, nocasematch);
                Some(if op == "!=" {
                    i32::from(matched)
                } else {
                    i32::from(!matched)
                })
            }
            _ => None,
        }
    }

    /// rubash#3382: consume a fatal arithmetic evalerror latched while
    /// expanding this `[[ ]]` command's operands, and arm the DISCARD
    /// class for the list loop. Returns true when a fatal record was
    /// consumed. GNU has no cross-command error state at all: expr.c's
    /// evalerror jumps DISCARD for the CURRENT command only, so the
    /// `[[ ]]` command itself must own the failure — the flags may
    /// not survive into the next command (where `abort_on_expansion_errors`
    /// would discard an innocent command instead). Nounset is excluded:
    /// it has its own FORCE_EOF path (`[[ $((b)) = x ]]` under `set -u`
    /// aborts the script, and the next command's abort check is what
    /// fires it today). Nonfatal arith errors (e.g. a ternary
    /// assignment error) do not fire this check — they print and the
    /// command continues with status 1.
    pub(super) fn take_conditional_arith_evalerror(&mut self) -> bool {
        if self.shell_state.arithmetic_expansion_error.get()
            && self.shell_state.arithmetic_fatal_error.get()
            && !self.shell_state.arithmetic_nounset_error.get()
        {
            self.shell_state.arithmetic_expansion_error.set(false);
            self.shell_state.arithmetic_fatal_error.set(false);
            // A nonfatal flag latched by this command's operands
            // belongs to this command too; leaving it standing would
            // let the next command's funnel misread it as its own.
            self.shell_state.arithmetic_nonfatal_error.set(false);
            // rubash#1518: the arithmetic evalerror class — the
            // reader's errexit promotion skips it, so the DISCARD
            // does not exit the script under `set -e`.
            self.evalerror_arith_pending.set(true);
            true
        } else {
            false
        }
    }

    /// rubash#1915: mask the process-substitution spans the parser
    /// recorded for THIS conditional word out of the text a `[[ ]]`
    /// nounset scan is about to judge. The lookup is by the word's
    /// exact operand text, and the spans come from that word's own
    /// parse record: a `<(...)`-shaped string inside a quoted sibling
    /// operand was never recorded for it, so its `$` remains a live
    /// parent reference and the scan still reports it. Words with no
    /// recorded span (including derived strings the evaluator builds)
    /// scan exactly as before.
    fn mask_conditional_procsub_spans<'a>(&self, word: &'a str) -> std::borrow::Cow<'a, str> {
        let Some((_, targets)) = self
            .conditional_procsub_span_targets
            .iter()
            .find(|(arg, _)| arg == word)
        else {
            return std::borrow::Cow::Borrowed(word);
        };
        Self::mask_recorded_span_targets(word, targets.iter().map(String::as_str))
    }

    pub(super) fn execute_conditional(&mut self, args: &[String]) -> i32 {
        // TODO(parse.y/execute_cmd.c/test.c): Bash `[[` is a compound command
        // with its own parser, operators, pattern matching, and short-circuit
        // logic. Keep extending this bridge with test.c-compatible primitives.
        // Reassembly only fires when a word ending in an extglob operator is
        // followed by a bare `(` token; when no such pair exists the whole-Vec
        // clone is a pure copy, so borrow the original slice instead.
        let reassembled;
        let args = if needs_extglob_reassembly(args) {
            reassembled = reassemble_extglob_args(args);
            reassembled.as_slice()
        } else {
            args
        };
        if let Some(inner) = conditional_outer_parentheses(args) {
            return self.execute_conditional(inner);
        }

        if let Some(index) = conditional_logical_index(args, "||") {
            let left = self.execute_conditional(&args[..index]);
            return if left == 0 {
                0
            } else {
                self.execute_conditional(&args[index + 1..])
            };
        }
        if let Some(index) = conditional_logical_index(args, "&&") {
            let left = self.execute_conditional(&args[..index]);
            return if left == 0 {
                self.execute_conditional(&args[index + 1..])
            } else {
                // GNU execute_cmd.c:3997-4001 (COND_AND): a non-zero
                // left result — including an error code such as the
                // rc 2 a `-t` operand raises (test.c:106
                // TEST_ERREXIT_STATUS) — propagates verbatim; only a
                // success evaluates the right side.
                left
            };
        }

        if let Some((left, right)) = conditional_regex_operands(args) {
            return self.conditional_regex_match_status(left, &right);
        }

        match args {
            // GNU parse.y:5123-5124 cond_term: `!` XORs CMD_INVERT_RETURN
            // onto the following term — `[[ ! -n "" ]]` traces `! -n ''`.
            // A `!` in front of `( ... )` inverts the group node instead,
            // so the inner leaf terms trace without `!`.
            [not, rest @ ..] if not == "!" => {
                if conditional_outer_parentheses(rest).is_none() {
                    let saved = self
                        .conditional_invert_pending
                        .replace(!self.conditional_invert_pending.get());
                    let status = self.execute_conditional(rest);
                    self.conditional_invert_pending.set(saved);
                    i32::from(status == 0)
                } else {
                    i32::from(self.execute_conditional(rest) == 0)
                }
            }
            // GNU cond.c `[[ -v name[sub] ]]` -> test.c's -v machinery: the
            // subscript of the already-expanded operand is evaluated under
            // no-expand rules; a surviving $name/$(...) is "operand
            // expected" and the evalerror discards the rest of the command
            // list (rewrite_conditional_v_operand raises it).
            [op, operand, end] if op == "-v" && end == "]]" => {
                // GNU cond_expand_word(op, 3) keeps the subscript text —
                // the operand as written is the right trace rendering.
                self.xtrace_conditional_term("-v", operand, None);
                match self.conditional_dash_v(operand, None) {
                    Ok(set) => i32::from(!set),
                    Err(()) => 1,
                }
            }
            [op, operand] if op == "-v" => {
                self.xtrace_conditional_term("-v", operand, None);
                match self.conditional_dash_v(operand, None) {
                    Ok(set) => i32::from(!set),
                    Err(()) => 1,
                }
            }
            [op, operand, end] if op == "-R" && end == "]]" => {
                let name = self.expand_conditional_word(operand);
                self.xtrace_conditional_term("-R", &name, None);
                i32::from(!is_marked_var(
                    &self.shell_state.env_vars,
                    NAMEREF_VARS,
                    &name,
                ))
            }
            [op, operand] if op == "-R" => {
                let name = self.expand_conditional_word(operand);
                self.xtrace_conditional_term("-R", &name, None);
                i32::from(!is_marked_var(
                    &self.shell_state.env_vars,
                    NAMEREF_VARS,
                    &name,
                ))
            }
            [op, operand, end] if op == "-o" && end == "]]" => {
                i32::from(!self.conditional_shell_option_unary(operand))
            }
            [op, operand] if op == "-o" => i32::from(!self.conditional_shell_option_unary(operand)),
            [op, operand, end] if matches!(op.as_str(), "-n" | "-z") && end == "]]" => {
                i32::from(!self.conditional_string_unary(op, operand))
            }
            [op, operand] if matches!(op.as_str(), "-n" | "-z") => {
                i32::from(!self.conditional_string_unary(op, operand))
            }
            // `[[ x ]]` is `[[ -n x ]]` (parse.y:5174-5178 synthesizes the
            // -n node), so the trace prints `-n <arg>`.
            [operand, end] if end == "]]" => {
                let value = self.expand_conditional_word(operand);
                self.xtrace_conditional_term("-n", &value, None);
                i32::from(value.is_empty())
            }
            [operand] => {
                let value = self.expand_conditional_word(operand);
                self.xtrace_conditional_term("-n", &value, None);
                i32::from(value.is_empty())
            }
            // GNU xtrace runs between cond_expand_word and cond_test
            // (execute_cmd.c:4024): `+ [[ -t X ]]` precedes the
            // `X: integer expected` diagnostic. Expand once, trace, then
            // validate and dispatch on the already-expanded operand.
            [op, operand, end] if op == "-t" && end == "]]" => {
                let w = self.expand_conditional_word(operand);
                self.xtrace_conditional_term(op, &w, None);
                if crate::builtins::test::valid_number(&w).is_none() {
                    self.report_conditional_error(&format!("{}: integer expected", w));
                    return 2;
                }
                let args = vec![op.to_string(), w];
                self.sync_fd_terminal_marks(None);
                i32::from(
                    !(crate::builtins::test::execute(
                        &args,
                        false,
                        &self.shell_state.env_vars,
                        self.shell_state.positional_len(),
                    )
                    .unwrap_or(1)
                        == 0),
                )
            }
            [op, operand] if op == "-t" => {
                let w = self.expand_conditional_word(operand);
                self.xtrace_conditional_term(op, &w, None);
                if crate::builtins::test::valid_number(&w).is_none() {
                    self.report_conditional_error(&format!("{}: integer expected", w));
                    return 2;
                }
                let args = vec![op.to_string(), w];
                self.sync_fd_terminal_marks(None);
                i32::from(
                    !(crate::builtins::test::execute(
                        &args,
                        false,
                        &self.shell_state.env_vars,
                        self.shell_state.positional_len(),
                    )
                    .unwrap_or(1)
                        == 0),
                )
            }
            [op, operand, end] if is_conditional_file_unary(op) && end == "]]" => {
                i32::from(!self.conditional_file_unary(op, operand))
            }
            [op, operand] if is_conditional_file_unary(op) => {
                i32::from(!self.conditional_file_unary(op, operand))
            }
            [left, op, right, end]
                if matches!(op.as_str(), "=" | "==" | "!=" | "=~" | "<" | ">") && end == "]]" =>
            {
                if op == "=~" {
                    return self.conditional_regex_match_status(left, right);
                }
                i32::from(!self.conditional_string_binary(left, op, right))
            }
            [left, op, right] if matches!(op.as_str(), "=" | "==" | "!=" | "=~" | "<" | ">") => {
                if op == "=~" {
                    return self.conditional_regex_match_status(left, right);
                }
                i32::from(!self.conditional_string_binary(left, op, right))
            }
            [left, op, right, end] if is_conditional_numeric_op(op) && end == "]]" => {
                self.conditional_numeric_binary_status(left, op, right)
            }
            [left, op, right] if is_conditional_numeric_op(op) => {
                self.conditional_numeric_binary_status(left, op, right)
            }
            [left, op, right, end] if is_conditional_file_binary(op) && end == "]]" => {
                i32::from(!self.conditional_file_binary(left, op, right))
            }
            [left, op, right] if is_conditional_file_binary(op) => {
                i32::from(!self.conditional_file_binary(left, op, right))
            }
            _ => 1,
        }
    }

    /// GNU cond.c cond_expand_word -> expand_word: the operand reaches the
    /// test with quote removal complete — a quoted-empty alternate
    /// expansion (`[[ -n ${a[@]+"${a[2]+x}"} ]]`, rubash#315) is the empty
    /// string, not the argv splitter's QUOTED_NULL_MARKER carrier. Strip
    /// the in-band carrier the way remove_quoted_nulls drops CTLNUL at
    /// dequote (subst.c:4795+); no [[ ]] context consumes the field-
    /// splitting semantics it encodes.
    /// rubash#1932: materialize the recorded process-substitution
    /// spans of a `[[ ]]` operand into `/dev/fd/N` words, the way GNU
    /// cond_expand_word -> expand_word realizes every operand
    /// (subst.c process_substitute runs the body and the word becomes
    /// the fd path) — not only the whole-operand file-test forms
    /// `conditional_process_substitution_unary` covers. A span in a
    /// string operand (`[[ <(cmd) =~ fd ]]`, `[[ -n <(cmd) ]]`, an
    /// embedded `a<(cmd)`) must run its body and splice the fd word
    /// before the comparison ever sees the operand. Only spans the
    /// parser recorded for THIS word materialize (the same table the
    /// nounset mask consults), so a quoted `"<(cmd)"` operand stays
    /// literal text. The fd words and output carriers register in the
    /// same command-scoped stores the unary path uses; the
    /// conditional wrapper drains both.
    fn materialize_conditional_procsub_spans(&mut self, word: &str) -> String {
        if !word.contains("<(") && !word.contains(">(") {
            return word.to_string();
        }
        let Some((_, targets)) = self
            .conditional_procsub_span_targets
            .iter()
            .find(|(arg, _)| arg == word)
        else {
            return word.to_string();
        };
        let targets: Vec<String> = targets.clone();
        if targets.is_empty() {
            return word.to_string();
        }
        let substitutions = crate::parser::WordMetadata::new(0, word.to_string(), word.to_string())
            .process_substitutions;
        let mut materialized = word.to_string();
        let mut cursor = 0usize;
        for substitution in substitutions {
            if !targets.contains(&substitution.target) {
                continue;
            }
            let search_from = cursor.min(materialized.len());
            let Some(start) = materialized[search_from..]
                .find(&substitution.target)
                .map(|offset| offset + search_from)
            else {
                continue;
            };
            let end = start + substitution.target.len();
            let word_form = if substitution.output {
                let Ok(path) = self.empty_process_substitution_temp() else {
                    continue;
                };
                let form = self.process_substitution_output_fd_word(&path);
                let line = self
                    .shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_LINE")
                    .and_then(|value| value.parse::<usize>().ok())
                    .filter(|value| *value > 0);
                self.conditional_output_procsubs
                    .push((path, substitution.source.clone(), line));
                form
            } else if let Some(form) =
                self.process_substitution_child_fd_word(&substitution.source, None)
            {
                form
            } else if let Some(output) =
                self.process_substitution_output_bytes(&substitution.source)
            {
                self.process_substitution_fd_word(&output)
            } else {
                continue;
            };
            materialized.replace_range(start..end, &word_form);
            cursor = start + word_form.len();
        }
        materialized
    }

    fn expand_conditional_word(&mut self, word: &str) -> String {
        // rubash#3605: GNU raises comsub_ignore_return around a flagged
        // `[[ ]]`'s operand expansion (execute_cmd.c:4012, :4060,
        // :4067 — `ignore` = the cond node's CMD_IGNORE_RETURN), so a
        // `$( )` inside an exempt conditional stamps CMD_IGNORE_RETURN
        // on its body commands (builtins/evalstring.c:496).
        if self.suppress_errexit > 0 {
            self.comsub_ignore_return += 1;
        }
        let result = self.expand_conditional_word_inner(word);
        if self.comsub_ignore_return > 0 {
            self.comsub_ignore_return -= 1;
        }
        result
    }

    /// Expand one cooked double-quoted segment from `quote_aware_glob_rhs` or
    /// `regex_rhs_marked_chars` with `STORAGE_WORD_PREFIX` provenance so
    /// `${...}` and `$*`/`$@` inside mixed-quoted RHS patterns retain
    /// `DoubleQuoted` semantics (subst.c:3040-3056, subst.c:4489).
    fn expand_conditional_double_quoted_segment(&mut self, cooked: &str) -> String {
        if cooked.starts_with(crate::executor::markers::STORAGE_WORD_PREFIX)
            || cooked.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
        {
            return self.expand_conditional_word(cooked);
        }
        let marked = format!(
            "{}{cooked}",
            crate::executor::markers::STORAGE_WORD_PREFIX_STR
        );
        let expanded = self.expand_conditional_word(&marked);
        crate::executor::markers::strip_ifs_glue(&expanded)
    }

    /// True when `raw` consists solely of adjacent double-quoted spans
    /// (`"..."`, `"..." "..."`), so every expansion site in the word is
    /// a quoted site. Quotes inside a `$(...)`/`${...}`/backtick unit
    /// belong to the unit's own grammar and are skipped as units
    /// (parse.y parse_matched_pair). Anything else — an unquoted byte,
    /// a single-quoted span, an unterminated span — declines.
    fn raw_is_fully_double_quoted(raw: &str) -> bool {
        let chars: Vec<char> = raw.chars().collect();
        let mut index = 0usize;
        let mut spans = 0usize;
        while index < chars.len() {
            if chars[index] != '"' {
                return false;
            }
            spans += 1;
            index += 1;
            let mut closed = false;
            while index < chars.len() {
                match chars[index] {
                    '\\' => index += 2,
                    '"' => {
                        index += 1;
                        closed = true;
                        break;
                    }
                    '`' => {
                        index += 1;
                        while index < chars.len() && chars[index] != '`' {
                            if chars[index] == '\\' {
                                index += 1;
                            }
                            index += 1;
                        }
                        index += 1;
                    }
                    '$' if chars.get(index + 1) == Some(&'(') => {
                        index = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                            .unwrap_or(chars.len());
                    }
                    '$' if chars.get(index + 1) == Some(&'{') => {
                        let rest: String = chars[index + 2..].iter().collect();
                        match super::parameter_ops::matching_parameter_brace(&rest) {
                            Some(end_byte) => {
                                index += 2 + rest[..=end_byte].chars().count();
                            }
                            None => return false,
                        }
                    }
                    _ => index += 1,
                }
            }
            if !closed {
                return false;
            }
        }
        spans > 0
    }

    fn expand_conditional_word_inner(&mut self, word: &str) -> String {
        // rubash#1422: an earlier operand already hit the DISCARD-class
        // error below; GNU abandons the conditional at the first bad
        // word, so later operands are never expanded at all.
        if self.conditional_expansion_error_status.get().is_some() {
            return String::new();
        }
        let raw_for_arg = self.conditional_arg_raw(word);
        let masked_raw_for_scan = raw_for_arg.as_deref().map(|raw| {
            let targets = self
                .conditional_procsub_span_targets
                .iter()
                .filter(|(target_word, _)| target_word == word)
                .flat_map(|(_, targets)| targets.iter().map(String::as_str));
            Self::mask_recorded_span_targets_preserving_len(raw, targets).into_owned()
        });
        // rubash#1932: realize the operand's recorded procsub spans
        // first — the nounset scan below then judges the fd words (no
        // span text remains to mask), and the expansion consumes the
        // same realized text GNU compares.
        let materialized = self.materialize_conditional_procsub_spans(word);
        let word = materialized.as_str();
        // GNU cond.c cond_expand_word -> expand_word: a nounset unbound
        // variable (or another FATAL expansion error) in a [[ ]]
        // operand raises FORCE_EOF, exactly as in a simple command's
        // words (rubash#1130). Expansion happens per term, so
        // short-circuited branches never reach this scan. The evaluator
        // returns only i32, so record the fatal for
        // execute_conditional_command_with_redirects to unwind.
        if !self.conditional_expansion_fatal.get() {
            // rubash#1915: the scan judges the parent word, never a
            // recorded procsub body — mask this word's recorded spans
            // (the expansion below still consumes the original word).
            let masked = self.mask_conditional_procsub_spans(word);
            if let Some((name, message, status)) = self
                .parameter_expansion_error_in_word_isolated_with_raw(
                    &masked,
                    masked_raw_for_scan.as_deref(),
                )
            {
                if status == 1 {
                    // GNU subst.c: a non-fatal word-expansion error
                    // (substring expression < 0, bad substitution) is
                    // an expand_wdesc_error -> DISCARD inside [[ ]]
                    // too: print the diagnostic, fail the conditional,
                    // and abandon the rest of the current command
                    // list, exactly as the simple-command path does
                    // (rubash#1422). Record the status; the unwind
                    // happens in
                    // execute_conditional_command_with_redirects.
                    let line = format!("{}{}: {}\n", self.diagnostic_prefix(), name, message);
                    self.write_diagnostic_fd2(line.as_bytes());
                    self.exit_code = status;
                    // rubash#439: expansion error, not a failed command.
                    self.command_expansion_failed.set(true);
                    self.conditional_expansion_error_status.set(Some(status));
                    return String::new();
                }
                if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                    let line = format!("{}{}: {}\n", self.diagnostic_prefix(), name, message);
                    self.write_diagnostic_fd2(line.as_bytes());
                    self.exit_code = if self.expansion_error_is_interactive_discard() {
                        self.note_unit_expansion_error_discard();
                        1
                    } else {
                        self.expansion_fatal_status()
                    };
                    // rubash#1201: park the fatal status — the conditional
                    // wrapper overwrites exit_code with the predicate result
                    // (0 for `-z` of the failed expansion) before it reads
                    // the fatal flag, which lost the status entirely.
                    self.conditional_fatal_status.set(Some(self.exit_code));
                    // rubash#439: expansion error, not a failed command.
                    self.command_expansion_failed.set(true);
                    self.conditional_expansion_fatal.set(true);
                    return String::new();
                }
            }
        }
        // A conditional word is a comparison VALUE: drop the
        // ANSI_C_IFS_GUARD pairs (decoded `$'...'` blanks) so both
        // operands compare as their real text (rubash#379).
        // E400-aware: user U+E401 data (E400 E401) must survive.
        // rubash#4273 / rubash#4276: GNU cond_expand_word (subst.c:4077-4126)
        // runs every `[[ ]]` operand with `expand_no_split_dollar_star = 1`
        // and `W_NOSPLIT2`, and keeps per-span quoting across the word.
        // - Fully double-quoted operands restore `STORAGE_WORD_PREFIX`
        //   (rubash#3084 / #4273) so whole-word `${...}` takes `DoubleQuoted`.
        // - Mixed-quoted operands mark quoted expansion sites with
        //   `QUOTED_EXPANSION_SITE` (via `mark_quoted_ifs_from_raw_checked`
        //   with `ifs = ""` so no spurious `IFS_GLUE` is injected), keeping
        //   unquoted spans unquoted (e.g. `a"${x:-$*}"b` vs `a${x:-$*}b`).
        // - Both paths run under `with_no_split_dollar_star` (subst.c:4087),
        //   so bare `$*`/`$@` in mixed-quoted and unquoted operands follow GNU
        //   `cond_expand_word` instead of splitting or emitting U+E31C.
        let marked_word;
        let (word, marked) = if !word.starts_with(crate::executor::markers::STORAGE_WORD_PREFIX)
            && !word.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
        {
            if raw_for_arg
                .as_deref()
                .is_some_and(Self::raw_is_fully_double_quoted)
            {
                marked_word = format!(
                    "{}{word}",
                    crate::executor::markers::STORAGE_WORD_PREFIX_STR
                );
                (marked_word.as_str(), true)
            } else if let Some(raw) = raw_for_arg
                .as_deref()
                .filter(|raw| raw.contains('"') || raw.contains('\''))
                .filter(|_| {
                    !crate::executor::markers::contains_bare_sentinel(
                        word,
                        crate::executor::markers::IFS_GLUE,
                    )
                })
            {
                let (site_marked, ok) = super::command_prepare::mark_quoted_ifs_from_raw_checked(
                    raw,
                    word,
                    "",
                    self.posix_mode_enabled(),
                );
                if ok && site_marked != word {
                    marked_word = site_marked;
                    (marked_word.as_str(), true)
                } else {
                    (word, false)
                }
            } else {
                (word, false)
            }
        } else {
            (word, false)
        };
        let expanded =
            crate::executor::expand_braced_replacement::with_no_split_dollar_star(|| {
                if let Some(ref raw_text) = raw_for_arg {
                    crate::executor::expand_word::with_pending_diagnostic_raw(
                        raw_text,
                        false,
                        || self.expand_word_mut(word),
                    )
                } else {
                    self.expand_word_mut(word)
                }
            });
        // rubash#4277: the STORAGE route claims the word before
        // expand_assignment_word, so a fully-quoted assignment-shaped
        // operand ("k0=v0" -> cooked `k0=\x1cv0`, the lexer's
        // QUOTED_WORD_VALUE_PREFIX) keeps the \x1c IFS_GLUE in the
        // comparison value: [[ "k0=v0" =~ ^k0=(v[0-9]+)$ ]] failed to
        // match and issue2827's flood re-check (`last`) came back "miss"
        // (CI census). A conditional word is a comparison VALUE with no
        // field-split consumer downstream, so drop the glue for marked
        // words (markers::strip_ifs_glue: a bare \x1c is always protocol,
        // never user data). Site-marked words need it too: the walkers
        // glue the IFS characters of each quoted site's result. Unmarked
        // words keep the old path: their glue was already consumed by
        // expand_assignment_word.
        let expanded = if marked {
            crate::executor::markers::strip_ifs_glue(&expanded)
        } else {
            expanded
        };
        crate::executor::markers::strip_ansi_c_ifs_guard(
            // E002 / E31C are registry-zone: typed `$'\uE002'` / `$'\uE31C'`
            // arrive E400-escaped and are user data — strip only BARE
            // carriers (rubash#840, rubash#4276).
            &crate::executor::markers::restore_bare_sentinels(
                &expanded,
                &[
                    (crate::executor::embedded_mutations::QUOTED_NULL_MARKER, ""),
                    (crate::executor::markers::SPLIT_ON_SPACES_SENTINEL, ""),
                ],
            ),
        )
    }

    fn conditional_status_with_metadata(
        &mut self,
        args: &[String],
        metadata: &[crate::parser::WordMetadata],
    ) -> Option<i32> {
        if args.len() != metadata.len() {
            return None;
        }

        // Bash rejects an empty conditional (`[[ ]]`) and a conditional that
        // starts with `)` (`[[ ) ]]`) as syntax errors. Rubash has no parser
        // error channel yet, so evaluate them as false instead of letting
        // the fallback treat them as a truthy word.
        if args.is_empty() || args[0] == ")" || (args.len() == 1 && args[0] == "]]") {
            return Some(1);
        }

        if conditional_outer_parentheses(args).is_some() {
            let end = conditional_effective_len(args);
            return self.conditional_status_with_metadata(&args[1..end - 1], &metadata[1..end - 1]);
        }

        if let Some(index) = conditional_logical_index(args, "||") {
            let left = self
                .conditional_status_with_metadata(&args[..index], &metadata[..index])
                .unwrap_or_else(|| self.execute_conditional(&args[..index]));
            return Some(if left == 0 {
                0
            } else {
                self.conditional_status_with_metadata(&args[index + 1..], &metadata[index + 1..])
                    .unwrap_or_else(|| self.execute_conditional(&args[index + 1..]))
            });
        }

        if let Some(index) = conditional_logical_index(args, "&&") {
            let left = self
                .conditional_status_with_metadata(&args[..index], &metadata[..index])
                .unwrap_or_else(|| self.execute_conditional(&args[..index]));
            return Some(if left == 0 {
                self.conditional_status_with_metadata(&args[index + 1..], &metadata[index + 1..])
                    .unwrap_or_else(|| self.execute_conditional(&args[index + 1..]))
            } else {
                // Same GNU COND_AND rule as execute_conditional
                // (execute_cmd.c:3997-4001): propagate the left
                // result verbatim, error codes included.
                left
            });
        }

        if let [not, rest @ ..] = args {
            // GNU parse.y:3168-3181 CHECK_FOR_RESERVED_WORD recognizes
            // the negation word from the RAW token text: a quoted `'!'`
            // (raw != "!") is an ordinary WORD operand, never BANG
            // (rubash#1706). Only the bare spelling negates.
            if not == "!" && metadata.first().is_some_and(|entry| entry.raw == "!") {
                // Same invert-pending bookkeeping as execute_conditional:
                // `!` marks the next leaf term unless it negates a
                // parenthesized group (GNU parse.y CMD_INVERT_RETURN).
                let saved = if conditional_outer_parentheses(rest).is_none() {
                    Some(
                        self.conditional_invert_pending
                            .replace(!self.conditional_invert_pending.get()),
                    )
                } else {
                    None
                };
                let status = self
                    .conditional_status_with_metadata(rest, &metadata[1..])
                    .unwrap_or_else(|| self.execute_conditional(rest));
                if let Some(saved) = saved {
                    self.conditional_invert_pending.set(saved);
                }
                return Some(i32::from(status == 0));
            }
        }

        // `[[ -v name[sub] ]]`: TEST_ARRAYEXP needs the raw operand token —
        // the cooked args collapse `'name[$k]'` and `name[\$k]` to the same
        // carrier text, but GNU's flag-1 valid_array_reference sees the real
        // quotes (execute_cmd.c:4015-4027).
        if let [op, operand, ..] = args {
            if op == "-v" && (args.len() == 2 || args.get(2).is_some_and(|end| end == "]]")) {
                let raw = metadata.get(1).map(|entry| entry.raw.as_str());
                self.xtrace_conditional_term("-v", operand, None);
                let status = match self.conditional_dash_v(operand, raw) {
                    Ok(set) => i32::from(!set),
                    Err(()) => 1,
                };
                return Some(status);
            }
        }

        // Arithmetic-comparison leaf (`[[ a -op b ]]`): the operands are
        // arithmetic values, not patterns, so the quoted-pattern pass below
        // can never fire for these operators. Handle it here instead of
        // falling through to `execute_conditional`, which would re-run
        // `reassemble_extglob_args` plus the paren/logical scans a second
        // time. The token shape must already match: a `(` token would change
        // it and falls through to the full path (where the extglob merge
        // happens), so this is admission, not a semantic shortcut. rubash#117:
        // the value work stays in `conditional_numeric_binary_status`.
        if let [left, op, right, end] = args {
            if end == "]]" && is_conditional_numeric_op(op) {
                return Some(self.conditional_numeric_binary_status(left, op, right));
            }
        }
        if let [left, op, right] = args {
            if is_conditional_numeric_op(op) {
                return Some(self.conditional_numeric_binary_status(left, op, right));
            }
        }

        // rubash#1706: a quoted `'!'` in the left-operand slot is data
        // (see the negation gate above), but the cooked-args evaluator
        // this function falls back to cannot tell it apart from the
        // negation operator and would invert a mangled primary, so the
        // binary primaries it heads are evaluated here, where the raw
        // spelling is still available. ==/!=/=~ with a quoted RHS stay
        // with quoted_conditional_pattern_status below (its literal /
        // quoted-regex handling owns those spellings).
        if args.first().map(String::as_str) == Some("!")
            && metadata.first().is_some_and(|entry| entry.raw != "!")
        {
            let operands = match args {
                [left, op, right, end] if end == "]]" => Some((left, op, right)),
                [left, op, right] => Some((left, op, right)),
                _ => None,
            };
            if let Some((left, op, right)) = operands {
                let rhs_quoted = metadata.get(2).is_some_and(|entry| {
                    Self::conditional_rhs_word_is_quoted(&entry.raw) || entry.raw.contains('\\')
                });
                let status = match op.as_str() {
                    "=" | "==" | "!=" if !rhs_quoted => {
                        Some(i32::from(!self.conditional_string_binary(left, op, right)))
                    }
                    "<" | ">" => Some(i32::from(!self.conditional_string_binary(left, op, right))),
                    "=~" if !rhs_quoted => Some(self.conditional_regex_match_status(left, right)),
                    _ if is_conditional_file_binary(op) => {
                        Some(i32::from(!self.conditional_file_binary(left, op, right)))
                    }
                    _ => None,
                };
                if status.is_some() {
                    return status;
                }
            }
            // The single-word shape (`[[ '!' ]]`) is a plain -n test of
            // the word (parse.y:5174-5178); left to the cooked fallback
            // it would be read as a negation with an empty term.
            let single = match args {
                [word] => Some(word),
                [word, end] if end == "]]" => Some(word),
                _ => None,
            };
            if let Some(word) = single {
                let value = self.expand_conditional_word(word);
                self.xtrace_conditional_term("-n", &value, None);
                return Some(i32::from(value.is_empty()));
            }
        }

        self.quoted_conditional_pattern_status(args, metadata)
    }

    /// Whether a conditional RHS operand word carries quote spans (GNU
    /// parse.y W_QUOTED on the `=~`/`==` RHS decides regex-vs-literal and
    /// pattern-vs-literal semantics). wt44/parse4: the parse-time word-quote
    /// scan is gone (GNU runs no per-word analyses at parse; subst.c/cond
    /// consult quoting at use), so the check re-derives the spans from the
    /// raw spelling on demand — the same pure function of the same input.
    fn conditional_rhs_word_is_quoted(raw: &str) -> bool {
        if !raw.contains('\'') && !raw.contains('"') {
            return false;
        }
        !crate::parser::word_quotes_in_raw_public(raw).is_empty()
    }

    fn quoted_conditional_pattern_status(
        &mut self,
        args: &[String],
        metadata: &[crate::parser::WordMetadata],
    ) -> Option<i32> {
        match args {
            [left, op, _, end]
                if end == "]]"
                    && matches!(op.as_str(), "=" | "==" | "!=")
                    && metadata.get(2).is_some_and(|m| {
                        Self::conditional_rhs_word_is_quoted(&m.raw) || m.raw.contains('\\')
                    }) =>
            {
                let left = self.expand_conditional_word(left);
                // One expansion of the right-hand word serves both the
                // trace and the match (execute_cmd.c:4068-4075).
                let (right_pattern, trace) = self.quote_aware_glob_rhs(&metadata[2]);
                self.xtrace_conditional_term(op, &left, Some(&trace));
                let nocasematch = crate::builtins::shopt::option_enabled(
                    &self.shell_state.env_vars,
                    "nocasematch",
                );
                let matched = if raw_rhs_has_unquoted_extglob_group(&metadata[2].raw) {
                    if nocasematch {
                        extglob_case_pattern_matches_nocase(&right_pattern, &left)
                    } else {
                        extglob_case_pattern_matches(&right_pattern, &left)
                    }
                } else if nocasematch {
                    crate::executor::conditional::case_pattern_matches_nocase(&right_pattern, &left)
                } else {
                    crate::executor::conditional::case_pattern_matches(&right_pattern, &left)
                };
                Some(match op.as_str() {
                    "!=" => i32::from(matched),
                    _ => i32::from(!matched),
                })
            }
            [left, op, _]
                if matches!(op.as_str(), "=" | "==" | "!=")
                    && metadata.get(2).is_some_and(|m| {
                        Self::conditional_rhs_word_is_quoted(&m.raw) || m.raw.contains('\\')
                    }) =>
            {
                let left = self.expand_conditional_word(left);
                // One expansion of the right-hand word serves both the
                // trace and the match (execute_cmd.c:4068-4075).
                let (right_pattern, trace) = self.quote_aware_glob_rhs(&metadata[2]);
                self.xtrace_conditional_term(op, &left, Some(&trace));
                let nocasematch = crate::builtins::shopt::option_enabled(
                    &self.shell_state.env_vars,
                    "nocasematch",
                );
                let matched = if raw_rhs_has_unquoted_extglob_group(&metadata[2].raw) {
                    if nocasematch {
                        extglob_case_pattern_matches_nocase(&right_pattern, &left)
                    } else {
                        extglob_case_pattern_matches(&right_pattern, &left)
                    }
                } else if nocasematch {
                    crate::executor::conditional::case_pattern_matches_nocase(&right_pattern, &left)
                } else {
                    crate::executor::conditional::case_pattern_matches(&right_pattern, &left)
                };
                Some(match op.as_str() {
                    "!=" => i32::from(matched),
                    _ => i32::from(!matched),
                })
            }
            [left, op, right, end]
                if end == "]]"
                    && op == "=~"
                    && metadata.get(2).is_some_and(|m| {
                        Self::conditional_rhs_word_is_quoted(&m.raw) || m.raw.contains('\\')
                    }) =>
            {
                Some(self.conditional_quoted_regex_match_status(left, right, &metadata[2]))
            }
            [left, op, right]
                if op == "=~"
                    && metadata.get(2).is_some_and(|m| {
                        Self::conditional_rhs_word_is_quoted(&m.raw) || m.raw.contains('\\')
                    }) =>
            {
                Some(self.conditional_quoted_regex_match_status(left, right, &metadata[2]))
            }
            _ => None,
        }
    }

    pub(super) fn conditional_string_binary(&mut self, left: &str, op: &str, right: &str) -> bool {
        let left = self.expand_conditional_word(left);
        // For the pattern operators the RHS backslashes are glob escape
        // syntax, not quote-removal subjects (GNU cond.c: the pattern
        // reaches patmatch with its backslashes intact — `a\\b` matches
        // the literal `a\b`). The lexer's DATA_BACKSLASH carrier stands
        // for ONE escaped backslash in the source; the pattern matcher
        // needs it doubled so its own escape arm reads it as a literal
        // backslash instead of an escape of the following character
        // (rubash#1092). The metadata path (quote_aware_glob_rhs) handles
        // the raw spelling directly; this is the no-metadata fallback.
        let right = if matches!(op, "=" | "==" | "!=") {
            let doubled = right.replace(
                crate::executor::markers::DATA_BACKSLASH,
                &crate::executor::markers::DATA_BACKSLASH
                    .to_string()
                    .repeat(2),
            );
            self.expand_conditional_word(&doubled)
        } else {
            self.expand_conditional_word(right)
        };
        self.xtrace_conditional_term(op, &left, Some(&right));
        let extglob = crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extglob")
            || contains_extglob_pattern(&right);
        let nocasematch =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "nocasematch");
        match op {
            "=" | "==" if extglob && nocasematch => {
                extglob_case_pattern_matches_nocase(&right, &left)
            }
            "=" | "==" if extglob => extglob_case_pattern_matches(&right, &left),
            "=" | "==" => conditional_pattern_or_string_matches(&left, &right, nocasematch),
            "!=" if extglob && nocasematch => !extglob_case_pattern_matches_nocase(&right, &left),
            "!=" if extglob => !extglob_case_pattern_matches(&right, &left),
            "!=" => !conditional_pattern_or_string_matches(&left, &right, nocasematch),
            "=~" => self.conditional_regex_match(&left, &right),
            // GNU test.c:404-425 binary_test, reached from
            // execute_cmd.c:4110 which always passes TEST_LOCALE for
            // `[[ ]]`: string `<`/`>` compare with strcoll(3) when
            // posixly_correct or the shell compatibility level is above
            // 40, and with strcmp otherwise. (The `test`/`[` builtin
            // reaches binary_test WITHOUT TEST_LOCALE — test.c:472 — and
            // is implemented separately in builtins/test.rs, so it keeps
            // byte order; do not route it through here.)
            "<" => self.conditional_string_less(&left, &right),
            ">" => self.conditional_string_less(&right, &left),
            _ => false,
        }
    }

    /// The `<` half of the `[[ ]]` string-order comparison (see the
    /// binary_test citation at the call site): strcoll under the active
    /// LC_COLLATE when the GNU gate is open, plain byte order otherwise.
    /// `crate::locale::strcoll` itself falls back to byte order under the
    /// C/POSIX collation family and for unresolvable locales, so the C
    /// locale stays byte-identical to strcmp.
    fn conditional_string_less(&self, a: &str, b: &str) -> bool {
        // rubash#4452: ordering compares data text — a CTLESC byte
        // (0x11) sorts below every real character, so a marked operand
        // would order below its own clean spelling. Dequote both sides
        // (see conditional_file_unary); the pattern arms of
        // conditional_string_binary do NOT come through here and keep
        // their marks for the pattern matcher.
        let a = crate::executor::markers::dequote_ctlesc_pairs_cow(a);
        let b = crate::executor::markers::dequote_ctlesc_pairs_cow(b);
        let (a, b) = (a.as_ref(), b.as_ref());
        let locale_compare = self.shell_state.env_vars.shell_option_enabled("posix")
            || crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 40;
        if locale_compare {
            crate::locale::strcoll(a, b) == std::cmp::Ordering::Less
        } else {
            a < b
        }
    }

    /// Build the `[[ ... == ... ]]` glob while retaining quote boundaries.
    /// Unquoted segments keep glob operators; quoted segments contribute
    /// literal text (including a quoted parameter's expanded value).
    /// Returns the matcher's pattern and the word `set -x` prints: GNU
    /// traces pathexp.c:212 quote_string_for_globbing's output, which
    /// backslashes a quoted character only when pathexp.c:164 glob_char_p
    /// (plus `%` `#`) accepts it and passes expanded text through as is.
    fn quote_aware_glob_rhs(&mut self, metadata: &crate::parser::WordMetadata) -> (String, String) {
        let chars: Vec<char> = metadata.raw.chars().collect();
        let mut output = String::new();
        let mut trace = String::new();
        let mut index = 0;
        let mut unquoted_start = 0;

        while index < chars.len() {
            // Nested expansion bodies have their own quote state (GNU
            // parse.y xparse_dolparen / parse_matched_pair): a `\` inside
            // `$(...)`/`${...}`/`` `...` `` quotes a character of the nested
            // body, not the outer word. Keep the span inside the unquoted
            // run so expand_word_mut handles its inner escapes.
            if let Some(next) =
                crate::parser::pathname_pattern::skip_nested_expansion(&chars, index)
            {
                index = next;
                continue;
            }
            if chars[index] == '\\' {
                if unquoted_start < index {
                    let segment = self.expand_conditional_rhs_segment_before_quote(
                        &chars[unquoted_start..index],
                        unquoted_start,
                    );
                    output.push_str(&segment);
                    trace.push_str(&segment);
                }
                if let Some(next) = chars.get(index + 1) {
                    output.push('\\');
                    output.push(*next);
                    append_traced_quoted_text(
                        &mut trace,
                        &next.to_string(),
                        chars.get(index + 2) == Some(&'('),
                    );
                    index += 2;
                } else {
                    index += 1;
                }
                unquoted_start = index;
                continue;
            }

            let Some((kind, opener_len, end)) = raw_quote_at(&chars, index) else {
                index += 1;
                continue;
            };
            if unquoted_start < index {
                let segment = self.expand_conditional_rhs_segment_before_quote(
                    &chars[unquoted_start..index],
                    unquoted_start,
                );
                output.push_str(&segment);
                trace.push_str(&segment);
            }
            let body = chars[index + opener_len..end].iter().collect::<String>();
            let value = match kind {
                QuoteKind::Single | QuoteKind::Backslash => body,
                QuoteKind::AnsiC => decode_ansi_c_escapes(&body),
                QuoteKind::Double | QuoteKind::Locale => {
                    // GNU cond.c cond_expand_word expands the pattern
                    // operand as a word WITH its quoting intact (parse.y
                    // read_token_word + subst.c expand_word_internal):
                    // inside double quotes `\$`, `\\`, `\"` and `` \` ``
                    // are escapes resolving to literal `$`, `\`, `"`,
                    // `` ` ``, and `'` is data (the double-quote scanner
                    // never opens single-quote state). Expanding the
                    // quote-stripped body as a bare fragment loses that
                    // context: `\$` misreads as `\` + a live `$name`
                    // expansion, `\\` never collapses, and a `'` hand-
                    // tagged with the U+E010 decoded-quote marker
                    // survives whenever a backslash routes the fragment
                    // through the mutable walker (which never decodes
                    // that marker) — so `[[ "\`x'" == ... ]]`,
                    // `[[ "a\$b" == ... ]]` and `[[ "a\\b" == ... ]]`
                    // all fail against GNU (rubash#2981). Cook the body
                    // to the lexer's carrier spelling first
                    // (cook_double_quoted_segment): escapes become DATA_*
                    // carriers and `'` becomes DATA_SQUOTE, the exact
                    // spelling the whole-word expansion of `right`
                    // already consumes correctly — so the segment expands
                    // to its literal text with no re-interpretation of
                    // raw escapes. Quotes inside a nested `$(...)`/
                    // `${...}`/backtick unit belong to that unit's own
                    // grammar and travel verbatim through the cooker
                    // (parse.y:3877 parse_matched_pair), so cooking
                    // cannot corrupt them; a raw `"` cannot appear in the
                    // body (it would have ended the span).
                    let cooked = crate::lexer::quotes::cook_double_quoted_segment(&body);
                    self.expand_conditional_double_quoted_segment(&cooked)
                }
            };
            append_literal_glob_text(&mut output, &value);
            append_traced_quoted_text(&mut trace, &value, chars.get(end + 1) == Some(&'('));
            index = end + 1;
            unquoted_start = index;
        }

        if unquoted_start < chars.len() {
            let segment = self.expand_conditional_rhs_raw_segment(
                &chars[unquoted_start..].iter().collect::<String>(),
            );
            output.push_str(&segment);
            trace.push_str(&segment);
        }
        (output, trace)
    }

    /// The unquoted segment in front of a quoted one. A leading `~` there
    /// is not a tilde-prefix: subst.c's word expansion takes the prefix up
    /// to an unquoted `/` and leaves it alone when any of it is quoted.
    fn expand_conditional_rhs_segment_before_quote(
        &mut self,
        segment: &[char],
        start: usize,
    ) -> String {
        let text = segment.iter().collect::<String>();
        if start == 0 && text.starts_with('~') && !text.contains(['/', '$', '`']) {
            return text;
        }
        self.expand_conditional_rhs_raw_segment(&text)
    }

    /// Expand one UNQUOTED segment of a raw `[[ ]]` pattern operand for
    /// [`Self::quote_aware_glob_rhs`]. The segment is SOURCE text that
    /// never passed the lexer's dequote walk, so the walk's entry contract
    /// (rubash#3816, `ansi::push_tagged_source_char`) is applied here: a
    /// literal byte that collides with a transport carrier rides as an
    /// owner-tagged raw-byte marker pair. GNU read_token_word sends every
    /// character of the word through got_character (parse.y:5695-5700),
    /// which puts a CTLESC in front of a raw CTLESC/CTLNUL byte at read
    /// time, so a bare carrier in the expanded word can only be quoting.
    /// A quote-free word arrives as the cooked value and is already tagged.
    fn expand_conditional_rhs_raw_segment(&mut self, segment: &str) -> String {
        self.expand_conditional_word(&crate::lexer::ansi::tag_literal_source_span(segment))
    }

    /// GNU `[[ -v name[sub] ]]` (execute_cmd.c:4008-4031): `varflag` runs
    /// `valid_array_reference(raw_word, VA_NOEXPAND)` — flag-1 — on the RAW
    /// operand token, so `'name[$k]'` is NOT TEST_ARRAYEXP (the `[` sits
    /// inside quotes and `'name` fails the name check) while `name[$k]` is.
    /// `raw` is the parser's raw operand token; nested `execute_conditional`
    /// fallback callers pass None and the check runs on the quote-carrier
    /// operand text instead. Err(()) means the diagnostic was already
    /// printed (evalerror abort).
    fn conditional_dash_v(&mut self, operand: &str, raw: Option<&str>) -> Result<bool, ()> {
        let arrayref = crate::executor::subscript_expansion::valid_array_reference_env(
            raw.unwrap_or(operand),
            true,
            false,
            &self.shell_state.env_vars,
        );
        let cooked = self.expand_conditional_word(operand);
        // subst.c:4093-4098 cond_expand_word dequotes a unary operand
        // before test.c performs the lookup. Keep the raw token above
        // for TEST_ARRAYEXP, but do not include glob guards in the key.
        let cooked = crate::executor::markers::dequote_ctlesc_pairs_cow(&cooked);
        let rewritten = self.rewrite_conditional_v_operand(&cooked, arrayref, raw)?;

        // rubash#2710: same frame-array plumbing as execute_test_words —
        // a carrier operand adjudicates against the composed array.
        let base = rewritten.split('[').next().unwrap_or(&rewritten);
        let overlaid_env = self.env_with_frame_arrays(&[base]);
        let env_vars = overlaid_env.as_ref().unwrap_or(&self.shell_state.env_vars);
        Ok(crate::builtins::test::variable_is_set(
            &rewritten,
            env_vars,
            self.shell_state.positional_len(),
        ))
    }

    pub(super) fn conditional_string_unary(&mut self, op: &str, operand: &str) -> bool {
        // rubash#4452: a comparison VALUE is data — drop any CTLESC
        // glob-protection pairs a quoted list element carried into the
        // operand (see conditional_file_unary).
        let value =
            crate::executor::markers::dequote_ctlesc_pairs(&self.expand_conditional_word(operand));
        self.xtrace_conditional_term(op, &value, None);
        match op {
            "-n" => !value.is_empty(),
            "-z" => value.is_empty(),
            _ => false,
        }
    }

    /// GNU print_cmd.c:956 xtrace_print_cond_term — one `+ [[ ... ]]`
    /// line per evaluated leaf term, with the cond_expand_word'd operands
    /// (empty prints `''`, a pending `!` inversion prints `! `). Emitted
    /// on fd 2 after the command's redirections are bound
    /// (execute_cmd.c:4024/4075 run after do_redirections).
    fn xtrace_conditional_term(&mut self, op: &str, arg1: &str, arg2: Option<&str>) {
        let invert = self.conditional_invert_pending.replace(false);
        if !self.xtrace_enabled() {
            return;
        }
        let prefix = self.xtrace_prefix();
        let invert_mark = if invert { "! " } else { "" };
        fn quote(value: &str) -> &str {
            if value.is_empty() {
                "''"
            } else {
                value
            }
        }
        let line = match arg2 {
            None => format!("{prefix}[[ {invert_mark}{op} {} ]]\n", quote(arg1)),
            Some(right) => format!(
                "{prefix}[[ {invert_mark}{} {op} {} ]]\n",
                quote(arg1),
                quote(right)
            ),
        };
        self.xtrace_write(line.as_bytes());
    }

    /// Report a `[[ ]]` syntax error to stderr using the GNU-style prefix
    /// (`<script>: line N: [[: <message>`), matching `test_syntax_error`
    /// in test.c as called from `cond_test`.
    fn report_conditional_error(&mut self, message: &str) {
        let prefix = if let (Some(script), Some(line)) = (
            self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME"),
            self.shell_state.env_vars.get("__RUBASH_CURRENT_LINE"),
        ) {
            format!("{script}: line {line}: [[: ")
        } else {
            "rubash: [[: ".to_string()
        };
        // Diagnostics go through the shell's fd-2 channel so `[[ ]] 2>f`
        // captures them (GNU prints via internal_error -> stderr, which is
        // the redirected stream inside execute_cond_command).
        let _ = self.write_default_stderr(format!("{prefix}{message}\n").as_bytes());
    }

    pub(super) fn conditional_shell_option_unary(&mut self, operand: &str) -> bool {
        let name = self.expand_conditional_word(operand);
        self.xtrace_conditional_term("-o", &name, None);
        crate::builtins::set::is_shell_option(&name)
            && self.shell_state.env_vars.shell_option_enabled(&name)
    }

    pub(super) fn conditional_file_unary(&mut self, op: &str, operand: &str) -> bool {
        if let Some(result) = self.conditional_process_substitution_unary(op, operand) {
            return result;
        }
        // rubash#4452: the operand is a path, i.e. DATA: CTLESC
        // glob-protection pairs (protect_quoted_field_chars marks quoted
        // list elements, e.g. every member of `"${svcs[@]}"` a for loop
        // stores) are the pattern layer's quoting protocol, and no field
        // splitting downstream of cond_expand_word consumes them — left
        // in, the test stats a byte string containing the sentinels and
        // every file test on such a value answers ENOENT. Dequote the
        // pairs the way dequote_string (subst.c:4807) does once pathname
        // expansion is past.
        let value =
            crate::executor::markers::dequote_ctlesc_pairs(&self.expand_conditional_word(operand));
        self.xtrace_conditional_term(op, &value, None);
        // rubash#1902: an fd-alias operand answers the bound fd's facts
        // (sh_stataccess stats the current binding, eaccess.c:116), so the
        // marks must be fresh for THIS evaluation — same contract as the
        // [ ] path's fused scan. rubash#2131: the `[[ ]]` command's own
        // redirection list rides along (stashed on the executor by its
        // wrapper — only fds 1/2 were bound, so fd 0's own redirect is
        // stated by the sync's overlay, not by an entry).
        if crate::special_paths::fd_alias_target(&value).is_some() {
            self.sync_fd_pipe_marks();
            let redirects = self.current_conditional_redirects.clone();
            self.sync_fd_alias_facts_scoped(None, redirects.as_deref());
        }
        let args = vec![op.to_string(), value];
        crate::builtins::test::execute(
            &args,
            false,
            &self.shell_state.env_vars,
            self.shell_state.positional_len(),
        )
        .unwrap_or(1)
            == 0
    }

    /// rubash#545 (cell 3): GNU realizes a `[[ ]]` process-substitution
    /// operand exactly like an argument — subst.c runs the body, the word
    /// becomes `/dev/fd/N`, and xtrace_print_cond_term prints the REALIZED
    /// path (`+ [[ -r /dev/fd/63 ]]`, the body's own `++ ` trace arriving
    /// from the substitution process). The old static matrix answered
    /// without running the body at all, so no trace line and no `++`
    /// firing ever appeared. The verdict matrix itself is unchanged (GNU's
    /// answers for a LIVE substitution: an input `/dev/fd/N` is `-r`/`-e`/
    /// `-a`/`-p`, an output one is `-w`/`-e`/`-a`/`-p`).
    fn conditional_process_substitution_unary(&mut self, op: &str, operand: &str) -> Option<bool> {
        let input = operand
            .strip_prefix("<(")
            .and_then(|operand| operand.strip_suffix(')'))
            .map(|source| (false, source));
        let output = operand
            .strip_prefix(">(")
            .and_then(|operand| operand.strip_suffix(')'))
            .map(|source| (true, source));
        let (is_output, source) = output.or(input)?;
        let _ = is_output;
        let word = if is_output {
            let path = self.empty_process_substitution_temp().ok()?;
            let word = self.process_substitution_output_fd_word(&path);
            // rubash#1184 f4: the body runs at finish in a spawned child;
            // capture the constructing `[[` command's line now (the
            // CURRENT_LINE discipline the in-process body parse seeds
            // from, rubash#1024) so the child's diagnostics attribute to
            // it instead of line 1.
            let line = self
                .shell_state
                .env_vars
                .get("__RUBASH_CURRENT_LINE")
                .and_then(|value| value.parse::<usize>().ok())
                .filter(|value| *value > 0);
            self.conditional_output_procsubs
                .push((path, source.to_string(), line));
            word
        } else {
            let output_bytes = self.process_substitution_output_bytes(source)?;
            self.process_substitution_fd_word(&output_bytes)
        };
        self.xtrace_conditional_term(op, &word, None);
        // WSL GNU 5.3.0(1) matrix (script-file probes, 2026-10-12 — the
        // ad-hoc nested-quoting channel gives polluted answers there, the
        // file channel is authoritative): a LIVE /dev/fd/N operand answers
        // TRUE for -e -p -r -w -L -h -O -G on BOTH substitution sides (the
        // fd is a readable-writable end of a pipe reached through a magic
        // symlink owned by this user), and FALSE for -f -d -x -s -b -c -S
        // -u -g -k -N (probe3/probe5: `-f <(:)`=1, `-s <(printf hello)`=1,
        // `-L <(:)`=0, `-r >(:)`=0).
        Some(match op {
            "-a" | "-e" | "-p" | "-r" | "-w" | "-L" | "-h" | "-O" | "-G" => true,
            "-f" | "-d" | "-x" | "-s" | "-S" | "-b" | "-c" | "-u" | "-g" | "-k" | "-N" => false,
            _ => return None,
        })
    }

    pub(super) fn conditional_file_binary(&mut self, left: &str, op: &str, right: &str) -> bool {
        // rubash#4452: path operands are data — dequote CTLESC pairs
        // (see conditional_file_unary).
        let left_exp =
            crate::executor::markers::dequote_ctlesc_pairs(&self.expand_conditional_word(left));
        let right_exp =
            crate::executor::markers::dequote_ctlesc_pairs(&self.expand_conditional_word(right));
        self.xtrace_conditional_term(op, &left_exp, Some(&right_exp));
        // rubash#3432: the binary file operators (-ef/-nt/-ot) resolve
        // an fd-alias operand through the fd table (sh_stataccess
        // stats the current binding, eaccess.c:116), so the marks
        // must be fresh for THIS evaluation — the same contract as
        // the unary arm above and the [ ] path's fused scan. The
        // binary arm never synced at all: without this, [[ ]] binary
        // ops read the marks stale from a previous evaluation (or
        // none) and fall to the literal path, whose OS fd namespace
        // is shifted one fd down from the user's.
        if crate::special_paths::fd_alias_target(&left_exp).is_some()
            || crate::special_paths::fd_alias_target(&right_exp).is_some()
        {
            self.sync_fd_pipe_marks();
            let redirects = self.current_conditional_redirects.clone();
            self.sync_fd_alias_facts_scoped(None, redirects.as_deref());
        }
        let args = vec![left_exp, op.to_string(), right_exp];
        crate::builtins::test::execute(
            &args,
            false,
            &self.shell_state.env_vars,
            self.shell_state.positional_len(),
        )
        .unwrap_or(1)
            == 0
    }

    pub(super) fn conditional_regex_match(&mut self, left: &str, right: &str) -> bool {
        // Both operands are byte strings in GNU (sh_regmatch regexec's the
        // expanded text); decode both transport spellings on the subject
        // side too, symmetric with the pattern decode inside
        // compile_conditional_regex (rubash#3545).
        let left_bytes = regex_subject_bytes(left);
        let left = decode_regex_operand(left);
        let right = restore_numeric_decimal_regex_escapes(right);
        let Ok(regex) = self.compile_conditional_regex(&right) else {
            return false;
        };
        let Some(captures) = regex.captures(&left, &left_bytes) else {
            self.clear_bash_rematch();
            return false;
        };

        self.store_bash_rematch(captures);
        true
    }

    pub(super) fn store_bash_rematch(&mut self, captures: Vec<Option<String>>) {
        // GNU execute_cmd.c:4144-4150 (sh_regmatch -> store: every group in
        // 0..nmatch gets an element): a group that did not participate is
        // bound to the EMPTY string, not left unset — `${#BASH_REMATCH[@]}`
        // counts it and `${BASH_REMATCH[i]+x}` reports it set (rubash#1059,
        // optional groups and the untaken side of an alternation alike).
        //
        // rubash#1365: if BASH_REMATCH is readonly, GNU refuses the store
        // (variables.c: bind_variable), emits "BASH_REMATCH: readonly
        // variable" on stderr, and keeps the stale value. The match itself
        // still succeeds.
        if self
            .shell_state
            .env_vars
            .is_marked(crate::executor::READONLY_VARS, "BASH_REMATCH")
        {
            eprintln!("{}BASH_REMATCH: readonly variable", self.error_prefix());
            return;
        }
        let entries: BTreeMap<usize, String> = captures
            .into_iter()
            .enumerate()
            .map(|(index, capture)| (index, capture.unwrap_or_default()))
            .collect();
        sync_typed_indexed_array(&mut self.shell_state.variables, "BASH_REMATCH", &entries);
        self.shell_state.env_vars.insert(
            "BASH_REMATCH".to_string(),
            format_indexed_array_storage(entries),
        );
        mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, "BASH_REMATCH");
    }

    pub(super) fn clear_bash_rematch(&mut self) {
        sync_typed_indexed_array(
            &mut self.shell_state.variables,
            "BASH_REMATCH",
            &BTreeMap::new(),
        );
        self.shell_state.env_vars.insert(
            "BASH_REMATCH".to_string(),
            format_indexed_array_storage(BTreeMap::new()),
        );
        mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, "BASH_REMATCH");
    }

    /// GNU cond.c cond_expand_word -> subst.c expand_word: the `=~`
    /// operands are expanded like any other `[[ ]]` word, so an unbound
    /// parameter under `set -u` raises err_unboundvar (subst.c:11027)
    /// BEFORE the match is attempted. The regex paths expand through
    /// expand_conditional_word, whose plain-reference arm carries no
    /// nounset verdict, so `[[ x =~ $u ]]` silently matched (rubash#1177).
    /// Scan both raw operands with the shared nounset scan, subject
    /// first (GNU expands left-to-right); on a hit, run the comsubs that
    /// precede it in the word (GNU forks each as the walk reaches it),
    /// print the diagnostic, and latch the fatal for the dispatch sites
    /// to convert via take_conditional_nounset_fatal.
    fn regex_operands_nounset_fatal(&mut self, left: &str, right: &str) -> bool {
        if !self.shell_state.env_vars.shell_option_enabled("nounset") {
            return false;
        }
        // niubash#993 §1: the operand walks below record `:=`/`=` binds
        // as they pass them — start from a fresh table so a previous
        // command's scan records never adjudicate this `[[ =~ ]]`.
        crate::executor::expand_braced_indices::scan_ctx_begin();
        let mut prefix_comsubs: Vec<String> = Vec::new();
        for word in [left, right] {
            // rubash#1915: same recorded-span masking as the operand
            // expansion scan — a procsub body's `$` is the child's,
            // never a parent reference for the `=~` nounset verdict.
            let masked = self.mask_conditional_procsub_spans(word);
            let (unbound, bodies) = self.nounset_unbound_parameter_with_comsubs(&masked);
            prefix_comsubs.extend(bodies);
            if let Some(name) = unbound {
                for body in &prefix_comsubs {
                    self.expand_command_substitution(body);
                }
                let line = format!("{}{}: unbound variable\n", self.diagnostic_prefix(), name);
                let _ = self.write_default_stderr(line.as_bytes());
                self.shell_state.conditional_nounset_error.set(true);
                return true;
            }
        }
        false
    }

    /// Convert a latched `[[ =~ ]]` nounset fatal (rubash#1177) into the
    /// exit the simple-command pre-scan produces for the same hit
    /// (command_prepare.rs parameter_expansion_error FATAL arm):
    /// interactive shells DISCARD the command with status 1; elsewhere
    /// the FORCE_EOF status is context-owned (expansion_fatal_status).
    pub(in crate::executor) fn take_conditional_nounset_fatal(
        &mut self,
    ) -> Option<Result<(), ExecuteError>> {
        if !self.shell_state.conditional_nounset_error.replace(false) {
            return None;
        }
        if self.expansion_error_is_interactive_discard() {
            self.note_unit_expansion_error_discard();
            self.exit_code = 1;
            self.command_expansion_failed.set(true);
            return Some(Err(ExecuteError::ExpansionFailure(1)));
        }
        let code = self.expansion_fatal_status();
        self.exit_code = code;
        Some(Err(ExecuteError::ExitCode(code)))
    }

    pub(super) fn conditional_regex_match_status(&mut self, left: &str, right: &str) -> i32 {
        if self.regex_operands_nounset_fatal(left, right) {
            return 1;
        }
        let left_exp = self.expand_conditional_word(left);
        let right_exp = self.expand_conditional_word(right);
        let right_f = restore_numeric_decimal_regex_escapes(&right_exp);
        let left_bytes = regex_subject_bytes(&left_exp);
        let left = decode_regex_operand(&left_exp);
        let right = right_f;
        // GNU xtrace prints arg2 as cond_expand_word returned it —
        // expanded but not yet glob-quoted (execute_cmd.c:4074).
        self.xtrace_conditional_term("=~", &left, Some(&right));
        let Ok(regex) = self.compile_conditional_regex(&right) else {
            self.report_invalid_regex(&right);
            return 2;
        };
        let Some(captures) = regex.captures(&left, &left_bytes) else {
            self.clear_bash_rematch();
            return 1;
        };

        self.store_bash_rematch(captures);
        0
    }

    fn conditional_quoted_regex_match_status(
        &mut self,
        left: &str,
        right: &str,
        metadata: &crate::parser::WordMetadata,
    ) -> i32 {
        // GNU execute_cmd.c:4048-4057 (execute_cond_node): `rmatch &&
        // shell_compatibility_level > 31` selects mode 2 (cond_expand_word
        // QGLOB_REGEXP: quoted characters literalize regex metacharacters).
        // The level is the derived compat level (shopt compatNN flags win,
        // else BASH_COMPAT): under `shopt -s compat31` OR `BASH_COMPAT=31`
        // the mode stays 0 — plain dequote_list — and sh_regmatch still
        // compiles the result as a REGEX (rubash#346).
        // The unquoted-RHS path (conditional_regex_match_status) already has
        // exactly those mode-0 semantics.
        if crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) <= 31 {
            return self.conditional_regex_match_status(left, right);
        }
        if self.regex_operands_nounset_fatal(left, right) {
            return 1;
        }
        let left_exp = self.expand_conditional_word(left);
        let left_bytes = regex_subject_bytes(&left_exp);
        let left = decode_regex_operand(&left_exp);
        let right = self.quote_aware_regex_rhs(right, metadata);
        let right = restore_numeric_decimal_regex_escapes(&right);
        self.xtrace_conditional_term("=~", &left, Some(&right));
        let Ok(regex) = self.compile_conditional_regex(&right) else {
            self.report_invalid_regex(&right);
            return 2;
        };
        let Some(captures) = regex.captures(&left, &left_bytes) else {
            self.clear_bash_rematch();
            return 1;
        };

        self.store_bash_rematch(captures);
        0
    }

    /// GNU execute_cmd.c:4137-4148 / lib/sh/shmatch.c:58 sh_regmatch: a
    /// failed regcomp is status 2 plus `invalid regular expression
    /// `<pat>': <regerror>` on stderr (pat is the post-
    /// quote_string_for_globbing pattern). glibc regerror texts differ
    /// from the regex crate's, so map the recognizable POSIX ERE shape
    /// failures onto the glibc wording.
    fn report_invalid_regex(&mut self, pattern: &str) {
        let reason = regexp_error_reason(pattern);
        self.report_conditional_error(&format!("invalid regular expression `{pattern}': {reason}"));
    }

    fn compile_conditional_regex(&self, pattern: &str) -> ConditionalRegexCompileResult {
        // perf (rubash#1119/#4211): compilation is a pure function of
        // the expanded pattern text, the nocasematch flag and the
        // locale granularity (rubash#1061 byte mode) — the decode,
        // POSIX bracket translation, class-name validation and the
        // regex build are all deterministic in those inputs — but a
        // full regex-crate build costs tens of microseconds where
        // glibc regcomp costs a few, so a `[[ =~ ]]` in a loop paid it
        // every iteration (233ms vs GNU 42ms for 2000 matches). GNU
        // execute_cmd.c:4096 unconditionally reaches lib/sh/shmatch.c
        // sh_regmatch, whose regcomp inputs are only the expanded
        // pattern and REG_ICASE. Key audit: compat31 has already
        // selected the caller-side RHS quoting mode
        // (execute_cmd.c:4054-4068), so any semantic difference is
        // part of `pattern` itself; posix mode is not an sh_regmatch
        // input; and the locale reaches this pipeline only through the
        // byte-mode verdict. The (pattern, byte_mode, nocasematch) key
        // is therefore complete. Hits clone only the Rc handle — never
        // the compiled regex program.
        let case_insensitive =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "nocasematch");
        let byte_mode = conditional_regex_byte_mode();
        if let Some(cached) = conditional_regex_cache_lookup(pattern, byte_mode, case_insensitive) {
            return cached;
        }
        let compiled = self
            .compile_conditional_regex_uncached(pattern, case_insensitive, byte_mode)
            .map(std::rc::Rc::new);
        conditional_regex_cache_store(
            ConditionalRegexCacheKey::new(pattern, byte_mode, case_insensitive),
            compiled.clone(),
        );
        compiled
    }

    fn compile_conditional_regex_uncached(
        &self,
        pattern: &str,
        case_insensitive: bool,
        byte_mode: bool,
    ) -> Result<CompiledConditionalRegex, ConditionalRegexCompileError> {
        // The comsub payload spelling is transport text, not regex syntax:
        // decode it to the carried byte so `[[ $v =~ a$(printf '\001')c ]]`
        // compiles the pattern GNU's cond_expand_word produced — the raw
        // byte 0x01 (execute_cmd.c:4137 sh_regmatch regcomps the expanded
        // operand). rubash#729 widened the protected byte set, so this
        // decode boundary is what keeps the sentinel out of regcomp.
        // rubash#3545: the same boundary must also fold the U+E000
        // raw-byte pairs, or a carrier byte the quoted path already
        // decoded to a raw byte never matches a pair-encoded subject —
        // decode_regex_operand covers both spellings, symmetric with
        // the subject decode at the three match entry points.
        // rubash#4133: in byte mode, pairs carrying a byte >= 0x80 are
        // rendered to `\xHH` escapes BEFORE the fold — after the fold
        // they are byte-chars, indistinguishable from genuine chars,
        // and expand_non_ascii_to_byte_escapes would UTF-8-encode them
        // into two-byte sequences glibc never compiles (it reads the
        // single raw byte).
        let pattern = if byte_mode {
            decode_regex_operand(&render_regex_pattern_raw_byte_escapes(pattern))
        } else {
            decode_regex_operand(pattern)
        };
        // In a UTF-8 locale the bracket classes expand to Unicode
        // tables (glibc regcomp resolves them through wctype); in byte
        // mode they pass through to the regex crate's ASCII classes,
        // which are exactly the single-byte tables (rubash#1621).
        let pattern = move_empty_ere_branches_last(&pattern);
        let pattern = translate_posix_bracket_classes(&pattern, !byte_mode);
        // GNU regcomp rejects an unknown `[:name:]` with REG_ECTYPE
        // ("Invalid character class name"); the regex crate parses the
        // span as a nested class instead, so validate names before
        // handing the pattern over (cond-regexp2.sub `[[:invalid:]`).
        if !posix_bracket_class_names_valid(&pattern)
            || posix_ere_has_extended_group(&pattern)
            || posix_ere_has_dangling_quantifier(&pattern)
            || posix_ere_has_empty_min_interval(&pattern)
        {
            return Err(ConditionalRegexCompileError);
        }
        // POSIX ERE quantifier spellings the regex crate reads
        // differently (nested `?`, empty-minimum intervals): rewrite
        // to the nested form before compiling (rubash#1058).
        let pattern = translate_posix_ere_quantifiers(&pattern);
        // Byte mode (rubash#3791): expand non-ASCII chars to their
        // `\xHH` byte escapes — see expand_non_ascii_to_byte_escapes.
        let pattern = if byte_mode {
            Self::expand_non_ascii_to_byte_escapes(&pattern)
        } else {
            pattern
        };
        // GNU regcomp is called WITHOUT REG_NEWLINE (lib/sh/shmatch.c
        // sh_regmatch), so `.` matches a newline (rubash#1058).
        // Granularity follows the locale model (rubash#1061): glibc
        // regexec matches one multibyte CHARACTER in a UTF-8 locale and
        // one BYTE otherwise; rubash's locale model (locale.rs is_utf8)
        // names the active case — an unset locale resolves to C there
        // (rubash#1622), so only an actually active UTF-8 locale keeps
        // the char engine.
        if byte_mode {
            ::regex::bytes::RegexBuilder::new(&pattern)
                .case_insensitive(case_insensitive)
                .dot_matches_new_line(true)
                .unicode(false)
                .build()
                .map(CompiledConditionalRegex::Bytes)
                .map_err(|_| ConditionalRegexCompileError)
        } else {
            ::regex::RegexBuilder::new(&pattern)
                .case_insensitive(case_insensitive)
                .dot_matches_new_line(true)
                .build()
                .map(CompiledConditionalRegex::Text)
                .map_err(|_| ConditionalRegexCompileError)
        }
    }

    /// Byte-mode only (rubash#3791): glibc regcomp in the C locale
    /// reads the pattern as bytes — a non-ASCII char inside a bracket
    /// expression is the set of its UTF-8 bytes (`[é]` is {0xC3,
    /// 0xA9}, `[é-ÿ]` is the byte range 0xA9-0xC3 plus 0xC3/0xBF;
    /// lib/sh/shmatch.c:79-86 sh_regmatch regcomps with REG_EXTENDED
    /// and no multibyte decoding). The regex crate in bytes mode
    /// (unicode(false)) rejects every non-ASCII char inside a class
    /// with "Unicode not allowed here", so expand each one to its
    /// `\xHH` byte escapes before compiling: ranges then resolve on
    /// bytes exactly as glibc resolves them, and a literal non-ASCII
    /// char outside brackets keeps the byte-sequence meaning it
    /// already had. A backslash before a non-ASCII char is dropped —
    /// glibc reads `\` + byte as the literal byte, while the crate
    /// rejects `\é` as an unrecognized escape. Runs after the bracket
    /// translation (which doubles bare backslashes inside brackets,
    /// so a `\` + non-ASCII pair can only be an outside-bracket
    /// escape here) and after the quantifier rewrite (which copies
    /// bracket spans verbatim). Every non-ASCII char reaching this
    /// function is a genuine char (or a sub-0x80 carrier folded to
    /// its ASCII/control char): raw-byte marker pairs carrying a
    /// byte >= 0x80 were already rendered to single-byte escapes by
    /// render_regex_pattern_raw_byte_escapes (rubash#4133) —
    /// expanding those as UTF-8 was the old both-sides-wrong
    /// spelling, consistent only because the subject was re-encoded
    /// the same way.
    fn expand_non_ascii_to_byte_escapes(pattern: &str) -> String {
        let chars: Vec<char> = pattern.chars().collect();
        let mut out = String::with_capacity(pattern.len());
        let mut index = 0usize;
        while index < chars.len() {
            let c = chars[index];
            if c == '\\' && index + 1 < chars.len() {
                let next = chars[index + 1];
                if next == '\\' {
                    out.push('\\');
                    out.push('\\');
                    index += 2;
                    continue;
                }
                if !next.is_ascii() {
                    Self::push_char_as_byte_escapes(&mut out, next);
                    index += 2;
                    continue;
                }
                out.push('\\');
                index += 1;
                continue;
            }
            if c.is_ascii() {
                out.push(c);
            } else {
                Self::push_char_as_byte_escapes(&mut out, c);
            }
            index += 1;
        }
        out
    }

    fn push_char_as_byte_escapes(out: &mut String, c: char) {
        let mut buf = [0u8; 4];
        for byte in c.encode_utf8(&mut buf).as_bytes() {
            out.push_str(&format!("\\x{byte:02X}"));
        }
    }

    /// GNU execute_cmd.c:4077 cond_expand_word(w, 2) -> subst.c:11229
    /// expand_word_internal keeps the quoting marks, then
    /// pathexp.c:212 quote_string_for_globbing(QGLOB_REGEXP|QGLOB_CTLESC)
    /// renders them as ERE quoting: a quoted ere_char gets a backslash,
    /// any other quoted char drops its mark, an unquoted `[` opens a
    /// bracket expression scanned with its own member rules, and a bare
    /// backslash in expanded text passes through untouched.
    fn quote_aware_regex_rhs(
        &mut self,
        right: &str,
        metadata: &crate::parser::WordMetadata,
    ) -> String {
        let marked = self.regex_rhs_marked_chars(right, metadata);
        quote_marked_chars_for_regexp(&marked)
    }

    /// Phase 1 of cond_expand_word(w, 2): expand the RHS word while
    /// retaining, per character, whether it was quoted (GNU's CTLESC).
    /// The parser's raw token (`metadata.raw`) supplies the quoting
    /// boundaries that the cooked arg already lost.
    fn regex_rhs_marked_chars(
        &mut self,
        right: &str,
        metadata: &crate::parser::WordMetadata,
    ) -> Vec<(char, bool)> {
        if metadata.raw.is_empty() {
            return self
                .expand_word_mut(right)
                .chars()
                .map(|c| (c, false))
                .collect();
        }

        let chars: Vec<char> = metadata.raw.chars().collect();
        let mut marked = Vec::new();
        let mut index = 0usize;
        while index < chars.len() {
            if chars[index] == '\\' {
                if let Some(&c) = chars.get(index + 1) {
                    marked.push((c, true));
                    index += 2;
                } else {
                    index += 1;
                }
                continue;
            }

            if let Some((kind, opener_len, end)) = raw_quote_at(&chars, index) {
                let body = chars[index + opener_len..end].iter().collect::<String>();
                let quoted = match kind {
                    QuoteKind::Single | QuoteKind::Backslash => body,
                    QuoteKind::AnsiC => decode_ansi_c_escapes(&body),
                    // Same DQ-context rule as quote_aware_glob_rhs
                    // (rubash#2981): cook the body to the lexer's carrier
                    // spelling before expanding, so `\$`/`\\`/`` \` ``
                    // resolve as double-quote escapes and `'` travels as
                    // DATA_SQUOTE data instead of being re-read from the
                    // raw fragment.
                    QuoteKind::Double | QuoteKind::Locale => {
                        let cooked = crate::lexer::quotes::cook_double_quoted_segment(&body);
                        self.expand_conditional_double_quoted_segment(&cooked)
                    }
                };
                let quoted =
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(&quoted);
                // The bytes are the UTF-8 encoding of the expanded text (the
                // carrier markers decoded); widening each byte to a char
                // Latin-1-encodes multi-byte payload, and the reassembled
                // regex RHS arrived mojibaked (中文 -> ä¸­). Decode back to
                // characters so the marked stream carries the same chars the
                // no-raw-token path above does. Byte products that are not
                // valid UTF-8 degrade to U+FFFD instead of distinct Latin-1
                // chars — they could never match a char-mode subject either
                // way.
                let quoted = String::from_utf8_lossy(&quoted);
                marked.extend(quoted.chars().map(|c| (c, true)));
                index = end + 1;
                continue;
            }

            let start = index;
            while index < chars.len() {
                // Nested `$(...)`/`${...}`/`` `...` `` bodies keep their own
                // quote state (GNU xparse_dolparen): `\` and quotes inside
                // them do not terminate the outer unquoted run.
                if let Some(next) =
                    crate::parser::pathname_pattern::skip_nested_expansion(&chars, index)
                {
                    index = next;
                    continue;
                }
                if chars[index] == '\\' || raw_quote_at(&chars, index).is_some() {
                    break;
                }
                index += 1;
            }
            let segment = chars[start..index].iter().collect::<String>();
            let expanded = self.expand_conditional_word(&segment);
            let expanded =
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(&expanded);
            let expanded = String::from_utf8_lossy(&expanded);
            marked.extend(expanded.chars().map(|c| (c, false)));
        }

        marked
    }

    /// GNU cond_expand_word(op, 3) -> expand_word_internal under Q_ARITH:
    /// a `name[sub]` operand region runs expand_array_subscript
    /// (subst.c:11107) — the subscript is expanded once
    /// (expand_subscript_string) and every product byte that could
    /// restart an expansion or delimit a subscript is backslash-quoted
    /// (abstab: `[` `]` `$` `` ` `` `~` `\` `'` `"`), so the later
    /// evalexp/array_expand_index passes see expansion products as data.
    /// `assoc[$key]` with key=`x],b[$(echo uname >&2)` cooks to
    /// `assoc[x\],b\[\$(echo uname >&2)]` — the `\]` stays inside the
    /// subscript and `\$(` never executes.
    fn expand_cond_arith_operand(&mut self, raw: &str) -> String {
        let bytes = raw.as_bytes();
        if !raw.contains('[') {
            // rubash#4452: arithmetic text is data — dequote CTLESC
            // pairs (see conditional_file_unary).
            return crate::executor::markers::dequote_ctlesc_pairs(
                &self.expand_conditional_word(raw),
            );
        }
        let mut output = String::new();
        let mut literal_start = 0usize;
        let mut index = 0usize;
        let mut single = false;
        let mut double = false;
        while index < bytes.len() {
            match bytes[index] {
                b'\\' => index += 1,
                b'\'' if !double => single = !single,
                b'"' if !single => double = !double,
                // `$(`/`${`/backquote bodies own their `[`: `${a[0]}` is a
                // parameter expansion for expand_word_mut, not an operand-level
                // array reference. GNU's arithcomp (test.c:357) sees it after
                // cond word expansion as the resolved value.
                b'`' => index = assoc_skip_substitution(bytes, index),
                b'$' if matches!(bytes.get(index + 1), Some(&b'(') | Some(&b'{')) => {
                    index = assoc_skip_substitution(bytes, index);
                }
                b'[' if !single && !double => {
                    let mut name_start = index;
                    while name_start > literal_start
                        && is_shell_name_char(bytes[name_start - 1] as char)
                    {
                        name_start -= 1;
                    }
                    let closed = name_start < index
                        && is_shell_name_start(bytes[name_start] as char)
                        && assoc_subscript_end(bytes, index) > index + 1
                        && bytes.get(assoc_subscript_end(bytes, index) - 1) == Some(&b']');
                    if !closed {
                        index += 1;
                        continue;
                    }
                    let end = assoc_subscript_end(bytes, index);
                    output.push_str(&crate::executor::markers::dequote_ctlesc_pairs(
                        &self.expand_conditional_word(&raw[literal_start..name_start]),
                    ));
                    output.push_str(&raw[name_start..index]);
                    output.push('[');
                    let expanded = crate::executor::markers::dequote_ctlesc_pairs(
                        &self.expand_subscript_string(&raw[index + 1..end - 1]),
                    );
                    for ch in expanded.chars() {
                        if matches!(ch, '[' | ']' | '$' | '`' | '~' | '\\' | '\'' | '"') {
                            output.push('\\');
                        }
                        output.push(ch);
                    }
                    output.push(']');
                    literal_start = end;
                    index = end;
                    continue;
                }
                _ => {}
            }
            index += 1;
        }
        if literal_start < raw.len() {
            output.push_str(&crate::executor::markers::dequote_ctlesc_pairs(
                &self.expand_conditional_word(&raw[literal_start..]),
            ));
        }
        output
    }

    /// Resolve both operands once. A miss must leave the full conditional
    /// expansion and left-to-right evalexp sequence untouched.
    fn try_fast_numeric_status(&mut self, left: &str, op: &str, right: &str) -> Option<i32> {
        if self.xtrace_enabled() {
            return None;
        }
        let left_val = cond_fast_arith_operand(left, &self.shell_state.env_vars)?;
        let right_val = cond_fast_arith_operand(right, &self.shell_state.env_vars)?;
        let _ = crate::executor::arithmetic::take_arith_eval_error();
        crate::executor::arithmetic::clear_arith_eval_events();
        // Also consumes a pending inversion when tracing is off.
        self.xtrace_conditional_term(op, left, Some(right));
        super::arithmetic::sync_arith_writes(self);
        Some(i32::from(!conditional_numeric_matches(
            left_val, op, right_val,
        )))
    }

    pub(super) fn conditional_numeric_binary_status(
        &mut self,
        left: &str,
        op: &str,
        right: &str,
    ) -> i32 {
        if let Some(status) = self.try_fast_numeric_status(left, op, right) {
            return status;
        }
        let left_expanded = self.expand_cond_arith_operand(left);
        let right_expanded = self.expand_cond_arith_operand(right);
        self.xtrace_conditional_term(op, &left_expanded, Some(&right_expanded));
        // GNU test.c:357 arithcomp -> evalexp: expr.c:1190-1216
        // expr_streval raises err_unboundvar for a bare unset name when
        // unbound_vars_is_error — but only for a name evalexp actually
        // READS (expr.c:1164-1167: `0 && u` short-circuits under noeval
        // and never reads `u`). The evaluator traps at its own read
        // points (rubash#3496), so no text scan may judge the operand
        // first: the pre-#3563 nounset prologue that scanned the
        // expanded text trapped exactly those never-read names
        // (rubash#3563 row 1). A failed evaluation whose category is
        // UnboundVariable takes the fatal nounset path below, with the
        // evaluator's own name; every other failure keeps the
        // arithmetic-error report.

        // GNU execute_cmd.c:4049-4068 -> test.c:357-372 arithcomp -> evalexp:
        // the operands were word-expanded by cond_expand_word (mode 3,
        // Q_ARITH). Under compat>51 arithcomp passes eflag=0, so
        // already_expanded is false and array_expand_index expands indexed
        // subscripts unconditionally (expr.c:1171 — the array_expand_once
        // gate needs already_expanded set). A surviving top-level
        // `$name`/`$(...)` is still readtok junk -> "operand expected"
        // (expr.c:1502-1510), hence no_expand inside the parser.
        let left_eval = self.expand_arith_indexed_subscripts(&left_expanded);
        let left_dynamic = self.arith_dynamic_context();
        // GNU execute_cmd.c:4164 execute_cond_command sets
        // this_command_name = "[[" for the whole conditional; the
        // arithcomp evalexp diagnostics carry that label
        // (rubash#3295).
        let (left_val, left_category) = {
            let _arith_label =
                crate::executor::arithmetic::arith_eval_label_scope(Some("[[".to_string()));
            eval_mutable_arith_value_with_random_flags(
                &left_eval,
                &mut self.shell_state.env_vars,
                Some(&self.shell_state.random_state),
                Some(&left_dynamic),
                true,
                // GNU cond_expand_word (execute_cmd.c:4024) word-expands
                // the operand before arithcomp's evalexp, so an empty
                // subscript expansion is the empty-bracket token
                // (rubash#3252).
                true,
                Some(&self.shell_state.variables),
            )
        };
        let Some(left_val) = left_val else {
            if left_category
                == Some(crate::executor::arithmetic::ArithmeticErrorCategory::UnboundVariable)
            {
                if let Some(status) = self.conditional_nounset_eval_trap() {
                    return status;
                }
            }
            self.flush_arith_diags();
            self.report_conditional_arithmetic_error(&left_eval);
            return 1;
        };
        self.flush_arith_diags();
        // rubash#404: GNU test.c:357-372 arithcomp -> evalexp binds the
        // operand's assignment side effects into the one variable store, so
        // the next parameter expansion sees them (`n=1; x='n+=2';
        // [[ x -eq 3 ]]; echo $n` prints 3). The evaluator wrote env_vars
        // only; sync the typed variables map at this boundary like the
        // `(( ))` / `let` / subscript evaluators do.
        super::arithmetic::sync_arith_writes(self);
        let right_eval = self.expand_arith_indexed_subscripts(&right_expanded);
        let right_dynamic = self.arith_dynamic_context();
        let (right_val, right_category) = {
            let _arith_label =
                crate::executor::arithmetic::arith_eval_label_scope(Some("[[".to_string()));
            eval_mutable_arith_value_with_random_flags(
                &right_eval,
                &mut self.shell_state.env_vars,
                Some(&self.shell_state.random_state),
                Some(&right_dynamic),
                true,
                // Same expand-entry law as the left operand above
                // (rubash#3252).
                true,
                Some(&self.shell_state.variables),
            )
        };
        let Some(right_val) = right_val else {
            if right_category
                == Some(crate::executor::arithmetic::ArithmeticErrorCategory::UnboundVariable)
            {
                if let Some(status) = self.conditional_nounset_eval_trap() {
                    return status;
                }
            }
            self.flush_arith_diags();
            self.report_conditional_arithmetic_error(&right_eval);
            return 1;
        };
        self.flush_arith_diags();
        super::arithmetic::sync_arith_writes(self);
        i32::from(!conditional_numeric_matches(left_val, op, right_val))
    }

    /// The `set -u` side of GNU's arithcomp evaluation (expr.c:1190-1216
    /// expr_streval -> err_unboundvar), judged by the evaluator itself:
    /// a failed operand evaluation whose category is UnboundVariable
    /// carries the name expr_streval trapped — the name actually read,
    /// after noeval short-circuits and assignment-target exclusions
    /// (rubash#3563 row 1: the text scan this replaces trapped `u` in
    /// `0 && u`, a name evalexp never reads). On a trap, mirror
    /// expand_conditional_word's FATAL branch — print the diagnostic
    /// through the conditional's fd 2 and park the fatal status for
    /// execute_conditional_command_with_redirects to unwind with the
    /// FORCE_EOF / interactive-DISCARD classes (rubash#1709).
    /// Returns None when the evaluator recorded no name, so the caller
    /// falls through to its arithmetic-error report.
    fn conditional_nounset_eval_trap(&mut self) -> Option<i32> {
        if !self.shell_state.env_vars.shell_option_enabled("nounset") {
            return None;
        }
        let name = super::arithmetic::take_arith_unbound_name()?;
        let line = format!(
            "{}{}: {}\n",
            self.diagnostic_prefix(),
            name,
            "unbound variable"
        );
        self.write_diagnostic_fd2(line.as_bytes());
        self.exit_code = if self.expansion_error_is_interactive_discard() {
            self.note_unit_expansion_error_discard();
            1
        } else {
            self.expansion_fatal_status()
        };
        self.conditional_fatal_status.set(Some(self.exit_code));
        self.command_expansion_failed.set(true);
        self.conditional_expansion_fatal.set(true);
        Some(self.exit_code)
    }
}

#[cfg(test)]
mod conditional_pattern_tests {
    //! GNU `[[ a -op b ]]` comparison verdict (test.c:357 arithcomp compares
    //! the two `intmax_t` results). Shared by the literal whitelist and the
    //! full expand+eval path so the two spellings cannot drift.
    //!
    //! rubash#1092: the unquoted `[[ == ]]` RHS keeps `\\` as a literal
    //! backslash for the matcher (GNU execute_cmd.c COND_BINARY
    //! patmatch arm + subst.c:4077 cond_expand_word special=1: no quote
    //! removal; sm_loop.c:121 `\\` arm), while expansion-produced `\`
    //! keeps its escape meaning. Cooked RHS spellings below mimic the
    //! lexer: unquoted `a\\b` cooks to `a\x14b` (DATA_BACKSLASH),
    //! `'a\b'` cooks to `a\b` (span bytes verbatim).
    use crate::executor::Executor;

    #[test]
    fn cond_rhs_double_backslash_is_literal_backslash() {
        let mut executor = Executor::new();
        // `[[ ab == a\\b ]]`: no match (GNU rc=1).
        assert!(!executor.conditional_string_binary("ab", "==", "a\u{14}b"));
        // `[[ 'a\b' == a\\b ]]`: match (GNU rc=0).
        assert!(executor.conditional_string_binary("a\\b", "==", "a\u{14}b"));
        // `[[ ab == a\b ]]` (cooked `ab`, like GNU's
        // pass_next_character consuming the quote): match.
        assert!(executor.conditional_string_binary("ab", "==", "ab"));
        // `!=` is the negation over the same pattern reading.
        assert!(executor.conditional_string_binary("ab", "!=", "a\u{14}b"));
        assert!(!executor.conditional_string_binary("a\\b", "!=", "a\u{14}b"));
    }

    #[test]
    fn cond_rhs_expansion_backslash_keeps_escape_meaning() {
        let mut executor = Executor::new();
        executor.set_env("x", "a\\b");
        // x='a\b'; `[[ ab == $x ]]` matches (GNU rc=0): the value's `\`
        // is an escape quoting `b`, unlike lex-level `\\`.
        assert!(executor.conditional_string_binary("ab", "==", "$x"));
        // ...and it does not match a literal-backslash word.
        assert!(!executor.conditional_string_binary("a\\b", "==", "$x"));
    }
}

#[cfg(test)]
mod conditional_numeric_fast_tests {
    use crate::executor::Executor;

    #[test]
    fn compiled_operands_reload_bindings_and_decline_side_effects() {
        let mut executor = Executor::new();
        executor.set_env("n", "5");
        assert_eq!(
            executor.try_fast_numeric_status("n*2+1", "-eq", "n+6"),
            Some(0)
        );
        executor.set_env("n", "6");
        assert_eq!(
            executor.try_fast_numeric_status("n*2+1", "-eq", "n+6"),
            Some(1)
        );

        for operand in [
            "n++", "++n", "n+=1", "n/0", "RANDOM+1", "$n+1", "n[0]+1", "n+",
        ] {
            assert_eq!(
                executor.try_fast_numeric_status("n+1", "-eq", operand),
                None,
                "{operand}"
            );
        }
        // The left write must happen exactly once, before the right read.
        assert_eq!(
            executor.conditional_numeric_binary_status("n++", "-eq", "n-1"),
            0
        );
        assert_eq!(executor.try_fast_numeric_status("n+1", "-eq", "8"), Some(0));

        for value in ["010", "1+1", "9223372036854775808"] {
            executor.set_env("n", value);
            assert_eq!(executor.try_fast_numeric_status("n+1", "-eq", "9"), None);
        }
    }

    #[test]
    fn plain_variable_operands_match_slow_arithmetic() {
        let mut executor = Executor::new();
        executor.set_env("cft_i", "5");
        assert_eq!(
            executor.conditional_numeric_binary_status("cft_i", "-lt", "50000"),
            0
        );
        assert_eq!(
            executor.conditional_numeric_binary_status("$cft_i", "-lt", "50000"),
            0
        );
        assert_eq!(
            executor.conditional_numeric_binary_status("$cft_i", "-gt", "50000"),
            1
        );

        executor.set_env("cft_i", "010");
        assert_eq!(
            executor.conditional_numeric_binary_status("cft_i", "-eq", "8"),
            0
        );
        executor.set_env("cft_i", "1+1");
        assert_eq!(
            executor.conditional_numeric_binary_status("$cft_i", "-eq", "2"),
            0
        );
    }
}

#[cfg(test)]
mod conditional_regex_cache_tests {
    use super::*;
    use std::rc::Rc;

    fn clear_cache() {
        CONDITIONAL_REGEX_CACHE.with(|cache| cache.borrow_mut().clear());
    }

    fn test_key(
        pattern: &str,
        case_insensitive: bool,
        byte_mode: bool,
    ) -> ConditionalRegexCacheKey {
        ConditionalRegexCacheKey::new(pattern, byte_mode, case_insensitive)
    }

    fn test_lookup(
        pattern: &str,
        case_insensitive: bool,
        byte_mode: bool,
    ) -> Option<ConditionalRegexCompileResult> {
        conditional_regex_cache_lookup(pattern, byte_mode, case_insensitive)
    }

    #[test]
    fn cache_hit_returns_same_rc_for_identical_inputs() {
        clear_cache();
        let executor = Executor::new();
        let pattern = "^(abc)([0-9]+)$";

        let first = executor
            .compile_conditional_regex(pattern)
            .expect("valid pattern should compile");
        let second = executor
            .compile_conditional_regex(pattern)
            .expect("cached pattern should compile");

        assert!(
            Rc::ptr_eq(&first, &second),
            "cache hit must hand out the same Rc instead of cloning the compiled regex"
        );
    }

    #[test]
    fn cache_separates_case_insensitive_and_byte_mode_keys() {
        clear_cache();
        let executor = Executor::new();
        let pattern = "^(abc)$";

        let cs_text = Rc::new(
            executor
                .compile_conditional_regex_uncached(pattern, false, false)
                .expect("compile case-sensitive text"),
        );
        let ci_text = Rc::new(
            executor
                .compile_conditional_regex_uncached(pattern, true, false)
                .expect("compile case-insensitive text"),
        );
        let cs_bytes = Rc::new(
            executor
                .compile_conditional_regex_uncached(pattern, false, true)
                .expect("compile case-sensitive bytes"),
        );

        conditional_regex_cache_store(test_key(pattern, false, false), Ok(cs_text.clone()));
        conditional_regex_cache_store(test_key(pattern, true, false), Ok(ci_text.clone()));
        conditional_regex_cache_store(test_key(pattern, false, true), Ok(cs_bytes.clone()));

        let hit_cs_text = test_lookup(pattern, false, false)
            .expect("case-sensitive text entry")
            .expect("stored case-sensitive text compile");
        let hit_ci_text = test_lookup(pattern, true, false)
            .expect("case-insensitive text entry")
            .expect("stored case-insensitive text compile");
        let hit_cs_bytes = test_lookup(pattern, false, true)
            .expect("case-sensitive byte entry")
            .expect("stored case-sensitive byte compile");

        assert!(Rc::ptr_eq(&hit_cs_text, &cs_text));
        assert!(Rc::ptr_eq(&hit_ci_text, &ci_text));
        assert!(Rc::ptr_eq(&hit_cs_bytes, &cs_bytes));
        assert!(hit_cs_text.captures("ABC", b"ABC").is_none());
        assert!(hit_ci_text.captures("ABC", b"ABC").is_some());
        assert!(matches!(&*hit_cs_bytes, CompiledConditionalRegex::Bytes(_)));
        assert!(matches!(&*hit_cs_text, CompiledConditionalRegex::Text(_)));
    }

    #[test]
    fn cache_evicts_least_recently_used_entry_at_capacity() {
        clear_cache();
        let executor = Executor::new();
        let compiled = Rc::new(
            executor
                .compile_conditional_regex_uncached("^a$", false, false)
                .expect("compile cache-fill pattern"),
        );
        let key = |index: usize| test_key(&format!("^p{index}$"), false, false);

        for index in 0..CONDITIONAL_REGEX_CACHE_CAP {
            conditional_regex_cache_store(key(index), Ok(compiled.clone()));
        }
        assert_eq!(
            CONDITIONAL_REGEX_CACHE.with(|cache| cache.borrow().len()),
            CONDITIONAL_REGEX_CACHE_CAP
        );

        // Refresh entry 0, then insert one more entry. Entry 1 is now the
        // least-recently-used tail and must be the one evicted.
        assert!(test_lookup("^p0$", false, false).is_some());
        conditional_regex_cache_store(key(CONDITIONAL_REGEX_CACHE_CAP), Ok(compiled));

        assert_eq!(
            CONDITIONAL_REGEX_CACHE.with(|cache| cache.borrow().len()),
            CONDITIONAL_REGEX_CACHE_CAP
        );
        assert!(test_lookup("^p0$", false, false).is_some());
        assert!(test_lookup("^p1$", false, false).is_none());
        assert!(test_lookup(&format!("^p{CONDITIONAL_REGEX_CACHE_CAP}$"), false, false).is_some());
    }

    #[test]
    fn invalid_patterns_fail_with_lightweight_error_and_are_cached() {
        clear_cache();
        let executor = Executor::new();
        let case_insensitive =
            crate::builtins::shopt::option_enabled(&executor.shell_state.env_vars, "nocasematch");
        let byte_mode = conditional_regex_byte_mode();

        for pattern in ["[[:invalid:]]", "*abc", "a{,2}", "("] {
            let first = executor.compile_conditional_regex(pattern);
            assert!(
                matches!(first, Err(ConditionalRegexCompileError)),
                "pattern {pattern:?} should fail with the lightweight error type"
            );
            let cached = test_lookup(pattern, case_insensitive, byte_mode)
                .expect("failure should be cached");
            assert!(
                matches!(cached, Err(ConditionalRegexCompileError)),
                "cached failure for {pattern:?} should use the lightweight error type"
            );
            let second = executor.compile_conditional_regex(pattern);
            assert!(
                matches!(second, Err(ConditionalRegexCompileError)),
                "cache hit for {pattern:?} should fail cleanly"
            );
        }
    }
}

#[cfg(test)]
mod cond_zero_alloc_equiv_tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::parser::parse;

    /// Legacy `execute_conditional_command` path (without the plain unary/binary
    /// fast path) retained in tests to verify exact behavioral equivalence.
    fn execute_conditional_command_legacy(
        executor: &mut Executor,
        command: &crate::parser::ConditionalCommand,
    ) -> i32 {
        let span_targets: Vec<(String, Vec<String>)> = command
            .args
            .iter()
            .zip(&command.arg_metadata)
            .filter_map(|(arg, metadata)| {
                if metadata.process_substitutions.is_empty() {
                    None
                } else {
                    Some((
                        arg.clone(),
                        metadata
                            .process_substitutions
                            .iter()
                            .map(|substitution| substitution.target.clone())
                            .collect(),
                    ))
                }
            })
            .collect();
        let raw_entries: Vec<(String, String)> = command
            .args
            .iter()
            .zip(&command.arg_metadata)
            .filter(|&(_arg, metadata)| !metadata.raw.is_empty())
            .map(|(arg, metadata)| (arg.clone(), metadata.raw.clone()))
            .collect();
        let _raw_guard = ConditionalArgRawsGuard::push(raw_entries);
        let saved_span_targets =
            std::mem::replace(&mut executor.conditional_procsub_span_targets, span_targets);
        let status = if let Some(status) =
            executor.conditional_status_with_metadata(&command.args, &command.arg_metadata)
        {
            status
        } else {
            executor.execute_conditional(&command.args)
        };
        executor.conditional_procsub_span_targets = saved_span_targets;
        status
    }

    fn assert_cond_matches_legacy(setup: &str, cond_script: &str, expect_fast: bool) {
        let mut ex_new = Executor::new();
        let mut ex_old = Executor::new();
        if !setup.is_empty() {
            let setup_ast = parse(&tokenize(setup));
            ex_new.execute_ast(&setup_ast).expect("setup new");
            ex_old.execute_ast(&setup_ast).expect("setup old");
        }
        let cond_ast = parse(&tokenize(cond_script));
        let cond_cmd = cond_ast
            .commands
            .iter()
            .find_map(|c| c.conditional_command.as_ref())
            .expect("expected ConditionalCommand");
        if expect_fast {
            assert!(
                ex_new
                    .try_fast_plain_conditional_command(cond_cmd)
                    .is_some(),
                "expected fast path for {cond_script}"
            );
        }
        let new_status = ex_new.execute_conditional_command(cond_cmd);
        let old_status = execute_conditional_command_legacy(&mut ex_old, cond_cmd);
        assert_eq!(
            new_status, old_status,
            "mismatch for setup={setup:?} cond={cond_script:?}"
        );
    }

    #[test]
    fn cond_zero_alloc_fast_path_matches_legacy_on_unary_and_binary() {
        let setup = r#"s="foobar123"; empty=""; pat="foo*""#;
        for (cond, expect_fast) in [
            ("[[ -n $s ]]", true),
            ("[[ -z $s ]]", true),
            ("[[ -n $empty ]]", true),
            ("[[ -z $empty ]]", true),
            ("[[ -n literal ]]", true),
            ("[[ $s == foo* ]]", true),
            ("[[ $s == bar* ]]", true),
            ("[[ $s != bar ]]", true),
            ("[[ $s != foo* ]]", true),
            ("[[ $s == $pat ]]", true),
            ("[[ $s = foobar123 ]]", true),
            (r#"[[ $s == "foo*" ]]"#, false),
            (r#"[[ $s == 'foo*' ]]"#, false),
            ("[[ $unset_var == '' ]]", false),
            ("[[ -n $unset_var ]]", false),
        ] {
            assert_cond_matches_legacy(setup, cond, expect_fast);
        }
    }

    #[test]
    fn cond_zero_alloc_respects_nocasematch_extglob_and_special_vars() {
        assert_cond_matches_legacy(
            r#"shopt -s nocasematch; s="foobar123""#,
            "[[ $s == FOO* ]]",
            true,
        );
        assert_cond_matches_legacy(
            r#"shopt -s extglob; s="foobar123""#,
            "[[ $s == @(foo|bar)* ]]",
            false,
        );
        assert_cond_matches_legacy(
            r#"arr=(one two); declare -n ref=arr"#,
            "[[ $ref == one ]]",
            false,
        );
        assert_cond_matches_legacy(r#"declare x"#, "[[ -z $x ]]", false);
    }
}
