//! Brace-group matching and parse-error subtree propagation.

use super::super::*;
use super::boundaries::{
    command_boundary_keyword_allowed, is_keyword, update_compound_boundary_stack,
};
use crate::lexer::{Token, TokenKind};

/// Deepest-first search for a parse-error marker inside a command subtree.
/// Mirrors GNU's unit-of-parse: a compound command (function definition,
/// brace group, subshell, if/while/for/case/select body) is parsed as one
/// command, and a syntax error anywhere inside it aborts the reader at
/// that command (parse.y parse_command -> report_syntax_error; verified:
/// GNU 5.3.0 rejects `f() { case x in ?(a)) :;; esac; }` with rc 2 at the
/// definition, and `bash -n` on bash-completion fails at the pattern line).
/// Rubash parks body errors as marker assignments on the inner node, so
/// this walks the child command containers and reports the innermost
/// marked node. Word-embedded command substitutions are deliberately not
/// walked: their failure is contained per GNU's child parse (rubash#131).
fn subtree_parse_error_node(command: &CommandNode) -> Option<&CommandNode> {
    fn walk<'a>(command: &'a CommandNode, found: &mut Option<&'a CommandNode>) {
        if found.is_some() {
            return;
        }
        if command
            .assignments
            .iter()
            .any(|(name, _)| name.starts_with("__RUBASH_PARSE_ERROR"))
        {
            *found = Some(command);
            return;
        }
        let mut bodies: Vec<&[CommandNode]> = Vec::new();
        if let Some(list) = &command.and_or_list {
            bodies.push(&list.commands);
        }
        if let Some(pipeline) = &command.pipeline_command {
            bodies.push(&pipeline.stages);
        }
        if let Some(compound) = &command.for_command {
            bodies.push(&compound.body);
        }
        if let Some(compound) = &command.select_command {
            bodies.push(&compound.body);
        }
        if let Some(compound) = &command.if_command {
            bodies.push(&compound.then_body);
            if let Some(else_body) = &compound.else_body {
                bodies.push(else_body);
            }
        }
        if let Some(compound) = &command.loop_command {
            bodies.push(&compound.body);
        }
        if let Some(compound) = &command.subshell_command {
            bodies.push(&compound.body);
        }
        if let Some(compound) = &command.case_command {
            for clause in &compound.clauses {
                bodies.push(&clause.body);
            }
        }
        if let Some(compound) = &command.function_command {
            bodies.push(&compound.body);
        }
        if let Some(compound) = &command.brace_group {
            bodies.push(&compound.body);
        }
        if let Some(compound) = &command.coproc_command {
            if let Some(body) = &compound.body {
                bodies.push(body);
            }
        }
        let singles: Vec<&CommandNode> = [
            command.time_command.as_ref().map(|c| &*c.command),
            command.background_command.as_ref().map(|c| &*c.command),
            command.inverted_command.as_ref().map(|c| &*c.command),
        ]
        .into_iter()
        .flatten()
        .collect();
        for body in bodies {
            for child in body {
                walk(child, found);
                if found.is_some() {
                    return;
                }
            }
        }
        for child in singles {
            walk(child, found);
            if found.is_some() {
                return;
            }
        }
    }
    let mut found = None;
    walk(command, &mut found);
    found
}

/// Bubble an inner parse-error marker up to the compound command's own
/// node so the executor's top-level marker check (which fires under `-n`
/// too, via the reader-loop diagnostics) reports the failure where GNU's
/// parser would have aborted (rubash#131).
pub(in super::super) fn propagate_subtree_parse_error(command: &mut CommandNode) {
    if command
        .assignments
        .iter()
        .any(|(name, _)| name.starts_with("__RUBASH_PARSE_ERROR"))
    {
        return;
    }
    // GNU yyerror's parser_error cites the parser's line_number at the
    // FAILURE (parse.y:6839 via error.c:300-316), which is the offending
    // token's line — an enclosing compound that adopts the subtree's error
    // must report it there, not at the compound's own opening line
    // (`while :; do case x in\nesac) ...` names the `esac)' line,
    // rubash#390 q3).
    let error_line;
    let markers: Vec<(String, String)> = match subtree_parse_error_node(command) {
        Some(inner) => {
            error_line = inner.line;
            inner
                .assignments
                .iter()
                .filter(|(name, _)| name.starts_with("__RUBASH_PARSE"))
                .cloned()
                .collect()
        }
        None => return,
    };
    command.line = error_line.or(command.line);
    for (name, value) in markers {
        command.insert_assignment(name, value);
    }
}

pub(super) fn is_boundary_keyword(tokens: &[Token], index: usize, value: &str) -> bool {
    command_boundary_keyword_allowed(tokens, index) && is_keyword(tokens, index, value)
}

pub(in super::super) fn token_completes_brace_group_command(token: &Token) -> bool {
    // GNU parse.y `compound_list: newline_list list0` and
    // `list0: list1 '\n' newline_list | list1 '&' newline_list |
    // list1 ';' newline_list` (parse.y:1262-1279): a `{ }` group closes
    // after a command terminated by `;', a newline, or `&'. `&&'/`||'
    // (And/Or) are connectors, not terminators — `{ a && }` stays an
    // error as in GNU.
    if matches!(token.kind, TokenKind::Semicolon | TokenKind::Background) {
        return true;
    }
    // GNU parse.y:1265 compound_list: `newline_list list1' — the list may
    // end in a bare completed command; a closed `[[ ]]' conditional is one
    // (COND_END is in reserved_word_acceptable's list, parse.y:5920, so a
    // following `}' is the group's close: `{ [[ a ]] }' parses). The `]]'
    // arrives as a word-shaped token (the conditional parser matches it by
    // raw text); the unquoted-raw check keeps quoted `"]]"' out.
    if token.value == "]]" && token.raw == "]]" {
        return true;
    }
    // An `(( ... ))' arithmetic-command token is likewise a completed
    // compound command (`{ ((1+2)) }' parses; ARITH_CMD is in the
    // acceptable list, parse.y:5912).
    if token.value.starts_with("((") && token.value.ends_with("))") {
        return true;
    }
    if token.kind != TokenKind::Keyword {
        return false;
    }
    if matches!(token.value.as_str(), "}" | ")" | "fi" | "done" | "esac") {
        return true;
    }
    if token.value.starts_with('{') && token.value.ends_with('}') && token.value.len() >= 2 {
        // A collapsed `{ ... }' group token is itself a completed compound
        // command (GNU parse.y:1196 group_command; a closed group satisfies
        // compound_list without a trailing separator). Whether ITS body ends
        // in a completed command is enforced when the group's own recursive
        // parse runs below — the innermost incomplete group reports the
        // error at its own level, where GNU's grammar checks it. The old
        // re-tokenize recursion here summed to O(depth²·input) on nested
        // single-line groups (rubash#176).
        return true;
    }
    false
}

pub(in super::super) fn matching_brace_group_end(tokens: &[Token], start: usize) -> Option<usize> {
    // The lexer keeps trailing blanks inside a '{' keyword token when the
    // brace is followed by blanks before the physical newline ("{\t"), so
    // recognize the opening brace the same way parse_function_command's
    // value.trim() == "{" gate does. An exact is_keyword(tokens, start,
    // "{") here rejects "{\t", the function-body scan returned None, and
    // the caller's last-'}' fallback silently absorbed the rest of the
    // script into a dead function body (GNU parse.y reads the reserved
    // word '{' and treats the blanks as a token separator).
    if !tokens
        .get(start)
        .is_some_and(|token| token.kind == TokenKind::Keyword && token.value.trim() == "{")
    {
        return None;
    }

    let mut depth = 1usize;
    let mut stack = Vec::new();
    let mut index = start + 1;
    while index < tokens.len() {
        // A token that popped (or pushed) a keyword/brace frame this pass
        // has already served its grammar role for this scan (e.g. a `}`
        // that closed a nested brace group inside an open loop frame) —
        // it must not ALSO adjust the brace depth, or an inner group's
        // closer terminates the outer group (rubash#314).
        let stack_depth_before = stack.len();
        update_compound_boundary_stack(tokens, index, &mut stack);
        if stack.len() != stack_depth_before || !stack.is_empty() {
            index += 1;
            continue;
        }

        if is_boundary_keyword(tokens, index, "{") || word_command_open_brace(tokens, index) {
            depth += 1;
        } else if is_boundary_keyword(tokens, index, "}") {
            // GNU parse.y requires a completed command before a brace-group
            // close. `{ command }` is malformed; `{ command; }`, a physical
            // newline, and a completed compound command before `}` are valid.
            let has_completed_command = index > start + 1
                && tokens
                    .get(index - 1)
                    .is_some_and(token_completes_brace_group_command);
            if !has_completed_command {
                return None;
            }
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
        }
        index += 1;
    }

    None
}

/// GNU's grammar puts `{` in command position after constructs whose
/// rubash token stream shows it following a WORD or a non-boundary
/// keyword, so `command_boundary_keyword_allowed` alone misses it:
/// `coproc [NAME] {` (parse.y:1125-1174 `coproc: COPROC [WORD]
/// shell_command`), `function NAME {` (function_def `FUNCTION WORD
/// command`), and the pipeline prefixes `!`, `time`, `time -p`,
/// `time --` (parse.y `time_pipeline`, `BANG`). Without this, the `{` is
/// invisible to the depth scan and that group's `}` is mistaken for the
/// enclosing brace's close (type4.sub `mkcoprocs`: `coproc a { cat
/// <<EOF1 ... }` aborted the whole function parse).
/// The walk leftwards consumes only genuine command prefixes, so
/// `echo coproc a {` and `foo bar {` keep `{` as a plain word.
pub(super) fn word_command_open_brace(tokens: &[Token], index: usize) -> bool {
    if !is_keyword(tokens, index, "{") {
        return false;
    }
    let mut j = index;
    let mut saw_prefix = false;
    while j > 0 {
        let prev = &tokens[j - 1];
        match prev.kind {
            TokenKind::Keyword => match prev.value.as_str() {
                // BANG negation, TIME, and `coproc {`/`function {`
                // (the latter malformed in GNU but harmless to accept).
                "!" | "time" | "coproc" | "function" => {
                    saw_prefix = true;
                    j -= 1;
                }
                // Any other keyword directly before a consumed prefix
                // chain (`{`, `then`, `do`, `else`, ...) is itself a
                // command-position boundary, so the chain stands: the
                // falsifying predecessor is a WORD (handled in the Word
                // arm — `echo coproc a {` keeps `{` a plain argument),
                // never a keyword. Returning false here made the `}` of
                // `coproc FC2 { cat; }` inside an outer brace group or
                // function body close the OUTER group instead
                // (rubash#1625).
                _ => return saw_prefix,
            },
            TokenKind::Word => match prev.value.as_str() {
                // `time -p` / `time --` options (TIMEOPT/TIMEIGN) —
                // only when spelled plainly: a quoted '-p' is a
                // command name, so the `{` after it is an argument,
                // not a group opener (parse.y special_case_tokens,
                // rubash#1548).
                "-p" | "--" if prev.raw.is_empty() || prev.raw == prev.value => j -= 1,
                _ => {
                    // A WORD directly before `{` is a command argument
                    // (`echo a {`) unless it is a coproc/function name,
                    // which must directly follow its keyword.
                    if j >= 2
                        && matches!(tokens[j - 2].kind, TokenKind::Keyword)
                        && matches!(tokens[j - 2].value.as_str(), "coproc" | "function")
                    {
                        saw_prefix = true;
                        j -= 2;
                        continue;
                    }
                    return false;
                }
            },
            // A separator or other non-word token: `{` opens a group only
            // when the walk consumed at least one command prefix.
            _ => return saw_prefix,
        }
    }
    saw_prefix
}
