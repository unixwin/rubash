use crate::lexer::{Token, TokenKind};

pub(in super::super::super) fn command_boundary_keyword_allowed(
    tokens: &[Token],
    index: usize,
) -> bool {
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
