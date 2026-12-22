//! Compound boundary tracking, brace-group matching, and parse-error subtree propagation.

use super::brace_and_errors::{is_boundary_keyword, word_command_open_brace};
use crate::executor::markers::{CASE_PATTERN_EXPECT, CASE_PATTERN_MAY_OPEN, CASE_PATTERN_PAREN};
use crate::lexer::{Token, TokenKind};

pub(in super::super) fn is_keyword(tokens: &[Token], index: usize, value: &str) -> bool {
    tokens.get(index).is_some_and(|token| {
        // rubash#461: a fragment of an open `=~' RHS regexp word is WORD
        // DATA, never a reserved word — GNU read_token jumps straight to
        // tokword under PST_REGEXP (parse.y:3663), so reserved-word
        // recognition never happens inside the regex (`while [[ x =~
        // x|case ]]; do' must not see a `case' keyword after the `|').
        !token.regexp_rhs_fragment && token.kind == TokenKind::Keyword && token.value == value
    })
}

/// Whether `token` IS the operator/terminator spelled `value` in the source —
/// not merely a word whose quote removal produced that text. GNU read_token
/// (parse.y:5305 read_token_word) consumes a quoted or escaped `)` / `;;` /
/// `)` as WORD TEXT that never becomes an operator token, so
/// `echo ')'` must print `)`. An operator token's raw spelling is exactly its
/// own text; any quoting (`')'`, `"')"`, `\;`) or other word content makes
/// raw differ from the de-quoted value. Fixes rubash#128.
pub(in super::super) fn is_unquoted_operator(token: &Token, value: &str) -> bool {
    token.value == value && token.raw == value
}

/// The blame text for an unexpected-token report on `token`. GNU's
/// lexer returns the digit run of a numbered redirection as its own
/// IO_NUMBER token (parse.y read_token), so an unexpected numbered
/// redirection is blamed by its number alone (`for i in 1 2>err`
/// blames `2'); this lexer fuses number and operator into one token
/// whose value is the fused spelling (`2>'), so the report takes the
/// digit run back off the front (rubash#2108).
pub(in super::super) fn near_blame_text(token: &Token) -> String {
    if matches!(
        token.kind,
        TokenKind::RedirectIn
            | TokenKind::RedirectOut
            | TokenKind::Append
            | TokenKind::RedirectErr
            | TokenKind::RedirectErrAppend
            | TokenKind::HereDoc
            | TokenKind::HereString
    ) {
        let digits: String = token
            .value
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            return digits;
        }
    }
    token.value.clone()
}

pub(in super::super) fn is_case_end_keyword(tokens: &[Token], index: usize) -> bool {
    if !is_keyword(tokens, index, "esac") {
        return false;
    }
    // parse.y:3433-3441 special_case_tokens: with a case open (the caller's
    // case frame / esacs_needed_count), `esac` DIRECTLY after the case's
    // `in` is the ESAC closer of the empty-case production (parse.y:1037) —
    // GNU never reads it as pattern text from that position, so the rule-4
    // refusals below must not second-guess it. This is what lets an
    // enclosing group scan see through `( case x in esac ) ;; esac`
    // (rubash#336): the inner `)` is a subshell closer, not a pattern
    // delimiter, and the `;;` belongs to the OUTER case.
    if follows_case_in_keyword(tokens, index) {
        return true;
    }
    // parse.y:3181-3184 (CHECK_FOR_RESERVED_WORD under PST_CASEPAT): a bare
    // `esac' in the pattern-list state is the terminator ESAC — only a
    // directly preceding `|' (Posix grammar rule 4) or `(' (the phantom
    // rule, an open pattern group) keeps it pattern TEXT. No
    // `;;`-lookahead applies: `case x in a) :;; esac) echo hi;; esac'
    // closes the case at the inter-clause `esac' and the `)' is the outer
    // grammar's error (rubash#390 q3/q4 — verified vs WSL GNU 5.3.0).
    !matches!(
        index.checked_sub(1).and_then(|i| tokens.get(i)),
        Some(token)
            if (token.kind == TokenKind::Pipe && token.value == "|")
                || (token.kind == TokenKind::PipeErr)
                || (token.kind == TokenKind::Keyword && token.value == "(")
    )
}

/// GNU parse.y:3428-3441 special_case_tokens(): `esac` DIRECTLY after the
/// case's `in` is returned as the ESAC token (the `case WORD newline_list IN
/// newline_list ESAC` empty-case production, parse.y:1037), even though `in`
/// is NOT a reserved-word boundary — reserved_word_acceptable (parse.y:5898)
/// has no IN, so this is the one special case that arms the recognition
/// (guarded there by esacs_needed_count, i.e. an open case, which at the
/// token-scanner call sites means the caller's case_depth is nonzero; at
/// depth 0 the saturating decrement is a no-op, keeping `for i in esac` a
/// word list). Group scanners whose case tracking is gated on
/// `command_boundary_keyword_allowed` must consult this alongside the
/// boundary check or they never close `( case x in esac )` (rubash#336).
pub(in super::super) fn follows_case_in_keyword(tokens: &[Token], index: usize) -> bool {
    // GNU parse.y:1037 `case_command: ... IN newline_list ESAC': the empty
    // case's `esac' may be separated from its `in' by a newline_list (the
    // physical newlines are Semicolon tokens with line_break here), so the
    // `in' witness must look back past them — `( case x in\nesac )` closes
    // the case at that `esac' and the `)' is the subshell closer
    // (rubash#390 q3; without this, the pattern heuristic in
    // case_pattern_starts_with_esac reclassified the terminator `esac' as
    // a pattern when a later `;;' existed on the line).
    let mut previous = index;
    while previous > 0 {
        previous -= 1;
        let token = &tokens[previous];
        if token.kind == TokenKind::Semicolon && token.line_break {
            continue;
        }
        return is_keyword(tokens, previous, "in");
    }
    false
}

fn is_case_clause_terminator_token(token: &Token) -> bool {
    token.kind == TokenKind::Word && matches!(token.raw.as_str(), ";;" | ";&" | ";;&")
}

/// GNU parse.y for_command/select_command/while_command/until_command all
/// accept either "do list done" or the brace-group form ("{ list }") as the
/// loop body, so the matching terminator may be "done" or "}".
const LOOP_BODY_TERMINATOR: &str = "done-or-brace";

/// Case-pattern region sentinels for `update_compound_boundary_stack`,
/// mirroring GNU's PST_CASEPAT reader state (parser.h:29, set at parse.y
/// 3379/3396 when the `in` of a case is read, cleared at the clause's `)`
/// at 3788). While the reader is inside a pattern list, CHECK_FOR_RESERVED
/// WORD (parse.y:3177-3186) refuses to recognize reserved words — `while'
/// in `case x in (while|break))' is PATTERN TEXT, never a loop opener
/// (only `esac' can match, and only when the previous token is not `|',
/// parse.y:3181 Posix grammar rule 4). The NUL prefix cannot collide with
/// any token value the stack otherwise holds.
// rubash#728: the sentinel consts moved to src/executor/markers.rs —
// governance 3.1's single declaration point. The doc comments live there.
///
/// The clause `)' that closes a pattern region: expected only when a
/// pattern sentinel sits on top of the stack.
fn case_pattern_state_step(tokens: &[Token], index: usize, stack: &mut Vec<&'static str>) -> bool {
    let top = stack.last().copied();
    if !matches!(
        top,
        Some(CASE_PATTERN_EXPECT) | Some(CASE_PATTERN_MAY_OPEN) | Some(CASE_PATTERN_PAREN)
    ) {
        return false;
    }
    let token = &tokens[index];
    // newline_list is legal before the clause's first pattern token and
    // around clause boundaries (parse.y:1225 pattern_list): a physical
    // newline never settles the may-open state and never counts as
    // pattern text (rubash#308: `case x in <newline> ( a ) ...' made the
    // newline consume the may-open slot, so the clause `(' became extglob
    // nesting and desynchronized the whole scan).
    if token.kind == TokenKind::Semicolon && token.line_break {
        return true;
    }
    if top == Some(CASE_PATTERN_MAY_OPEN) {
        // The optional clause-opening `(' (or anything else) settles the
        // state; re-dispatch below against CASE_PATTERN_EXPECT.
        stack.pop();
        stack.push(CASE_PATTERN_EXPECT);
        if is_unquoted_operator(token, "(") && token.kind == TokenKind::Keyword {
            // Consumed as the clause open; pattern text begins after it.
            return true;
        }
    }
    if is_unquoted_operator(token, "(") && token.kind == TokenKind::Keyword {
        stack.push(CASE_PATTERN_PAREN);
        return true;
    }
    if is_unquoted_operator(token, ")") && token.kind == TokenKind::Keyword {
        if stack.last().copied() == Some(CASE_PATTERN_PAREN) {
            stack.pop();
        } else {
            // The clause-closing `)': leaves the pattern region (GNU clears
            // PST_CASEPAT here, parse.y:3788).
            stack.pop();
        }
        return true;
    }
    if token.kind == TokenKind::Keyword
        && token.value == "esac"
        && !matches!(index.checked_sub(1).and_then(|i| tokens.get(i)), Some(prev) if prev.value == "|")
    {
        // `esac' after `in'/terminator is recognized even in pattern state
        // (`case x in esac' empty case); pop the pattern sentinel and let
        // the caller's expect matching run for the "esac" below it.
        stack.pop();
        return false;
    }
    // Pattern text: words, `|' alternatives, and every reserved word stay
    // inert — no compound opener is pushed (GNU parse.y:3177-3178).
    true
}
/// GNU parse.y:879-880 select_command/for_command have TWO body forms —
/// `... do list done` and `... '{' list '}'`. Once the `do` of the do-form
/// has been read, the only legal closer is `done`; a `}` inside the body
/// closes the innermost open brace group (a nested group or a function
/// definition body), never the loop. The frame is transformed at `do` so
/// the LOOP_BODY_TERMINATOR `}` shortcut keeps applying only to the
/// brace-form production.
const LOOP_DO_TERMINATOR: &str = "done";

pub(in super::super) fn update_compound_boundary_stack(
    tokens: &[Token],
    index: usize,
    stack: &mut Vec<&'static str>,
) {
    // rubash#461: a fragment of an open `=~' RHS regexp word is one GNU
    // word's interior (PST_REGEXP, parse.y:3663 goto tokword) — it can
    // neither open a compound frame (`case' after the regex `|') nor
    // close one (`done' as regex data), so the whole boundary grammar is
    // inert for it.
    if tokens
        .get(index)
        .is_some_and(|token| token.regexp_rhs_fragment)
    {
        return;
    }

    // Case-pattern region first: keywords inside `in ... )' are pattern
    // text (GNU PST_CASEPAT), never compound openers (rubash#308:
    // `(while|break)' inside a function body opened a phantom loop that
    // swallowed the function's `}' and corrupted every enclosing scan).
    if case_pattern_state_step(tokens, index, stack) {
        return;
    }

    if let Some(expected) = stack.last().copied() {
        let expected_matches = if expected == "esac" {
            is_case_end_keyword(tokens, index)
        } else if expected == LOOP_BODY_TERMINATOR {
            is_keyword(tokens, index, "done")
                || is_boundary_keyword(tokens, index, "}")
                || folded_brace_group_closes_loop(tokens, index)
        } else if expected == LOOP_DO_TERMINATOR {
            is_keyword(tokens, index, "done")
        } else if expected == "}" {
            is_boundary_keyword(tokens, index, "}")
        } else {
            is_keyword(tokens, index, expected)
        };
        if expected_matches {
            stack.pop();
            // GNU parse.y for_command/select_command brace-form body: the
            // `'}' that closes the '{' list '}' body also ends the loop —
            // one token, one grammar role. A do-form loop sits on
            // LOOP_DO_TERMINATOR here, so this only fires for the
            // brace-form frame directly beneath a just-closed brace group.
            if expected == "}" && stack.last().copied() == Some(LOOP_BODY_TERMINATOR) {
                stack.pop();
            }
            return;
        }
    }

    // The case's own `in' (parse.y:3379/3396 sets PST_CASEPAT) and the
    // clause terminators that restart the pattern list enter the pattern
    // state regardless of command-boundary position: `in' follows the case
    // WORD, and `;;' follows the clause body's last command.
    if is_keyword(tokens, index, "in") && stack.last().copied() == Some("esac") {
        stack.push(CASE_PATTERN_MAY_OPEN);
        return;
    }
    if is_case_clause_terminator_token(&tokens[index]) && stack.last().copied() == Some("esac") {
        stack.push(CASE_PATTERN_MAY_OPEN);
        return;
    }

    if !command_boundary_keyword_allowed(tokens, index) {
        return;
    }

    if is_keyword(tokens, index, "if") {
        stack.push("fi");
    } else if matches!(
        tokens.get(index).map(|token| token.value.as_str()),
        Some("for" | "select" | "while" | "until")
    ) {
        stack.push(LOOP_BODY_TERMINATOR);
    } else if is_keyword(tokens, index, "case") {
        stack.push("esac");
    } else if is_keyword(tokens, index, "do") && stack.last().copied() == Some(LOOP_BODY_TERMINATOR)
    {
        // parse.y:882-884 `do newline_list list done`: with the `do` read,
        // `done` is the only terminator (see LOOP_DO_TERMINATOR).
        stack.pop();
        stack.push(LOOP_DO_TERMINATOR);
    } else if is_boundary_keyword(tokens, index, "{") || word_command_open_brace(tokens, index) {
        // A brace group opened inside any open keyword frame is its own
        // nesting level (parse.y:936 simple_command '{' list '}'): its '}'
        // must not serve as an enclosing loop's terminator or an outer
        // group's closer (rubash#314: a multi-line `g() { ... }` as a
        // direct statement of a loop body inside a function lost its
        // closing brace to the enclosing function's group scan).
        stack.push("}");
    }
}

/// Whether `tokens[index]` is a folded complete `{ ...; }' group that
/// terminates an open brace-form loop frame (LOOP_BODY_TERMINATOR). GNU
/// parse.y:879-884/936 `... '{' compound_list '}'` — a loop whose
/// brace-form body arrives as one folded keyword token is COMPLETE after
/// it, exactly like the unfolded `}' closer, so the body scan of an
/// ENCLOSING construct must not keep the loop frame open and steal the
/// next `}' (invocation3.sub: `for i in 1 2 3; { select var in a; { :; }
/// <<<a; }` — the select's folded `{ :; }' body left its frame open and
/// the for's `}' closed the select instead, failing the whole script).
/// A folded group followed by `do' is a loop CONDITION (`while { :; };
/// do :; done', parse.y:886 `while_command: WHILE compound_list DO ...`),
/// not the body — keep the frame so the do-form transform still applies.
fn folded_brace_group_closes_loop(tokens: &[Token], index: usize) -> bool {
    let Some(token) = tokens.get(index) else {
        return false;
    };
    if token.kind != TokenKind::Keyword
        || !token.value.starts_with('{')
        || !token.value.ends_with('}')
        || token.value.len() < 2
    {
        return false;
    }
    // `while { :; }; do' / `while { :; }\ndo' keep LOOP_BODY open: skip
    // separators (`;', newlines) and let the FIRST significant token
    // decide — `do' means the group was the loop's condition list.
    !tokens[index + 1..]
        .iter()
        .find(|next| next.kind != TokenKind::Semicolon)
        .is_some_and(|next| next.kind == TokenKind::Keyword && next.value == "do")
}

pub(in super::super) fn command_boundary_keyword_allowed(tokens: &[Token], index: usize) -> bool {
    let Some(previous) = index.checked_sub(1).and_then(|i| tokens.get(i)) else {
        return true;
    };

    if previous.kind == TokenKind::Keyword
        && ((previous.value.starts_with('{') && previous.value.ends_with('}'))
            // A folded `(( ... ))' arithmetic group is GNU's ARITH_CMD
            // token, which reserved_word_acceptable (parse.y:5899) also
            // accepts as the predecessor of a reserved word — `if (( x
            // == y )) then' / `while (( x )) do' carry no `;' terminator
            // (rubash#460; the unfolded `))' closer is handled by
            // compound_close_precedes below).
            || (previous.value.starts_with("((")
                && previous.value.ends_with("))")
                && previous.value.len() >= 4))
    {
        return true;
    }

    // GNU parse.y reads reserved words at any position where a command is
    // complete: separators, `)`/`}`-style closers, and the `]]`/`))` that
    // end `[[ ]]`/`(( ))` (cond.tests:230 `if [[ str ]] then [[ str ]] fi`
    // — no `;` before `then`). A `]]`/`))` that never closed a matching
    // opener is a plain word argument (`if echo ]] then` is a GNU syntax
    // error, not a boundary), so verify the pairing backward.
    matches!(
        previous.kind,
        TokenKind::Semicolon
            | TokenKind::HereDocBody
            | TokenKind::And
            | TokenKind::Or
            | TokenKind::Pipe
            | TokenKind::PipeErr
            | TokenKind::Background
    ) || (previous.kind == TokenKind::Keyword
        && matches!(
            previous.value.as_str(),
            "{" | "(" | ")" | "then" | "do" | "else" | "elif" | "fi" | "done" | "esac" | "}"
                // GNU parse.y:5899-5940 reserved_word_acceptable also
                // accepts BANG, TIME, TIMEOPT, TIMEIGN, IF, WHILE, UNTIL
                // and COPROC as the preceding token: a compound command
                // is a legal pipeline element after `!' (rubash#257
                // `if ...; then ! case x in ...) ;; esac; fi') and after
                // `time'/`if'/`while'/`until'/`coproc'. Without these the
                // if/loop body-boundary scanner never pushes the inner
                // compound and truncates the body at its own closer
                // (`esac' arrives "where `fi' was expected").
                | "!" | "time" | "if" | "while" | "until" | "coproc"
        ))
        || (previous.kind == TokenKind::Word
            && matches!(previous.raw.as_str(), ";;" | ";&" | ";;&"))
        // GNU parse.y:5906-5908 TIMEOPT/TIMEIGN: `-p' after `time' and
        // `--' after `time'/`time -p' also leave a command boundary.
        || time_option_precedes(tokens, index)
        // GNU parse.y:5934-5939: a WORD directly after `coproc' or
        // `function' (the NAME of `coproc NAME cmd' / `function f {')
        // is followed by an acceptable reserved word.
        || (previous.kind == TokenKind::Word
            && matches!(
                index.checked_sub(2).and_then(|i| tokens.get(i)).map(|t| {
                    (t.kind.clone(), t.value.clone())
                }),
                Some((TokenKind::Keyword, ref v)) if v == "coproc" || v == "function"
            ))
        || compound_close_precedes(tokens, index)
}

/// Whether the token at `index - 1` is a TIMEOPT/TIMEIGN option word —
/// `-p` right after the `time` keyword, or `--` after `time`/`time -p`
/// (GNU parse.y:3470-3479 tokenizes exactly these two spellings).
fn time_option_precedes(tokens: &[Token], index: usize) -> bool {
    let Some(previous) = index.checked_sub(1).and_then(|i| tokens.get(i)) else {
        return false;
    };
    if previous.kind != TokenKind::Word {
        return false;
    }
    let before_that = index
        .checked_sub(2)
        .and_then(|i| tokens.get(i))
        .map(|t| (t.kind.clone(), t.value.clone()));
    match previous.raw.as_str() {
        "-p" => {
            matches!(&before_that, Some((TokenKind::Keyword, v)) if v == "time")
        }
        "--" => match &before_that {
            Some((TokenKind::Keyword, v)) if v == "time" => true,
            Some((TokenKind::Word, w)) if w == "-p" => {
                matches!(
                    index.checked_sub(3).and_then(|i| tokens.get(i)).map(|t| {
                        (t.kind.clone(), t.value.clone())
                    }),
                    Some((TokenKind::Keyword, v)) if v == "time"
                )
            }
            _ => false,
        },
        _ => false,
    }
}

/// Whether the token at `index - 1` is a `]]` or `))` that actually
/// closed a matching `[[`/`((` opener (GNU: the closer ends the compound
/// command, so the next token sits at a command boundary). Scans backward
/// counting closer/opener balance on raw spelling so quoted `']]'` and
/// word-argument `]]` never count.
fn compound_close_precedes(tokens: &[Token], index: usize) -> bool {
    let Some(previous) = index.checked_sub(1).and_then(|i| tokens.get(i)) else {
        return false;
    };
    let (closer, opener) = match previous.raw.as_str() {
        "]]" => ("]]", "[["),
        "))" => ("))", "(("),
        _ => return false,
    };
    let mut depth = 0i32;
    for token in tokens[..index].iter().rev() {
        if token.raw == closer {
            depth += 1;
        } else if token.raw == opener {
            depth -= 1;
            if depth == 0 {
                return true;
            }
        }
    }
    false
}
