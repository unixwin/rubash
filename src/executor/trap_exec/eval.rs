use std::rc::Rc;

use super::*;
use crate::executor::compound_exec::compound_command_has_redirects;
use crate::executor::runtime_parse_cache::{
    EvalRead, EvalReads, RuntimeParseKind, EVAL_READS_MAX_SOURCE_BYTES,
};

/// Tokenize and parse one read of an eval string. GNU eval reports errors
/// with the caller line numbering: the string lines continue the script
/// line counter (posix2.tests: "eval: line 199: syntax error ...").
fn parse_eval_source(source: &str, caller_line: usize, posix_mode: bool) -> Ast {
    let mut tokens = crate::lexer::tokenize_with_initial_posix(source, posix_mode);
    if caller_line > 1 {
        for token in tokens.iter_mut() {
            token.position += caller_line - 1;
            // rubash#3605: end_position shares position's line space.
            token.end_position += caller_line - 1;
            // rubash#3605: the gather end line shifts in lockstep
            // (see script_driver.rs).
            token.heredoc_end_line = token.heredoc_end_line.map(|line| line + caller_line - 1);
        }
    }
    crate::parser::parse_with_options(
        &tokens,
        crate::parser::ParseLoopOptions {
            stray_close_is_error: true,
            diagnostic_text: None,
            source_text: Some(source.into()),
            source_line_offset: caller_line.saturating_sub(1),
        },
    )
}

/// No syntax-error marker and no read-time substitution error anywhere, so
/// the screens a fresh parse goes through leave it as it is.
fn eval_parse_is_clean(ast: &Ast) -> bool {
    !ast.commands
        .iter()
        .any(crate::script_driver::command_tree_has_parse_error)
        && crate::executor::command_substitution::read_time_body_error(&ast.commands, 0).is_none()
}

/// The parser state a recorded read depends on: posix, extglob gate,
/// expand_aliases, alias generation.
type EvalReadState = (bool, bool, bool, u64);

fn eval_command_has_no_redirects(cmd: &CommandNode) -> bool {
    cmd.redirects.is_empty()
        && cmd.redirect_in.is_none()
        && cmd.redirect_out.is_none()
        && cmd.append.is_none()
        && cmd.redirect_err.is_none()
        && cmd.redirect_err_append.is_none()
        && cmd.heredoc.is_none()
        && cmd.heredoc_body.is_none()
        && cmd.here_string.is_none()
        && cmd.here_string_carrier.is_none()
        && cmd.heredoc_redirects.is_empty()
}

fn eval_source_needs_reparse_cleanup(source: &str) -> bool {
    source
        .bytes()
        .any(|b| !(((0x20..0x7f).contains(&b) && b != b'`') || b == b'\n' || b == b'\t'))
}

fn eval_source_has_delimiter_bytes(source: &str) -> bool {
    source.bytes().any(|b| {
        matches!(
            b,
            b'(' | b')' | b'{' | b'}' | b'\'' | b'"' | b'`' | b'\\' | b'[' | b']' | b'<'
        )
    })
}

#[inline]
fn eval_is_special_var_name(name: &str) -> bool {
    // GNU variables.c:1558 get_bash_command reads the executing command,
    // not the stored scalar. Leave every live parameter to the evaluator.
    Executor::is_live_parameter_name(name)
        || matches!(
            name,
            "BASH_ALIASES"
                | "BASH_CMDS"
                | "BASH_COMPAT"
                | "DIRSTACK"
                | "COMP_WORDS"
                | "BASH_LINENO"
                | "BASH_ARGC"
                | "BASH_ARGV"
                | "BASH_REMATCH"
                | "POSIXLY_CORRECT"
                | "PPID"
                | "UID"
                | "EUID"
                | "SHLVL"
                | "OPTIND"
                | "PWD"
                | "OLDPWD"
                | "_"
        )
}

#[inline]
fn eval_is_safe_bare_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'_' | b'.' | b'/' | b'-' | b'+' | b':' | b'@' | b',' | b'%'
        )
}

enum EvalFastRhs<'a> {
    Literal(&'a str),
    Var(&'a str),
}

fn eval_parse_fast_rhs(rhs: &str, allow_var: bool) -> Option<EvalFastRhs<'_>> {
    let bytes = rhs.as_bytes();
    if bytes.is_empty() {
        return Some(EvalFastRhs::Literal(""));
    }
    if bytes.len() >= 2 && bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'' {
        let inner = &rhs[1..rhs.len() - 1];
        if inner.bytes().all(|b| b >= 0x20 && b != 0x7f && b != b'\'') {
            return Some(EvalFastRhs::Literal(inner));
        }
        return None;
    }
    if bytes.len() >= 2 && bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"' {
        let inner = &rhs[1..rhs.len() - 1];
        if inner
            .bytes()
            .all(|b| b >= 0x20 && b != 0x7f && !matches!(b, b'"' | b'$' | b'`' | b'\\'))
        {
            return Some(EvalFastRhs::Literal(inner));
        }
        if allow_var {
            if let Some(var) = eval_parse_simple_var_ref(inner) {
                return Some(EvalFastRhs::Var(var));
            }
        }
        return None;
    }
    if allow_var {
        if let Some(var) = eval_parse_simple_var_ref(rhs) {
            return Some(EvalFastRhs::Var(var));
        }
    }
    if bytes.iter().copied().all(eval_is_safe_bare_byte) {
        return Some(EvalFastRhs::Literal(rhs));
    }
    None
}

fn eval_parse_simple_var_ref(text: &str) -> Option<&str> {
    let rest = text.strip_prefix('$')?;
    let name = rest
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .unwrap_or(rest);
    if !crate::builtins::setattr::value::valid_identifier(name) || eval_is_special_var_name(name) {
        return None;
    }
    Some(name)
}

fn eval_parse_single_assignment(text: &str, allow_var: bool) -> Option<(&str, EvalFastRhs<'_>)> {
    let (name, rhs) = text.split_once('=')?;
    if !crate::builtins::setattr::value::valid_identifier(name) || eval_is_special_var_name(name) {
        return None;
    }
    let rhs = eval_parse_fast_rhs(rhs, allow_var)?;
    Some((name, rhs))
}

fn eval_parse_clean_i64(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let (neg, digits) = if bytes[0] == b'-' {
        (true, &bytes[1..])
    } else {
        (false, bytes)
    };
    if digits.is_empty() || digits.len() > 18 {
        return None;
    }
    if digits.len() > 1 && digits[0] == b'0' {
        return None;
    }
    if neg && digits == b"0" {
        return None;
    }
    let mut acc: i64 = 0;
    for &b in digits {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc * 10 + (b - b'0') as i64;
    }
    Some(if neg { -acc } else { acc })
}

/// Parse a simple side-effect-free-except-target `(( expr ))` command:
/// `VAR += INT`, `VAR -= INT`, `VAR = INT`, `VAR++`, `++VAR`, `VAR--`, `--VAR`.
fn eval_parse_simple_arith_cmd(source: &str) -> Option<(&str, u8, i64)> {
    let trimmed = source.trim_matches([' ', '\t']);
    let inner = trimmed.strip_prefix("((")?.strip_suffix("))")?;
    if inner.bytes().any(|b| {
        matches!(
            b,
            b'(' | b')'
                | b'$'
                | b'`'
                | b'\''
                | b'"'
                | b'\\'
                | b';'
                | b'\n'
                | b'['
                | b']'
                | b'<'
                | b'>'
                | b'|'
                | b'&'
        )
    }) {
        return None;
    }
    let body = inner.trim_matches([' ', '\t']);
    if let Some(name) = body.strip_prefix("++") {
        let name = name.trim_matches([' ', '\t']);
        if crate::builtins::setattr::value::valid_identifier(name)
            && !eval_is_special_var_name(name)
        {
            return Some((name, b'+', 1));
        }
        return None;
    }
    if let Some(name) = body.strip_prefix("--") {
        let name = name.trim_matches([' ', '\t']);
        if crate::builtins::setattr::value::valid_identifier(name)
            && !eval_is_special_var_name(name)
        {
            return Some((name, b'-', 1));
        }
        return None;
    }
    if let Some(name) = body.strip_suffix("++") {
        let name = name.trim_matches([' ', '\t']);
        if crate::builtins::setattr::value::valid_identifier(name)
            && !eval_is_special_var_name(name)
        {
            return Some((name, b'P', 1));
        }
        return None;
    }
    if let Some(name) = body.strip_suffix("--") {
        let name = name.trim_matches([' ', '\t']);
        if crate::builtins::setattr::value::valid_identifier(name)
            && !eval_is_special_var_name(name)
        {
            return Some((name, b'M', 1));
        }
        return None;
    }
    if let Some((lhs, rhs)) = body.split_once("+=") {
        let name = lhs.trim_matches([' ', '\t']);
        let val = eval_parse_clean_i64(rhs.trim_matches([' ', '\t']))?;
        if crate::builtins::setattr::value::valid_identifier(name)
            && !eval_is_special_var_name(name)
        {
            return Some((name, b'+', val));
        }
        return None;
    }
    if let Some((lhs, rhs)) = body.split_once("-=") {
        let name = lhs.trim_matches([' ', '\t']);
        let val = eval_parse_clean_i64(rhs.trim_matches([' ', '\t']))?;
        if crate::builtins::setattr::value::valid_identifier(name)
            && !eval_is_special_var_name(name)
        {
            return Some((name, b'-', val));
        }
        return None;
    }
    if let Some((lhs, rhs)) = body.split_once('=') {
        let name = lhs.trim_matches([' ', '\t']);
        let val = eval_parse_clean_i64(rhs.trim_matches([' ', '\t']))?;
        if crate::builtins::setattr::value::valid_identifier(name)
            && !eval_is_special_var_name(name)
        {
            return Some((name, b'=', val));
        }
        return None;
    }
    None
}

fn eval_is_plain_colon_noop(source: &str) -> bool {
    let trimmed = source.trim_matches([' ', '\t']);
    if trimmed == ":" {
        return true;
    }
    let Some(rest) = trimmed.strip_prefix(':') else {
        return false;
    };
    if !rest.starts_with([' ', '\t']) {
        return false;
    }
    rest.bytes()
        .all(|b| b == b' ' || b == b'\t' || eval_is_safe_bare_byte(b))
}

impl Executor {
    /// Fast path for simple, redirect-free `eval` commands when no
    /// debug/xtrace/verbose/noexec hooks are active:
    /// 1. Single plain/quoted/indirect scalar assignment (`x=val`, `x='a b'`,
    ///    `x="a b"`, `x=$var`, `x="$var"`).
    /// 2. Multiple literal scalar assignments separated by spaces or `;`
    ///    (`x=1 y=2`, `x=1; y=2`).
    /// 3. Simple arithmetic update command (`((s+=1))`, `((s++))`, `((s=0))`).
    /// 4. Plain `:` no-op command (`: ...`) when `:` is neither aliased nor a
    ///    shell function.
    fn try_execute_eval_plain_assignment(&mut self, cmd: &CommandNode, source: &str) -> bool {
        if !eval_command_has_no_redirects(cmd)
            || self.xtrace_enabled()
            || self.noexec_enabled()
            || self.shell_state.env_vars.shell_option_enabled("verbose")
            || crate::builtins::trap::has_active_trap_action(
                &self.shell_state.env_vars,
                "DEBUG",
                "__RUBASH_TRAP_DEBUG",
            )
            || self.debugger_session_here()
        {
            return false;
        }
        let trimmed = source.trim_matches([' ', '\t']);
        if trimmed.is_empty() {
            return false;
        }

        // Fast lane 1: single assignment (literal, single/double quoted, or `$var`).
        if let Some((name, rhs)) = eval_parse_single_assignment(trimmed, true) {
            return self.exec_eval_fast_single_assign(name, rhs);
        }

        // Fast lane 2: simple `(( ... ))` arithmetic command.
        if trimmed.starts_with("((") {
            if let Some((name, op, delta)) = eval_parse_simple_arith_cmd(trimmed) {
                let attrs = self.shell_state.env_vars.attr_of(name);
                if attrs.array
                    || attrs.assoc
                    || attrs.nameref
                    || attrs.readonly
                    || attrs.declared_unset
                {
                    return false;
                }
                let Some(cur_str) = self.shell_state.env_vars.get(name) else {
                    return false;
                };
                let Some(cur) = eval_parse_clean_i64(cur_str) else {
                    return false;
                };
                let (new_val, expr_val) = match op {
                    b'+' => {
                        let Some(v) = cur.checked_add(delta) else {
                            return false;
                        };
                        (v, v)
                    }
                    b'-' => {
                        let Some(v) = cur.checked_sub(delta) else {
                            return false;
                        };
                        (v, v)
                    }
                    b'P' => {
                        let Some(v) = cur.checked_add(1) else {
                            return false;
                        };
                        (v, cur)
                    }
                    b'M' => {
                        let Some(v) = cur.checked_sub(1) else {
                            return false;
                        };
                        (v, cur)
                    }
                    b'=' => (delta, delta),
                    _ => return false,
                };
                if expr_val == 0
                    && (self.errexit_enabled()
                        || crate::builtins::trap::has_active_trap_action(
                            &self.shell_state.env_vars,
                            "ERR",
                            "__RUBASH_TRAP_ERR",
                        ))
                {
                    return false;
                }
                let ok = self.apply_shell_assignment(name, new_val.to_string(), None);
                if !ok {
                    return false;
                }
                self.exit_code = if expr_val != 0 { 0 } else { 1 };
                self.compound_redirect_failed.set(false);
                return true;
            }
            return false;
        }

        // Fast lane 3: plain `:` no-op command.
        if eval_is_plain_colon_noop(trimmed)
            && !self.shell_state.functions.contains_key(":")
            && !self.shell_state.aliases.contains_key(":")
            && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, ":")
        {
            self.exit_code = 0;
            self.compound_redirect_failed.set(false);
            return true;
        }

        // Fast lane 4: multiple plain literal assignments separated by `;` or
        // ASCII whitespace (`x=1 y=2`, `x=1; y=2`). All tokens are validated
        // before any mutation so partial writes can never occur.
        if trimmed.contains([' ', '\t', ';'])
            && !trimmed.contains(['\'', '"', '$', '`', '\\', '\n'])
        {
            let mut pairs: Vec<(&str, &str)> = Vec::new();
            // GNU parse.y:1373,1401 simple_list allows one trailing
            // separator, but each interior separator needs two commands.
            for stmt in trimmed.strip_suffix(';').unwrap_or(trimmed).split(';') {
                let stmt = stmt.trim_matches([' ', '\t']);
                if stmt.is_empty() {
                    return false;
                }
                for word in stmt.split([' ', '\t']).filter(|w| !w.is_empty()) {
                    let Some((name, EvalFastRhs::Literal(val))) =
                        eval_parse_single_assignment(word, false)
                    else {
                        return false;
                    };
                    let attrs = self.shell_state.env_vars.attr_of(name);
                    if attrs.integer
                        || attrs.array
                        || attrs.assoc
                        || attrs.nameref
                        || attrs.readonly
                    {
                        return false;
                    }
                    pairs.push((name, val));
                }
            }
            if !pairs.is_empty() {
                for (name, val) in pairs {
                    if !self.apply_shell_assignment(name, val.to_string(), None) {
                        self.exit_code = 1;
                        self.compound_redirect_failed.set(false);
                        return true;
                    }
                }
                self.exit_code = 0;
                self.compound_redirect_failed.set(false);
                return true;
            }
        }

        false
    }

    fn exec_eval_fast_single_assign(&mut self, name: &str, rhs: EvalFastRhs<'_>) -> bool {
        let attrs = self.shell_state.env_vars.attr_of(name);
        if attrs.integer || attrs.array || attrs.assoc || attrs.nameref || attrs.readonly {
            return false;
        }
        let value = match rhs {
            EvalFastRhs::Literal(lit) => lit.to_string(),
            EvalFastRhs::Var(src) => {
                let src_attrs = self.shell_state.env_vars.attr_of(src);
                if src_attrs.nameref
                    || src_attrs.array
                    || src_attrs.assoc
                    || src_attrs.declared_unset
                {
                    return false;
                }
                match self.shell_state.env_vars.get(src) {
                    Some(v) => {
                        if crate::executor::markers::contains_word_marker_bytes(v) {
                            return false;
                        }
                        v.clone()
                    }
                    None => {
                        if self.shell_state.env_vars.shell_option_enabled("nounset") {
                            return false;
                        }
                        String::new()
                    }
                }
            }
        };
        let ok = self.apply_shell_assignment(name, value, None);
        self.exit_code = if ok { 0 } else { 1 };
        self.compound_redirect_failed.set(false);
        true
    }

    pub(in crate::executor) fn execute_eval(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        let raw_args = &cmd.words[1..];
        let needs_option_diag = raw_args.first().is_some_and(|first| {
            first == "--help" || (first.starts_with('-') && first != "-" && first != "--")
        });
        if needs_option_diag {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let prefix = self.diagnostic_prefix();
            if let crate::builtins::eval::EvalAction::Complete(status) =
                crate::builtins::eval::execute_with_io(
                    raw_args.iter().map(String::as_str),
                    &prefix,
                    &mut stdout,
                    &mut stderr,
                )?
            {
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                self.exit_code = status;
                // rubash#2117: eval's option faces (an invalid option,
                // --help) return EX_USAGE (builtins/eval.def:
                // CASE_HELPOPT / the invalidopt return) — a special
                // builtin's usage error marks special_builtin_failed
                // (execute_cmd.c:4886-4888). The Complete arm's status
                // vocabulary is only success or this face; statuses of
                // the executed string ride the Execute arm and never
                // mark it (an inner command's plain 2 is not > EX_SHERRBASE).
                if status == crate::builtins::eval::EX_USAGE {
                    self.special_builtin_failed.set(true);
                }
                return Ok(());
            }
        }

        let start = usize::from(raw_args.first().map(String::as_str) == Some("--"));
        let operands = &raw_args[start..];
        if operands.is_empty() {
            self.write_buffered_builtin_output(cmd, &[], &[])?;
            self.exit_code = 0;
            return Ok(());
        }

        let source: std::borrow::Cow<'_, str> = if operands.len() == 1 {
            std::borrow::Cow::Borrowed(operands[0].as_str())
        } else {
            let total_len: usize =
                operands.iter().map(String::len).sum::<usize>() + operands.len() - 1;
            let mut joined = String::with_capacity(total_len);
            for (idx, word) in operands.iter().enumerate() {
                if idx > 0 {
                    joined.push(' ');
                }
                joined.push_str(word);
            }
            std::borrow::Cow::Owned(joined)
        };

        let source: std::borrow::Cow<'_, str> = if eval_source_needs_reparse_cleanup(&source) {
            std::borrow::Cow::Owned(eval_source_for_reparse(&source))
        } else {
            source
        };

        if self.try_execute_eval_plain_assignment(cmd, &source) {
            if self.respawn_payload_face.get() == 4 {
                self.respawn_payload_face.set(0);
            }
            return Ok(());
        }

        self.write_buffered_builtin_output(cmd, &[], &[])?;
        // With nothing to bind, the bracket below only consumes the
        // one-shot respawn face (rubash#4046).
        if !compound_command_has_redirects(cmd) {
            if self.respawn_payload_face.get() == 4 {
                self.respawn_payload_face.set(0);
            }
            return self.execute_eval_execute_arm(cmd, &source);
        }
        // GNU execute_cmd.c:5606-5614 (execute_builtin_or_function)
        // runs a builtin under its own do_redirections (redir.c
        // do_redirection_internal, RX_UNDOABLE): eval's INPUT
        // redirections — `< file`, heredocs, here-strings, numbered
        // inputs — bind for the whole parse_and_execute, so the
        // reparsed body's commands read eval's descriptors, not the
        // ambient stdin (rubash#4158: they were never installed, the
        // body read the caller's stdin and hung on a live one). The
        // ordinary redirect plan (with_command_input_redirects)
        // installs them; the output half keeps its existing
        // application inside execute_eval_source and nests under
        // this binding.
        self.with_loop_fd_heredocs(cmd, |executor| {
            executor.with_command_input_redirects(cmd, |executor| {
                executor.execute_eval_execute_arm(cmd, &source)
            })
        })
    }

    /// The Execute arm of execute_eval, run under the eval command's
    /// own bound redirections (see the call site). Split out so the
    /// binding scope wraps every exit path of the arm at once.
    fn execute_eval_execute_arm(
        &mut self,
        cmd: &CommandNode,
        source: &str,
    ) -> Result<(), ExecuteError> {
        // A string with reads on record already passed the screens below,
        // which depend on nothing but the text and the key.
        let key = self.eval_reads_key(source);
        let recorded = key
            .as_ref()
            .and_then(|key| self.runtime_parse_cache.borrow_mut().eval_reads(key));
        if let Some(reads) = recorded {
            let caller_line = self.eval_caller_line();
            return self.execute_eval_reading(source, caller_line, cmd, true, Some(&reads));
        }
        // GNU parse.y: EOF inside a matched-pair construct of the
        // eval string reports "unexpected EOF while looking for
        // matching `X'" naming the innermost close delimiter
        // (eval3.sub: `eval 'x() { _;}>_[${' -> "eval: line N:
        // unexpected EOF while looking for matching `}'"). The
        // probe runs on the raw eval text: GNU's parser sees the
        // string as written, before alias expansion splices bodies
        // (which can consume `${ $() }' text and hide the error).
        // Heredoc bodies are raw text, so inputs carrying `<<` skip
        // this probe like the script driver does.
        if eval_source_has_delimiter_bytes(source) && !source.contains("<<") {
            // rubash#318/#333: an unclosed `(' in the eval string is
            // NOT the generic close-char shape. GNU re-parses the
            // string as fresh parser input continuing the caller's
            // line counter (evalstring.c:345-357), and the failure
            // class decides both the diagnostic and the abort:
            //
            // 1. A token error inside a comsub body (`$(echo (`)
            //    fails the comsub's own yyparse and parse.y:4588-
            //    4596 jumps FORCE_EOF — exit 1, nothing after the
            //    eval, no `command' gate.
            // 2. A token error inside a compound-assignment list
            //    (`x=((`) dies the same way in posix mode
            //    (parse.y:7173-7179, exit 1) and is otherwise
            //    contained with eval status 1 (DISCARD arm).
            // 3. Everything else — an unclosed comsub at EOF
            //    (parse.y:4576-4587 returns matched_pair_error
            //    without jumping), a plain subshell at the main
            //    level, or a main-level token error — fails the
            //    MAIN yyparse into evalstring.c:584-600. That arm
            //    only exits when posixly_correct AND the builtin is
            //    eval/source AND NOT under `command'
            //    (executing_command_builtin, execute_cmd.c:4735):
            //    ERREXIT exit 2 before the || branch runs. In every
            //    other case the error is CONTAINED to the eval
            //    string — push_stream/pop_stream clear EOF_Reached
            //    per stream (parse.y:1908/1915), so it can never
            //    stop the outer script's reader by itself.
            if let Some((shape, open_line)) = crate::lexer::unclosed_comsub_eof_shape(
                source,
                // The classification must use the same live
                // extglob value the unit's parse will use
                // (the pin execute_eval_source applies):
                // a pattern operator's group inside a
                // compound assignment is word text only
                // while the gate is live (rubash#2876).
                crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extglob"),
            ) {
                let caller_line: usize = self
                    .shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_LINE")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(1);
                // evalstring.c:359-451: complete commands before the
                // failing construct's line already ran.
                if open_line > 1 {
                    let prefix = source
                        .lines()
                        .take(open_line - 1)
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !prefix.trim().is_empty() {
                        self.execute_eval_source(&prefix, caller_line, cmd, true)?;
                    }
                }
                let saved_eval_context = self
                    .shell_state
                    .env_vars
                    .insert("__RUBASH_EVAL_CONTEXT".to_string(), "1".to_string());
                let diagnostic = match &shape {
                    crate::lexer::UnclosedComsubShape::ComsubBodyTokenError { line, token } => {
                        // parse.y:6858-6865 with shell_eof_token==')'
                        // (parse.y:4519): the paren shifted as a
                        // function-definition candidate, the NEXT
                        // token named, plus the offending source
                        // line, all at the paren's line.
                        let report = caller_line + line - 1;
                        let prefix = self.parser_error_prefix_for_line(report);
                        let offending =
                            source.lines().nth(line - 1).unwrap_or_default().to_string();
                        self.record_run_diagnostic(
                                format!(
                                    "syntax error near unexpected token `{token}' while looking for matching `)'"
                                ),
                                Some(report),
                            );
                        format!(
                                "{prefix}syntax error near unexpected token `{token}' while looking for matching `)'\n{prefix}`{offending}'\n"
                            )
                    }
                    crate::lexer::UnclosedComsubShape::ComsubEof { line } => {
                        self.record_run_diagnostic(
                            "unexpected EOF while looking for matching `)'".to_string(),
                            Some(caller_line + line),
                        );
                        format!(
                            "{}unexpected EOF while looking for matching `)'\n",
                            self.parser_error_prefix_for_line(caller_line + line)
                        )
                    }
                    crate::lexer::UnclosedComsubShape::ArithEof { line } => {
                        self.record_run_diagnostic(
                            "unexpected EOF while looking for matching `)'".to_string(),
                            Some(caller_line + line - 1),
                        );
                        format!(
                            // parse.y:3908-3915 parse_matched_pair:
                            // the arithmetic scan's EOF names its
                            // start_lineno — the `$((` open line,
                            // mapped like the other open-line reports
                            // (caller_line + line - 1).
                            "{}unexpected EOF while looking for matching `)'\n",
                            self.parser_error_prefix_for_line(caller_line + line - 1)
                        )
                    }
                    crate::lexer::UnclosedComsubShape::PlainSubshellEof { line, open_line } => {
                        // y.tab.c:9258-9260: the bash-5.3 compoundcmd
                        // EOF report — a plain `(` leaves
                        // shell_eof_token == 0, so yyerror's EOF
                        // branch names the construct instead of a
                        // close delimiter. Reported at one past the
                        // last input line; the `('s line is in the
                        // message text.
                        self.record_run_diagnostic(
                            format!(
                                "syntax error: unexpected end of file from `(' command on line {}",
                                caller_line + open_line - 1
                            ),
                            Some(caller_line + line),
                        );
                        format!(
                            "{}syntax error: unexpected end of file from `(' command on line {}\n",
                            self.parser_error_prefix_for_line(caller_line + line),
                            caller_line + open_line - 1
                        )
                    }
                    crate::lexer::UnclosedComsubShape::MainLevelTokenError { line, token } => {
                        // y.tab.c:9208-9215 yyerror branch 1 with
                        // shell_eof_token == 0: same token naming as
                        // the comsub class but WITHOUT the
                        // "while looking for matching" suffix.
                        let report = caller_line + line - 1;
                        let prefix = self.parser_error_prefix_for_line(report);
                        let offending =
                            source.lines().nth(line - 1).unwrap_or_default().to_string();
                        self.record_run_diagnostic(
                            format!("syntax error near unexpected token `{token}'"),
                            Some(report),
                        );
                        format!(
                                "{prefix}syntax error near unexpected token `{token}'\n{prefix}`{offending}'\n"
                            )
                    }
                    crate::lexer::UnclosedComsubShape::CompassignTokenError {
                        line,
                        token,
                        in_comsub,
                    } => {
                        // parse.y:7141-7159: the compound-assignment
                        // token loop rejects the first non-WORD
                        // token at the list's own level;
                        // report_syntax_error (parse.y:6858-6859)
                        // appends the matching suffix when the
                        // list sits inside a command/process
                        // substitution (shell_eof_token `)').
                        let report = caller_line + line - 1;
                        let prefix = self.parser_error_prefix_for_line(report);
                        let offending =
                            source.lines().nth(line - 1).unwrap_or_default().to_string();
                        let suffix = if *in_comsub {
                            " while looking for matching `)'"
                        } else {
                            ""
                        };
                        self.record_run_diagnostic(
                            format!("syntax error near unexpected token `{token}'{suffix}"),
                            Some(report),
                        );
                        format!(
                                "{prefix}syntax error near unexpected token `{token}'{suffix}\n{prefix}`{offending}'\n"
                            )
                    }
                };
                let write_result =
                    self.write_buffered_builtin_output(cmd, &[], diagnostic.as_bytes());
                match saved_eval_context {
                    Some(previous) => {
                        self.shell_state
                            .env_vars
                            .insert("__RUBASH_EVAL_CONTEXT".to_string(), previous);
                    }
                    None => {
                        self.shell_state.env_vars.remove("__RUBASH_EVAL_CONTEXT");
                    }
                }
                write_result?;
                let posix_mode = self.get_env("__RUBASH_POSIX_MODE") == Some("1");
                let interactive = self.invocation_interactive();
                // evalstring.c:588-595: the ONLY exit for a
                // main-grammar parse error in the eval'd string —
                // non-interactive + posix + bare eval/source (not
                // under `command`). ERREXIT unwinds before the ||
                // branch runs (GNU probes p3/p5a/p8a/p17/p18: rc 2,
                // empty stdout).
                let posix_errexit = posix_mode && !interactive && self.command_builtin_depth == 0;
                match shape {
                    // parse.y:4588-4596: the comsub body's own
                    // yyparse failed (r != 0) — FORCE_EOF exits 1
                    // with no `command' gate (GNU probes p12a-c:
                    // `command eval '$(echo ('` dies rc 1 too). The
                    // status is stored like exit.def does so the
                    // grouped reader's break keeps it as the shell's
                    // exit status.
                    crate::lexer::UnclosedComsubShape::ComsubBodyTokenError { .. } => {
                        self.exit_code = 1;
                        return Err(ExecuteError::ExitCode(1));
                    }
                    // parse.y:7173-7179: a token error inside a
                    // compound assignment — posix dies rc 1 with no
                    // `command' gate (GNU probe p24), otherwise the
                    // DISCARD arm contains it with status 1.
                    crate::lexer::UnclosedComsubShape::CompassignTokenError {
                        line,
                        in_comsub,
                        ..
                    } => {
                        // error.c:324-327: a parser_error printed
                        // while errexit is live exits 2 before the
                        // FORCE_EOF/DISCARD decision.
                        // GAP-1: the exit IS the errexit
                        // decision (error.c:324-326 exit_shell
                        // under exit_immediately_on_error), so
                        // the raise carries the errexit mark
                        // like every other errexit gate — an
                        // unmarked ExitCode read as a real
                        // exit jump in the run classification.
                        if self.errexit_enabled() && self.errexit_is_active() {
                            self.exit_code = 2;
                            return Err(self.errexit_exit(2));
                        }
                        if in_comsub || (posix_mode && !interactive) {
                            self.exit_code = 1;
                            return Err(ExecuteError::ExitCode(1));
                        }
                        self.exit_code = 1;
                        let mut seen_nl = 0usize;
                        let mut tail_start = None;
                        for (idx, ch) in source.char_indices() {
                            if ch == '\n' {
                                seen_nl += 1;
                                if seen_nl == line {
                                    tail_start = Some(idx + 1);
                                    break;
                                }
                            }
                        }
                        if let Some(off) = tail_start {
                            let tail = &source[off..];
                            if !tail.trim().is_empty() {
                                return self.execute_eval_source(
                                    tail,
                                    caller_line + line,
                                    cmd,
                                    true,
                                );
                            }
                        }
                        return Ok(());
                    }
                    // Main-grammar parse errors: contained to the
                    // eval string (never a reader abort — pop_stream
                    // clears EOF_Reached, parse.y:1915), except the
                    // posix ERREXIT gate above. eval returns 2
                    // (EX_BADUSAGE, evalstring.c:586).
                    _ => {
                        if self.errexit_enabled() && self.errexit_is_active() {
                            self.exit_code = 2;
                            return Err(self.errexit_exit(2));
                        }
                        if posix_errexit {
                            self.exit_code = 2;
                            return Err(ExecuteError::ExitCode(2));
                        }
                        self.exit_code = 2;
                        return Ok(());
                    }
                }
            }
            let eval_posix = self.get_env("__RUBASH_POSIX_MODE") == Some("1");
            if let Some(unclosed) =
                crate::lexer::unclosed_input_close_char_posix(source, eval_posix)
            {
                let (close, open_line, eof_line, report_open, array_list) = (
                    unclosed.close,
                    unclosed.open_line,
                    unclosed.eof_line,
                    unclosed.report_open,
                    unclosed.array_list,
                );
                // GNU eval continues the caller's line numbering:
                // eval-input line i sits at caller_line+i-1;
                // quote/arithmetic constructs report their open line,
                // while `}'/`)' report the end-of-input line
                // (parse.y:3912 start_lineno vs 6891 line_number).
                let caller_line: usize = self
                    .shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_LINE")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(1);
                // GNU's eval reader executes the complete input lines
                // before the line where the unclosed construct
                // opened; that line itself is part of the failed
                // parse and runs nothing.
                if open_line > 1 {
                    let prefix = source
                        .lines()
                        .take(open_line - 1)
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !prefix.trim().is_empty() {
                        self.execute_eval_source(&prefix, caller_line, cmd, true)?;
                    }
                }
                let internal = if report_open {
                    open_line.saturating_sub(1)
                } else {
                    // GNU yyerror (parse.y:6883-6891) reports
                    // `line_number` at EOF — one past the last
                    // input line of the string, in the SAME
                    // numbering the open_line arm maps through
                    // `caller_line + i - 1` (evalstring.c:345
                    // line_number--). eof_line is a line index,
                    // so it takes the identical -1 mapping:
                    // `eval 'f() { _; } >_[${ $() }]'` at caller
                    // line N reports N+1, not N+2 (rubash#3605
                    // class B, run-exportfunc). Siblings
                    // (command_substitution.rs, command_input_
                    // scope.rs) already map `base + eof_line - 1`.
                    eof_line.saturating_sub(1)
                };
                let saved_eval_context = self
                    .shell_state
                    .env_vars
                    .insert("__RUBASH_EVAL_CONTEXT".to_string(), "1".to_string());
                // GNU eval_builtin binds the builtin's redirections
                // before parse_and_execute reads the string
                // (redir.c do_redirection_internal), so the EOF
                // diagnostic honors eval's own `2>/dev/null` — route
                // it through the command's fd-2 endpoint instead of a
                // raw eprintln that bypasses every redirect
                // (rubash#167 family, seen from rubash#190).
                let diagnostic = format!(
                    "{}unexpected EOF while looking for matching `{close}'\n",
                    self.parser_error_prefix_for_line(caller_line + internal)
                );
                self.write_buffered_builtin_output(cmd, &[], diagnostic.as_bytes())?;
                match saved_eval_context {
                    Some(previous) => {
                        self.shell_state
                            .env_vars
                            .insert("__RUBASH_EVAL_CONTEXT".to_string(), previous);
                    }
                    None => {
                        self.shell_state.env_vars.remove("__RUBASH_EVAL_CONTEXT");
                    }
                }
                // GNU error.c:324-327: this single-line diagnostic is
                // also a parser_error, so with live errexit the shell
                // exit_shell(2)s right after it — even inside a
                // function body — instead of returning eval's rc=2.
                if self.errexit_enabled() && self.errexit_is_active() {
                    self.exit_code = 2;
                    return Err(self.errexit_exit(2));
                }
                // rubash#318: an unclosed `name=(` compound list is
                // the parse_compound_assignment EOF family — eval
                // returns its exit 1 (verified vs WSL GNU 5.3.0:
                // `eval "x=("` -> rc 1), like the script-level path
                // (parse.y:7140-7152). In posix mode the failure is
                // fatal instead: parse.y:7173-7179 jumps FORCE_EOF
                // with status 1 and NO `command'-builtin gate (GNU
                // probe p13/p24: `command eval 'x=('` posix dies
                // rc 1, nothing after the eval runs), while
                // non-posix keeps the DISCARD containment (p6b).
                if array_list && eval_posix {
                    self.exit_code = 1;
                    return Err(ExecuteError::ExitCode(1));
                }
                self.exit_code = if array_list { 1 } else { 2 };
                return Ok(());
            }
        }
        // GNU parse.y re-reads the eval string as parser input, so
        // alias expansion applies at command position
        // (parse.y alias_expand_token / push_string; comsub21.sub
        // `eval my_alias` inside a substitution body expands here).
        let source: std::borrow::Cow<'_, str> = if (self.alias_expansion_enabled()
            || self.posix_mode_enabled())
            && !self.shell_state.aliases.is_empty()
        {
            std::borrow::Cow::Owned(self.comsub_body_alias_splice(source))
        } else {
            std::borrow::Cow::Borrowed(source)
        };
        // GNU eval continues the caller's line numbering: eval-input
        // line i sits at script line caller_line+i-1, and EOF inside
        // the input reports at one past the last input line.
        let caller_line = self.eval_caller_line();
        let reads = key.map(|key| {
            let reads: Rc<EvalReads> = Rc::default();
            self.runtime_parse_cache
                .borrow_mut()
                .insert_eval_reads(key, Rc::clone(&reads));
            reads
        });
        self.execute_eval_reading(&source, caller_line, cmd, true, reads.as_deref())
    }

    fn eval_caller_line(&self) -> usize {
        self.shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|value| value.parse().ok())
            .unwrap_or(1)
    }

    /// None while the text does not decide the read by itself: an alias
    /// could fire, `set -v` echoes input, or the lexer's extglob gate is
    /// out of step with the shopt that the unit is about to pin it to.
    fn eval_read_state(&self) -> Option<EvalReadState> {
        let state = self.runtime_parse_state();
        let (posix_mode, extglob_gate, aliases_enabled, _) = state;
        let live_alias = (aliases_enabled || posix_mode) && !self.shell_state.aliases.is_empty();
        let decided = !live_alias
            && !self.shell_state.env_vars.shell_option_enabled("verbose")
            && extglob_gate
                == crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extglob");
        decided.then_some(state)
    }

    fn eval_reads_key(&self, source: &str) -> Option<RuntimeParseCacheKey> {
        // Outside the key: `$'\u...'` decodes under the live locale, and
        // here-documents keep gather state outside the AST.
        if source.len() > EVAL_READS_MAX_SOURCE_BYTES
            || source.contains("<<")
            || source.contains("\\u")
            || source.contains("\\U")
        {
            return None;
        }
        let (posix_mode, extglob_gate, aliases_enabled, alias_generation) =
            self.eval_read_state()?;
        let mut key = RuntimeParseCacheKey::eval(
            source,
            self.eval_caller_line().saturating_sub(1),
            posix_mode,
            extglob_gate,
            aliases_enabled,
            alias_generation,
        );
        key.kind = RuntimeParseKind::EvalReads;
        Some(key)
    }

    /// Set the extglob gate from the live `extglob` shopt state (GNU
    /// builtins/shopt.def:640 keeps the parser's `extended_glob` equal
    /// to `extglob_flag`; see `execute_eval_source` for why the pin
    /// spans the whole parse_and_execute unit, rubash#2876).
    fn pin_extglob_gate_to_live(&self) {
        crate::lexer::set_parse_extended_glob(crate::builtins::shopt::option_enabled(
            &self.shell_state.env_vars,
            "extglob",
        ));
    }

    /// Reparse and execute one eval-source string with the caller's line
    /// numbering (GNU variables.c:parse_and_execute SEVAL flags; eval-input
    /// line i sits at script line caller_line+i-1).
    ///
    /// rubash#817: the string is its own read unit — evalstring.c
    /// parse_and_execute pushes it as fresh parser input — so alias
    /// definitions inside record a fresh read-generation (enter_read_unit)
    /// and an eval-body line that renumbers onto the caller's physical
    /// line N must not collide with a use at the caller's line N (GNU
    /// expands there: the definition was read in the eval string's stream,
    /// earlier than the caller's token). The generation drops when the
    /// string's execution returns, on every path.
    // pub(in crate::executor): the mapfile -C callback path
    // (mapfile_helpers.rs) runs its command string through this same
    // parse_and_execute unit (rubash#1586).
    //
    // `redirects_bound`: the caller already holds `cmd`'s redirections in
    // the fd table (eval's with_command_input_redirects bracket), so the
    // body runs against that one binding, as GNU's does. Without it the
    // unit binds the output redirections itself.
    pub(in crate::executor) fn execute_eval_source(
        &mut self,
        source: &str,
        caller_line: usize,
        cmd: &CommandNode,
        redirects_bound: bool,
    ) -> Result<(), ExecuteError> {
        self.execute_eval_reading(source, caller_line, cmd, redirects_bound, None)
    }

    /// `execute_eval_source` with the string's recorded reads, if it may
    /// have any.
    fn execute_eval_reading(
        &mut self,
        source: &str,
        caller_line: usize,
        cmd: &CommandNode,
        redirects_bound: bool,
        reads: Option<&EvalReads>,
    ) -> Result<(), ExecuteError> {
        let saved_read_generation = self.enter_read_unit();
        // rubash#1563: the string runs through GNU's parse_and_execute
        // (evalstring.c) — push its frame (the DISCARD fold catch, and
        // the CMD_IGNORE_RETURN errexit-clearing frame when this eval
        // was itself dispatched from an exempt position) for the body's
        // duration, restored on every path below.
        let saved_frame = self.enter_parse_and_execute_frame();
        // rubash#2876: the extglob gate is pinned to the live shopt
        // state for the WHOLE parse_and_execute unit, parse and
        // execution alike. GNU keeps one live value:
        // builtins/shopt.def:640 (shopt_set_extglob) writes
        // extended_glob = extglob_flag and parse.y:3502 (reset_parser)
        // propagates it, so evalstring.c parse_and_execute parses the
        // string and runs it against the same flag. rubash reads the
        // gate at execution time too — compound-assignment element
        // splitting (split_compound_assignment_words) and the pattern
        // consumers in the assignment/array executors — so a pin that
        // ends at the parse boundary leaves those readers on the
        // ambient stream gate and an eval'd `arr=(x/!(a))` dies with a
        // syntax error even with extglob on. On exit the gate is
        // pinned again to the live state AS IT THEN STANDS: a
        // `shopt -s/-u extglob` executed by the eval'd text updated
        // that state (and the gate, through the shopt builtin) and
        // must persist, exactly like GNU's single variable — restoring
        // the value saved at entry would silently undo it.
        self.pin_extglob_gate_to_live();
        // rubash#2824: this unit is a parse_and_execute string unit;
        // GNU runs those with SEVAL_NOHIST unless the caller asked
        // otherwise (evalstring.c:291-292), which clears
        // remember_on_history for the unit — a `history -s` inside
        // appends without popping (builtins/history.def:435-439).
        // The depth is raised around the inner body only, so the
        // restore below runs on every path out of the unit.
        self.nohist_parse_depth
            .set(self.nohist_parse_depth.get() + 1);
        // rubash#3320: GNU builtins/evalstring.c:359-451 parse_and_execute
        // loops command-by-command, calling shell_getc (parse.y:2712) to
        // read physical lines on demand so mid-string `set -v` / `set +v`
        // toggles take effect for subsequent lines. Single-line evals
        // are read all at once at entry; multi-line evals gather and
        // execute group-by-group via `read_next_source_group`.
        let result = if source.contains('\n') {
            self.execute_eval_source_grouped(source, caller_line, cmd, redirects_bound, reads)
        } else {
            crate::script_driver::echo_verbose_input_lines(self, source);
            match reads.and_then(|reads| reads.borrow().first().cloned()) {
                Some(read) => self.execute_eval_read(&read, cmd, !redirects_bound, true).0,
                None => {
                    let record = reads.map(|reads| (reads, 0, 1));
                    self.execute_eval_source_inner(
                        source,
                        caller_line,
                        cmd,
                        !redirects_bound,
                        true,
                        record,
                    )
                    .0
                }
            }
        };
        self.nohist_parse_depth
            .set(self.nohist_parse_depth.get() - 1);
        self.pin_extglob_gate_to_live();
        self.exit_parse_and_execute_frame(saved_frame);
        self.exit_read_unit(saved_read_generation);
        // rubash#846: eval runs its string as a fresh frame (GNU evalstring
        // parse_and_execute) — an inner compound's own redirect failure
        // arrives here as plain status, never flipped. Discard the mark;
        // the caller judges by status only.
        self.compound_redirect_failed.set(false);
        result
    }

    fn execute_eval_source_grouped(
        &mut self,
        source: &str,
        caller_line: usize,
        cmd: &CommandNode,
        redirects_bound: bool,
        reads: Option<&EvalReads>,
    ) -> Result<(), ExecuteError> {
        // A recorded read stands only while the state it was read under
        // holds, and any group can change that state.
        let entry_state = self.eval_read_state();
        let mut reads = reads.filter(|_| entry_state.is_some());
        let mut run = |executor: &mut Executor| {
            let raw_lines: Vec<&str> = source.split_inclusive('\n').collect();
            let mut index = 0usize;
            let mut at = 0usize;
            let mut any_commands = false;
            loop {
                // Once dropped, stays dropped: line positions may no longer
                // match the record.
                reads = reads.filter(|_| executor.eval_read_state() == entry_state);
                let recorded = reads.and_then(|reads| reads.borrow().get(at).cloned());
                let (res, had_commands, had_parse_error) = if let Some(read) = recorded {
                    index = read.next_line;
                    executor.execute_eval_read(&read, cmd, false, false)
                } else {
                    let Some((pending, start_line, _group, _feeder_tokens, _gather_info)) =
                        crate::script_driver::read_next_source_group(
                            executor, &raw_lines, &mut index,
                        )
                    else {
                        break;
                    };
                    let group_caller_line = caller_line + start_line.saturating_sub(1);
                    executor.execute_eval_source_inner(
                        &pending,
                        group_caller_line,
                        cmd,
                        false,
                        false,
                        reads.map(|reads| (reads, at, index)),
                    )
                };
                at += 1;
                if had_commands {
                    any_commands = true;
                }
                res?;
                if had_parse_error {
                    break;
                }
            }
            if !any_commands {
                executor.exit_code = 0;
            }
            Ok(())
        };
        if redirects_bound {
            run(self)
        } else {
            self.with_compound_output_redirects(cmd, run)
        }
    }

    fn execute_eval_source_inner(
        &mut self,
        source: &str,
        caller_line: usize,
        cmd: &CommandNode,
        wrap_redirects: bool,
        reset_empty_exit: bool,
        // Where to record this read if it parses clean: the string's reads,
        // its position among them, and the line after it.
        record: Option<(&EvalReads, usize, usize)>,
    ) -> (Result<(), ExecuteError>, bool, bool) {
        // The extglob gate for this unit is pinned by the caller
        // (execute_eval_source) for the unit's whole duration, parse
        // AND execution (rubash#2876). GNU evalstring.c
        // parse_and_execute parses the string with the CURRENT
        // extglob_flag (builtins/shopt.def:640 propagates the option
        // to the parser when the builtin RUNS), and that same live
        // value serves every execution-side gate reader. The pin must
        // not end at this parse boundary: the lexer global is a
        // lex-time simulation for the script stream — the feeder flips
        // it when it LEXES a `shopt -s/-u extglob` line, which can be
        // lines ahead of execution, so an eval running before that
        // shopt line executes would see the gate flipped early and
        // accept extglob patterns GNU rejects (rubash#1114) — and
        // compound-assignment element splitting reads the gate when
        // the assignment RUNS, after this parse is done, so restoring
        // the stream value here left the split on the ambient gate
        // (rubash#2876).
        // rubash#1520: eval's string is a fresh reader unit parsed at
        // this moment (evalstring.c parse_and_execute), so its initial
        // parse mode is the live one — the plain tokenize() default
        // (posix off) would freeze parse-time verdicts (e.g. the `time`
        // dash-word rule, parse.y:3286) under the wrong mode.
        // rubash#2828: bounded content-keyed parse cache. The key carries
        // the exact (already alias-spliced) bytes the tokenize sees plus
        // every parser-affecting input — caller line offset, posix mode,
        // the ambient extglob gate, expand_aliases, and the alias-table
        // generation — so a repeated `eval "$x"` re-executes the AST
        // instead of re-tokenizing and re-parsing, while an alias
        // mutation between two identical strings can never serve a stale
        // expansion.
        let (posix_mode, extglob_gate, aliases_enabled, alias_generation) =
            self.runtime_parse_state();
        let cache_key = RuntimeParseCacheKey::eval(
            source,
            caller_line.saturating_sub(1),
            posix_mode,
            extglob_gate,
            aliases_enabled,
            alias_generation,
        );
        let mut ast = match self.runtime_parse_lookup_shared(&cache_key) {
            Some(ast) => ast,
            None => {
                let ast = parse_eval_source(source, caller_line, posix_mode);
                match record {
                    Some((reads, at, next_line))
                        if reads.borrow().len() == at && eval_parse_is_clean(&ast) =>
                    {
                        let read = Rc::new(EvalRead {
                            ast,
                            post_extglob_gate: crate::lexer::parse_extended_glob(),
                            next_line,
                        });
                        reads.borrow_mut().push(Rc::clone(&read));
                        return self.execute_eval_read(
                            &read,
                            cmd,
                            wrap_redirects,
                            reset_empty_exit,
                        );
                    }
                    _ => {
                        let ast = Rc::new(ast);
                        self.runtime_parse_store_shared(cache_key, Rc::clone(&ast));
                        ast
                    }
                }
            }
        };
        // Graft resolution (#4078 x #4071): the PR's cache block above,
        // the redirect application in #4071's conditional form — the
        // function now returns (Result, bool, bool), so the PR's bare
        // `?` would not compile here.
        if wrap_redirects {
            if let Err(err) =
                self.apply_command_output_redirects(cmd, std::rc::Rc::make_mut(&mut ast))
            {
                return (Err(err), false, false);
            }
        }
        // rubash#4440 (follow-up to the #4449 subject-scanner fix):
        // GNU validates a `$(`/funsub body while the eval string's own
        // yyparse runs — parse_comsub parses the body in place with
        // shell_eof_token armed (parse.y:4519), and a body grammar
        // failure jumps FORCE_EOF (parse.y:4588-4596), killing the
        // shell before anything executes. The unclosed-shape probe
        // above catches still-open bodies; a CLOSED body whose parse
        // recorded the error as a marker node reached the execution
        // path instead, and a definition like
        // `eval 'f () { X=$(case $2 in b) [[ a == a ]] xyz :;; esac); }'`
        // was ACCEPTED with the marker riding as a literal assignment
        // inside the body — `export -f f` then serialized that marker
        // text verbatim and every child shell failed the import
        // re-parse, while GNU defines nothing and exits 1. Screen the
        // freshly parsed unit with the same read-time verdict the
        // script driver applies (rubash#2789), ahead of the unit
        // voiding below for the same reason.
        let saved_eval_context = self
            .shell_state
            .env_vars
            .insert("__RUBASH_EVAL_CONTEXT".to_string(), "1".to_string());
        if let Some((marker, body_text, funsub)) =
            crate::executor::command_substitution::read_time_body_error(&ast.commands, 0)
        {
            // Park the eval string as the reader unit so the
            // offending-line echo resolves the string's own line at
            // the marker's caller-continued line (GNU print_offending_line
            // over the parse_and_execute stream), then report in the
            // read-time shape and exit 1 like the unclosed-shape
            // ComsubBodyTokenError arm (no `command' gate, GNU probes
            // p12a-c).
            let saved_unit_source = self.shell_state.reader_unit_source.replace(Some((
                std::rc::Rc::from(source),
                caller_line.saturating_sub(1),
            )));
            self.report_comsub_body_parse_error(&marker, Some(&body_text), funsub);
            self.shell_state
                .reader_unit_source
                .replace(saved_unit_source);
            match saved_eval_context {
                Some(previous) => {
                    self.shell_state
                        .env_vars
                        .insert("__RUBASH_EVAL_CONTEXT".to_string(), previous);
                }
                None => {
                    self.shell_state.env_vars.remove("__RUBASH_EVAL_CONTEXT");
                }
            }
            self.exit_code = 1;
            return (
                Err(ExecuteError::ExitCode(1)),
                !ast.commands.is_empty(),
                true,
            );
        }
        if crate::script_driver::has_parse_error_unit(&ast) {
            crate::script_driver::apply_parse_error_unit_voiding(std::rc::Rc::make_mut(&mut ast));
        }
        // A syntax error inside the eval string makes eval return 2;
        // it does not abort the calling script the way a top-level
        // parse error does. An inner exit still exits the shell, so
        // only the parse-error marker (status 2) becomes a status.
        let has_parse_error = ast
            .commands
            .iter()
            .any(|command| command.has_assignment("__RUBASH_PARSE_ERROR__"));
        self.run_eval_ast(
            &ast,
            cmd,
            wrap_redirects,
            reset_empty_exit,
            has_parse_error,
            saved_eval_context,
        )
    }

    /// Run a recorded read. Splicing the command's redirections is the one
    /// thing that needs a copy of the shared AST.
    fn execute_eval_read(
        &mut self,
        read: &EvalRead,
        cmd: &CommandNode,
        wrap_redirects: bool,
        reset_empty_exit: bool,
    ) -> (Result<(), ExecuteError>, bool, bool) {
        crate::lexer::set_parse_extended_glob(read.post_extglob_gate);
        let splices = wrap_redirects
            && (cmd.redirect_out.is_some()
                || cmd.append.is_some()
                || cmd.redirect_err.is_some()
                || cmd.redirect_err_append.is_some());
        let spliced;
        let ast = if splices {
            let mut copy = read.ast.clone();
            if let Err(err) = self.apply_command_output_redirects(cmd, &mut copy) {
                return (Err(err), false, false);
            }
            spliced = copy;
            &spliced
        } else {
            &read.ast
        };
        let saved_eval_context = self
            .shell_state
            .env_vars
            .insert("__RUBASH_EVAL_CONTEXT".to_string(), "1".to_string());
        self.run_eval_ast(
            ast,
            cmd,
            wrap_redirects,
            reset_empty_exit,
            false,
            saved_eval_context,
        )
    }

    /// Execute one parsed read of the eval string and fold its outcome.
    fn run_eval_ast(
        &mut self,
        ast: &Ast,
        cmd: &CommandNode,
        wrap_redirects: bool,
        reset_empty_exit: bool,
        has_parse_error: bool,
        saved_eval_context: Option<String>,
    ) -> (Result<(), ExecuteError>, bool, bool) {
        // GNU builtins/evalstring.c:351 parse_and_execute: last_result starts
        // at EXECUTION_SUCCESS, so a string that parses to zero commands
        // (empty, blank, or comment-only) returns 0 instead of preserving $?
        // (rubash#1013: `false; eval ""; echo $?` -> 0).
        if ast.commands.is_empty() && reset_empty_exit {
            self.exit_code = 0;
        }
        // rubash#1013: an eval string that parses to no commands at all
        // (empty, blanks, or comments only) succeeds — GNU evalstring.c
        // parse_and_execute on an empty string leaves eval_builtin
        // returning EXECUTION_SUCCESS, so the caller's $? must not
        // survive it (`false; eval ""; echo $?` -> 0).
        let no_commands = ast.commands.is_empty();
        // eval re-reads its string as fresh parser input; the alias
        // expansion GNU applies there (parse.y alias_expand_token)
        // already ran on `source` above via comsub_body_alias_splice,
        // so executor-level expansion must not fire a second time.
        let saved_alias_streamed = self.mark_alias_streamed();
        // GNU eval_builtin runs the reparsed body with eval's own
        // redirections still bound (redir.c do_redirection_internal for the
        // builtin's duration), so a body's `1>&3` resolves fd 3 to eval's
        // `3>&1`, not the leaf's own fd 1.
        let saved_eval_list_depth = self
            .eval_list_depth
            .replace(Some(self.evalerror_exec_depth.get() + 1));
        // GNU builtins/evalstring.c:348: parse_and_execute raises
        // indirection_level around the eval'd list, so under `set -x`
        // the body's traces render one PS4 level deeper than the eval
        // line itself (`++ echo ...`) — rubash#1341.
        let result = if wrap_redirects {
            self.with_compound_output_redirects(cmd, |executor| {
                executor.with_xtrace_indirection(|executor| executor.execute_ast(ast))
            })
        } else {
            self.with_xtrace_indirection(|executor| executor.execute_ast(ast))
        };
        self.eval_list_depth.set(saved_eval_list_depth);

        self.resume_alias_streamed(saved_alias_streamed);
        match saved_eval_context {
            Some(previous) => {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_EVAL_CONTEXT".to_string(), previous);
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_EVAL_CONTEXT");
            }
        }
        // GNU evalstring.c:579-599 (parse_and_execute parse-failure arm):
        // a syntax error in the string being evaluated only `break`s the
        // parse_and_execute loop and RETURNS EX_BADUSAGE to the builtin;
        // `should_jump_to_top_level` fires solely when `posixly_correct`
        // (evalstring.c:583-589). The eval'd parse-error diagnosis sets the
        // executor's reader-abort flag (command_execute mark_parse_error on
        // the __RUBASH_PARSE_ERROR__ node) on its way up; take it now so the
        // containment below cannot leave it set — otherwise the script
        // driver treats the eval'd parse error as a top-level syntax error
        // and aborts the whole script instead of continuing with eval's
        // rc=2 (rubash#306: `eval "echo >"` must not kill the caller).
        // The flag also covers parse errors diagnosed in nested layers the
        // top-level AST marker cannot see (comsub bodies inside the eval
        // string, ast_exec last_command_substitution_parse_error), which
        // GNU's single yyparse rejects wholesale before running anything.
        let parse_error_raised_during_eval = self.take_parse_error();
        // GNU error.c:324-327: a parse-error diagnostic printed while errexit
        // was live already exit_shell(2)ed inside parser_error — before
        // parse_and_execute's containment could see it. Such an error is a
        // real shell exit, not eval's rc=2.
        let parser_error_errexited = self.parser_error_errexited.take();
        let eval_result = match result {
            Err(ExecuteError::ExitCode(code))
                if code == 2
                    && !parser_error_errexited
                    && (has_parse_error || parse_error_raised_during_eval) =>
            {
                self.exit_code = code;
                // rubash#2126: GNU builtins/evalstring.c:589-596 — a
                // syntax error (EX_BADSYNTAX) out of parse_and_execute
                // in a posixly_correct non-interactive shell whose most
                // recent dispatch is eval/source itself is NOT contained
                // by the eval boundary: jump_to_top_level (ERREXIT) with
                // EX_BADUSAGE. The containment arms own every other
                // shape (non-POSIX mode, `command eval` via the depth
                // gate inside evalstring_syntax_error_exits, a string
                // whose own commands already dispatched something else).
                if self.evalstring_syntax_error_exits() {
                    Err(ExecuteError::ExitCode(2))
                } else {
                    Ok(())
                }
            }
            // Same containment when an inner boundary already absorbed the
            // error and execute_ast came back Ok with the flag set: GNU's
            // parse-failure arm still breaks the eval loop with
            // EX_BADUSAGE, never the caller's reader.
            Ok(()) if parse_error_raised_during_eval && !parser_error_errexited => {
                self.exit_code = 2;
                // rubash#2126: same evalstring.c:589-596 conversion for
                // the surface where the driver swallowed the abort into
                // an Ok result (parse unit voided after a good prefix).
                if self.evalstring_syntax_error_exits() {
                    Err(ExecuteError::ExitCode(2))
                } else {
                    Ok(())
                }
            }
            // GNU evalstring.c:372 installs a local top_level catch for the
            // string being evaluated ("prevents errors in substitution from
            // restarting the reader loop directly"); its DISCARD arm
            // (evalstring.c:423-450) runs the pe_dispose cleanup, forces
            // last_command_exit_value = EXECUTION_FAILURE, and — outside a
            // subshell — RETURNS from parse_and_execute instead of
            // unwinding further. A bad substitution (or any DISCARD-class
            // word-expansion failure) inside `eval '...'` therefore ends
            // only the eval'd string: eval yields the failure status and
            // the CALLER's remaining commands run — inside a function body
            // `f() { eval 'x=${.sh.version}'; return 5; }` reaches the
            // `return 5` (rubash#188), and at script top level the next
            // line runs. The flat-subshell boundary in the eval'd list
            // absorbs its own ExpansionFailure before it can reach here,
            // matching GNU's forked-subshell re-jump.
            Err(ExecuteError::ExpansionFailure(code)) => {
                // rubash#1563: in a subshell environment GNU's
                // parse_and_execute DISCARD arm does NOT return — it
                // folds the status and re-jumps to the enclosing catch
                // (evalstring.c:427-450 should_jump_to_top_level), so
                // the enclosing body (comsub body, `( )` region) is
                // abandoned with the folded status instead of
                // continuing past the eval. The class cleanup still
                // runs (pe_dispose), then the Err keeps unwinding.
                if self.in_subshell_environment() {
                    self.absorb_failglob_discard();
                    return (
                        Err(ExecuteError::ExpansionFailure(code)),
                        !no_commands,
                        false,
                    );
                }
                self.exit_code = code;
                // rubash#753: the escaped Err can only be a failglob /
                // redirect-no-match discard raised where the eval'd list's
                // own dispatch could not consume it (a function body called
                // from the string keeps function_depth > 0, so its frame
                // absorbed the Err instead). GNU's evalstring DISCARD arm
                // contains it here — drop the class flag (and the abandon
                // it armed) so the caller's reader loop does not also skip
                // its same-line commands (`f() { eval 'set -- nope*'; };
                // f; echo after` prints `after`). Other classes keep their
                // established escaping behavior (rubash#637/#639).
                self.absorb_failglob_discard();
                Ok(())
            }
            // GNU evalstring.c:365,422-442: a DISCARD-class word-expansion
            // failure (failglob / redirect no-match, rubash#753) inside the
            // eval'd string is caught at the eval boundary — eval returns
            // the failure status and the CALLER's remaining commands run
            // (`eval 'set -- /no/such/*.zzz'; echo K` prints K, verified
            // GNU 5.3). The same-line skip inside the string already ran at
            // the eval'd list level (`eval_list_depth` makes that list the
            // discard boundary); this arm owns the trailing case — the
            // failing command was the string's last, so the armed abandon
            // survived the list — and must not leak into the caller's
            // reader loop. The exit code is left alone: the failglob site
            // already set 1, and a later line that ran fine yields eval rc
            // 0, GNU's parse_and_execute loop semantics.
            Ok(()) if self.absorb_failglob_discard() => Ok(()),
            Ok(()) if self.evalerror_subscript_pending.replace(false) => {
                // GNU evalstring.c:365,422-442: DISCARD inside the eval'd
                // string is caught at the eval boundary — eval returns
                // failure and the caller continues (rubash#637). Absorb
                // exactly the bad-subscript class (armed alongside the
                // abort); arithmetic and nounset failures keep escaping,
                // and a real Err below propagates untouched. The exit code
                // is left alone: it already holds the last status (a later
                // line that ran fine yields eval rc 0, GNU's
                // parse_and_execute loop semantics).
                self.evalerror_pending.set(false);
                self.evalerror_line.set(None);
                Ok(())
            }
            other => {
                // A real error outranks containment: drop a subscript mark
                // the eval did not absorb so an outer eval cannot mistake
                // it for its own string's failure. Plain Ok results never
                // reach here with the mark set (the absorb arm above owns
                // Ok+marked), so an ancestor eval's mark survives a nested
                // successful eval untouched.
                if other.is_err() {
                    self.evalerror_subscript_pending.set(false);
                }
                // Not a contained parse error (e.g. a real `exit`): the
                // parse-error flag raised inside the eval'd string keeps its
                // abort meaning for the enclosing reader.
                if parse_error_raised_during_eval {
                    self.mark_parse_error();
                }
                // GAP-1: a parser_error that exit_shell(2)ed under
                // live errexit (error.c:324-326, recorded as
                // parser_error_errexited) propagates as the
                // errexit-class exit it is — carry the errexit
                // mark so the run classification names an errexit
                // break, not an exit jump.
                if parser_error_errexited {
                    if let Err(ExecuteError::ExitCode(code)) = other {
                        return (Err(self.errexit_exit(code)), !no_commands, true);
                    }
                }
                other
            }
        };
        // rubash#1013: see `no_commands` above — an empty eval string
        // that ran without error reports success, not the stale status.
        if eval_result.is_ok() && no_commands && reset_empty_exit {
            self.exit_code = 0;
        }
        (
            eval_result,
            !no_commands,
            has_parse_error || parse_error_raised_during_eval,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_unchanged_by_the_reparse_restore() {
        let alphabet: Vec<char> = (0u8..=127)
            .map(char::from)
            .filter(|c| !eval_source_needs_reparse_cleanup(&c.to_string()))
            .chain("'\"$\\".chars().cycle().take(40))
            .collect();
        // xorshift: the corpus is random but fixed.
        let mut seed = 0x1234_5678_9abc_def1_u64;
        let mut next = |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize % bound
        };
        for _ in 0..20_000 {
            let source: String = (0..next(24))
                .map(|_| alphabet[next(alphabet.len())])
                .collect();
            assert!(!eval_source_needs_reparse_cleanup(&source));
            assert_eq!(eval_source_for_reparse(&source), source);
        }
        assert!(eval_source_needs_reparse_cleanup(""));
    }
}
