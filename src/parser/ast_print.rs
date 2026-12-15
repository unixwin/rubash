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

    fn print_for_command(&mut self, for_command: &ForCommand) {
        if let Some(arithmetic) = &for_command.arithmetic {
            // print_cmd.c print_arith_for_command: cprintf ("for (("), each
            // section's raw text with its leading blanks skipped (expr.c
            // echoes the section text as written between the (( )) markers),
            // "; " separators, cprintf ("))") and no semicolon before the
            // do-line (newline ("do\n") follows directly).
            // GNU make_arith_for_command substitutes empty sections with "1"
            // (make_cmd.c:300-302), so the printer must emit "1" for empty.
            let init = arithmetic.init_metadata.expression.trim_start();
            let init = if init.trim().is_empty() { "1" } else { init };
            let test = arithmetic.test_metadata.expression.trim_start();
            let test = if test.trim().is_empty() { "1" } else { test };
            let update = arithmetic.update_metadata.expression.trim_start();
            let update = if update.trim().is_empty() {
                "1"
            } else {
                update
            };
            self.cprintf("for ((");
            self.cprintf(init);
            self.cprintf("; ");
            self.cprintf(test);
            self.cprintf("; ");
            self.cprintf(update);
            self.cprintf("))");
            self.print_do_done_body(&for_command.body);
            return;
        }
        self.cprintf(&format!("for {} in ", for_command.variable));
        if for_command.default_positional {
            // GNU parse.y:895 (for_command with no `in` clause) materializes
            // the word list at parse time as the literal quoted word
            // `"$@"` (add_string_to_list ("\"$@\"", NULL)), so
            // print_for_command_head (print_cmd.c:602) prints
            // `for VAR in "$@"`. Printing nothing here instead turned the
            // exported-function roundtrip (BASH_FUNC_name%% env entries,
            // variables.c:4875) into an explicit empty list `for VAR in ;`
            // — zero iterations — so a respawned process-substitution
            // child re-importing its function table lost the loop body
            // (rubash#2520). Explicit `for VAR in ;` keeps
            // default_positional=false and still prints empty.
            self.cprintf("\"$@\"");
        } else {
            for (index, word) in for_command.words.iter().enumerate() {
                if index > 0 {
                    self.cprintf(" ");
                }
                let rendered =
                    self.render_standalone_word(word, for_command.word_metadata.get(index));
                self.cprintf(&rendered);
            }
        }
        self.print_loop_body(&for_command.body);
    }

    /// Shared for/select tail: `;`, `do` on its own line, body, `done`.
    /// Shared for/select tail: header semicolon, then the do/done body.
    fn print_loop_body(&mut self, body: &[CommandNode]) {
        self.cprintf(";");
        self.print_do_done_body(body);
    }

    /// print_for_command tail after the header: do-line, body, semicolon,
    /// done (print_cmd.c prints do, the body, a semicolon, then done).
    fn print_do_done_body(&mut self, body: &[CommandNode]) {
        self.newline("do\n");
        self.indentation += self.indentation_amount;
        self.print_command_list(body);
        self.print_deferred_heredocs("");
        self.semicolon();
        self.indentation -= self.indentation_amount;
        self.newline("done");
    }

    fn print_select_command(&mut self, select: &SelectCommand) {
        self.cprintf(&format!("select {} in ", select.variable));
        if select.default_positional {
            // GNU parse.y:981 (select_command with no `in` clause)
            // materializes the literal quoted word `"$@"` the same way
            // the for grammar does; print_select_command_head
            // (print_cmd.c:656) prints it, so the exported-function
            // roundtrip keeps iterating the positional params
            // (rubash#2520, for/select share the grammar shape).
            self.cprintf("\"$@\"");
        } else {
            for (index, word) in select.words.iter().enumerate() {
                if index > 0 {
                    self.cprintf(" ");
                }
                let rendered = self.render_standalone_word(word, select.word_metadata.get(index));
                self.cprintf(&rendered);
            }
        }
        self.print_loop_body(&select.body);
    }

    fn print_loop_command(&mut self, loop_command: &LoopCommand) {
        let keyword = if loop_command.until || loop_command.kind == crate::parser::LoopKind::Until {
            "until"
        } else {
            "while"
        };
        self.cprintf(&format!("{keyword} "));
        self.skip_this_indent += 1;
        self.print_condition_list(&loop_command.condition);
        self.print_deferred_heredocs("");
        self.semicolon();
        if self.was_heredoc {
            self.indent(self.indentation);
            self.cprintf("do\n");
            self.was_heredoc = false;
        } else {
            self.cprintf(" do\n");
        }
        self.indentation += self.indentation_amount;
        self.print_command_list(&loop_command.body);
        self.print_deferred_heredocs("");
        self.indentation -= self.indentation_amount;
        self.semicolon();
        self.newline("done");
    }

    fn print_if_command(&mut self, if_command: &IfCommand) {
        self.cprintf("if ");
        self.skip_this_indent += 1;
        self.print_condition_list(&if_command.condition);
        self.print_deferred_heredocs("");
        self.semicolon();
        if self.was_heredoc {
            self.indent(self.indentation_amount);
            self.cprintf("then\n");
            self.was_heredoc = false;
        } else {
            self.cprintf(" then\n");
        }
        self.indentation += self.indentation_amount;
        self.print_command_list(&if_command.then_body);
        self.print_deferred_heredocs("");
        self.indentation -= self.indentation_amount;

        self.print_if_tail(if_command);

        self.semicolon();
        self.newline("fi");
    }

    /// `elif` chains reprint the way bash parses them: a complete nested
    /// `if` inside the `else` branch, one indentation level deeper.
    fn print_if_tail(&mut self, if_command: &IfCommand) {
        if let Some((first, rest)) = if_command.elif_branches.split_first() {
            self.semicolon();
            self.newline("else\n");
            self.indentation += self.indentation_amount;
            let nested = IfCommand {
                keyword: first.keyword.clone(),
                keyword_metadata: first.keyword_metadata.clone(),
                condition: first.condition.clone(),
                condition_terminator: first.condition_terminator.clone(),
                condition_terminator_metadata: first.condition_terminator_metadata.clone(),
                then_keyword: first.then_keyword.clone(),
                then_keyword_metadata: first.then_keyword_metadata.clone(),
                then_body: first.body.clone(),
                elif_branches: rest.to_vec(),
                else_keyword: if_command.else_keyword.clone(),
                else_keyword_metadata: if_command.else_keyword_metadata.clone(),
                else_body: if_command.else_body.clone(),
                end_keyword: if_command.end_keyword.clone(),
                end_keyword_metadata: if_command.end_keyword_metadata.clone(),
            };
            let nested_node = CommandNode {
                if_command: Some(Box::new(nested)),
                ..CommandNode::new()
            };
            self.make_command_string(&nested_node);
            self.indentation -= self.indentation_amount;
        } else if let Some(else_body) = &if_command.else_body {
            self.semicolon();
            self.newline("else\n");
            self.indentation += self.indentation_amount;
            self.print_command_list(else_body);
            self.print_deferred_heredocs("");
            self.indentation -= self.indentation_amount;
        }
    }

    fn print_case_command(&mut self, case_command: &crate::parser::CaseCommand) {
        let word = if case_command.word_metadata.raw.is_empty() {
            case_command.word.clone()
        } else {
            case_command.word_metadata.raw.clone()
        };
        self.cprintf(&format!("case {word} in "));
        self.print_case_clauses(&case_command.clauses);
        self.newline("esac");
    }

    fn print_case_clauses(&mut self, clauses: &[crate::parser::CaseClause]) {
        self.indentation += self.indentation_amount;
        let mut first = true;
        for clause in clauses {
            if !self.printing_comsub || !first {
                self.newline("");
            }
            first = false;
            for (index, pattern) in clause.patterns.iter().enumerate() {
                if index > 0 {
                    self.cprintf(" | ");
                }
                let raw = clause
                    .pattern_nodes
                    .get(index)
                    .filter(|node| !node.raw_text.is_empty())
                    .map(|node| node.raw_text.clone())
                    .unwrap_or_else(|| pattern.clone());
                self.cprintf(&raw);
            }
            self.cprintf(")\n");
            self.indentation += self.indentation_amount;
            self.print_command_list(&clause.body);
            self.indentation -= self.indentation_amount;
            self.print_deferred_heredocs("");
            self.newline(match clause.terminator {
                crate::parser::CaseTerminator::FallThrough => ";&",
                crate::parser::CaseTerminator::TestNext => ";;&",
                crate::parser::CaseTerminator::Break => ";;",
            });
        }
        self.indentation -= self.indentation_amount;
    }

    /// print_group_command: `{ ` ... ` }`. Inside a function definition the
    /// group prints multiline; the body's last command gets no `;`.
    fn print_group_command(&mut self, body: &[CommandNode]) {
        self.cprintf("{ ");
        if self.inside_function_def > 0 {
            self.cprintf("\n");
            self.indentation += self.indentation_amount;
        } else {
            self.skip_this_indent += 1;
        }
        self.print_command_list(body);
        self.print_deferred_heredocs("");
        if self.inside_function_def > 0 {
            self.cprintf("\n");
            self.indentation -= self.indentation_amount;
            self.indent(self.indentation);
        } else {
            self.semicolon();
            self.cprintf(" ");
        }
        self.cprintf("}");
        self.was_heredoc = false;
    }

    fn print_coproc_command(&mut self, coproc: &CoprocCommand) {
        self.cprintf("coproc ");
        if coproc.body.is_some() {
            // GNU print_cmd.c:357-361 prints the coproc name for every
            // non-simple body; unnamed coprocs are stored with the implicit
            // name "COPROC" (parse.y:1127 make_coproc_command("COPROC", ...)).
            let name = coproc.name.as_deref().unwrap_or("COPROC");
            self.cprintf(&format!("{name} "));
        }
        // GNU does `skip_this_indent++` before make_command_string_internal
        // on the coproc's inner command node (print_cmd.c:360). This port
        // calls the group/subshell printers directly rather than through
        // make_command_string, so no skip is taken here — a stray skip would
        // leak into the body's first command and eat its indent.
        if let Some(body) = &coproc.body {
            match coproc.body_kind {
                crate::parser::CoprocBodyKind::Subshell => {
                    // Same shape as the cm_subshell case in
                    // make_command_string_internal (print_cmd.c:346-355),
                    // including was_heredoc = 0 after the close paren.
                    self.cprintf("( ");
                    self.skip_this_indent += 1;
                    self.print_command_list(body);
                    self.print_deferred_heredocs("");
                    self.cprintf(" )");
                    self.was_heredoc = false;
                }
                _ => self.print_group_command(body),
            }
        } else {
            for (index, word) in coproc.words.iter().enumerate() {
                if index > 0 {
                    self.cprintf(" ");
                }
                let rendered = self.render_standalone_word(word, coproc.word_metadata.get(index));
                self.cprintf(&rendered);
            }
        }
    }

    fn print_conditional_command(&mut self, conditional: &ConditionalCommand) {
        self.cprintf("[[ ");
        let rendered: Vec<String> = conditional
            .args
            .iter()
            .enumerate()
            .map(|(index, arg)| {
                self.render_standalone_word(arg, conditional.arg_metadata.get(index))
            })
            .collect();
        // parse.y:5187-5194: a bare cond TERM whose next token is the end,
        // `&&`, `||` or `)` is parsed as an explicit COND_UNARY `-n` operand
        // ("Special case. [[ x ]] is equivalent to [[ -n x ]]"), and
        // print_cond_node (print_cmd.c:881) prints the stored op — so GNU
        // re-serializes `[[ x && y ]]` as `[[ -n x && -n y ]]`. Rubash keeps
        // the [[ ]] body as a flat arg list; reproduce the wrap at print
        // time. Terms that are OPERANDS of a unary/binary operator (prev is
        // Unary/Binary) are not wrapped, and operator matching runs on the
        // rendered word (a quoted `"&&"` keeps its quotes and classifies as
        // a term, exactly like GNU's token stream).
        let mut parts: Vec<String> = Vec::with_capacity(rendered.len());
        let mut prev: Option<CondToken> = None;
        for (index, word) in rendered.iter().enumerate() {
            let kind = classify_cond_token(Some(word.as_str()));
            if matches!(kind, CondToken::Term)
                && matches!(
                    prev,
                    None | Some(CondToken::Lpar | CondToken::And | CondToken::Or | CondToken::Not)
                )
                && matches!(
                    classify_cond_token(rendered.get(index + 1).map(String::as_str)),
                    CondToken::End
                        | CondToken::Rpar
                        | CondToken::And
                        | CondToken::Or
                        | CondToken::Term
                )
            {
                parts.push("-n".to_string());
            }
            parts.push(word.clone());
            prev = Some(kind);
        }
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                self.cprintf(" ");
            }
            self.cprintf(part);
        }
        // The parser keeps the closing `]]` in args (command_text.rs renders
        // `[[ {args}` verbatim); only add the delimiter when it is absent.
        if conditional.args.last().map(String::as_str) != Some("]]") {
            self.cprintf(" ]]");
        }
    }

    /// Multi-command conditions (`if a; b; then`): GNU stores one
    /// connection chain; join the way `;` connectors render mid-line.
    fn print_condition_list(&mut self, conditions: &[CommandNode]) {
        for (index, condition) in conditions.iter().enumerate() {
            if index > 0 {
                self.cprintf("; ");
            }
            self.make_command_string(condition);
        }
    }

    // ---- redirections ----

    /// Render a redirect slice in order (def-redirect lists and exportstr
    /// roundtrips). Heredoc headers print inline; their bodies cannot be
    /// deferred across a `}` boundary the way GNU's global printer does, so
    /// only the header is emitted.
    fn print_redirect_slice(&mut self, redirects: &[Redirect]) {
        let count = redirects.len();
        for (index, redirect) in redirects.iter().enumerate() {
            if redirect.kind == RedirectKind::HereDoc {
                let info = HereDocRedirect {
                    fd: redirect.fd,
                    fd_var: redirect.fd_var.clone(),
                    operator: redirect.operator.clone(),
                    operator_metadata: redirect.operator_metadata.clone(),
                    delimiter: redirect.target.clone(),
                    delimiter_metadata: redirect.target_metadata.clone(),
                    strip_tabs: redirect.operator.ends_with("<<-"),
                    quoted_delimiter: false,
                    here_string: false,
                    body: None,
                    body_carrier: None,
                    target_start_position: None,
                    gather_line: None,
                };
                self.cprintf(&heredoc_header(&info));
            } else {
                self.print_redirection(redirect);
            }
            if index + 1 < count {
                self.cprintf(" ");
            }
        }
    }

    /// print_function_def (print_cmd.c:1323): nested `function NAME () ...`
    /// printing. Non-posix mode always prefixes the `function` keyword; the
    /// body indents relative to the enclosing printer state, and the
    /// definition's redirections print after the closing brace.
    fn print_function_def_node(&mut self, cmd: &CommandNode) {
        let Some(function) = cmd.function_command.as_ref() else {
            return;
        };
        self.cprintf(&format!("function {} () \n", function.name));
        self.indent(self.indentation);
        self.cprintf("{ \n");
        self.inside_function_def += 1;
        self.indentation += self.indentation_amount;
        if function.body_kind == crate::parser::FunctionBodyKind::Subshell {
            self.indent(self.indentation);
            self.cprintf("( ");
            self.skip_this_indent += 1;
            self.print_command_list(&function.body);
            self.print_deferred_heredocs("");
            self.cprintf(" )");
            let def_redirects = self.collect_redirects(cmd);
            if !def_redirects.is_empty() {
                self.cprintf(" ");
                self.print_redirect_slice(&def_redirects);
            }
            self.was_heredoc = false;
        } else {
            self.print_command_list(&function.body);
            self.print_deferred_heredocs("");
        }
        self.indentation -= self.indentation_amount;
        self.inside_function_def = self.inside_function_def.saturating_sub(1);
        if function.body_kind != crate::parser::FunctionBodyKind::Subshell {
            let def_redirects = self.collect_redirects(cmd);
            if def_redirects.is_empty() {
                self.newline("}");
            } else {
                self.newline("} ");
                self.print_redirect_slice(&def_redirects);
            }
        } else {
            self.newline("}");
        }
    }

    fn print_redirection_list(&mut self, cmd: &CommandNode) {
        self.was_heredoc = false;
        let redirects = self.collect_redirects(cmd);
        let count = redirects.len();
        let mut heredoc_index = 0usize;
        for (index, redirect) in redirects.iter().enumerate() {
            if redirect.kind == RedirectKind::HereDoc {
                let info = self.heredoc_info(cmd, redirect, heredoc_index);
                heredoc_index += 1;
                self.cprintf(&heredoc_header(&info));
                let body = heredoc_body_text(cmd, &info);
                self.deferred_heredocs.push(DeferredHeredoc { body });
            } else {
                self.print_redirection(redirect);
            }
            if index + 1 < count {
                self.cprintf(" ");
            }
        }

        if self.deferred_heredocs.is_empty() {
            return;
        }
        if self.printing_connection > 0 {
            return; // bodies flush at the connector
        }
        self.print_heredoc_bodies();
    }

    fn heredoc_info(
        &self,
        cmd: &CommandNode,
        redirect: &Redirect,
        heredoc_index: usize,
    ) -> HereDocRedirect {
        heredoc_redirect_info(cmd, redirect, heredoc_index)
    }

    fn collect_redirects(&self, cmd: &CommandNode) -> Vec<Redirect> {
        if !cmd.redirects.is_empty() {
            return cmd.redirects.clone();
        }
        let mut redirects = Vec::new();
        if let Some(redirect) = &cmd.redirect_in {
            redirects.push(redirect.as_ref().clone());
        }
        if let Some(redirect) = &cmd.redirect_out {
            redirects.push(redirect.as_ref().clone());
        }
        if let Some(redirect) = &cmd.append {
            redirects.push(redirect.as_ref().clone());
        }
        if let Some(redirect) = &cmd.redirect_err {
            redirects.push(redirect.as_ref().clone());
        }
        if let Some(redirect) = &cmd.redirect_err_append {
            redirects.push(redirect.as_ref().clone());
        }
        if let Some(here_string) = &cmd.here_string {
            if !redirects
                .iter()
                .any(|redirect| redirect.kind == RedirectKind::HereString)
            {
                redirects.push(Redirect {
                    fd: None,
                    fd_var: None,
                    operator: "<<<".to_string(),
                    operator_metadata: Box::new(crate::parser::WordMetadata::literal(
                        0,
                        "<<<".to_string(),
                        "<<<".to_string(),
                    )),
                    kind: RedirectKind::HereString,
                    target: here_string.clone(),
                    target_metadata: Box::new(crate::parser::WordMetadata::literal(
                        0,
                        here_string.clone(),
                        here_string.clone(),
                    )),
                    target_start_position: None,
                    append: false,
                    clobber: false,
                    memo_source: None,
                });
            }
        }
        redirects
    }

    /// print_redirection: byte-exact operator rendering per instruction
    /// (the shared [`print_redirection_text`] owner).
    fn print_redirection(&mut self, redirect: &Redirect) {
        self.cprintf(&print_redirection_text(redirect));
    }

    fn print_heredoc_bodies(&mut self) {
        self.cprintf("\n");
        let deferred = std::mem::take(&mut self.deferred_heredocs);
        for heredoc in &deferred {
            self.cprintf(&heredoc.body);
            self.cprintf("\n");
        }
        self.was_heredoc = true;
    }

    /// print_deferred_heredocs(connector): print the connector string, then
    /// any deferred heredoc bodies. `;`-only connectors are swallowed.
    fn print_deferred_heredocs(&mut self, connector: &str) {
        let print_connector =
            !connector.is_empty() && (connector.as_bytes()[0] != b';' || connector.len() > 1);
        if print_connector {
            self.cprintf(connector);
        }
        if !self.deferred_heredocs.is_empty() {
            self.print_heredoc_bodies();
            if print_connector {
                self.cprintf(" ");
            }
        }
        self.deferred_heredocs.clear();
    }
}

/// print_cmd.c:1150 print_redirection — the ONE text owner for a single
/// redirection, shared by the `declare -f` printer above and the
/// print_comsub canonical serializer (executor/print_comsub.rs, the text
/// parse.y:4632 parse_comsub stores in the word). Here-documents print
/// their header through [`heredoc_header`] instead (print_cmd.c:1118).
///
/// Per instruction (print_cmd.c:1162-1306):
/// - `<`/`<>`/`<<<` omit a 0 redirector, `>`/`>|`/`>>` omit a 1;
/// - r_duplicating_input/output and r_move_input/output (numeric
///   redirectee) print BOTH fds unconditionally: `>&2` -> `1>&2`,
///   `<&0` -> `0<&0`, `3>&2-` -> `3>&2-`;
/// - r_duplicating_*_word omits the default redirector (`>&$x`, `<&$x`);
///   r_move_*_word (`>&$x-`) prints it unconditionally: `1>&$x-`;
/// - r_close_this prints `%d>&-` for BOTH `<&-` and `>&-` (the parser
///   builds one instruction, parse.y:754-789, source 0 for `<&-` and 1
///   for `>&-`): `<&-` -> `0>&-`, `2<&-` -> `2>&-`, `{v}<&-` -> `{v}>&-`;
/// - `&>`/`&>>` print `&> word`/`&>> word`.
pub(crate) fn print_redirection_text(redirect: &Redirect) -> String {
    let fd_prefix = |redirect: &Redirect, default_fd: u32| -> String {
        if let Some(var) = &redirect.fd_var {
            format!("{{{var}}}")
        } else if let Some(fd) = redirect.fd {
            if fd != default_fd {
                format!("{fd}")
            } else {
                String::new()
            }
        } else {
            String::new()
        }
    };
    // print_redirection prints `redirectee->word`, in which GNU has already
    // decoded ANSI-C spans at parse time (parse.y:5566-5575 ansiexpand +
    // sh_single_quote re-wrap). Apply the same decode to the stored raw
    // target so `> $'a\tb'` prints `> 'a<TAB>b'` (rubash#3539). Marker-zone
    // literals arrive E400-escaped from script entry (#856): fold the escape
    // back so the printed target shows the user's source chars, the same
    // post-pass render_standalone_word applies to command words.
    let target = if redirect.target_metadata.raw.is_empty() {
        redirect.target.clone()
    } else {
        crate::executor::markers::fold_literal_char_escapes(&decode_ansi_c_word_spans(
            &redirect.target_metadata.raw,
        ))
    };
    match redirect.kind {
        RedirectKind::Input => format!("{}< {target}", fd_prefix(redirect, 0)),
        RedirectKind::Output => format!("{}> {target}", fd_prefix(redirect, 1)),
        RedirectKind::ClobberOutput => format!("{}>| {target}", fd_prefix(redirect, 1)),
        RedirectKind::Append => format!("{}>> {target}", fd_prefix(redirect, 1)),
        RedirectKind::ReadWrite => format!("{}<> {target}", fd_prefix(redirect, 0)),
        RedirectKind::HereString => format!("{}<<< {target}", fd_prefix(redirect, 0)),
        RedirectKind::DuplicateInput => duplication_text(redirect, &target, '<', 0),
        RedirectKind::DuplicateOutput => duplication_text(redirect, &target, '>', 1),
        RedirectKind::CloseInput | RedirectKind::CloseOutput => {
            if let Some(var) = &redirect.fd_var {
                format!("{{{var}}}>&-")
            } else {
                let default_fd = if redirect.kind == RedirectKind::CloseInput {
                    0
                } else {
                    1
                };
                format!("{}>&-", redirect.fd.unwrap_or(default_fd))
            }
        }
        RedirectKind::CombinedOutput => format!("&> {target}"),
        RedirectKind::CombinedAppend => format!("&>> {target}"),
        RedirectKind::Unknown => {
            // Keep the operator verbatim rather than losing it.
            let fd = redirect.fd.map(|fd| fd.to_string()).unwrap_or_default();
            format!("{fd}{} {target}", redirect.operator)
        }
        // Handled by the caller (headers) and deferred bodies.
        RedirectKind::HereDoc => String::new(),
    }
}

/// The `<&`/`>&` duplication arms of print_redirection (print_cmd.c:1236-
/// 1293): `direction` is `<` or `>`, `default_fd` the redirector the
/// `_word` forms omit.
fn duplication_text(redirect: &Redirect, target: &str, direction: char, default_fd: u32) -> String {
    if let Some(var) = &redirect.fd_var {
        let fd = redirect
            .fd
            .map(|fd| fd.to_string())
            .unwrap_or_else(|| target.trim_start_matches('&').to_string());
        return format!("{{{var}}}{direction}&{fd}");
    }
    let redirectee = target.trim_start_matches('&');
    let redirector = redirect.fd.unwrap_or(default_fd);
    if let Some(bare) = redirectee.strip_suffix('-') {
        // make_cmd.c:704-717: a trailing `-` makes r_move_input/output
        // (numeric) or r_move_*_word; both print the redirector
        // unconditionally (print_cmd.c:1267-1293).
        return format!("{redirector}{direction}&{bare}-");
    }
    if redirectee.chars().all(|ch| ch.is_ascii_digit()) {
        // r_duplicating_input/output print both fds unconditionally:
        // `<&3` -> `0<&3`, `>&2` -> `1>&2`.
        format!("{redirector}{direction}&{redirectee}")
    } else if redirector == default_fd {
        // r_duplicating_*_word omits the default redirector.
        format!("{direction}&{redirectee}")
    } else {
        format!("{redirector}{direction}&{redirectee}")
    }
}

/// The HereDocRedirect record for the `heredoc_index`-th HereDoc
/// redirect of `cmd`: the parallel `heredoc_redirects` store when it
/// has the entry, else a record synthesized from the redirect itself
/// plus the legacy body fields. Shared by the parser-side printer and
/// the executor's respawn text renderer (rubash#2388) so both correlate
/// bodies to redirects the same way.
pub(crate) fn heredoc_redirect_info(
    cmd: &CommandNode,
    redirect: &Redirect,
    heredoc_index: usize,
) -> HereDocRedirect {
    if let Some(info) = cmd.heredoc_redirects.get(heredoc_index) {
        return info.clone();
    }
    HereDocRedirect {
        fd: redirect.fd,
        fd_var: redirect.fd_var.clone(),
        operator: redirect.operator.clone(),
        operator_metadata: redirect.operator_metadata.clone(),
        delimiter: redirect.target.clone(),
        delimiter_metadata: redirect.target_metadata.clone(),
        strip_tabs: redirect.operator.ends_with("<<-"),
        quoted_delimiter: false,
        here_string: false,
        body: cmd.heredoc.clone(),
        body_carrier: None,
        target_start_position: None,
        gather_line: cmd.heredoc_gather_line,
    }
}

pub(crate) fn heredoc_header(info: &HereDocRedirect) -> String {
    let mut prefix = String::new();
    if let Some(var) = &info.fd_var {
        prefix.push_str(&format!("{{{var}}}"));
    } else if let Some(fd) = info.fd {
        prefix.push_str(&format!("{fd}"));
    }
    let dash = if info.strip_tabs { "-" } else { "" };
    if info.quoted_delimiter {
        format!("{prefix}<<{dash}'{}'", info.delimiter)
    } else {
        format!("{prefix}<<{dash}{}", info.delimiter)
    }
}

pub(crate) fn heredoc_body_text(cmd: &CommandNode, info: &HereDocRedirect) -> String {
    let body = info
        .body
        .clone()
        .or_else(|| cmd.heredoc.clone())
        .unwrap_or_default();
    let body = body
        .strip_prefix(crate::lexer::QUOTED_HEREDOC_MARKER)
        .unwrap_or(&body)
        .to_string();
    // print_heredoc_body prints the stored body word plus the delimiter.
    format!("{}{}", body, info.delimiter)
}

/// Reconstruct the printed form of an assignment value. The lexer stores a
/// private `\x1c` marker on quoted right-hand sides plus the decoded value;
/// upstream bash prints the word verbatim, so re-quote the way bash would
/// have printed it: double quotes for values containing `$`/backtick,
/// single quotes (with `'"'"'` escaping) for shell metacharacters and
/// control characters, verbatim otherwise.
fn render_assignment_value(value: &str) -> String {
    let Some(quoted_value) = value.strip_prefix(crate::executor::markers::IFS_GLUE) else {
        return value.to_string();
    };
    if quoted_value.chars().any(|ch| ch.is_control()) {
        return format!("'{quoted_value}'");
    }
    if quoted_value.contains('$') || quoted_value.contains('`') {
        let escaped = quoted_value.replace('"', "\\\"").replace('`', "\\`");
        return format!("\"{escaped}\"");
    }
    let needs_quoting = quoted_value.is_empty()
        || quoted_value.chars().any(|ch| {
            matches!(
                ch,
                ' ' | '\t'
                    | '\n'
                    | '\''
                    | '"'
                    | '\\'
                    | '|'
                    | '&'
                    | ';'
                    | '('
                    | ')'
                    | '<'
                    | '>'
                    | '!'
                    | '{'
                    | '}'
                    | '*'
                    | '['
                    | '?'
                    | ']'
                    | '^'
                    | '~'
                    | '#'
            )
        });
    if needs_quoting {
        format!("'{}'", quoted_value.replace('\'', "'\"'\"'"))
    } else {
        format!("'{quoted_value}'")
    }
}

/// Token classes of the flat `[[ ... ]]` argument list used to reproduce
/// parse.y's bare-term `-n` wrap at print time (see
/// print_conditional_command). Operator membership follows the exact GNU
/// tables: test.c:760 test_unop and test.c:707 test_binop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CondToken {
    Lpar,
    Rpar,
    And,
    Or,
    Not,
    Unary,
    Binary,
    /// The parser keeps the closing `]]` as the final argument.
    End,
    Term,
}

fn classify_cond_token(word: Option<&str>) -> CondToken {
    let Some(word) = word else {
        return CondToken::Term;
    };
    match word {
        "(" => CondToken::Lpar,
        ")" => CondToken::Rpar,
        "]]" => CondToken::End,
        "&&" => CondToken::And,
        "||" => CondToken::Or,
        "!" => CondToken::Not,
        _ => {
            if cond_test_unop(word) {
                CondToken::Unary
            } else if cond_test_binop(word) {
                CondToken::Binary
            } else {
                CondToken::Term
            }
        }
    }
}

/// test.c:760 test_unop: `-` + one of the test unary letters (two chars).
fn cond_test_unop(op: &str) -> bool {
    let bytes = op.as_bytes();
    bytes.len() == 2
        && bytes[0] == b'-'
        && matches!(
            bytes[1],
            b'a' | b'b'
                | b'c'
                | b'd'
                | b'e'
                | b'f'
                | b'g'
                | b'h'
                | b'k'
                | b'n'
                | b'o'
                | b'p'
                | b'r'
                | b's'
                | b't'
                | b'u'
                | b'v'
                | b'w'
                | b'x'
                | b'z'
                | b'G'
                | b'L'
                | b'O'
                | b'S'
                | b'N'
                | b'R'
        )
}

/// test.c:707 test_binop: `=`, `<`, `>`, `==`, `!=`, `=~`, `!~` plus the
/// four-letter forms -nt -ot -lt -gt -eq -ef -ne -ge -le.
fn cond_test_binop(op: &str) -> bool {
    matches!(
        op,
        "=" | "<"
            | ">"
            | "=="
            | "!="
            | "=~"
            | "!~"
            | "-nt"
            | "-ot"
            | "-lt"
            | "-gt"
            | "-eq"
            | "-ef"
            | "-ne"
            | "-ge"
            | "-le"
    )
}

/// GNU parse.y read_token_word (5566-5575, sh_single_quote) decodes an
/// ANSI-C `$'...'` span at PARSE time and stores the decoded bytes wrapped
/// in plain single quotes in the word text — so print_cmd.c re-serializes
/// `$'a\nb'` as `'a<LF>b'` with the literal bytes (rubash#202 class 4).
/// Reproduce that transformation on the raw word/assignment text: decode
/// every ANSI-C span that sits in an UNQUOTED region and re-wrap it in
/// `'...'`. `$'` inside `"..."` or `'...'` is literal data and stays.
fn decode_ansi_c_word_spans(text: &str) -> String {
    if !text.contains("$'") {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            out.push(ch);
            escaped = false;
            index += 1;
            continue;
        }
        if in_double {
            if ch == '\\' {
                out.push(ch);
                escaped = true;
            } else if ch == '"' {
                in_double = false;
                out.push(ch);
            } else {
                out.push(ch);
            }
            index += 1;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            out.push(ch);
            index += 1;
            continue;
        }
        match ch {
            '\\' => {
                out.push(ch);
                escaped = true;
                index += 1;
            }
            '\'' => {
                in_single = true;
                out.push(ch);
                index += 1;
            }
            '"' => {
                in_double = true;
                out.push(ch);
                index += 1;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                // Scan the span body: a backslash escapes any following
                // char (including the closing quote); a bare `'` ends it.
                let mut cursor = index + 2;
                let mut end = None;
                while cursor < chars.len() {
                    if chars[cursor] == '\\' {
                        cursor += 2;
                        continue;
                    }
                    if chars[cursor] == '\'' {
                        end = Some(cursor);
                        break;
                    }
                    cursor += 1;
                }
                match end {
                    Some(end) => {
                        let body: String = chars[index + 2..end].iter().collect();
                        out.push('\'');
                        out.push_str(&crate::lexer::decode_ansi_c_quoted(&body));
                        out.push('\'');
                        index = end + 1;
                    }
                    // Unterminated span: leave the rest untouched.
                    None => {
                        out.push_str(&chars[index..].iter().collect::<String>());
                        return out;
                    }
                }
            }
            _ => {
                out.push(ch);
                index += 1;
            }
        }
    }
    out
}

/// The result of [`pretty_print_input`]: the canonical text to print,
/// plus the parse-error command that stopped the loop, if any.
pub struct PrettyPrintOutcome {
    /// Everything pretty_print_loop would print before the stop point
    /// (or the whole input's canonical text on success), in its
    /// newline discipline.
    pub output: String,
    /// The command node carrying a parse-error marker, when one was
    /// read. GNU pretty_print_loop aborts there (eval.c:215-253): the
    /// parser's stderr diagnostic is the only other output and the
    /// loop returns EXECUTION_FAILURE. Callers with an executor report
    /// it via `Executor::report_pretty_print_parse_error` and exit 1;
    /// the node itself must never be printed as command text.
    pub parse_error: Option<CommandNode>,
}

/// pretty_print_loop (eval.c:215-253) over a whole input text: parse
/// the input and render each command canonically (print_cmd.c) with
/// one trailing newline, the way `bash --pretty-print` does
/// (shell.c:830-831). The loop reads one command at a time: a blank
/// input line ends the current command, an empty parse prints one
/// newline (suppressed right after another newline), and commands
/// with blank lines inside are kept whole while their syntax is
/// still open.
///
/// This is the library entry for the face (rubash#1977 /
/// niubash#656): the loop used to exist only inside the rubash
/// binary's main, and niubash carried a mirror whose emptiness table
/// lacked the subshell/background/inverted/time fields — those whole
/// commands were judged empty and printed nothing. Both binaries now
/// run this entry.
pub fn pretty_print_input(contents: &str, posix: bool) -> PrettyPrintOutcome {
    let mut output = String::new();
    let mut pending = String::new();
    let mut last_was_newline = false;
    for line in contents.lines() {
        if line.trim().is_empty() && !crate::lexer::has_unclosed_input_syntax_posix(&pending, posix)
        {
            match flush_pretty_print_chunk(&pending, posix, &mut output, last_was_newline) {
                Ok(next) => last_was_newline = next,
                Err(node) => {
                    return PrettyPrintOutcome {
                        output,
                        parse_error: Some(node),
                    };
                }
            }
            pending.clear();
            if !last_was_newline {
                output.push('\n');
                last_was_newline = true;
            }
            continue;
        }
        if !pending.is_empty() {
            pending.push('\n');
        }
        pending.push_str(line);
    }
    match flush_pretty_print_chunk(&pending, posix, &mut output, last_was_newline) {
        Ok(next) => last_was_newline = next,
        Err(node) => {
            return PrettyPrintOutcome {
                output,
                parse_error: Some(node),
            };
        }
    }
    // GNU's reader delivers an empty parse at EOF after the last command
    // (eval.c:225-247), printing one final newline.
    if !last_was_newline && !output.is_empty() {
        output.push('\n');
    }
    PrettyPrintOutcome {
        output,
        parse_error: None,
    }
}

/// Print one parsed command batch the way pretty_print_loop does.
/// Returns the updated last_was_newline state, or the parse-error
/// command node when one was read (GNU aborts pretty-printing there
/// after the parser's stderr diagnostic).
// clippy::result_large_err: the Err variant deliberately carries the
// parse-error CommandNode; boxing it would reshape the internal API for
// one cold pretty-print path.
#[allow(clippy::result_large_err)]
fn flush_pretty_print_chunk(
    chunk: &str,
    posix: bool,
    output: &mut String,
    last_was_newline: bool,
) -> Result<bool, CommandNode> {
    let tokens = crate::lexer::tokenize_with_initial_posix(chunk, posix);
    let ast = crate::parser::parse(&tokens);
    let mut printed = false;
    for command in &ast.commands {
        // The parse-error nodes carry their diagnostics as internal
        // `__RUBASH_PARSE_*` marker assignments; pretty-printing those as
        // command text leaks the markers into stdout. GNU's reader
        // longjmps before any print (eval.c:225 `code = setjmp_nosigs
        // (top_level)`); the caller reports the diagnostic and stops.
        if command.assignments.iter().any(|(name, _)| {
            name.starts_with("__RUBASH_PARSE_ERROR") || name == "__RUBASH_COMPOUND_SYNTAX_ERROR"
        }) {
            return Err(command.clone());
        }
        if is_pretty_print_empty(command) {
            continue;
        }
        output.push_str(&pretty_print_command(command));
        output.push('\n');
        printed = true;
    }
    if printed {
        return Ok(false);
    }
    Ok(last_was_newline)
}

/// Comment-only and whitespace-only parses must not print (GNU parses them
/// as empty commands and suppresses the output).
fn is_pretty_print_empty(command: &CommandNode) -> bool {
    command.words.is_empty()
        && command.assignments.is_empty()
        && command.compound_assignments.is_empty()
        && command.array_element_assignments.is_empty()
        && command.for_command.is_none()
        && command.select_command.is_none()
        && command.loop_command.is_none()
        && command.if_command.is_none()
        && command.case_command.is_none()
        && command.function_command.is_none()
        && command.arithmetic_command.is_none()
        && command.conditional_command.is_none()
        && command.coproc_command.is_none()
        && command.brace_group.is_none()
        && command.pipeline_command.is_none()
        && command.and_or_list.is_none()
        && command.subshell_command.is_none()
        && command.background_command.is_none()
        && command.inverted_command.is_none()
        && command.time_command.is_none()
}

#[cfg(test)]
mod pretty_print_input_tests {
    // rubash#1977 / niubash#656: the pretty_print_loop entry. The
    // canonical forms were measured against GNU bash 5.3.20
    // --pretty-print on the same input; the time / subshell /
    // background / inverted shapes are the ones niubash's mirror
    // emptiness table swallowed whole.
    use super::pretty_print_input;

    #[test]
    fn prints_time_subshell_background_inverted_and_plain_forms() {
        let outcome = pretty_print_input(
            "time echo hi\n(echo subshell)\necho bg &\n! echo inv\ntime -p echo t2\n",
            false,
        );
        assert!(outcome.parse_error.is_none());
        assert_eq!(
            outcome.output,
            "time echo hi\n( echo subshell )\necho bg &\n! echo inv\ntime -p echo t2\n\n"
        );
    }

    #[test]
    fn blank_line_separates_commands_and_empty_input_prints_nothing() {
        let outcome = pretty_print_input("echo a\n\necho b\n", false);
        assert!(outcome.parse_error.is_none());
        assert_eq!(outcome.output, "echo a\n\necho b\n\n");

        let outcome = pretty_print_input("", false);
        assert!(outcome.parse_error.is_none());
        assert_eq!(outcome.output, "");
    }

    #[test]
    fn parse_error_stops_the_loop_after_prior_commands() {
        // GNU pretty_print_loop aborts at the command read_command
        // fails on: earlier commands have printed, later ones never
        // do, and the error node is handed back for reporting instead
        // of being printed as marker-assignment text.
        let outcome = pretty_print_input("echo before\nif then fi\necho after\n", false);
        assert_eq!(outcome.output, "echo before\n");
        assert!(outcome.parse_error.is_some());
    }
}
