//! GNU bash print_cmd.c port: pretty-print a command tree the way bash
//! prints `declare -f` / `type NAME` function bodies.
//!
//! The formatting rules are the ones implemented in
//! third_party/bash/print_cmd.c: the list connector prints `;` + newline
//! inside function definitions, `semicolon()` suppresses the `;` after a
//! newline or `&`, brace groups add no trailing `;` to their last command,
//! heredoc bodies print after the redirection list (headers in place),
//! `for` puts `do` on its own line while `while` keeps `; do` on the test
//! line, `elif` reprints as a nested `if` inside `else`, and command
//! substitutions stored in words are re-serialized from their parsed trees
//! (parse.y does the same at parse time via print_comsub, so
//! `$( echo x )` prints as `$(echo x)`).

use crate::parser::{
    CommandNode, ConditionalCommand, CoprocCommand, ForCommand, HereDocRedirect, IfCommand,
    LoopCommand, Redirect, RedirectKind, SelectCommand, WordMetadata,
};

#[path = "ast_print_compound.rs"]
mod ast_print_compound;
#[path = "ast_print_helpers.rs"]
mod ast_print_helpers;
#[path = "ast_print_redirects.rs"]
mod ast_print_redirects;

use ast_print_helpers::{
    classify_cond_token, decode_ansi_c_word_spans, render_assignment_value, CondToken,
};
pub(crate) use ast_print_helpers::{
    heredoc_body_text, heredoc_header, heredoc_redirect_info, print_redirection_text,
};
pub use ast_print_helpers::{pretty_print_input, PrettyPrintOutcome};

const INDENTATION_AMOUNT: i32 = 4;

struct DeferredHeredoc {
    body: String,
}

struct Printer {
    out: String,
    indentation: i32,
    /// print_cmd.c keeps a COUNTER (static int inside_function_def): nested
    /// function defs increment while the enclosing def is still printing, so
    /// the flag stays set for the enclosing list's `;`+newline connectors.
    inside_function_def: usize,
    skip_this_indent: usize,
    was_heredoc: bool,
    printing_connection: usize,
    printing_comsub: bool,
    deferred_heredocs: Vec<DeferredHeredoc>,
    /// print_cmd.c:54 indentation_amount: the per-level step nested
    /// constructs (if/for/case/group/function-def) add to `indentation`.
    /// The default is 4; named_function_string's export form (flags=0,
    /// print_cmd.c:1428-1431) temporarily sets indentation=1 and
    /// indentation_amount=0, so nested keywords reprint at one space in
    /// exportstr values while `declare -f` keeps the 4-space form
    /// (rubash#2500).
    indentation_amount: i32,
}

/// Render `name () { body }` the way `declare -f` / `type NAME` print it
/// (named_function_string with FUNC_MULTILINE, no trailing newline).
pub fn multiline_function_def_text(name: &str, body: &[CommandNode]) -> String {
    multiline_function_def_text_with(name, body, None, &[])
}

/// named_function_string port with the function-definition metadata: the
/// body kind (`( ... )` bodies print inside the braces) and the redirections
/// attached to the definition itself, which print after the closing brace
/// (print_cmd.c:1419-1462: `newline ("} "); print_redirection_list`).
pub fn multiline_function_def_text_with(
    name: &str,
    body: &[CommandNode],
    body_kind: Option<crate::parser::FunctionBodyKind>,
    def_redirects: &[Redirect],
) -> String {
    multiline_function_def_text_inner(name, body, body_kind, def_redirects, false)
}

/// The bare `set`/`declare` listing form (print_func_list,
/// variables.c:1079-1090): GNU calls named_function_string with name=NULL,
/// so the `name && *name` gate (print_cmd.c:1419-1425) skips BOTH the
/// `function ` fallback and the name itself — print_func_list supplies the
/// `name ` prefix itself. A function whose name is an assignment word
/// (`function a=b { ...; }`) therefore lists as `a=b () ` here even though
/// `declare -f a=b` prints `function a=b () `.
pub fn multiline_function_listing_text(
    name: &str,
    body: &[CommandNode],
    body_kind: Option<crate::parser::FunctionBodyKind>,
    def_redirects: &[Redirect],
) -> String {
    multiline_function_def_text_inner(name, body, body_kind, def_redirects, true)
}

fn multiline_function_def_text_inner(
    name: &str,
    body: &[CommandNode],
    body_kind: Option<crate::parser::FunctionBodyKind>,
    def_redirects: &[Redirect],
    listing_form: bool,
) -> String {
    let mut printer = Printer::new();
    // named_function_string: prefix `function ` when the name is not a valid
    // function name (general.c valid_function_name with pflags=0/4 —
    // POSIX_RESTRICT_FUNCNAME is off in the 5.3 build, so only the
    // assignment-word check fires, e.g. `a=2`). The listing form never
    // reaches this branch: print_func_list passes name=NULL.
    if !listing_form && is_assignment_word_name(name) {
        printer.cprintf("function ");
    }
    printer.cprintf(&format!("{name} () \n"));
    printer.indent(printer.indentation);
    printer.cprintf("{ \n");
    printer.inside_function_def += 1;
    printer.indentation += INDENTATION_AMOUNT;
    if body_kind == Some(crate::parser::FunctionBodyKind::Subshell) {
        // cm_subshell branch of make_command_string_internal: the indent
        // lands before `( ` and the inner command follows it directly. The
        // definition's redirects belong to the subshell command, so they
        // print after ` )` INSIDE the braces (GNU `u () { ( echo y ) 2>&1 }`).
        printer.indent(printer.indentation);
        printer.cprintf("( ");
        printer.skip_this_indent += 1;
        printer.print_command_list(body);
        printer.print_deferred_heredocs("");
        printer.cprintf(" )");
        if !def_redirects.is_empty() {
            printer.cprintf(" ");
            printer.print_redirect_slice(def_redirects);
        }
        printer.was_heredoc = false;
    } else {
        printer.print_command_list(body);
        printer.print_deferred_heredocs("");
    }
    printer.indentation -= INDENTATION_AMOUNT;
    printer.inside_function_def = printer.inside_function_def.saturating_sub(1);
    if body_kind != Some(crate::parser::FunctionBodyKind::Subshell) {
        if def_redirects.is_empty() {
            printer.newline("}");
        } else {
            printer.newline("} ");
            printer.print_redirect_slice(def_redirects);
        }
    } else {
        printer.newline("}");
    }
    printer.out
}

/// Redirects of a command node in printed order (the Printer's
/// collect_redirects logic exposed for the exportstr roundtrip).
pub fn collected_redirects(cmd: &CommandNode) -> Vec<Redirect> {
    Printer::new().collect_redirects(cmd)
}

/// named_function_string(NULL, command, 0) — the exportstr value form
/// (variables.c:4875 make_env_array_from_var_list calls it with flags 0
/// for every exported function). flags=0 takes the non-FUNC_MULTILINE
/// branch (print_cmd.c:1428-1431): indentation = 1, indentation_amount =
/// 0, so the body list prints as `() {  cmd;\n cmd\n}` with every nested
/// keyword (`else`, `fi`, `do`...) at one space, unlike the 4-space
/// multiline form `declare -f` prints (rubash#2500). The definition's
/// redirections print after the closing brace (`newline("} ")`),
/// print_cmd.c:1452-1458.
pub fn exported_function_string(body: &[CommandNode], def_redirects: &[Redirect]) -> String {
    let mut printer = Printer::new();
    // name == NULL: no `name ` prefix and no `function ` fallback — the
    // env name carries the function name.
    printer.cprintf("() ");
    printer.indentation = 1;
    printer.indentation_amount = 0;
    printer.cprintf("{ ");
    printer.inside_function_def += 1;
    printer.print_command_list(body);
    printer.print_deferred_heredocs("");
    printer.indentation = 0;
    printer.indentation_amount = INDENTATION_AMOUNT;
    printer.inside_function_def = printer.inside_function_def.saturating_sub(1);
    if def_redirects.is_empty() {
        printer.newline("}");
    } else {
        printer.newline("} ");
        printer.print_redirect_slice(def_redirects);
    }
    printer.out
}

/// Render a redirect list the way print_redirection_list does (headers only
/// for heredocs; the exportstr cannot carry deferred bodies inline).
pub fn redirect_list_text(redirects: &[Redirect]) -> String {
    let mut printer = Printer::new();
    printer.print_redirect_slice(redirects);
    printer.out
}

/// general.c assignment(): non-zero when NAME is an assignment word — a
/// legal variable name followed by `=` (possibly `name[...]=` / `name+=`).
/// valid_function_name rejects such names, so named_function_string and
/// print_function_def prefix the `function` keyword when printing them.
fn is_assignment_word_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    let bytes = name.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let ch = bytes[index] as char;
        if ch == '=' {
            return true;
        }
        if ch == '+' && bytes.get(index + 1) == Some(&b'=') {
            return true;
        }
        if ch == '[' {
            // GNU assignment() skips a subscript and requires `]` then `=`.
            let mut depth = 0usize;
            let mut cursor = index;
            while cursor < bytes.len() {
                if bytes[cursor] == b'[' {
                    depth += 1;
                } else if bytes[cursor] == b']' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                cursor += 1;
            }
            if cursor >= bytes.len() {
                return false;
            }
            index = cursor;
        } else if !(ch.is_ascii_alphanumeric() || ch == '_') {
            return false;
        }
        index += 1;
    }
    false
}

/// print_cmd.c print_command for one parsed command: the canonical text the
/// shell prints for --pretty-print (eval.c:215-253 pretty_print_loop prints
/// this plus one newline per command).
pub fn pretty_print_command(command: &CommandNode) -> String {
    let mut printer = Printer::new();
    printer.make_command_string(command);
    printer.print_deferred_heredocs("");
    printer.out
}

impl Printer {
    fn new() -> Self {
        Self {
            out: String::new(),
            indentation: 0,
            inside_function_def: 0,
            skip_this_indent: 0,
            was_heredoc: false,
            printing_connection: 0,
            printing_comsub: false,
            deferred_heredocs: Vec::new(),
            indentation_amount: INDENTATION_AMOUNT,
        }
    }

    fn cprintf(&mut self, text: &str) {
        self.out.push_str(text);
    }

    fn indent(&mut self, amount: i32) {
        for _ in 0..amount.max(0) {
            self.out.push(' ');
        }
    }

    /// print_cmd.c newline(): newline, re-indent, then an optional string.
    fn newline(&mut self, tail: &str) {
        self.out.push('\n');
        self.indent(self.indentation);
        if !tail.is_empty() {
            self.cprintf(tail);
        }
    }

    /// print_cmd.c semicolon(): suppress after a newline or after " &".
    fn semicolon(&mut self) {
        if self.out.ends_with('\n') || self.out.ends_with(" &") {
            return;
        }
        self.out.push(';');
    }

    /// make_command_string_internal: indent (unless skipped), then dispatch.
    fn make_command_string(&mut self, cmd: &CommandNode) {
        if self.skip_this_indent > 0 {
            self.skip_this_indent -= 1;
        } else {
            self.indent(self.indentation);
        }
        self.command_body(cmd);
    }

    /// The switch() in make_command_string_internal plus the trailing
    /// redirect list for compound commands.
    fn command_body(&mut self, cmd: &CommandNode) {
        // time [-p] [!] command — CMD_TIME_PIPELINE / CMD_TIME_POSIX prefixes.
        if let Some(time) = &cmd.time_command {
            self.cprintf("time ");
            if time.posix_format {
                self.cprintf("-p ");
            }
            if time.inverted {
                self.cprintf("! ");
            }
            self.skip_this_indent += 1;
            self.make_command_string(&time.command);
            return;
        }
        // `! command` — CMD_INVERT_RETURN prefix.
        if let Some(inverted) = &cmd.inverted_command {
            self.cprintf("! ");
            self.skip_this_indent += 1;
            self.make_command_string(&inverted.command);
            return;
        }
        // `command &` — connection with connector '&'; the space before a
        // following command belongs to the enclosing list logic.
        if let Some(background) = &cmd.background_command {
            self.skip_this_indent += 1;
            self.make_command_string(&background.command);
            self.cprintf(" &");
            return;
        }

        let mut rendered_compound = true;
        if let Some(for_command) = &cmd.for_command {
            self.print_for_command(for_command);
        } else if let Some(case_command) = &cmd.case_command {
            self.print_case_command(case_command);
        } else if let Some(loop_command) = &cmd.loop_command {
            self.print_loop_command(loop_command);
        } else if let Some(if_command) = &cmd.if_command {
            self.print_if_command(if_command);
        } else if let Some(arithmetic) = &cmd.arithmetic_command {
            // GNU print_cmd.c:871-876 print_arith_command: `((` + the
            // expression's word text + `))`, joined with " " only BETWEEN
            // word-list elements. The expression is one word carrying its
            // source spacing, so `((NUM_JOBS++))`, `(( NUM_JOBS++ ))` and
            // `((x = 1 + 2))` all reprint exactly as written — the old
            // trim-and-repad normalized every form to `(( expr ))`
            // (rubash#202 class 4).
            let expression = match arithmetic.raw_expression.as_ref() {
                Some(raw) if !raw.trim().is_empty() => raw.clone(),
                _ => arithmetic.expression.trim().to_string(),
            };
            self.cprintf(&format!("(({expression}))"));
        } else if let Some(conditional) = &cmd.conditional_command {
            self.print_conditional_command(conditional);
        } else if let Some(subshell) = &cmd.subshell_command {
            self.cprintf("( ");
            self.skip_this_indent += 1;
            self.print_command_list(&subshell.body);
            self.print_deferred_heredocs("");
            self.cprintf(" )");
            self.was_heredoc = false;
        } else if let Some(group) = &cmd.brace_group {
            self.print_group_command(&group.body);
        } else if let Some(coproc) = &cmd.coproc_command {
            self.print_coproc_command(coproc);
        } else if cmd.function_command.is_some() {
            // Nested function definitions print through print_function_def,
            // which owns the definition's own redirect list (printed after
            // the closing brace) — the generic trailing print below must
            // not repeat it.
            self.print_function_def_node(cmd);
            if cmd.background {
                self.cprintf(" &");
            }
            return;
        } else if let Some(select) = &cmd.select_command {
            self.print_select_command(select);
        } else if let Some(pipeline) = &cmd.pipeline_command {
            self.printing_connection += 1;
            self.skip_this_indent += 1; // the pipeline node consumed the indent
            self.print_pipeline_stages(&pipeline.stages, &pipeline.operators);
            if self.printing_connection == 1 {
                self.print_deferred_heredocs("");
            }
            self.printing_connection -= 1;
        } else if let Some(and_or_list) = &cmd.and_or_list {
            self.printing_connection += 1;
            self.skip_this_indent += 1; // the connection node consumed the indent
            for (index, command) in and_or_list.commands.iter().enumerate() {
                if index > 0 {
                    let and = and_or_list
                        .connectors
                        .get(index - 1)
                        .copied()
                        .unwrap_or(true);
                    if and {
                        self.print_deferred_heredocs(" && ");
                    } else {
                        self.print_deferred_heredocs(" || ");
                    }
                    self.skip_this_indent += 1;
                }
                self.make_command_string(command);
            }
            if self.printing_connection == 1 {
                self.print_deferred_heredocs("");
            }
            self.printing_connection -= 1;
        } else {
            rendered_compound = false;
            self.print_simple_command(cmd);
        }

        // Compound commands print their redirects after the body (the switch
        // tail in make_command_string_internal); simple commands printed
        // theirs right after the words.
        if rendered_compound && self.redirects_present(cmd) {
            self.cprintf(" ");
            self.print_redirection_list(cmd);
        }
        if cmd.background {
            self.cprintf(" &");
        }
    }

    fn redirects_present(&self, cmd: &CommandNode) -> bool {
        !cmd.redirects.is_empty() || !cmd.heredoc_redirects.is_empty() || cmd.here_string.is_some()
    }

    /// A `;`/newline-separated command list (compound_list). A previous
    /// `command &` turns the connector into `&` (list1 AMPERSAND list1).
    fn print_command_list(&mut self, commands: &[CommandNode]) {
        for (index, command) in commands.iter().enumerate() {
            if index > 0 {
                let previous = &commands[index - 1];
                if previous.background || previous.background_command.is_some() {
                    // The " &" suffix was already printed by the command
                    // itself; the connector only adds the separating space.
                    self.cprintf(" ");
                    self.skip_this_indent += 1;
                    self.make_command_string(command);
                    continue;
                }
                // Connection with connector ';'/newline: the
                // inside_function_def branch of print_cmd.c.
                if self.deferred_heredocs.is_empty() {
                    if self.was_heredoc {
                        self.was_heredoc = false;
                    } else if self.printing_comsub && previous.separator_newline {
                        // print_cmd.c:292 `s[0] = printing_comsub ? c : ';'`:
                        // in comsub mode the connector char itself is
                        // printed, so a newline separator reprints as the
                        // newline (print_comsub preserves body newlines
                        // without turning them into `;`), while `;`
                        // reprints as `;` (rubash#2500).
                        self.cprintf("\n");
                    } else {
                        self.cprintf(";");
                    }
                } else {
                    let connector = if self.inside_function_def > 0 {
                        ""
                    } else {
                        ";"
                    };
                    self.print_deferred_heredocs(connector);
                }
                if self.inside_function_def > 0 {
                    self.cprintf("\n");
                } else if self.printing_comsub && previous.separator_newline {
                    // The newline connector was already emitted above (the
                    // print_cmd.c:311 `was_newline` guard doubles nothing).
                } else {
                    self.cprintf(" ");
                    self.skip_this_indent += 1;
                }
            }
            self.make_command_string(command);
        }
    }

    fn print_pipeline_stages(&mut self, stages: &[CommandNode], operators: &[String]) {
        for (index, stage) in stages.iter().enumerate() {
            if index > 0 {
                let operator = operators.get(index - 1).map(String::as_str).unwrap_or("|");
                // parse.y lowers `a |& b` to `a 2>&1 | b` in the command
                // tree, so print_cmd.c reprints the dup redirect on the LHS.
                let connector = if operator == "|&" { " 2>&1 |" } else { " |" };
                self.print_deferred_heredocs(connector);
                self.cprintf(" ");
                self.skip_this_indent += 1;
            }
            self.make_command_string(stage);
        }
    }

    fn print_simple_command(&mut self, cmd: &CommandNode) {
        // GNU print_cmd.c print_simple_command prints each assignment word's
        // TEXT as lexed (quotes ride in word->word until expansion, not at
        // parse): `declare -f` shows `X=""` and `PS1="$(printf 'p %s' "")"`
        // exactly as written. Prefer the parser-recorded raw RHS
        // (assignment_raws, index-aligned with assignments) and fall back to
        // value re-quoting only for synthetic entries (rubash#202 classes
        // 2/4: nested comsub quotes printed as `\"`, `""` printed as `''`).
        let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
        let mut parts: Vec<String> = Vec::new();
        for (index, (name, value)) in cmd.assignments.iter().enumerate() {
            let rendered_rhs = if let Some(source) =
                value.strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
            {
                // `a+=(...)` compounds ride the COMPOUND_ASSIGNMENT_MARKER
                // with the parenthesized source text verbatim (parser
                // token_actions.rs); the name already carries the `+`.
                // print_cmd.c reprints assignments as source-level text
                // only (xtrace_print_assignment, print_cmd.c:514), so the
                // transport marker must never survive into declare -f
                // output (rubash#126). Marker-zone literals inside the
                // compound source carry the script-entry E400 escape —
                // fold it for display (rubash#856).
                crate::executor::markers::fold_literal_char_escapes(source)
            } else if raws_aligned && !cmd.assignment_raws[index].is_empty() {
                // GNU's assignment word text carries comsub bodies
                // normalized at parse time (parse.y:4632 print_comsub) and
                // ANSI-C spans decoded (parse.y:5566-5575). The raw slice
                // keeps the source verbatim, so re-serialize `$(...)`
                // spans from their parsed trees before decoding — without
                // this, comments and original indentation inside the
                // substitution leaked into declare -f / exportstr values
                // and the child's function-import check refused them
                // (rubash#2500).
                let raw = cmd.assignment_raws[index].clone();
                let mut rendered = raw.clone();
                for node in &crate::parser::command_substitutions_in_word_live_public(&raw) {
                    if node.backtick || node.current_shell {
                        continue;
                    }
                    if node.text.is_empty() || !rendered.contains(&node.text) {
                        continue;
                    }
                    let replacement = self.comsub_text(node);
                    rendered = rendered.replacen(&node.text, &replacement, 1);
                }
                crate::executor::markers::fold_literal_char_escapes(&decode_ansi_c_word_spans(
                    &rendered,
                ))
            } else {
                render_assignment_value(value)
            };
            parts.push(format!("{name}={rendered_rhs}"));
        }
        // `{name}` words consumed as fd-variable redirect prefixes
        // (`exec {v}>>file`) belong to the redirection, not the word list.
        let fd_vars: Vec<String> = self
            .collect_redirects(cmd)
            .iter()
            .filter_map(|redirect| redirect.fd_var.clone())
            .collect();
        for _index in 0..cmd.words.len() {
            let raw = cmd
                .word_metadata
                .get(_index)
                .filter(|metadata| !metadata.raw.is_empty())
                .map(|metadata| metadata.raw.as_str())
                .unwrap_or_else(|| cmd.words[_index].as_str());
            if let Some(name) = raw
                .strip_prefix('{')
                .and_then(|rest| rest.strip_suffix('}'))
            {
                if fd_vars.iter().any(|v| v == name) {
                    continue;
                }
            }
            parts.push(self.render_word(cmd, _index));
        }
        self.cprintf(&parts.join(" "));

        if self.redirects_present(cmd) && !parts.is_empty() {
            self.cprintf(" ");
        }
        if self.redirects_present(cmd) {
            self.print_redirection_list(cmd);
        }
    }

    /// One word: prefer the raw source text, with command substitutions
    /// re-serialized from their parsed trees (GNU normalizes them at parse
    /// time; `$( echo x )` must print as `$(echo x)`).
    fn render_word(&mut self, cmd: &CommandNode, index: usize) -> String {
        let metadata = cmd.word_metadata.get(index);
        let word = cmd.words.get(index).cloned().unwrap_or_default();
        self.render_standalone_word(&word, metadata)
    }

    fn render_standalone_word(&mut self, word: &str, metadata: Option<&WordMetadata>) -> String {
        let raw = metadata
            .filter(|metadata| metadata.value == word && !metadata.raw.is_empty())
            .map(|metadata| metadata.raw.clone())
            .unwrap_or_else(|| word.to_string());
        let mut rendered = raw;
        // wt44/parse4: GNU normalizes `$( ... )` spans at parse time
        // (parse.y:4451 parse_comsub + print_comsub); the parse-time word
        // scan that captured the substitution trees is gone, so the
        // renderer re-derives them from the word text on demand — the same
        // scan the intake used to run (identical span boundaries; the LIVE
        // variant replays read_token_word's quote state so single-quoted
        // and backslash-escaped `$(` stay literal, rubash#3543).
        if metadata.is_some() {
            for node in &crate::parser::command_substitutions_in_word_live_public(word) {
                if node.backtick || node.current_shell {
                    continue;
                }
                if node.text.is_empty() || !rendered.contains(&node.text) {
                    continue;
                }
                let replacement = self.comsub_text(node);
                rendered = rendered.replacen(&node.text, &replacement, 1);
            }
        }
        // GNU's word text carries ANSI-C spans decoded (parse.y:5566-5575);
        // decode raw `$'...'` spans the same way before printing. Marker-
        // zone literals arrive E400-escaped from script entry (#856): fold
        // the escape back so the printed word shows the user's source chars.
        crate::executor::markers::fold_literal_char_escapes(&decode_ansi_c_word_spans(&rendered))
    }

    /// Re-serialize a command substitution body (print_comsub): newlines in
    /// the source list are preserved, and the body renders with a fresh
    /// printer so surrounding indentation does not leak in.
    fn comsub_text(&mut self, node: &crate::parser::CommandSubstitutionNode) -> String {
        let mut printer = Printer::new();
        printer.printing_comsub = true;
        printer.skip_this_indent += 1; // no leading indent after `$(`
        printer.print_command_list(&node.commands);
        printer.print_deferred_heredocs("");
        let mut text = printer.out;
        while text.starts_with(' ') {
            text.remove(0);
        }
        format!("$({text})")
    }
}
