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
    ArithmeticCommand, CommandNode, ConditionalCommand, CoprocCommand, ForCommand, HereDocRedirect,
    IfCommand, LoopCommand, Redirect, RedirectKind, SelectCommand,
};

#[path = "ast_print_compound.rs"]
mod ast_print_compound;
#[path = "ast_print_dispatch.rs"]
mod ast_print_dispatch;
#[path = "ast_print_helpers.rs"]
mod ast_print_helpers;
#[path = "ast_print_redirects.rs"]
mod ast_print_redirects;
#[path = "ast_print_simple.rs"]
mod ast_print_simple;

pub(crate) use ast_print_helpers::{
    heredoc_body_text, heredoc_header, heredoc_redirect_info, print_redirection_text,
};
pub use ast_print_helpers::{pretty_print_input, PrettyPrintOutcome};

/// GNU parse.y:4963 parse_arith_cmd and print_cmd.c:871 print_arith_command.
/// Even an all-blank word carries source text. Only nodes without a raw
/// capture need the structured expression as a fallback.
pub(crate) fn arithmetic_command_text(command: &ArithmeticCommand) -> String {
    let word = command
        .raw_expression
        .as_deref()
        .unwrap_or(&command.expression);
    format!("(({word}))")
}

/// GNU parse.y:5080 cond_term and print_cmd.c:881 print_cond_node.
/// A single word between term boundaries has an implicit -n, even when
/// that word could be a binary operator elsewhere. Use rendered words so
/// quotes distinguish literal operands from syntax.
pub(crate) fn conditional_command_text(words: impl Iterator<Item = String>) -> String {
    let mut text = String::from("[[");
    let mut words = words.peekable();
    let mut term_start = true;
    let mut inverted = false;
    while let Some(word) = words.next() {
        // The parser usually includes the final delimiter in the arg list.
        if word == "]]" && words.peek().is_none() {
            break;
        }
        if term_start && word == "!" {
            // Negation toggles a flag on the following term (parse.y:5123).
            inverted = !inverted;
            continue;
        }
        if inverted {
            text.push_str(" !");
            inverted = false;
        }
        if term_start
            && matches!(
                words.peek().map(String::as_str),
                None | Some("]]" | ")" | "&&" | "||")
            )
        {
            text.push_str(" -n");
        }
        text.push(' ');
        text.push_str(&word);
        term_start = matches!(word.as_str(), "(" | "&&" | "||");
    }
    text.push_str(" ]]");
    text
}

/// GNU parse.y:4636 parse_comsub separates a leading parenthesis from
/// the opener so an arithmetic command cannot turn into an expansion.
pub(crate) fn command_substitution_text(body: &str) -> String {
    let separator = if body.starts_with('(') { " " } else { "" };
    format!("$({separator}{body})")
}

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
