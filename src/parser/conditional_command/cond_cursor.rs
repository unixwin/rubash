use super::*;

/// The GNU yacc-level token for one collected argument. Shell metacharacters
/// are structural only when unquoted (raw == value); `!` negates even quoted
/// (parse.y:5115 checks the WORD's text). End-of-input presents as a virtual
/// `newline` then `EOF`: operand slots see `newline` (GNU probes for
/// `bash -c '[[ -n'` report `unexpected argument `newline'`), while
/// newline-skipping positions consume it and see `EOF`.
#[derive(Clone, PartialEq)]
pub(super) enum CondTok {
    Word,
    Bang,
    LParen,
    RParen,
    AndAnd,
    OrOr,
    End,
    Char(char),
    Newline,
    Eof,
}

pub(super) struct CondCursor<'a> {
    pub(super) args: &'a [CondArg],
    pub(super) index: usize,
    pub(super) closed: bool,
    /// Line of the input stream's EOF (one past its last newline).
    /// Computed only when a diagnostic needs it: it reads the whole input.
    /// parse_matched_pair scans the raw regex word to EOF, so GNU's
    /// follow-up diagnostic lands on the stream's EOF line, not on
    /// the last collected conditional argument (rubash#1290 residual).
    pub(super) stream_eof_line: &'a dyn Fn() -> usize,
    /// The arg index whose leading `\n' token was already consumed, so each
    /// physical newline surfaces exactly once (GNU read_token returns it as
    /// a token in operand slots).
    pub(super) newline_consumed_for: Option<usize>,
    /// The virtual `\n' GNU's reader reports at end-of-input before EOF.
    pub(super) virtual_newline_seen: bool,
    /// Whether the NEXT token sits at a term position — GNU's
    /// `reserved_word_acceptable(last_read_token)' restricted to the `[['
    /// token population (parse.y:5901-5945). read_token maps the word `!`
    /// to BANG only through CHECK_FOR_RESERVED_WORD (parse.y:3168-3181),
    /// so an unquoted `!` negates ONLY after a term opener (expression
    /// start, `(', `&&', `||', another `!', a newline); after a WORD or
    /// `<'/`>' it stays a WORD operand (`[[ $1 == -* || $1 == ! ]]`,
    /// bats-exec-test:67 — the RHS `!` is a literal pattern, not
    /// negation).
    pub(super) bang_term_position: bool,
}

impl<'a> CondCursor<'a> {
    /// Current lookahead: (kind, error line, offending arg index — None for
    /// the virtual newline/EOF/closer, anchor arg index). The anchor is the
    /// argument a virtual newline precedes (or args.len() at end), used to
    /// find the last real token for error_token_from_text.
    pub(super) fn peek(&self) -> (CondTok, usize, Option<usize>, usize) {
        if self.index < self.args.len() {
            let (value, raw, ws, line) = &self.args[self.index];
            if ws.contains('\n') && self.newline_consumed_for != Some(self.index) {
                return (
                    CondTok::Newline,
                    line.saturating_sub(ws.matches('\n').count()),
                    None,
                    self.index,
                );
            }
            let tok = match (value.as_str(), raw == value) {
                // `(_, false)` first: any quoted fragment is a WORD — GNU's
                // bang check (parse.y:5117) reads the parser's raw word
                // text, where a quoted `"!"` starts with `"` and is a term.
                (_, false) => CondTok::Word,
                ("!", _) if self.bang_term_position => CondTok::Bang,
                ("&&", true) => CondTok::AndAnd,
                ("||", true) => CondTok::OrOr,
                ("(", true) => CondTok::LParen,
                (")", true) => CondTok::RParen,
                ("]]", true) => CondTok::End,
                ("&", true) => CondTok::Char('&'),
                ("|", true) => CondTok::Char('|'),
                (";", true) => CondTok::Char(';'),
                ("<", true) => CondTok::Char('<'),
                (">", true) => CondTok::Char('>'),
                _ => CondTok::Word,
            };
            return (tok, *line, Some(self.index), self.index);
        }
        let last_line = self.args.last().map(|a| a.3).unwrap_or(1);
        if self.closed {
            (CondTok::End, last_line, None, self.args.len())
        } else if !self.virtual_newline_seen {
            (CondTok::Newline, last_line, None, self.args.len())
        } else {
            (CondTok::Eof, last_line + 1, None, self.args.len())
        }
    }

    /// Consume the lookahead token and return it. Newline/EOF/closer consume
    /// only their virtual state; real arguments advance the index.
    fn next(&mut self) -> (CondTok, usize, Option<usize>, usize) {
        let peeked = self.peek();
        // parse.y CHECK_FOR_RESERVED_WORD runs against last_read_token, so
        // the token just consumed decides whether a following `!' word is
        // eligible to become BANG: only the term openers (BANG itself, `(',
        // `&&', `||', and a newline — parse.y:5901-5945 lists all of them)
        // leave a term position; a WORD or `<'/`>' does not.
        self.bang_term_position = matches!(
            peeked.0,
            CondTok::Bang | CondTok::LParen | CondTok::AndAnd | CondTok::OrOr | CondTok::Newline
        );
        match peeked.0 {
            CondTok::Newline => {
                if self.index < self.args.len() {
                    self.newline_consumed_for = Some(self.index);
                } else {
                    self.virtual_newline_seen = true;
                }
            }
            _ if self.index < self.args.len() => self.index += 1,
            _ => {}
        }
        peeked
    }

    /// cond_skip_newlines (parse.y:5063): consume `\n' tokens and return the
    /// following token.
    fn skip_newlines(&mut self) -> (CondTok, usize, Option<usize>, usize) {
        loop {
            let peeked = self.next();
            if peeked.0 != CondTok::Newline {
                return peeked;
            }
        }
    }

    /// Look past newline tokens without consuming what follows them (the
    /// cond_token lookahead that cond_and/cond_or inspect).
    pub(super) fn peek_skip_newlines(&mut self) -> (CondTok, usize, Option<usize>, usize) {
        loop {
            let peeked = self.peek();
            if peeked.0 != CondTok::Newline {
                return peeked;
            }
            self.next();
        }
    }
}

fn etext(tok: &CondTok) -> &'static str {
    match tok {
        CondTok::End => "]]",
        CondTok::Newline => "newline",
        CondTok::Eof => "EOF",
        CondTok::AndAnd => "&&",
        CondTok::OrOr => "||",
        _ => "",
    }
}

/// rubash#1353: the IO_NUMBER error shape. When the primary word is an
/// unquoted digit run glued to `<'/`>' characters (`1<', `12>>'), GNU's
/// cond reader has lexed it as IO_NUMBER + redirection operator, and
/// cond_error (parse.y:5010-5013) reports `unexpected token `DIGITS' in
/// conditional command' with a near of the digits plus ONE operator
/// character. Returns None for every other primary shape.
fn io_number_cond_fail(args: &[CondArg], word_index: usize, line: usize) -> Option<CondFail> {
    let (value, raw, _, _) = &args[word_index];
    if raw != value {
        return None;
    }
    let digits_len = raw.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 || digits_len == raw.len() {
        return None;
    }
    let rest = &raw[digits_len..];
    if !rest.chars().all(|c| c == '<' || c == '>') {
        return None;
    }
    let digits = &raw[..digits_len];
    let op = rest.chars().next()?;
    Some(CondFail {
        messages: vec![(
            line,
            format!("unexpected token `{digits}' in conditional command"),
        )],
        offending: CondOffending::Fixed(format!("{digits}{op}"), word_index),
    })
}

/// cond_term (parse.y:5074-5247). `Err` carries the printed parser_error
/// messages and the offending token — equivalent to COND_RETURN_ERROR.
fn cond_term(cursor: &mut CondCursor) -> Result<(), CondFail> {
    let (tok, line, index, anchor) = cursor.skip_newlines();
    match tok {
        // `[[ ]]` — COND_END at term start is a silent COND_ERROR; cond_error
        // prints nothing and yyerror reports `syntax error near `]]''.
        CondTok::End => Err(CondFail {
            messages: Vec::new(),
            offending: CondOffending::End(index),
        }),
        CondTok::Eof => Err(CondFail {
            messages: vec![(
                line,
                "unexpected token `EOF' in conditional command".to_string(),
            )],
            offending: CondOffending::Eof,
        }),
        CondTok::LParen => {
            let paren_line = line;
            if let Err(mut inner) = cond_or(cursor) {
                // parse.y:5100-5109: an inner COND_ERROR makes the expected
                // `)' report the bare `expected `)'' form.
                inner
                    .messages
                    .push((paren_line, "expected `)'".to_string()));
                return Err(inner);
            }
            let (tok, _, index, anchor) = cursor.skip_newlines();
            if tok == CondTok::RParen {
                Ok(())
            } else {
                let text = cond_offending_text(cursor, &tok, index);
                Err(CondFail {
                    messages: vec![(
                        paren_line,
                        format!("unexpected token `{text}', expected `)'"),
                    )],
                    offending: CondOffending::of(&tok, index, anchor),
                })
            }
        }
        CondTok::Bang => cond_term(cursor),
        CondTok::Word => {
            let Some(word_index) = index else {
                return Ok(());
            };
            let word = cursor.args[word_index].0.clone();
            // GNU parse.y:5125 tests the parser's word text, which still
            // carries quote characters (quote removal is deferred to
            // expansion, subst.c dequote_string) — a quoted `"-a"` starts
            // with `"` and never matches a unary operator. Rubash strips
            // quote markers when collecting args, so gate the unary path on
            // the raw text being unquoted (rubash#129: `[[ "-a" =~ -a ]]`
            // mis-took the quoted LHS for unary `-a` and errored).
            let unquoted = cursor.args[word_index].1 == word;
            if is_conditional_unary_operator(&word) && word.len() == 2 && unquoted {
                let (tok, line, index, anchor) = cursor.next();
                if tok != CondTok::Word {
                    let text = cond_offending_text(cursor, &tok, index);
                    return Err(CondFail {
                        messages: vec![(
                            line,
                            format!("unexpected argument `{text}' to conditional unary operator"),
                        )],
                        offending: CondOffending::of(&tok, index, anchor),
                    });
                }
                return Ok(());
            }
            // Left argument of a binary operator, or the bare `-n` shortcut.
            let (tok, line, index, anchor) = cursor.next();
            let binop = match (&tok, index) {
                (CondTok::Word, Some(op_idx)) => {
                    // GNU parse.y:5156-5174: the binary-operator slot
                    // matches the parser's word TEXT — quote removal has
                    // not run (parse.y cond_term reads cond_token words),
                    // so a quoted `'=='` / `'<'` or an escaped `\==` /
                    // `\<` matches no operator and falls to the error
                    // branch (`unexpected token `\<', conditional binary
                    // operator expected`, rubash#360). The unescaped char
                    // operators arrive as Char tokens below.
                    let (op, raw) = (&cursor.args[op_idx].0, &cursor.args[op_idx].1);
                    raw == op && is_conditional_binary_operator(op)
                }
                (CondTok::Char('<') | CondTok::Char('>'), _) => true,
                _ => false,
            };
            if binop {
                // parse.y:5163-5174: only `=~` sets PST_REGEXP (==/!= set
                // PST_EXTPAT), and the parse.y:5443 `(`-folding arm is
                // PST_REGEXP-only — gate the unclosed-paren shape on it.
                let op_is_regex = match (&tok, index) {
                    (CondTok::Word, Some(op_idx)) => cursor.args[op_idx].0 == "=~",
                    _ => false,
                };
                let op_is_pattern = match (&tok, index) {
                    (CondTok::Word, Some(op_idx)) => {
                        matches!(cursor.args[op_idx].0.as_str(), "==" | "!=" | "=")
                    }
                    _ => false,
                };
                let (tok, line, index, anchor) = cursor.next();
                // parse.y:5443-5460 read_token_word under PST_REGEXP: an
                // unquoted `(' in the regex word opens parse_matched_pair
                // (`(',`)') which scans to EOF — its own EOF report names `)'
                // at the `(' line (start_lineno, parse.y:3901-3912) and sets
                // PST_NOERROR, so the cond parser's "unexpected argument to
                // conditional binary operator" (parse.y:5223-5227, at the EOF
                // line) is the LAST diagnostic and yyerror's
                // report_syntax_error tail is suppressed (parse.y:6724-6726).
                // `[[ a =~ (b ]]` prints exactly two lines and no
                // offending-line echo (#551 C4, 2026-10-12 WSL GNU 5.3.0
                // probes n6 / `[[ x =~ (unclosed`).
                if op_is_regex && tok == CondTok::Word {
                    let Some(rhs_idx) = index else {
                        return Ok(());
                    };
                    let (value, raw, _, arg_line) = &cursor.args[rhs_idx];
                    // An unquoted first fragment makes raw == value and the
                    // cooked word is the scan text. When the merge swallowed
                    // following lines into the RHS (the unclosed scan's own
                    // doing), later fragments carry quoting, so raw != value
                    // — but parse_matched_pair scans the RAW stream, where
                    // those quote characters are just data inside the pair
                    // (parse.y:3901-3912); scan the raw form then
                    // (rubash#1290 residual: file-mode probes printed the
                    // generic `]]' EOF shape instead).
                    let paren_line = if raw == value {
                        unclosed_regex_paren_line(value, *arg_line)
                    } else {
                        unclosed_regex_paren_line_in_raw(raw, *arg_line)
                    };
                    if let Some(paren_line) = paren_line {
                        let eof_line = (cursor.stream_eof_line)();
                        return Err(CondFail {
                            messages: vec![
                                (
                                    paren_line,
                                    "unexpected EOF while looking for matching `)'".to_string(),
                                ),
                                (
                                    eof_line,
                                    "unexpected argument to conditional binary operator"
                                        .to_string(),
                                ),
                            ],
                            offending: CondOffending::BareEof,
                        });
                    }
                }
                // parse.y:5466-5489 read_token_word under PST_EXTPAT:
                // the pattern word is read with the extglob group
                // machinery armed, so a PATTERN_CHAR tail's group goes
                // to parse_matched_pair and its EOF is the same pair of
                // reports as the PST_REGEXP arm above (the pair EOF at
                // the group's line, then the dangling-operator report
                // at the EOF line, PST_NOERROR suppressing the tail) —
                // rubash#3229: `[[ ab == @(ab ]]` printed the generic
                // `]]' EOF shape instead.
                if op_is_pattern && tok == CondTok::Word {
                    let Some(rhs_idx) = index else {
                        return Ok(());
                    };
                    let (value, raw, _, arg_line) = &cursor.args[rhs_idx];
                    let group_line = if raw == value {
                        unclosed_pattern_group_line(value, *arg_line)
                    } else {
                        unclosed_pattern_group_line_in_raw(raw, *arg_line)
                    };
                    if let Some(group_line) = group_line {
                        let eof_line = (cursor.stream_eof_line)();
                        return Err(CondFail {
                            messages: vec![
                                (
                                    group_line,
                                    "unexpected EOF while looking for matching `)'".to_string(),
                                ),
                                (
                                    eof_line,
                                    "unexpected argument to conditional binary operator"
                                        .to_string(),
                                ),
                            ],
                            offending: CondOffending::BareEof,
                        });
                    }
                }
                if tok != CondTok::Word {
                    let text = cond_offending_text(cursor, &tok, index);
                    return Err(CondFail {
                        messages: vec![(
                            line,
                            format!("unexpected argument `{text}' to conditional binary operator"),
                        )],
                        offending: CondOffending::of(&tok, index, anchor),
                    });
                }
                return Ok(());
            }
            match tok {
                // `[[ x ]]` / `[[ x && .. ]]` — the `-n` shortcut keeps the
                // lookahead token for the caller (parse.y:5178-5187).
                CondTok::End | CondTok::AndAnd | CondTok::OrOr | CondTok::RParen => {
                    if let Some(i) = index {
                        cursor.index = i;
                    }
                    Ok(())
                }
                _ => {
                    // rubash#1353: a primary word of the form DIGITS+</>
                    // (`1<', `12>') is GNU's IO_NUMBER token — the cond
                    // reader lexes digit runs before a redirection
                    // operator as IO_NUMBER, which is illegal at term
                    // position, and cond_error reports the DIGITS with
                    // the `in conditional command' wording and a near of
                    // digits + the single operator character (`1<').
                    if let Some(fail) = io_number_cond_fail(cursor.args, word_index, line) {
                        return Err(fail);
                    }
                    let text = cond_offending_text(cursor, &tok, index);
                    // rubash#1353: an offending fragment LED by a single
                    // `&' or `|' names just that character in GNU's
                    // report (`unexpected token `&'' for `&3]]'), not the
                    // whole glued fragment.
                    let text = match text.chars().next() {
                        Some(c @ ('&' | '|')) if text != "&&" && text != "||" => c.to_string(),
                        _ => text,
                    };
                    Err(CondFail {
                        messages: vec![(
                            line,
                            format!(
                                "unexpected token `{text}', conditional binary operator expected"
                            ),
                        )],
                        offending: CondOffending::of(&tok, index, anchor),
                    })
                }
            }
        }
        _ => {
            let text = cond_offending_text(cursor, &tok, index);
            Err(CondFail {
                messages: vec![(
                    line,
                    format!("unexpected token `{text}' in conditional command"),
                )],
                offending: CondOffending::of(&tok, index, anchor),
            })
        }
    }
}

fn cond_and(cursor: &mut CondCursor) -> Result<(), CondFail> {
    cond_term(cursor)?;
    // parse.y:5052: cond_term leaves the next token in cond_token; only a
    // `&&` consumes it and starts another term.
    if cursor.peek_skip_newlines().0 == CondTok::AndAnd {
        cursor.next();
        return cond_and(cursor);
    }
    Ok(())
}

pub(super) fn cond_or(cursor: &mut CondCursor) -> Result<(), CondFail> {
    cond_and(cursor)?;
    if cursor.peek_skip_newlines().0 == CondTok::OrOr {
        cursor.next();
        return cond_or(cursor);
    }
    Ok(())
}

/// error_token_from_token text for the diagnostic: real arguments render as
/// their text; virtual/newline/EOF and the `]]` closer use GNU's alist names.
pub(super) fn cond_offending_text(
    cursor: &CondCursor,
    tok: &CondTok,
    index: Option<usize>,
) -> String {
    if let Some(i) = index {
        // GNU error_token_from_token prints the word's raw text — quote
        // characters and escapes are still attached (`\<', `'=='`), so the
        // operator-slot rejection names the exact source form.
        return cursor.args[i].1.clone();
    }
    match tok {
        CondTok::Char(c) => c.to_string(),
        other => etext(other).to_string(),
    }
}

/// The offending-line echo for `[[` conditional syntax errors.
///
/// GNU parse.y:6814-6826 `print_offending_line` echoes the ENTIRE physical
/// `shell_input_line' of the error's line number — trailing newlines
/// stripped, everything else verbatim. That line regularly contains text
/// OUTSIDE the conditional's own token slice: a function-definition body is
/// re-parsed from a re-lexed slice (`c12() { [[ ((zz)) == zz ]] ...; }'
/// echoes with the `c12() { ' prefix and closing `}'), an inline section
/// (`while false; do [[ ... ]]; done') echoes with the loop head and
/// `done'. Token-slice reconstruction cannot see that text, so when the
/// parse carries the original source (ParseLoopOptions::diagnostic_text /
/// source_text), the echo is the verbatim physical line from it; the token
/// walk below remains the fallback for synthesized inputs (eval bodies,
/// alias-spliced groups without text).
pub(super) fn conditional_offending_line(
    tokens: &[Token],
    start: usize,
    end: usize,
    echo_line: Option<usize>,
    diagnostic_text: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> Option<String> {
    let line = echo_line.or_else(|| tokens.get(start).map(|token| token.position))?;
    if let Some(text) = diagnostic_text {
        if let Some(source) = line
            .checked_sub(source_line_offset)
            .and_then(|in_text| super::parse_loop::source_line_by_number(text, in_text))
        {
            return Some(source);
        }
    }
    conditional_error_source(tokens, start, end, echo_line)
}

/// Echo the input line containing the offending token for `syntax error
/// near` reports (print_offending_line, parse.y:6814): GNU echoes that one
/// input line verbatim; reconstruct it from the tokens sharing its line,
/// dropping `\n' separator pseudo-tokens (their raw is `;', not source text).
fn conditional_error_source(
    tokens: &[Token],
    start: usize,
    _end: usize,
    echo_line: Option<usize>,
) -> Option<String> {
    let line = echo_line.or_else(|| tokens.get(start).map(|token| token.position))?;
    let mut source = String::new();
    let mut began = false;
    // GNU print_offending_line (parse.y:6814) echoes the WHOLE input line
    // of the offending token — including text after `]]' when the
    // conditional is followed on the same line (`[[ x \< y ]] || echo no'
    // echoes the full line), so the walk must not stop at the closer.
    for token in tokens {
        if token.position != line {
            if began {
                break;
            }
            continue;
        }
        if token.line_break {
            continue;
        }
        began = true;
        source.push_str(&token.leading_ws);
        source.push_str(&token.raw);
    }
    (!source.is_empty()).then_some(source)
}
