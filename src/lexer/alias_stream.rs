//! GNU parse.y alias expansion ported to the input-text layer.
//!
//! GNU expands aliases while reading tokens: `alias_expand_token`
//! (parse.y:3249 / y.tab.c:5620) pushes the replacement text back onto the
//! parser input through `push_string` (parse.y:2055 / y.tab.c:4433), so the
//! alias value and the remaining source share one character stream. An
//! unclosed quote inside the alias value continues into the following
//! input (alias4.sub: `alias foo="echo 'Error:"` + `foo bar'` prints
//! `Error: bar`, and `foo x` is an unexpected-EOF syntax error), and
//! alias-introduced `;`, newlines, or redirections are real syntax.
//!
//! Word-level expansion after parsing cannot reproduce any of that — the
//! tokenizer has already consumed the unclosed quote before the executor
//! sees a word list. The script driver therefore expands each command
//! group's text before the tokenizer's quote-balance decisions, using the
//! alias table live at that moment — the same instant GNU sees it.

/// Alias lookup: name -> (replacement text, expand_next). `expand_next` is
/// alias.c's AL_EXPANDNEXT (value ends in blank → the next token is also
/// alias-expanded; parse.y:2098 sets PST_ALEXPNEXT when the pushed string
/// pops).
pub(crate) type AliasLookup<'a> = dyn Fn(&str) -> Option<(String, bool)> + 'a;

/// Last-token kinds needed by GNU's command-position predicates:
/// `command_token_position` (parse.y:3157), `assignment_acceptable`
/// (parse.y:3164), `reserved_word_acceptable` (y.tab.c:8258), and the
/// special-case token rules (y.tab.c:5725 special_case_tokens).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tok {
    Start,
    Newline,
    Semi,
    SemiSemi,
    SemiAnd,
    SemiSemiAnd,
    And,
    AndAnd,
    OrOr,
    Pipe,
    BarAnd,
    LParen,
    RParen,
    LBrace,
    RBrace,
    Bang,
    Word,
    Assign,
    RedirOp,
    RedirTarget,
    If,
    Then,
    Elif,
    Else,
    Fi,
    While,
    Until,
    Do,
    Done,
    For,
    Select,
    Case,
    In,
    Esac,
    Function,
    Time,
    TimeOpt,
    TimeIgn,
    Coproc,
    CondStart,
    CondEnd,
    ArithCmd,
}

/// y.tab.c:8258 reserved_word_acceptable — last tokens that allow the next
/// word to be a reserved word (and, through command_token_position, an
/// alias candidate). `case`, `for`, `select`, `in`, `function`, and `[[`
/// are deliberately absent: the word following them is an operand, not a
/// command.
fn reserved_ok(t: Tok) -> bool {
    matches!(
        t,
        Tok::Start
            | Tok::Newline
            | Tok::Semi
            | Tok::SemiSemi
            | Tok::SemiAnd
            | Tok::SemiSemiAnd
            | Tok::LParen
            | Tok::RParen
            | Tok::Pipe
            | Tok::And
            | Tok::LBrace
            | Tok::RBrace
            | Tok::AndAnd
            | Tok::ArithCmd
            | Tok::Bang
            | Tok::BarAnd
            | Tok::CondEnd
            | Tok::Do
            | Tok::Done
            | Tok::Elif
            | Tok::Else
            | Tok::Esac
            | Tok::Fi
            | Tok::If
            | Tok::OrOr
            | Tok::Then
            | Tok::Time
            | Tok::TimeOpt
            | Tok::TimeIgn
            | Tok::Coproc
            | Tok::Until
            | Tok::While
    )
}

/// parse.y:3157 command_token_position: the next word may be a command
/// name (alias candidate). ASSIGNMENT_WORD, a non-redirection token inside
/// a redirection list, and anything reserved_word_acceptable — except the
/// case-pattern separators `;;` `;&` `;;&`, which introduce a pattern.
fn command_pos(last: Tok, last2: Tok) -> bool {
    if last == Tok::Assign || last == Tok::RedirTarget {
        return true;
    }
    // y.tab.c:8301: `coproc NAME cmd` — a WORD right after COPROC leaves
    // the following word in command position too.
    if last == Tok::Word && last2 == Tok::Coproc {
        return true;
    }
    !matches!(last, Tok::SemiSemi | Tok::SemiAnd | Tok::SemiSemiAnd) && reserved_ok(last)
}

/// CHECK_FOR_RESERVED_WORD (parse.y:3168-3199, from read_token_word):
/// `word` is the grammar keyword when it is unquoted, the previous token
/// allows a reserved word (reserved_word_acceptable, parse.y:5899), and
/// the case-pattern state does not suppress it (every reserved word but a
/// pattern-position `esac'; Posix grammar rule 4 after `|'/`(',
/// y.tab.c:5536-5545). Applies the macro's parser-state side effects
/// (expecting_in_command, esacs_needed_count, PST_CASEPAT clear,
/// open_brace_count, PST_CONDEXPR) and returns the token; None leaves the
/// word a plain word. Shared by the posix PRE-alias check and the default
/// POST-alias check (parse.y:5751-5769, rubash#414).
fn check_reserved_word(
    word: &str,
    quoted: bool,
    last: Tok,
    casepat: &mut bool,
    case_needed: &mut usize,
    expect_in: &mut usize,
    expect_in_cmd: &mut Tok,
    open_brace: &mut usize,
    cond: &mut usize,
) -> Option<Tok> {
    let esac_suppressed = *casepat && matches!(last, Tok::Pipe | Tok::LParen);
    if quoted || !reserved_ok(last) || (*casepat && word != "esac") || esac_suppressed {
        return None;
    }
    let tok = match word {
        "if" => Some(Tok::If),
        "then" => Some(Tok::Then),
        "elif" => Some(Tok::Elif),
        "else" => Some(Tok::Else),
        "fi" => Some(Tok::Fi),
        "while" => Some(Tok::While),
        "until" => Some(Tok::Until),
        "do" => Some(Tok::Do),
        "done" => Some(Tok::Done),
        "for" => Some(Tok::For),
        "select" => Some(Tok::Select),
        "case" => Some(Tok::Case),
        "esac" => Some(Tok::Esac),
        "function" => Some(Tok::Function),
        "coproc" => Some(Tok::Coproc),
        "time" => Some(Tok::Time),
        "!" => Some(Tok::Bang),
        "{" => Some(Tok::LBrace),
        "}" if *open_brace > 0 => Some(Tok::RBrace),
        "[[" => Some(Tok::CondStart),
        // `]]' is NOT here: parse.y:3481-3484 intercepts it in
        // special_case_tokens before this function (and before alias
        // expansion) on PST_CONDEXPR alone; see the intercept in
        // expand_aliases_in_source.
        _ => None,
    }?;
    match tok {
        Tok::Case | Tok::For | Tok::Select => {
            *expect_in_cmd = tok;
            *expect_in += 1;
        }
        Tok::Esac => {
            *case_needed = case_needed.saturating_sub(1);
            *casepat = false;
        }
        Tok::LBrace => *open_brace += 1,
        Tok::RBrace => *open_brace = open_brace.saturating_sub(1),
        Tok::CondStart => *cond += 1,
        _ => {}
    }
    Some(tok)
}

/// One pushed expansion being consumed: GNU's pushed_string_list entry.
/// `end` is the buffer index where the pushed text ends; when the scan
/// position reaches it the alias leaves AL_BEINGEXPANDED and, when the
/// alias value ended in a blank, PST_ALEXPNEXT is set (parse.y:2098-2107).
#[derive(Clone)]
struct Boundary {
    end: usize,
    expander: String,
    expand_next: bool,
}

/// Expand every alias that GNU's reader would expand while scanning
/// `source`, given the alias table in `lookup`. Returns the rewritten
/// source; everything outside the replaced words is byte-identical.
///
/// `posix` is `posixly_correct`: it selects the reserved-word/alias ORDER
/// of read_token_word's tail (parse.y:5751-5769) — posix checks reserved
/// words BEFORE alias expansion (a reserved word at an acceptable position
/// is the keyword and never alias text), default mode expands the alias
/// first and checks reserved words after (rubash#414).
pub(crate) fn expand_aliases_in_source(
    source: &str,
    lookup: &AliasLookup<'_>,
    posix: bool,
) -> String {
    expand_aliases_in_source_marked(source, lookup, posix).0
}

/// `expand_aliases_in_source` plus the byte offsets of every `\n` the
/// expansion itself introduced (second element of the pair, ascending).
/// GNU's line_number only advances when yy_readline_get fetches a REAL
/// input line (parse.y:2504); pushed alias text is consumed by
/// shell_getc without the bump — those newlines are line separators to
/// the parser but not line advances for diagnostics. The lexer skips
/// them when stamping tokens. Newlines the `$(`/`${ ' body pre-pass
/// (`expand_comsub_alias_bodies_marked`) introduces are tracked both in
/// the outer mark set and per comsub body (`expand_aliases_in_source_marked_with_comsubs`,
/// rubash#3838).
pub(crate) fn expand_aliases_in_source_marked(
    source: &str,
    lookup: &AliasLookup<'_>,
    posix: bool,
) -> (String, Vec<usize>) {
    let (expanded, marks, _) = expand_aliases_in_source_marked_with_comsubs(source, lookup, posix);
    (expanded, marks)
}

/// `expand_aliases_in_source_marked` plus `(body, byte_marks)` pairs
/// for every `$(...)` / `${ ... }` / `${| ... }` body whose pre-pass
/// alias expansion introduced newlines (rubash#3838).
pub(crate) fn expand_aliases_in_source_marked_with_comsubs(
    source: &str,
    lookup: &AliasLookup<'_>,
    posix: bool,
) -> (String, Vec<usize>, Vec<(String, Vec<usize>)>) {
    let (source, mut expansion_newlines, comsub_records) =
        expand_comsub_alias_bodies_marked(source, lookup, posix);
    let source = source.as_str();
    let mut buf: Vec<char> = source.chars().collect();
    let mut pos = 0usize;
    // Live parse-time extglob gate (shopt.def:640 `extglob_flag' ->
    // reset_parser parse.y:3502 `extended_glob'). Sampled once per pass:
    // the grouped driver runs the pre-pass per command group, after the
    // previous groups' `shopt' calls have executed — the same instant
    // GNU's reader would see the flag.
    let extglob = super::parse_extended_glob();
    // AL_BEINGEXPANDED stack (parse.y:3259) — an alias does not expand
    // while its own pushed text is still being consumed.
    let mut expanding: Vec<String> = Vec::new();
    // Pending pushed-text boundaries, innermost last (LIFO like GNU's
    // pushed_string_list).
    let mut bounds: Vec<Boundary> = Vec::new();
    let mut alexpnext = false; // PST_ALEXPNEXT
    let mut last = Tok::Start;
    let mut last2 = Tok::Start;
    let mut casepat = false; // PST_CASEPAT
    let mut case_needed = 0usize; // esacs_needed_count
    let mut expect_in = 0usize; // expecting_in_token
    let mut expect_in_cmd = Tok::Start; // expecting_in_command
    let mut cond = 0usize; // inside [[ ]]
    let mut open_brace = 0usize; // open_brace_count for `}` recognition
                                 // Heredoc state: `<<`/<<- record their delimiter word; after the next
                                 // newline the body lines are raw data — GNU reads them with
                                 // here_document_to_fd, outside the token stream, so no alias expansion
                                 // ever applies inside a heredoc body.
    let mut expect_heredoc: Option<bool> = None; // strip_tabs for <<-
    let mut pending_heredocs: Vec<(String, bool)> = Vec::new();
    // >0 while scanning the element words of a compound array assignment
    // `NAME=( w1 w2 ... )` (the value is the nesting depth of raw `(`).
    // parse.y:5652-5673 read_token_word consumes the whole `( ... )` into
    // the SAME word via parse_compound_assignment (parse.y:7104), which
    // reads the element words with `last_read_token = WORD` — "so it means
    // we won't be in a command position and so alias expansion won't
    // happen" (parse.y:7113-7117). Element words are alias candidates only
    // through PST_ALEXPNEXT (parse.y:3254) and are never reserved words.
    // Newlines are plain whitespace here (parse.y:7142); operator
    // characters are a syntax error GNU raises after the alias pass, so
    // they pass through unrewritten.
    let mut compassign = 0usize;

    macro_rules! emit {
        ($tok:expr) => {{
            last2 = last;
            last = $tok;
            alexpnext = false;
        }};
    }

    while pos < buf.len() {
        // shell_getc boundary pops (parse.y:2081 pop_string).
        while bounds.last().is_some_and(|b| pos >= b.end) {
            let Some(b) = bounds.pop() else {
                break;
            };
            expanding.retain(|name| name != &b.expander);
            if b.expand_next {
                alexpnext = true;
            }
        }
        if pos >= buf.len() {
            break;
        }
        let c = buf[pos];
        if compassign > 0 {
            // Inside `NAME=( ... )` — parse.y:7104 parse_compound_assignment
            // reads element words with last_read_token = WORD: no command
            // position, so no alias candidates and no reserved words; only
            // PST_ALEXPNEXT (parse.y:3254) can still expand an element.
            match c {
                ' ' | '\t' | '\n' | ';' | '&' | '|' | '<' | '>' => pos += 1,
                '#' => {
                    // Comments are skipped by the reader, never token input.
                    while pos < buf.len() && buf[pos] != '\n' {
                        pos += 1;
                    }
                }
                '(' => {
                    // A raw nested `(` is a syntax error GNU raises after
                    // the alias pass; depth-count through it so the real
                    // closer still lands.
                    compassign += 1;
                    pos += 1;
                }
                ')' => {
                    compassign -= 1;
                    pos += 1;
                    if compassign == 0 {
                        // The whole `NAME=( ... )` is one ASSIGNMENT_WORD
                        // (parse.y:5652-5673, `goto next_character`), so a
                        // word glued to the closer (`A=(1)B`) continues the
                        // same token and is never an alias candidate.
                        let (cont, _) = scan_word(&buf, pos, extglob);
                        pos = cont;
                        emit!(Tok::Assign);
                    }
                }
                _ => {
                    let ws = pos;
                    let (end, quoted) = scan_word(&buf, pos, extglob);
                    pos = end;
                    let word: String = buf[ws..end].iter().collect();
                    if alexpnext && !quoted && !expanding.iter().any(|name| name == &word) {
                        if let Some((value, expand_next)) = lookup(&word) {
                            splice_alias_value(
                                &mut buf,
                                &mut bounds,
                                &mut expanding,
                                &mut expansion_newlines,
                                ws,
                                end,
                                &word,
                                &value,
                                expand_next,
                                false,
                            );
                            pos = ws;
                            continue;
                        }
                    }
                    // parse.y:5766: an eligible token with no expansion
                    // clears PST_ALEXPNEXT; every element word is a plain
                    // WORD for the token stream.
                    emit!(Tok::Word);
                }
            }
            continue;
        }
        match c {
            ' ' | '\t' => pos += 1,
            '\n' => {
                emit!(Tok::Newline);
                pos += 1;
                // After the line carrying a `<<` operator ends, consume the
                // heredoc body lines verbatim until each delimiter
                // (parse.y here_document_to_fd): body text is never token
                // input, so it must not be scanned for aliases.
                while let Some((delimiter, strip_tabs)) = pending_heredocs.first().cloned() {
                    let line_start = pos;
                    let mut line_end = pos;
                    while line_end < buf.len() && buf[line_end] != '\n' {
                        line_end += 1;
                    }
                    let line: String = buf[line_start..line_end].iter().collect();
                    let candidate = if strip_tabs {
                        line.trim_start_matches('\t')
                    } else {
                        line.as_str()
                    };
                    pos = (line_end + 1).min(buf.len());
                    if candidate == delimiter {
                        pending_heredocs.remove(0);
                    }
                    if line_end >= buf.len() {
                        pending_heredocs.clear();
                        break;
                    }
                }
            }
            '#' => {
                // PST_COMMENT: to end of line (the newline itself emits a
                // token on the next iteration).
                while pos < buf.len() && buf[pos] != '\n' {
                    pos += 1;
                }
            }
            ';' => {
                if pos + 1 < buf.len() && buf[pos + 1] == ';' {
                    if pos + 2 < buf.len() && buf[pos + 2] == '&' {
                        emit!(Tok::SemiSemiAnd);
                        casepat = true; // y.tab.c:6118
                        pos += 3;
                    } else {
                        emit!(Tok::SemiSemi);
                        casepat = true; // y.tab.c:6069
                        pos += 2;
                    }
                } else if pos + 1 < buf.len() && buf[pos + 1] == '&' {
                    emit!(Tok::SemiAnd);
                    casepat = true; // y.tab.c:6118
                    pos += 2;
                } else {
                    emit!(Tok::Semi);
                    pos += 1;
                }
            }
            '&' => {
                if pos + 1 < buf.len() && buf[pos + 1] == '&' {
                    emit!(Tok::AndAnd);
                    pos += 2;
                } else if pos + 1 < buf.len() && buf[pos + 1] == '>' {
                    emit!(Tok::RedirOp);
                    pos += if pos + 2 < buf.len() && buf[pos + 2] == '>' {
                        3
                    } else {
                        2
                    };
                } else {
                    emit!(Tok::And);
                    pos += 1;
                }
            }
            '|' => {
                if pos + 1 < buf.len() && buf[pos + 1] == '|' {
                    emit!(Tok::OrOr);
                    pos += 2;
                } else if pos + 1 < buf.len() && buf[pos + 1] == '&' {
                    emit!(Tok::BarAnd);
                    pos += 2;
                } else {
                    emit!(Tok::Pipe);
                    pos += 1;
                }
            }
            '(' => {
                // parse_dparen (y.tab.c:7218): `((` is an arithmetic command
                // when a matching `))` exists, else a nested subshell.
                if pos + 1 < buf.len() && buf[pos + 1] == '(' {
                    if let Some(end) = match_dparen(&buf, pos) {
                        emit!(Tok::ArithCmd);
                        pos = end;
                    } else {
                        emit!(Tok::LParen);
                        pos += 1;
                    }
                } else {
                    emit!(Tok::LParen);
                    pos += 1;
                }
            }
            ')' => {
                if casepat {
                    casepat = false; // y.tab.c:6146
                }
                emit!(Tok::RParen);
                pos += 1;
            }
            '<' | '>' => {
                // `<<` / `<<-` declare a heredoc whose next word is the
                // delimiter; `<<<` is a herestring (no body to skip).
                if c == '<' && buf.get(pos + 1) == Some(&'<') && buf.get(pos + 2) != Some(&'<') {
                    expect_heredoc = Some(buf.get(pos + 2) == Some(&'-'));
                }
                emit!(Tok::RedirOp);
                pos += redir_op_len(&buf, pos);
            }
            _ => {
                // Word token: quoted regions and substitutions stay opaque.
                let ws = pos;
                let (end, quoted) = scan_word(&buf, pos, extglob);
                pos = end;
                let word: String = buf[ws..end].iter().collect();

                // `NAME=` immediately followed by `(` opens a compound array
                // assignment (parse.y:5652-5673 read_token_word): the whole
                // `( ... )` is consumed into this one word by
                // parse_compound_assignment (parse.y:7104), whose element
                // words are read with last_read_token = WORD — outside
                // command position, so "alias expansion won't happen"
                // (parse.y:7113-7117). Not after a redirection operator:
                // there the word is the target/delimiter and GNU never
                // starts a compound assignment (it is a syntax error).
                if compassign == 0
                    && last != Tok::RedirOp
                    && buf.get(pos) == Some(&'(')
                    && word.ends_with('=')
                    && is_assignment_syntax(&word)
                {
                    compassign = 1;
                    pos += 1;
                    last2 = Tok::Word;
                    last = Tok::Word;
                    continue;
                }

                // A word right after a redirection operator is its target
                // (file, fd, or heredoc delimiter): not command position,
                // but PST_ALEXPNEXT still expands it (alias `c='< '` makes
                // `a2 foo c file` read `file` as the expanded target,
                // alias7.sub). A `<<`/`<<-` target also declares the body
                // delimiter, dequoted for the line comparison.
                if last == Tok::RedirOp && !alexpnext {
                    if let Some(strip_tabs) = expect_heredoc.take() {
                        pending_heredocs.push((dequote_heredoc_delimiter(&word), strip_tabs));
                    }
                    emit!(Tok::RedirTarget);
                    continue;
                }

                // y.tab.c:8085: an all-digit word before < or > is the fd
                // of a redirection, as is the {varname} form — but only
                // when they share one input read: a digit word ending at a
                // pushed-alias boundary does not merge with a < or > in the
                // outer text (`alias foo='echo 0'` + `foo>&2` prints `0` to
                // stderr; GNU read the `0` as an argument, not fd 0).
                if (word.chars().all(|d| d.is_ascii_digit()) && !word.is_empty()
                    || is_var_redir_name(&word))
                    && pos < buf.len()
                    && (buf[pos] == '<' || buf[pos] == '>')
                    && !bounds.iter().any(|b| b.end == end)
                {
                    emit!(Tok::RedirOp);
                    pos += redir_op_len(&buf, pos);
                    continue;
                }

                // special_case_tokens (parse.y:3481-3484): `]]' returns
                // COND_END while a conditional is being parsed
                // (PST_CONDEXPR), with NO last-token condition — the cond
                // reader freezes last_read_token at COND_START, so the
                // normal reserved-word gate could never fire for the
                // everyday `[[ a == b ]]` shape. special_case_tokens runs
                // BEFORE alias expansion (parse.y:5743-5750), so `]]' is
                // never alias text even after `(' `)' `&&' `||' where the
                // frozen-token rule alone would leave it eligible.
                if cond > 0 && word == "]]" {
                    cond = cond.saturating_sub(1);
                    emit!(Tok::CondEnd);
                    continue;
                }

                // special_case_tokens (y.tab.c:5725) run BEFORE alias
                // expansion: `in`, `do`, and `esac` in their grammar slots
                // can never be alias text.
                if word == "in"
                    && ((last == Tok::Word && matches!(last2, Tok::For | Tok::Case | Tok::Select))
                        || (expect_in > 0 && matches!(last, Tok::Word | Tok::Newline)))
                {
                    if expect_in_cmd == Tok::Case {
                        casepat = true; // y.tab.c:5736
                        case_needed += 1;
                    }
                    expect_in = expect_in.saturating_sub(1);
                    expect_in_cmd = Tok::Start;
                    emit!(Tok::In);
                    continue;
                }
                if word == "do" && last == Tok::Word && matches!(last2, Tok::For | Tok::Select) {
                    expect_in = expect_in.saturating_sub(1);
                    expect_in_cmd = Tok::Start;
                    emit!(Tok::Do);
                    continue;
                }
                if word == "esac" && case_needed > 0 && last == Tok::In {
                    case_needed -= 1;
                    casepat = false;
                    emit!(Tok::Esac);
                    continue;
                }
                // `time` is a reserved word only immediately after
                // ; \n || && & (y.tab.c:5695 comment + TIMEOPT/TIMEIGN).
                if word == "-p" && last == Tok::Time {
                    emit!(Tok::TimeOpt);
                    continue;
                }
                if word == "--" && matches!(last, Tok::Time | Tok::TimeOpt) {
                    emit!(Tok::TimeIgn);
                    continue;
                }

                // parse.y:5751-5755 (read_token_word): "Posix.2 does not
                // allow reserved words to be aliased, so check for all of
                // them ... before expanding the current token as an alias."
                // In posix mode a reserved word at an acceptable position
                // returns as the keyword and alias expansion never sees it
                // (rubash#414: `alias for=echo` + `al for foo in v` under
                // -o posix keeps the loop keyword, unlike default mode).
                if posix {
                    if let Some(tok) = check_reserved_word(
                        &word,
                        quoted,
                        last,
                        &mut casepat,
                        &mut case_needed,
                        &mut expect_in,
                        &mut expect_in_cmd,
                        &mut open_brace,
                        &mut cond,
                    ) {
                        emit!(tok);
                        continue;
                    }
                }

                // alias_expand_token (parse.y:3249): unquoted word in a
                // command position (PST_ALEXPNEXT or
                // assignment_acceptable) with a live alias that is not
                // currently being expanded. Inside `[[ ]]` (cond > 0) NO
                // word is command-position eligible: the cond interior is
                // read by parse_cond_command's recursive descent
                // (parse.y:3586-3604 read_token cond branch → parse.y:5254),
                // whose read_token calls bypass yylex — the ONLY
                // `last_read_token' bookkeeper (parse.y:3076-3078) — so the
                // token stays frozen at COND_START, which
                // reserved_word_acceptable never accepts (parse.y:3157
                // command_token_position). Verified against GNU 5.3.0:
                // `[[ ( zz == zz ) ]]`, `[[ a || zz == zz ]]`,
                // `[[ $cur != ?(*/).. ]]` never expand (2026-10-02
                // wt56-aliascond matrix). PST_ALEXPNEXT (parse.y:3254)
                // still applies — but it is always clear at the interior's
                // first word: the `[[` word itself read it off
                // (parse.y:5763 NO_EXPANSION clears it), and no interior
                // expansion can set it again.
                let eligible = alexpnext || (cond == 0 && !casepat && command_pos(last, last2));
                if eligible && !quoted && !expanding.iter().any(|name| name == &word) {
                    if let Some((value, expand_next)) = lookup(&word) {
                        // push_string: splice the replacement text in place
                        // and re-read it under the same parser state.
                        splice_alias_value(
                            &mut buf,
                            &mut bounds,
                            &mut expanding,
                            &mut expansion_newlines,
                            ws,
                            end,
                            &word,
                            &value,
                            expand_next,
                            true,
                        );
                        pos = ws;
                        continue;
                    }
                }

                // alexpnext made the word alias-eligible but no alias was
                // defined: it is still the redirection's target.
                if last == Tok::RedirOp {
                    if let Some(strip_tabs) = expect_heredoc.take() {
                        pending_heredocs.push((dequote_heredoc_delimiter(&word), strip_tabs));
                    }
                    emit!(Tok::RedirTarget);
                    continue;
                }

                // parse.y:5767-5769 (read_token_word): "If not in Posix.2
                // mode, check for reserved words after alias expansion" —
                // the default-mode POST check (posix ran its check before
                // the alias block above, so the keyword decision there is
                // already final).
                if !posix {
                    if let Some(tok) = check_reserved_word(
                        &word,
                        quoted,
                        last,
                        &mut casepat,
                        &mut case_needed,
                        &mut expect_in,
                        &mut expect_in_cmd,
                        &mut open_brace,
                        &mut cond,
                    ) {
                        emit!(tok);
                        continue;
                    }
                }
                if cond > 0 {
                    // Inside [[ ]] words are expression operands.
                    emit!(Tok::Word);
                    continue;
                }
                if is_assignment_syntax(&word) && command_pos(last, last2) && !casepat {
                    emit!(Tok::Assign);
                } else {
                    emit!(Tok::Word);
                }
            }
        }
    }
    // Convert the char-offset marks into byte offsets of the output
    // string (sorted by construction order of the walk below).
    let out: String = buf.into_iter().collect();
    let marked = char_offsets_to_byte_offsets(&out, &expansion_newlines);
    (out, marked, comsub_records)
}

/// push_string (parse.y:2055): replace the just-scanned word at `ws..end`
/// with the alias value; the caller re-reads from `ws` under the same
/// parser state. Pushed-string boundaries after the splice shift by the
/// length delta. `fd_boundary` appends the literal blank that keeps a
/// value-final digit from merging with a `<`/`>` of the outer input
/// (y.tab.c:8085): `alias foo='echo 0'` + `foo>&2` is `echo 0 >&2`,
/// printing `0` on stderr.
/// `expansion_newlines` accumulates the char offsets (in `buf`) of every
/// `\n` the spliced text carries — GNU consumes pushed text through
/// shell_getc without the yy_readline_get line_number bump
/// (parse.y:2504), so those newlines are non-advancing. Earlier marks
/// shift by the splice delta exactly like `bounds`.
fn splice_alias_value(
    buf: &mut Vec<char>,
    bounds: &mut Vec<Boundary>,
    expanding: &mut Vec<String>,
    expansion_newlines: &mut Vec<usize>,
    ws: usize,
    end: usize,
    word: &str,
    value: &str,
    expand_next: bool,
    fd_boundary: bool,
) {
    let mut value_chars: Vec<char> = value.chars().collect();
    if fd_boundary
        && value_chars.last().is_some_and(|ch| ch.is_ascii_digit())
        && matches!(buf.get(end), Some('<') | Some('>'))
    {
        value_chars.push(' ');
    }
    let vlen = value_chars.len();
    let removed = end - ws;
    // Positions of the new text's newlines in post-splice `buf` space.
    let spliced_newlines: Vec<usize> = value_chars
        .iter()
        .enumerate()
        .filter(|(_, ch)| **ch == '\n')
        .map(|(i, _)| ws + i)
        .collect();
    buf.splice(ws..end, value_chars);
    let delta = vlen as isize - removed as isize;
    for b in bounds.iter_mut() {
        b.end = (b.end as isize + delta) as usize;
    }
    // Marks earlier than the splice point stay; marks at/after it ride
    // the same delta as `bounds` (a mark can never sit inside the
    // replaced word — scan_word terminates at '\n').
    for mark in expansion_newlines.iter_mut() {
        if *mark >= ws {
            *mark = (*mark as isize + delta) as usize;
        }
    }
    expansion_newlines.extend(spliced_newlines);
    bounds.push(Boundary {
        end: ws + vlen,
        expander: word.to_string(),
        expand_next,
    });
    expanding.push(word.to_string());
}

/// Scan one word starting at `pos`: returns (end, quoted). Quoting and
/// substitution constructs are consumed opaquely; the word ends at an
/// unquoted shell break (blank, newline, or metachar). With `extglob` on,
/// a ksh extended-pattern opener `X(` (X a PATTERN_CHAR, syntax.h:90-91:
/// `@ * + ? !`) consumes its matched `(...)` into the SAME word
/// (read_token_word parse.y:5464-5477: parse_matched_pair + `goto
/// next_character`), so the pattern's interior and the text glued after
/// its `)` are never separate alias candidates.
fn scan_word(buf: &[char], mut pos: usize, extglob: bool) -> (usize, bool) {
    let mut quoted = false;
    while pos < buf.len() {
        match buf[pos] {
            ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => break,
            '\\' => {
                quoted = true;
                pos += if pos + 1 < buf.len() { 2 } else { 1 };
            }
            '\'' => {
                quoted = true;
                pos = skip_single_quote(buf, pos);
            }
            '"' => {
                quoted = true;
                pos = skip_double_quote(buf, pos);
            }
            '`' => {
                pos = skip_backtick(buf, pos);
            }
            '$' if pos + 1 < buf.len() => match buf[pos + 1] {
                '\'' => {
                    quoted = true;
                    pos = skip_ansi_quote(buf, pos + 2);
                }
                '"' => {
                    quoted = true;
                    pos = skip_double_quote(buf, pos + 1);
                }
                '(' => pos = skip_dollar_paren(buf, pos),
                '{' => pos = skip_dollar_brace(buf, pos),
                _ => pos += 1,
            },
            // parse.y:5464-5477: `extended_glob && PATTERN_CHAR (character)'
            // with a peeked `(' — parse_matched_pair splices the whole
            // `(...)' into the token and the word continues after it.
            '@' | '*' | '+' | '?' | '!' if extglob && matches!(buf.get(pos + 1), Some('(')) => {
                pos = skip_matched_paren(buf, pos + 1);
            }
            _ => pos += 1,
        }
    }
    (pos, quoted)
}

/// parse_matched_pair (parse.y:3877) over one `(...)` unit: `buf[pos]` is
/// the `('; skips quotes, escapes, and nested pairs; returns the index
/// just past the matching `)'. An unbalanced opener swallows the rest of
/// the input — the downstream parser reports the syntax error GNU raises
/// as matched_pair_error.
fn skip_matched_paren(buf: &[char], mut pos: usize) -> usize {
    let mut depth = 1usize;
    while pos < buf.len() {
        match buf[pos] {
            '\\' => pos = (pos + 2).min(buf.len()),
            '\'' => pos = skip_single_quote(buf, pos),
            '"' => pos = skip_double_quote(buf, pos),
            '`' => pos = skip_backtick(buf, pos),
            '$' if buf.get(pos + 1) == Some(&'$') => {
                pos += 2;
            }
            '$' if buf.get(pos + 1) == Some(&'\'') => {
                pos = skip_ansi_quote(buf, pos + 2);
            }
            '(' => {
                depth += 1;
                pos += 1;
            }
            ')' => {
                depth -= 1;
                pos += 1;
                if depth == 0 {
                    return pos;
                }
            }
            _ => pos += 1,
        }
    }
    pos
}

fn skip_single_quote(buf: &[char], mut pos: usize) -> usize {
    pos += 1;
    while pos < buf.len() && buf[pos] != '\'' {
        pos += 1;
    }
    (pos + 1).min(buf.len())
}

fn skip_ansi_quote(buf: &[char], mut pos: usize) -> usize {
    while pos < buf.len() {
        match buf[pos] {
            '\\' => pos = (pos + 2).min(buf.len()),
            '\'' => return pos + 1,
            _ => pos += 1,
        }
    }
    pos
}

fn skip_double_quote(buf: &[char], mut pos: usize) -> usize {
    pos += 1;
    while pos < buf.len() {
        match buf[pos] {
            '\\' => pos = (pos + 2).min(buf.len()),
            '"' => return pos + 1,
            '`' => pos = skip_backtick(buf, pos),
            '$' if pos + 1 < buf.len() && buf[pos + 1] == '(' => {
                pos = skip_dollar_paren(buf, pos);
            }
            '$' if pos + 1 < buf.len() && buf[pos + 1] == '{' => {
                pos = skip_dollar_brace(buf, pos);
            }
            _ => pos += 1,
        }
    }
    pos
}

fn skip_backtick(buf: &[char], mut pos: usize) -> usize {
    pos += 1;
    while pos < buf.len() {
        match buf[pos] {
            '\\' => pos = (pos + 2).min(buf.len()),
            '`' => return pos + 1,
            _ => pos += 1,
        }
    }
    pos
}

/// GNU expands aliases while reading a `$(...)` body — parse_comsub feeds
/// the same token reader, so alias_expand_token applies inside the
/// substitution (comsub5.sub: `alias switch=case` + `$( switch foo in foo)
/// ...)` runs to the `)` after `esac`, not `foo)`). The substitution's
/// extent is therefore decided on post-alias text; iterate because a splice
/// can move the close paren (`case` protects a mid-body `)`, and an alias
/// can contribute the closing `)` itself: `short='echo ok 8 )'`).
/// `'` bodies and `\` escapes hide `$(`; `"` and `` ` `` interiors do not.
fn expand_comsub_alias_bodies_marked(
    source: &str,
    lookup: &AliasLookup<'_>,
    posix: bool,
) -> (String, Vec<usize>, Vec<(String, Vec<usize>)>) {
    if !source.contains("$(")
        && !source.contains("${ ")
        && !source.contains("${\t")
        && !source.contains("${\n")
        && !source.contains("${|")
    {
        return (source.to_string(), Vec::new(), Vec::new());
    }
    let mut chars: Vec<char> = source.chars().collect();
    let mut pos = 0usize;
    let mut in_double = false;
    let mut changed = false;
    let mut comsub_char_marks: Vec<usize> = Vec::new();
    let mut comsub_body_records: Vec<(String, Vec<usize>)> = Vec::new();
    // Whether the next character begins a new token (shell_getc position,
    // parse.y:3631): `#' only starts a comment at token start — after the
    // input start, a blank, a newline, or an operator. A `#' reached there
    // is ALWAYS a comment for GNU's reader (read_token_word consumes word
    // characters — including `#' — without returning to shell_getc, so a
    // mid-word `#' like `a#b' never comments); the walker must skip its
    // text without quote-tracking, or an apostrophe inside a comment
    // ("modernish's") opens a phantom string that swallows the rest of the
    // input and hides real `$(' units from expansion.
    let mut at_word_start = true;
    while pos < chars.len() {
        match chars[pos] {
            ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => {
                pos += 1;
                at_word_start = true;
            }
            '#' if at_word_start => {
                while pos < chars.len() && chars[pos] != '\n' {
                    pos += 1;
                }
            }
            '\\' => {
                pos = (pos + 2).min(chars.len());
                at_word_start = false;
            }
            '$' if chars.get(pos + 1) == Some(&'$') => {
                pos += 2;
            }
            '$' if chars.get(pos + 1) == Some(&'\'') => {
                // ANSI-C `$'...'`: `\'` inside is an escaped quote, not the
                // close — skip_single_quote would end the span at `')`.
                pos = skip_ansi_quote(&chars, pos + 2);
                at_word_start = false;
            }
            '\'' if !in_double => {
                pos = skip_single_quote(&chars, pos);
                at_word_start = false;
            }
            '"' => {
                in_double = !in_double;
                pos += 1;
                at_word_start = false;
            }
            '`' if !in_double => {
                pos = skip_backtick(&chars, pos);
                at_word_start = false;
            }
            '$' if chars.get(pos + 1) == Some(&'(') => {
                pos = splice_substitution_body(
                    &mut chars,
                    pos,
                    lookup,
                    posix,
                    &mut changed,
                    &mut comsub_char_marks,
                    &mut comsub_body_records,
                    |chars, open| crate::lexer::skip_parenthesized_unit_corrected(chars, open),
                );
                at_word_start = false;
            }
            // Bash 5.3 funsub (parser.h:85, the live `#else' arm of
            // FUNSUB_CHAR, parse.y:5506): `${ ' followed by blank, newline
            // or `|' parses a command list like `$(` — its body gets the
            // same one-pass expansion. A `(' right after `${' is NOT a
            // funsub opener (the parser.h:83 spelling listing `(' is `#if 0'
            // dead code): `${(M)x}' stays parameter text for
            // parse_matched_pair (parse.y:5513) and fails at expansion time.
            '$' if chars.get(pos + 1) == Some(&'{')
                && chars
                    .get(pos + 2)
                    .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|')) =>
            {
                pos = splice_substitution_body(
                    &mut chars,
                    pos,
                    lookup,
                    posix,
                    &mut changed,
                    &mut comsub_char_marks,
                    &mut comsub_body_records,
                    skip_funsub_body,
                );
                at_word_start = false;
            }
            _ => {
                pos += 1;
                at_word_start = false;
            }
        }
    }
    let out = if changed {
        chars.into_iter().collect()
    } else {
        source.to_string()
    };
    (out, comsub_char_marks, comsub_body_records)
}

fn byte_offsets_to_char_offsets(text: &str, byte_offsets: &[usize]) -> Vec<usize> {
    if byte_offsets.is_empty() {
        return Vec::new();
    }
    let mut char_offsets = Vec::with_capacity(byte_offsets.len());
    let mut next = 0usize;
    let mut char_idx = 0usize;
    for (byte_idx, _) in text.char_indices() {
        while next < byte_offsets.len() && byte_offsets[next] < byte_idx {
            next += 1;
        }
        if next < byte_offsets.len() && byte_offsets[next] == byte_idx {
            char_offsets.push(char_idx);
            next += 1;
        }
        char_idx += 1;
    }
    char_offsets
}

fn char_offsets_to_byte_offsets(text: &str, char_offsets: &[usize]) -> Vec<usize> {
    if char_offsets.is_empty() {
        return Vec::new();
    }
    let mut sorted = char_offsets.to_vec();
    sorted.sort_unstable();
    let mut byte_offsets = Vec::with_capacity(sorted.len());
    let mut next = 0usize;
    let mut byte = 0usize;
    for (idx, ch) in text.chars().enumerate() {
        while next < sorted.len() && sorted[next] < idx {
            next += 1;
        }
        if next < sorted.len() && sorted[next] == idx {
            byte_offsets.push(byte);
            next += 1;
        }
        byte += ch.len_utf8();
    }
    byte_offsets
}

/// Shared body expansion for `$(` and `${ `: expand the body in ONE pass —
/// alias chains already resolve inside expand_aliases_in_source via
/// pushed-text boundaries. Expansion can move the closer's extent (e.g.
/// `switch`→`case` makes a following `foo)` case syntax, not the closer);
/// the freshly included tail is then new input and gets its own pass.
/// Already-spliced text is never rescanned — a self-referential alias must
/// not fire twice (AL_BEINGEXPANDED, parse.y:3259): `let` → `let --`
/// stays. The loop is bounded so an unclosed body cannot spin.
/// `extent(chars, open)` returns the index just past the closer, like
/// skip_parenthesized_unit_corrected.
#[allow(clippy::too_many_arguments)]
fn splice_substitution_body(
    chars: &mut Vec<char>,
    pos: usize,
    lookup: &AliasLookup<'_>,
    posix: bool,
    changed: &mut bool,
    comsub_char_marks: &mut Vec<usize>,
    comsub_body_records: &mut Vec<(String, Vec<usize>)>,
    extent: fn(&[char], usize) -> Option<usize>,
) -> usize {
    let open = pos + 1;
    let is_funsub = chars.get(open) == Some(&'{');
    let body_end = extent(chars, open)
        .unwrap_or(chars.len() + 1)
        .saturating_sub(1)
        .min(chars.len());
    let body: String = chars[open + 1..body_end].iter().collect();
    let (expanded, body_byte_marks, nested_records) =
        expand_aliases_in_source_marked_with_comsubs(&body, lookup, posix);
    comsub_body_records.extend(nested_records);
    let mut local_char_marks = byte_offsets_to_char_offsets(&expanded, &body_byte_marks);
    if expanded != body {
        chars.splice(open + 1..body_end, expanded.chars());
        *changed = true;
    }
    let mut consumed = expanded.chars().count();
    for _ in 0..8 {
        let new_end = extent(chars, open)
            .unwrap_or(chars.len() + 1)
            .saturating_sub(1)
            .min(chars.len());
        let tail_start = open + 1 + consumed;
        if new_end <= tail_start || tail_start >= chars.len() {
            break;
        }
        let tail: String = chars[tail_start..new_end].iter().collect();
        let (tail_expanded, tail_byte_marks, tail_nested) =
            expand_aliases_in_source_marked_with_comsubs(&tail, lookup, posix);
        comsub_body_records.extend(tail_nested);
        for c in byte_offsets_to_char_offsets(&tail_expanded, &tail_byte_marks) {
            local_char_marks.push(consumed + c);
        }
        if tail_expanded == tail {
            break;
        }
        chars.splice(tail_start..new_end, tail_expanded.chars());
        *changed = true;
        consumed += tail_expanded.chars().count();
    }
    let end = extent(chars, open).unwrap_or(chars.len() + 1);
    let final_body_end = end.saturating_sub(1).min(chars.len());
    if !local_char_marks.is_empty() {
        for &c in &local_char_marks {
            comsub_char_marks.push(open + 1 + c);
        }
        let full_body: String = chars[open + 1..final_body_end].iter().collect();
        let full_byte_marks = char_offsets_to_byte_offsets(&full_body, &local_char_marks);
        if !full_byte_marks.is_empty() {
            if is_funsub {
                // function_substitute receives the body with the single
                // leading introducer (` `, `\t`, `\n`, `|`) stripped
                // (expand_word.rs / extract_funsub_body).
                if full_body
                    .as_bytes()
                    .first()
                    .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'|'))
                {
                    let no_intro_marks: Vec<usize> = full_byte_marks
                        .iter()
                        .copied()
                        .filter(|&m| m >= 1)
                        .map(|m| m - 1)
                        .collect();
                    if !no_intro_marks.is_empty() {
                        comsub_body_records.push((full_body[1..].to_string(), no_intro_marks));
                    }
                }
            }
            // Execution callers (`expand_command_substitution_*`) trim
            // leading/trailing whitespace (and strip leading `|` for
            // valsub), so record the trimmed form too.
            let stripped = if is_funsub {
                full_body.strip_prefix('|').unwrap_or(&full_body)
            } else {
                &full_body
            };
            let lead_strip = full_body.len() - stripped.len();
            let trimmed = stripped.trim();
            let lead_trim = stripped.len() - stripped.trim_start().len();
            let total_lead = lead_strip + lead_trim;
            if total_lead > 0 || trimmed.len() != full_body.len() {
                let trimmed_marks: Vec<usize> = full_byte_marks
                    .iter()
                    .copied()
                    .filter(|&m| m >= total_lead && m < total_lead + trimmed.len())
                    .map(|m| m - total_lead)
                    .collect();
                if !trimmed_marks.is_empty() {
                    comsub_body_records.push((trimmed.to_string(), trimmed_marks));
                }
            }
            comsub_body_records.push((full_body, full_byte_marks));
        }
    }
    end.max(pos + 2).min(chars.len())
}

/// Extent of a `${ command; }' funsub body: `open` is the index of `{` —
/// scan to the `}` that returns depth to 0, skipping quoted spans and
/// escape pairs (mirrors Lexer::skip_braced's funsub branch, skip.rs).
/// GNU parse.y:4451 parse_comsub parses the body with the real parser, so
/// the closing `}` must be a LONE WORD in command position
/// (parse.y:3465-3468 special_case_tokens +
/// reserved_word_acceptable): after `;', `&', `|', a newline, or a closed
/// `{ }'/`( )' command construct, and with a word-breaking char (or end
/// of input) following. Returns the index just past the closing `}`.
/// Byte length of a `${ command; }` funsub body starting at `{` (index 0 of
/// `rest_from_open`), returning `None` if unclosed.
pub(crate) fn skip_funsub_body_byte_len(rest_from_open: &str) -> Option<usize> {
    let chars: Vec<char> = rest_from_open.chars().collect();
    let end_char = skip_funsub_body(&chars, 0)?;
    Some(chars[..end_char].iter().map(|c| c.len_utf8()).sum())
}

pub(crate) fn skip_funsub_body(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = open + 1;
    let mut single = false;
    let mut double = false;
    // Command position: true at body start and after a command terminator
    // (`;` `&` `|` newline) or a closed `{ }` group / `( )` subshell.
    let mut term = true;
    let mut paren_depth = 0usize;
    // Shell_getc token-boundary state for `#` comment recognition
    // (parse.y:3631-3645): true at the body start and after a blank,
    // newline, or operator (`;` `&` `|` `(` `)` `<` `>`); false inside
    // a word. `term` above answers a different question (is `}` a group
    // closer here) — after `echo hi ` it is false while a `#` still
    // comments — so the comment arm needs its own state, kept in
    // lockstep with the batch walkers (expand_comsub_alias_bodies) and
    // with skip_parenthesized_unit_corrected's token_boundary. Without
    // it an apostrophe inside a comment (`# don't`) opened a phantom
    // single-quote that swallowed the rest of the input (rubash#3813,
    // same class as #2033's pre-pass walkers).
    let mut at_word_start = true;
    // parse.y:5899 reserved_word_acceptable is a TOKEN-level predicate:
    // `term` alone sees only the last character class, so a body ending
    // in a compound command spelled by reserved words (`... fi`,
    // `... done`, `... esac`, `... ]]`) or a bare `)` needs the word
    // itself classified — the same tracker extract_funsub_body_tail and
    // the continuation.rs funsub delimiters carry (rubash#4017).
    let mut word = crate::lexer::classification::FunsubWordTracker::default();
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' && !single {
            // An escape makes the word quoted — never a reserved word
            // (parse.y:3170 CHECK_FOR_RESERVED_WORD's `quoted` gate).
            word.poison(term);
            if !double {
                term = false;
            }
            at_word_start = false;
            index += 2;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '$' => {
                // parse.y:5494 read_token_word (shellexp branch): `$'
                // followed by `{', `(' or `'' is consumed as ONE unit at
                // ANY word position — no command-position gate, unlike the
                // bare `{' group opener below. A nested `${ ... }' inside
                // the funsub body therefore never opens a bare brace group
                // and its matching `}' never terminates the body; only a
                // word BEGINNING with `}' does (parse.y:5400-5416).
                // Without this arm `${ echo X${ echo nested; }Y; }' ended
                // the outer body at the inner funsub's `}' (341bf41b
                // follow-up; the same rule lives in skip.rs,
                // command_substitution.rs and embedded_mutations.rs).
                // A `$` unit is expansion material: the word is quoted
                // for reserved-word purposes (parse.y:3170).
                word.poison(term);
                index = match chars.get(index + 1) {
                    Some('{')
                        if chars
                            .get(index + 2)
                            .is_some_and(|c| *c == '|' || c.is_whitespace()) =>
                    {
                        skip_funsub_body(chars, index + 1).unwrap_or(chars.len())
                    }
                    Some('{') => skip_dollar_brace(chars, index),
                    Some('(') => skip_dollar_paren(chars, index),
                    Some('\'') => skip_ansi_quote(chars, index),
                    _ => index + 1,
                };
                term = false;
                at_word_start = false;
                continue;
            }
            '\'' => {
                single = true;
                word.poison(term);
                term = false;
                at_word_start = false;
            }
            '"' => {
                double = true;
                word.poison(term);
                term = false;
                at_word_start = false;
            }
            '(' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth += 1;
                term = false;
                at_word_start = true;
            }
            ')' if paren_depth > 0 => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth -= 1;
                term = paren_depth == 0;
                at_word_start = true;
            }
            // A bare `)` (no open subshell) is a metacharacter, not word
            // text: `)` itself is in reserved_word_acceptable
            // (parse.y:5919), so a `}` after it is recognized.
            ')' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                term = true;
                at_word_start = true;
            }
            // A lone `{` opens a brace group at command position, at the
            // FUNCTION/COPROC-name fallback position, or under
            // PST_ALLOWOPNBRC after `function` (parse.y:3444-3451
            // `{'.tokstr is the single-char "{"' whole-token gate + parse.y:5940-5943);
            // `{x`-glued text stays word characters.
            '{' if !word.word_active()
                && (term || word.brace_open_ctx())
                && paren_depth == 0
                && crate::lexer::classification::brace_token_boundary_next(
                    chars.get(index + 1).copied(),
                ) =>
            {
                word.note_brace_open();
                depth += 1;
                term = true;
            }
            '}' if (term || word.name_ctx_fallback()) && paren_depth == 0 => {
                // parse.y:5407-5416: a word beginning with `}` in an
                // acceptable position (reserved_word_acceptable —
                // including the FUNCTION/COPROC-name fallback,
                // parse.y:5940-5943) terminates the substitution;
                // term==false covers mid-word `}` (`a}b`, `\"}`) as word
                // text.
                if depth > 1 {
                    word.note_hard_token();
                    depth -= 1;
                    term = true;
                    at_word_start = true;
                    index += 1;
                    continue;
                }
                return Some(index + 1);
            }
            ';' | '&' | '|' | '\n' => {
                // Flush the pending word before the separator verdict:
                // `x;` must not leave "x" active to be classified at the
                // NEXT whitespace, where its Word verdict would clobber
                // the command position this separator just restored.
                word.finish();
                word.note_hard_token();
                // `term` stays false inside a subshell (an inner group's
                // `}` must not read as this funsub's closer), but the
                // token boundary is real at any depth: `#` after `;`
                // comments even inside `( ... )`.
                if paren_depth == 0 {
                    term = true;
                }
                at_word_start = true;
            }
            ' ' | '\t' | '\r' => {
                // Whitespace is not a token: the verdict a pending
                // word earned (`fi` → FI, `x` → WORD) is what a
                // following `}` sees (parse.y:5899 `term` semantics).
                word.finish_into(&mut term);
                at_word_start = true;
            }
            // parse.y:3631 shell_getc: `#` at a token start discards to
            // EOL; a quote character inside the comment is inert, so an
            // apostrophe (`# don't`) must not open a phantom quote that
            // swallows the rest of the input (rubash#3813). The newline
            // itself is left for the next iteration (`;`/`&`/`|`/`\n`
            // arm), which restores command position.
            '#' if at_word_start => {
                while index + 1 < chars.len() && chars[index + 1] != '\n' {
                    index += 1;
                }
            }
            // Heredoc bodies are raw lines (make_cmd.c:512): a `}` or a
            // quote character inside the body must not move this scan
            // (rubash#3813: a `}` line ended the funsub early, an
            // apostrophe swallowed it). `<<<` is a herestring — no body
            // to skip — and falls through to the plain `<`/`>` arm.
            '<' if chars.get(index + 1) == Some(&'<') && chars.get(index + 2) != Some(&'<') => {
                word.finish_into(&mut term);
                word.note_hard_token();
                let (next, _closes) =
                    super::heredoc_scan::skip_heredoc_in_chars_with_closure(chars, index);
                index = next;
                // A heredoc terminator ends on its own line, so the next
                // character begins a fresh token — and, at funsub level,
                // a `}` there is the body's closer.
                at_word_start = true;
                if paren_depth == 0 {
                    term = true;
                }
                continue;
            }
            '<' | '>' => {
                // A redirection operator ends the previous word: the
                // target word starts here, so a `#` there comments
                // (parse.y:3631; `echo >#f` is a comment in GNU, #2033).
                // `term` is untouched — a `}` right after `>` is the
                // redirect's target word, not this body's closer.
                word.finish_into(&mut term);
                word.note_hard_token();
                at_word_start = true;
                term = false;
            }
            // A backquote span is one word element (parse.y:5494's
            // backquote branch → parse_matched_pair P_COMMAND): consume
            // it whole so `;`/`}`/quotes inside cannot move this scan.
            '`' => {
                word.poison(term);
                term = false;
                at_word_start = false;
                index += 1;
                while index < chars.len() {
                    match chars[index] {
                        '\\' => index += 2,
                        '`' => {
                            index += 1;
                            break;
                        }
                        _ => index += 1,
                    }
                }
                continue;
            }
            _ => {
                word.push(ch, term);
                term = false;
                at_word_start = false;
            }
        }
        index += 1;
    }
    None
}

/// Skip `$( ... )` to just past its matching `)`, or to end of input when
/// unbalanced. Delegates to the corrected paren scanner
/// (`skip_parenthesized_unit_corrected`, skip.rs): the previous local
/// depth-only scan treated quote characters inside `#` comments and
/// heredoc bodies as real quotes, so an apostrophe in a comment
/// (`# don't`) opened a phantom single-quote that swallowed the rest of
/// the input — and every alias after the substitution with it
/// (rubash#3813: alias `E='}; }'` never expanded, leaving the
/// alias-introduced `{` unclosed). The corrected scanner skips comments
/// at token boundaries and heredoc bodies as opaque (parse.y:3631
/// shell_getc; parse.y:4451 parse_comsub), and resolves case-pattern
/// `)` like the body parser instead of closing at the first paren.
/// Unbalanced input still swallows to EOF, exactly as before.
fn skip_dollar_paren(buf: &[char], pos: usize) -> usize {
    crate::lexer::skip_parenthesized_unit_corrected(buf, pos + 1).unwrap_or(buf.len())
}

fn skip_dollar_brace(buf: &[char], mut pos: usize) -> usize {
    pos += 2;
    // Bash 5.3 funsub (parser.h:85 FUNSUB_CHAR, parse.y:5506): `${ ` /
    // `${|` opens a command list, not a parameter form — its body is
    // scanned by the funsub extent scanner (the same one
    // `expand_comsub_alias_bodies` uses), whose `#`-comment and heredoc
    // arms keep quotes inside them opaque. Without this branch the naive
    // depth count below treats a `'` in a comment or heredoc body as a
    // real quote and swallows the rest of the input, hiding every later
    // alias from the main scan (rubash#3823 f1/h2/h3: the closing alias
    // `E` never expanded).
    if buf
        .get(pos)
        .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|'))
    {
        return skip_funsub_body(buf, pos - 1).unwrap_or(buf.len());
    }
    let mut depth = 1usize;
    while pos < buf.len() && depth > 0 {
        match buf[pos] {
            '\\' => pos = (pos + 2).min(buf.len()),
            '\'' => pos = skip_single_quote(buf, pos),
            '$' if buf.get(pos + 1) == Some(&'$') => {
                pos += 2;
            }
            '$' if buf.get(pos + 1) == Some(&'\'') => {
                pos = skip_ansi_quote(buf, pos + 2);
            }
            '"' => pos = skip_double_quote(buf, pos),
            // A nested `$(...)` inside `${...}` is a command list of its
            // own: its `#` comments and heredoc bodies are opaque, so a
            // quote character inside them must not leak into this brace
            // scan (rubash#3813: `${x:-$(echo hi # don't\n)}` swallowed
            // the rest of the input the same way). Delegate to the
            // corrected paren scanner. `#` itself stays an operator
            // here — no comment arm: `${x:-a # b}` must keep passing.
            '$' if buf.get(pos + 1) == Some(&'(') => {
                pos = skip_dollar_paren(buf, pos);
            }
            '{' => {
                depth += 1;
                pos += 1;
            }
            '}' => {
                depth -= 1;
                pos += 1;
            }
            _ => pos += 1,
        }
    }
    pos
}

/// Match `(( ... ))` from `pos` (which points at the first `(`). Returns
/// the index just past the closing `))`, or None for a nested subshell.
fn match_dparen(buf: &[char], mut pos: usize) -> Option<usize> {
    pos += 2;
    let mut depth = 2usize;
    while pos < buf.len() {
        match buf[pos] {
            '\\' => pos = (pos + 2).min(buf.len()),
            '\'' => pos = skip_single_quote(buf, pos),
            '$' if buf.get(pos + 1) == Some(&'$') => pos += 2,
            '$' if buf.get(pos + 1) == Some(&'\'') => pos = skip_ansi_quote(buf, pos + 2),
            '"' => pos = skip_double_quote(buf, pos),
            '`' => pos = skip_backtick(buf, pos),
            '$' if buf.get(pos + 1) == Some(&'$') => {
                pos += 2;
            }
            '$' if buf.get(pos + 1) == Some(&'\'') => {
                pos = skip_ansi_quote(buf, pos + 2);
            }
            '(' => {
                depth += 1;
                pos += 1;
            }
            ')' => {
                depth -= 1;
                pos += 1;
                if depth == 0 {
                    return Some(pos);
                }
            }
            _ => pos += 1,
        }
    }
    None
}

/// Length of a redirection operator at `pos` (`buf[pos]` is `<` or `>`).
fn redir_op_len(buf: &[char], pos: usize) -> usize {
    let c = buf[pos];
    let next = buf.get(pos + 1).copied();
    let third = buf.get(pos + 2).copied();
    match (c, next, third) {
        ('<', Some('<'), Some('<')) => 3, // <<<
        ('<', Some('<'), Some('-')) => 3, // <<-
        ('<', Some('<'), _) => 2,         // <<
        ('>', Some('>'), _) => 2,         // >>
        ('<', Some('&'), _) => 2,         // <&
        ('>', Some('&'), _) => 2,         // >&
        ('<', Some('>'), _) => 2,         // <>
        ('>', Some('|'), _) => 2,         // >|
        _ => 1,
    }
}

/// Strip quote syntax from a heredoc delimiter word for the body-line
/// comparison (parse.y: the delimiter is remembered dequoted; a quoted
/// delimiter only suppresses body expansion, not matching).
///
/// rubash#738: this used to drop every `\` along with the quote characters,
/// so `<<E\'OF` compared against `EOF` and the heredoc ran to EOF. The
/// shared helper performs GNU quote removal instead (an escaped character
/// stays literal).
fn dequote_heredoc_delimiter(word: &str) -> String {
    super::dequote_heredoc_delimiter(word)
}

/// `{name}` redirection target prefix (exec {fd}>file).
fn is_var_redir_name(word: &str) -> bool {
    word.len() > 2
        && word.starts_with('{')
        && word.ends_with('}')
        && word[1..word.len() - 1]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// GNU general.c assignment(): NAME=, NAME+=, NAME[subscript]= — the
/// value may be empty and the subscript may contain anything balanced.
fn is_assignment_syntax(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    let mut i = 0usize;
    if i >= chars.len() || !(chars[i].is_ascii_alphabetic() || chars[i] == '_') {
        return false;
    }
    while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
        i += 1;
    }
    if i < chars.len() && chars[i] == '[' {
        // Skip a bracketed subscript (may itself contain quotes/brackets).
        let mut depth = 0usize;
        while i < chars.len() {
            match chars[i] {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    if i < chars.len() && chars[i] == '+' {
        i += 1;
    }
    i < chars.len() && chars[i] == '='
}

// ---------------------------------------------------------------------
// Streaming alias expansion (rubash#1961).
//
// The batch entry points above expand a whole command group at once.
// The source gather used to re-run that batch expansion AND a full
// re-lex over the whole accumulated group at EVERY candidate line of
// the alias-live arm — the O(group^2) disease #1940 fixed for the
// certified arm. The scanners below drive the same two phases
// (comsub-body pre-pass, then the parse.y main scan) incrementally:
// input is fed line by line, each phase advances as far as the
// available text decides, and output is released only up to a commit
// watermark — text the scan has provably finished with, which later
// input can never rewrite (splices only ever target the word currently
// being scanned, and comsub bodies are rewritten only inside their own
// extent).
//
// A phase PARKS when the next decision needs input that has not been
// fed yet (an unterminated word/quote/substitution, an operator whose
// pairing character is still missing, a heredoc body line that has not
// arrived complete): it stops with its position rewound to the unit
// start, so a later feed resumes the unit from scratch under the same
// state. Parking is always safe — the caller falls back to the batch
// verdict for that candidate. Two shapes cannot be rewound and POISON
// the scanner instead (the caller then uses the batch verdict for the
// rest of the group, exactly the pre-#1961 behavior):
//   - a comsub body whose expansion reached for input beyond what was
//     fed (an internal extent computation missed during
//     splice_substitution_body: the closer moved past the fed text);
//   - a compound-assignment word whose glued continuation word is
//     unterminated after element words already spliced.
// While a scanner is not parked, the committed output is EXACTLY the
// batch expansion of the input fed so far (the differential tests at
// the bottom of this file pin that identity line by line); while it is
// parked, the committed output is a prefix of it.

thread_local! {
    /// Set by the tracked extent wrappers when an extent computation
    /// inside splice_substitution_body missed (returned None and was
    /// treated as "to end of buffer").
    static COMSUB_EXTENT_MISS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn extent_paren_tracked(chars: &[char], open: usize) -> Option<usize> {
    let resolved = crate::lexer::skip_parenthesized_unit_corrected(chars, open);
    if resolved.is_none() {
        COMSUB_EXTENT_MISS.with(|flag| flag.set(true));
    }
    resolved
}

fn extent_funsub_tracked(chars: &[char], open: usize) -> Option<usize> {
    let resolved = skip_funsub_body(chars, open);
    if resolved.is_none() {
        COMSUB_EXTENT_MISS.with(|flag| flag.set(true));
    }
    resolved
}

/// End (index just past the closer) of the single-quoted span starting
/// at `pos`, or None when the available text ends inside it.
fn single_quote_end(buf: &[char], pos: usize) -> Option<usize> {
    let mut index = pos + 1;
    while index < buf.len() {
        if buf[index] == '\'' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

/// End of the backtick span starting at `pos`, or None when the
/// available text ends inside it (mirrors skip_backtick's escapes).
fn backtick_end(buf: &[char], pos: usize) -> Option<usize> {
    let mut index = pos + 1;
    while index < buf.len() {
        match buf[index] {
            '\\' => index += 2,
            '`' => return Some(index + 1),
            _ => index += 1,
        }
    }
    None
}

/// Retry deadline for a span-rescan park: the buffer length at which
/// the parked unit may be re-scanned. The interval is proportional
/// to the UNIT's span (buffer end minus park position), not to the
/// whole buffer: a buffer-proportional interval pushes the retry
/// past end-of-input on any large group (a unit that closed a line
/// later would stay "parked" for the rest of the file, and every
/// later candidate would pay the caller's speculative path). With a
/// span-proportional interval the total re-scan work stays within a
/// small multiple of the span, and a unit that closes is retried
/// within a few chars of fed text. There is deliberately no absolute
/// floor on the interval: a floor of N chars strands every unit whose
/// span is under ~16*N for the whole of any shorter input (rubash#2653
/// — a 22-char span under a 2048-char floor was never retried across a
/// ~110-byte script). The span/16 growth alone keeps the re-scan count
/// geometric, so the total re-scan work stays linear in the span fed.
/// Parking longer is safe for the commit contract (nothing is
/// released meanwhile), but a park the throttle re-arms without a
/// re-scan is STALE — it testifies nothing about the text fed since —
/// and the phases report that through `park_stale` so no caller
/// mistakes it for a current "unterminated" verdict.
fn retry_deadline(buffer_len: usize, park_pos: usize) -> usize {
    let span = buffer_len.saturating_sub(park_pos);
    buffer_len + (span / 16).max(1)
}

/// Streaming form of expand_comsub_alias_bodies: same scan, fed in
/// pieces. `chars` accumulates every fed char (splice positions stay
/// absolute); output is released from the commit watermark.
#[derive(Clone)]
struct ComsubAliasScanner<'a> {
    lookup: &'a AliasLookup<'a>,
    posix: bool,
    chars: Vec<char>,
    pos: usize,
    in_double: bool,
    commit: usize,
    released: usize,
    parked: bool,
    poisoned: bool,
    /// Span-proportional retry throttle for span-rescan parks: the
    /// position of the unit the last drive parked on, whether
    /// retrying it costs O(span) (a quote/substitution extent
    /// re-scan), and the input length at which it may be retried
    /// (see retry_deadline). Without this, a unit spanning N lines
    /// is re-scanned from its start on every line — the O(span^2)
    /// shape rubash#1961 exists to remove. Retrying late is safe for
    /// the commit contract (the scanner simply stays parked and
    /// releases nothing), but the re-armed park is stale — see
    /// park_stale.
    park_pos: Option<usize>,
    park_rescan: bool,
    retry_at: usize,
    /// The current park is on a `$(` / `${ ` unit whose extent is not
    /// decidable yet — the one park class where the batch verdict over
    /// the accumulated text can still answer "complete" (an alias
    /// value inside the truncated body contributing its closer), so
    /// the caller owes it the batch check (see AliasStreamScanner).
    park_comsub: bool,
    /// The current park was re-armed WITHOUT re-scanning the
    /// accumulated text (the retry throttle fired, or the poison
    /// latch re-armed): it describes the input as of the last real
    /// scan and cannot testify that the text is still unterminated —
    /// the span it parked on may have closed in text fed since. Set
    /// by a throttled drive, cleared by any drive that actually
    /// scans. AliasStreamScanner::park_needs_batch surfaces it, so
    /// the grouped driver's gather never reads a stale park as "the
    /// group stays open by construction" (rubash#2653).
    park_stale: bool,
    /// Shell_getc token-boundary state for `#' comment recognition
    /// (parse.y:3631): true after the input start, a blank, a newline, or
    /// an operator; false inside a word. Kept in lockstep with the batch
    /// walker in expand_comsub_alias_bodies.
    at_word_start: bool,
}

impl<'a> ComsubAliasScanner<'a> {
    fn new(lookup: &'a AliasLookup<'a>, posix: bool) -> Self {
        Self {
            lookup,
            posix,
            chars: Vec::new(),
            pos: 0,
            in_double: false,
            commit: 0,
            released: 0,
            parked: false,
            poisoned: false,
            park_pos: None,
            park_rescan: false,
            retry_at: 0,
            park_comsub: false,
            park_stale: false,
            at_word_start: true,
        }
    }

    fn feed(&mut self, text: &str) {
        self.chars.extend(text.chars());
    }

    /// Release the committed output not yet handed out.
    fn take_output(&mut self) -> String {
        let out: String = self.chars[self.released..self.commit].iter().collect();
        self.released = self.commit;
        out
    }

    fn drive(&mut self, final_pass: bool) {
        self.parked = false;
        if self.poisoned {
            self.parked = true;
            self.park_stale = true;
            return;
        }
        if !final_pass
            && self.park_rescan
            && self.park_pos == Some(self.pos)
            && self.chars.len() < self.retry_at
        {
            self.parked = true;
            self.park_stale = true;
            return;
        }
        self.park_stale = false;
        let mut rescan_park = false;
        let mut comsub_park = false;
        while self.pos < self.chars.len() {
            let pos = self.pos;
            // The `$` arms below read one and two chars ahead; a `$` at
            // the very edge of the fed text has no decidable arm yet.
            if self.chars[pos] == '$' && !final_pass {
                if pos + 1 >= self.chars.len()
                    || (self.chars[pos + 1] == '{' && pos + 2 >= self.chars.len())
                {
                    self.parked = true;
                    break;
                }
            }
            match self.chars[pos] {
                ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => {
                    self.pos = pos + 1;
                    self.at_word_start = true;
                }
                // parse.y:3631 shell_getc: `#' at a token start discards to
                // EOL outside every quote state; the same rule as the batch
                // walker (expand_comsub_alias_bodies). Without this, an
                // apostrophe in a comment ("modernish's") opens a phantom
                // string that parks the phase across whole spans of input.
                '#' if self.at_word_start => {
                    if !final_pass && !self.chars[pos..].contains(&'\n') {
                        self.parked = true;
                        break;
                    }
                    while self.pos < self.chars.len() && self.chars[self.pos] != '\n' {
                        self.pos += 1;
                    }
                }
                '\\' => {
                    if pos + 1 >= self.chars.len() && !final_pass {
                        self.parked = true;
                        break;
                    }
                    self.pos = (pos + 2).min(self.chars.len());
                    self.at_word_start = false;
                }
                '$' if self.chars.get(pos + 1) == Some(&'$') => {
                    self.pos = pos + 2;
                    self.at_word_start = false;
                }
                '$' if self.chars.get(pos + 1) == Some(&'\'') => {
                    // ANSI-C `$'...'`: `\'` inside is an escaped quote, not
                    // the close — single_quote_end would end it at `')`.
                    self.pos = skip_ansi_quote(&self.chars, pos + 2);
                    self.at_word_start = false;
                }
                '\'' if !self.in_double => match single_quote_end(&self.chars, pos) {
                    Some(end) => {
                        self.pos = end;
                        self.at_word_start = false;
                    }
                    None if !final_pass => {
                        self.parked = true;
                        rescan_park = true;
                        break;
                    }
                    None => {
                        self.pos = self.chars.len();
                        self.at_word_start = false;
                    }
                },
                '"' => {
                    self.in_double = !self.in_double;
                    self.pos = pos + 1;
                    self.at_word_start = false;
                }
                '`' if !self.in_double => match backtick_end(&self.chars, pos) {
                    Some(end) => {
                        self.pos = end;
                        self.at_word_start = false;
                    }
                    None if !final_pass => {
                        self.parked = true;
                        rescan_park = true;
                        break;
                    }
                    None => {
                        self.pos = self.chars.len();
                        self.at_word_start = false;
                    }
                },
                '$' if self.chars.get(pos + 1) == Some(&'(') => {
                    // Park BEFORE any mutation while the unit's extent
                    // is not decidable from the fed text; once the
                    // extent is real, every extent the splice derives
                    // either closes inside the fed text too (identical
                    // to the batch run) or misses — which poisons.
                    if !final_pass
                        && crate::lexer::skip_parenthesized_unit_corrected(&self.chars, pos + 1)
                            .is_none()
                    {
                        self.parked = true;
                        rescan_park = true;
                        comsub_park = true;
                        break;
                    }
                    COMSUB_EXTENT_MISS.with(|flag| flag.set(false));
                    let mut changed = false;
                    let mut dummy_marks = Vec::new();
                    let mut dummy_records = Vec::new();
                    self.pos = splice_substitution_body(
                        &mut self.chars,
                        pos,
                        self.lookup,
                        self.posix,
                        &mut changed,
                        &mut dummy_marks,
                        &mut dummy_records,
                        extent_paren_tracked,
                    );
                    self.at_word_start = false;
                    if !final_pass && COMSUB_EXTENT_MISS.with(|flag| flag.get()) {
                        self.poisoned = true;
                        self.parked = true;
                        break;
                    }
                }
                '$' if self.chars.get(pos + 1) == Some(&'{')
                    && self
                        .chars
                        .get(pos + 2)
                        .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|')) =>
                {
                    if !final_pass && skip_funsub_body(&self.chars, pos + 1).is_none() {
                        self.parked = true;
                        rescan_park = true;
                        comsub_park = true;
                        break;
                    }
                    COMSUB_EXTENT_MISS.with(|flag| flag.set(false));
                    let mut changed = false;
                    let mut dummy_marks = Vec::new();
                    let mut dummy_records = Vec::new();
                    self.pos = splice_substitution_body(
                        &mut self.chars,
                        pos,
                        self.lookup,
                        self.posix,
                        &mut changed,
                        &mut dummy_marks,
                        &mut dummy_records,
                        extent_funsub_tracked,
                    );
                    self.at_word_start = false;
                    if !final_pass && COMSUB_EXTENT_MISS.with(|flag| flag.get()) {
                        self.poisoned = true;
                        self.parked = true;
                        break;
                    }
                }
                _ => {
                    self.pos = pos + 1;
                    self.at_word_start = false;
                }
            }
            self.commit = self.pos;
        }
        if self.parked {
            self.park_pos = Some(self.pos);
            self.park_rescan = rescan_park;
            self.park_comsub = comsub_park;
            if rescan_park {
                self.retry_at = retry_deadline(self.chars.len(), self.pos);
            }
        } else {
            self.park_pos = None;
            self.park_rescan = false;
            self.park_comsub = false;
        }
    }
}

/// Scalar scanner state at the start of the word currently being
/// read, for the compound-assignment continuation rewind (see
/// MainAliasScanner::drive).
#[derive(Clone, Copy)]
struct ScanMark {
    last: Tok,
    last2: Tok,
    alexpnext: bool,
    casepat: bool,
    case_needed: usize,
    expect_in: usize,
    expect_in_cmd: Tok,
    cond: usize,
    open_brace: usize,
    compassign: usize,
    expect_heredoc: Option<bool>,
    bounds_len: usize,
    expanding_len: usize,
    splice_count: usize,
}

/// Streaming form of expand_aliases_in_source's main scan: the same
/// token walk over a buffer that grows by feeds, with end-of-input
/// decisions replaced by parks while more input may still arrive.
#[derive(Clone)]
struct MainAliasScanner<'a> {
    lookup: &'a AliasLookup<'a>,
    posix: bool,
    extglob: bool,
    buf: Vec<char>,
    pos: usize,
    commit: usize,
    released: usize,
    parked: bool,
    poisoned: bool,
    expanding: Vec<String>,
    bounds: Vec<Boundary>,
    alexpnext: bool,
    last: Tok,
    last2: Tok,
    casepat: bool,
    case_needed: usize,
    expect_in: usize,
    expect_in_cmd: Tok,
    cond: usize,
    open_brace: usize,
    expect_heredoc: Option<bool>,
    pending_heredocs: Vec<(String, bool)>,
    compassign: usize,
    unit_start: usize,
    mark: Option<ScanMark>,
    splice_count: usize,
    /// Span-proportional retry throttle for span-rescan parks (see
    /// ComsubAliasScanner's fields).
    park_pos: Option<usize>,
    park_rescan: bool,
    retry_at: usize,
    /// The current park was re-armed without a re-scan and is stale
    /// (see ComsubAliasScanner::park_stale).
    park_stale: bool,
}

impl<'a> MainAliasScanner<'a> {
    fn new(lookup: &'a AliasLookup<'a>, posix: bool) -> Self {
        Self {
            lookup,
            posix,
            // Same sampling instant as the batch pass: once, when the
            // scan starts (nothing executes during a gather, so the
            // flag cannot move mid-scan).
            extglob: super::parse_extended_glob(),
            buf: Vec::new(),
            pos: 0,
            commit: 0,
            released: 0,
            parked: false,
            poisoned: false,
            expanding: Vec::new(),
            bounds: Vec::new(),
            alexpnext: false,
            last: Tok::Start,
            last2: Tok::Start,
            casepat: false,
            case_needed: 0,
            expect_in: 0,
            expect_in_cmd: Tok::Start,
            cond: 0,
            open_brace: 0,
            expect_heredoc: None,
            pending_heredocs: Vec::new(),
            compassign: 0,
            unit_start: 0,
            mark: None,
            splice_count: 0,
            park_pos: None,
            park_rescan: false,
            retry_at: 0,
            park_stale: false,
        }
    }

    fn feed(&mut self, text: &str) {
        self.buf.extend(text.chars());
    }

    /// The committed output not yet handed out (chars before the
    /// commit watermark are final: splices only target the word
    /// currently being scanned, which starts at or after it).
    fn take_committed(&mut self) -> String {
        let out: String = self.buf[self.released..self.commit].iter().collect();
        self.released = self.commit;
        out
    }

    /// All output, committed or not (final pass only).
    fn rest(&self) -> String {
        self.buf[self.released..].iter().collect()
    }

    fn emit(&mut self, tok: Tok) {
        self.last2 = self.last;
        self.last = tok;
        self.alexpnext = false;
    }

    fn splice(
        &mut self,
        ws: usize,
        end: usize,
        word: &str,
        value: &str,
        expand_next: bool,
        fd_boundary: bool,
    ) {
        // The streaming output is String-only (take_committed returns no
        // marks), so expansion-newline tracking drops here — unobservable:
        // the only consumers of stream-expanded text are the gather's
        // completeness machines and the feeder-token reuse, which the
        // exec callers refuse whenever an expansion newline exists.
        let mut dropped_newlines = Vec::new();
        splice_alias_value(
            &mut self.buf,
            &mut self.bounds,
            &mut self.expanding,
            &mut dropped_newlines,
            ws,
            end,
            word,
            value,
            expand_next,
            fd_boundary,
        );
        self.splice_count += 1;
    }

    fn take_mark(&self) -> ScanMark {
        ScanMark {
            last: self.last,
            last2: self.last2,
            alexpnext: self.alexpnext,
            casepat: self.casepat,
            case_needed: self.case_needed,
            expect_in: self.expect_in,
            expect_in_cmd: self.expect_in_cmd,
            cond: self.cond,
            open_brace: self.open_brace,
            compassign: self.compassign,
            expect_heredoc: self.expect_heredoc,
            bounds_len: self.bounds.len(),
            expanding_len: self.expanding.len(),
            splice_count: self.splice_count,
        }
    }

    fn restore_mark(&mut self, mark: ScanMark) {
        self.last = mark.last;
        self.last2 = mark.last2;
        self.alexpnext = mark.alexpnext;
        self.casepat = mark.casepat;
        self.case_needed = mark.case_needed;
        self.expect_in = mark.expect_in;
        self.expect_in_cmd = mark.expect_in_cmd;
        self.cond = mark.cond;
        self.open_brace = mark.open_brace;
        self.compassign = mark.compassign;
        self.expect_heredoc = mark.expect_heredoc;
    }

    fn drive(&mut self, final_pass: bool) {
        self.parked = false;
        if self.poisoned {
            self.parked = true;
            self.park_stale = true;
            return;
        }
        if !final_pass
            && self.park_rescan
            && self.park_pos == Some(self.pos)
            && self.buf.len() < self.retry_at
        {
            self.parked = true;
            self.park_stale = true;
            return;
        }
        self.park_stale = false;
        let mut rescan_park = false;
        while self.pos < self.buf.len() {
            // shell_getc boundary pops (parse.y:2081 pop_string).
            while self.bounds.last().is_some_and(|b| self.pos >= b.end) {
                let Some(b) = self.bounds.pop() else {
                    break;
                };
                self.expanding.retain(|name| name != &b.expander);
                if b.expand_next {
                    self.alexpnext = true;
                }
            }
            if self.pos >= self.buf.len() {
                break;
            }
            let pos = self.pos;
            let c = self.buf[pos];
            if self.compassign > 0 {
                // Inside `NAME=( ... )` — see the batch scan for the
                // parse.y:7104 contract this mirrors.
                match c {
                    ' ' | '\t' | '\n' | ';' | '&' | '|' | '<' | '>' => self.pos = pos + 1,
                    '#' => {
                        // Comments are skipped by the reader, never token input.
                        if !final_pass && !self.buf[pos..].contains(&'\n') {
                            self.parked = true;
                            self.commit = self.unit_start;
                            break;
                        }
                        while self.pos < self.buf.len() && self.buf[self.pos] != '\n' {
                            self.pos += 1;
                        }
                    }
                    '(' => {
                        self.compassign += 1;
                        self.pos = pos + 1;
                    }
                    ')' => {
                        self.compassign -= 1;
                        self.pos = pos + 1;
                        if self.compassign == 0 {
                            let (cont, _) = scan_word(&self.buf, self.pos, self.extglob);
                            if cont >= self.buf.len() && !final_pass {
                                // The word glued to the closer is
                                // unterminated: rewind to the compound
                                // word's start when nothing spliced or
                                // popped since (the scan is then exactly
                                // reproducible), else poison.
                                if let Some(mark) = self.mark {
                                    if mark.splice_count == self.splice_count
                                        && mark.bounds_len == self.bounds.len()
                                        && mark.expanding_len == self.expanding.len()
                                    {
                                        self.restore_mark(mark);
                                        self.pos = self.unit_start;
                                    } else {
                                        self.poisoned = true;
                                    }
                                } else {
                                    self.poisoned = true;
                                }
                                self.parked = true;
                                rescan_park = true;
                                self.commit = self.unit_start;
                                break;
                            }
                            self.pos = cont;
                            self.emit(Tok::Assign);
                        }
                    }
                    _ => {
                        let ws = pos;
                        let (end, quoted) = scan_word(&self.buf, pos, self.extglob);
                        if end >= self.buf.len() && !final_pass {
                            self.parked = true;
                            rescan_park = true;
                            self.commit = self.unit_start;
                            break;
                        }
                        self.pos = end;
                        let word: String = self.buf[ws..end].iter().collect();
                        if self.alexpnext
                            && !quoted
                            && !self.expanding.iter().any(|name| name == &word)
                        {
                            if let Some((value, expand_next)) = (self.lookup)(&word) {
                                self.splice(ws, end, &word, &value, expand_next, false);
                                self.pos = ws;
                                continue;
                            }
                        }
                        self.emit(Tok::Word);
                    }
                }
                if self.compassign == 0 {
                    self.commit = self.pos;
                }
                continue;
            }
            match c {
                ' ' | '\t' => self.pos = pos + 1,
                '\n' => {
                    // After the line carrying a `<<` operator ends, the
                    // heredoc body lines are consumed verbatim; while
                    // more lines may arrive, an incomplete body line
                    // parks the whole newline (state snapshot first).
                    if !final_pass && !self.pending_heredocs.is_empty() {
                        let saved_heredocs = self.pending_heredocs.clone();
                        let (saved_last, saved_last2, saved_alexpnext) =
                            (self.last, self.last2, self.alexpnext);
                        self.emit(Tok::Newline);
                        self.pos = pos + 1;
                        if !self.consume_heredoc_bodies(false) {
                            self.pending_heredocs = saved_heredocs;
                            self.last = saved_last;
                            self.last2 = saved_last2;
                            self.alexpnext = saved_alexpnext;
                            self.pos = pos;
                            self.parked = true;
                            self.commit = pos;
                            break;
                        }
                    } else {
                        self.emit(Tok::Newline);
                        self.pos = pos + 1;
                        self.consume_heredoc_bodies(final_pass);
                    }
                    self.commit = self.pos;
                }
                '#' => {
                    if !final_pass && !self.buf[pos..].contains(&'\n') {
                        self.parked = true;
                        self.commit = pos;
                        break;
                    }
                    while self.pos < self.buf.len() && self.buf[self.pos] != '\n' {
                        self.pos += 1;
                    }
                    self.commit = self.pos;
                }
                ';' => {
                    if !final_pass
                        && (pos + 1 >= self.buf.len()
                            || (self.buf[pos + 1] == ';' && pos + 2 >= self.buf.len()))
                    {
                        self.parked = true;
                        self.commit = pos;
                        break;
                    }
                    if pos + 1 < self.buf.len() && self.buf[pos + 1] == ';' {
                        if pos + 2 < self.buf.len() && self.buf[pos + 2] == '&' {
                            self.emit(Tok::SemiSemiAnd);
                            self.casepat = true; // y.tab.c:6118
                            self.pos = pos + 3;
                        } else {
                            self.emit(Tok::SemiSemi);
                            self.casepat = true; // y.tab.c:6069
                            self.pos = pos + 2;
                        }
                    } else if pos + 1 < self.buf.len() && self.buf[pos + 1] == '&' {
                        self.emit(Tok::SemiAnd);
                        self.casepat = true; // y.tab.c:6118
                        self.pos = pos + 2;
                    } else {
                        self.emit(Tok::Semi);
                        self.pos = pos + 1;
                    }
                    self.commit = self.pos;
                }
                '&' => {
                    if !final_pass
                        && (pos + 1 >= self.buf.len()
                            || (self.buf[pos + 1] == '>' && pos + 2 >= self.buf.len()))
                    {
                        self.parked = true;
                        self.commit = pos;
                        break;
                    }
                    if pos + 1 < self.buf.len() && self.buf[pos + 1] == '&' {
                        self.emit(Tok::AndAnd);
                        self.pos = pos + 2;
                    } else if pos + 1 < self.buf.len() && self.buf[pos + 1] == '>' {
                        self.emit(Tok::RedirOp);
                        self.pos = pos
                            + if pos + 2 < self.buf.len() && self.buf[pos + 2] == '>' {
                                3
                            } else {
                                2
                            };
                    } else {
                        self.emit(Tok::And);
                        self.pos = pos + 1;
                    }
                    self.commit = self.pos;
                }
                '|' => {
                    if !final_pass && pos + 1 >= self.buf.len() {
                        self.parked = true;
                        self.commit = pos;
                        break;
                    }
                    if pos + 1 < self.buf.len() && self.buf[pos + 1] == '|' {
                        self.emit(Tok::OrOr);
                        self.pos = pos + 2;
                    } else if pos + 1 < self.buf.len() && self.buf[pos + 1] == '&' {
                        self.emit(Tok::BarAnd);
                        self.pos = pos + 2;
                    } else {
                        self.emit(Tok::Pipe);
                        self.pos = pos + 1;
                    }
                    self.commit = self.pos;
                }
                '(' => {
                    if !final_pass && pos + 1 >= self.buf.len() {
                        self.parked = true;
                        self.commit = pos;
                        break;
                    }
                    // parse_dparen (y.tab.c:7218)
                    if pos + 1 < self.buf.len() && self.buf[pos + 1] == '(' {
                        match match_dparen(&self.buf, pos) {
                            Some(end) => {
                                self.emit(Tok::ArithCmd);
                                self.pos = end;
                            }
                            None if !final_pass => {
                                self.parked = true;
                                rescan_park = true;
                                self.commit = pos;
                                break;
                            }
                            None => {
                                self.emit(Tok::LParen);
                                self.pos = pos + 1;
                            }
                        }
                    } else {
                        self.emit(Tok::LParen);
                        self.pos = pos + 1;
                    }
                    self.commit = self.pos;
                }
                ')' => {
                    if self.casepat {
                        self.casepat = false; // y.tab.c:6146
                    }
                    self.emit(Tok::RParen);
                    self.pos = pos + 1;
                    self.commit = self.pos;
                }
                '<' | '>' => {
                    if !final_pass
                        && (pos + 1 >= self.buf.len()
                            || (c == '<' && self.buf[pos + 1] == '<' && pos + 2 >= self.buf.len()))
                    {
                        self.parked = true;
                        self.commit = pos;
                        break;
                    }
                    if c == '<'
                        && self.buf.get(pos + 1) == Some(&'<')
                        && self.buf.get(pos + 2) != Some(&'<')
                    {
                        self.expect_heredoc = Some(self.buf.get(pos + 2) == Some(&'-'));
                    }
                    self.emit(Tok::RedirOp);
                    self.pos = pos + redir_op_len(&self.buf, pos);
                    self.commit = self.pos;
                }
                _ => {
                    // Word token: quoted regions and substitutions stay opaque.
                    let ws = pos;
                    self.unit_start = ws;
                    self.mark = Some(self.take_mark());
                    let (end, quoted) = scan_word(&self.buf, pos, self.extglob);
                    if end >= self.buf.len() && !final_pass {
                        // Unterminated word: nothing has been decided
                        // yet (scan_word is pure), so park in place.
                        self.parked = true;
                        rescan_park = true;
                        self.commit = ws;
                        break;
                    }
                    self.pos = end;
                    let word: String = self.buf[ws..end].iter().collect();

                    if self.compassign == 0
                        && self.last != Tok::RedirOp
                        && self.buf.get(self.pos) == Some(&'(')
                        && word.ends_with('=')
                        && is_assignment_syntax(&word)
                    {
                        self.compassign = 1;
                        self.pos += 1;
                        self.last2 = Tok::Word;
                        self.last = Tok::Word;
                        continue;
                    }

                    if self.last == Tok::RedirOp && !self.alexpnext {
                        if let Some(strip_tabs) = self.expect_heredoc.take() {
                            self.pending_heredocs
                                .push((dequote_heredoc_delimiter(&word), strip_tabs));
                        }
                        self.emit(Tok::RedirTarget);
                        self.commit = self.pos;
                        continue;
                    }

                    if (word.chars().all(|d| d.is_ascii_digit()) && !word.is_empty()
                        || is_var_redir_name(&word))
                        && self.pos < self.buf.len()
                        && (self.buf[self.pos] == '<' || self.buf[self.pos] == '>')
                        && !self.bounds.iter().any(|b| b.end == end)
                    {
                        self.emit(Tok::RedirOp);
                        self.pos += redir_op_len(&self.buf, self.pos);
                        self.commit = self.pos;
                        continue;
                    }

                    if self.cond > 0 && word == "]]" {
                        self.cond = self.cond.saturating_sub(1);
                        self.emit(Tok::CondEnd);
                        self.commit = self.pos;
                        continue;
                    }

                    if word == "in"
                        && ((self.last == Tok::Word
                            && matches!(self.last2, Tok::For | Tok::Case | Tok::Select))
                            || (self.expect_in > 0
                                && matches!(self.last, Tok::Word | Tok::Newline)))
                    {
                        if self.expect_in_cmd == Tok::Case {
                            self.casepat = true; // y.tab.c:5736
                            self.case_needed += 1;
                        }
                        self.expect_in = self.expect_in.saturating_sub(1);
                        self.expect_in_cmd = Tok::Start;
                        self.emit(Tok::In);
                        self.commit = self.pos;
                        continue;
                    }
                    if word == "do"
                        && self.last == Tok::Word
                        && matches!(self.last2, Tok::For | Tok::Select)
                    {
                        self.expect_in = self.expect_in.saturating_sub(1);
                        self.expect_in_cmd = Tok::Start;
                        self.emit(Tok::Do);
                        self.commit = self.pos;
                        continue;
                    }
                    if word == "esac" && self.case_needed > 0 && self.last == Tok::In {
                        self.case_needed -= 1;
                        self.casepat = false;
                        self.emit(Tok::Esac);
                        self.commit = self.pos;
                        continue;
                    }
                    if word == "-p" && self.last == Tok::Time {
                        self.emit(Tok::TimeOpt);
                        self.commit = self.pos;
                        continue;
                    }
                    if word == "--" && matches!(self.last, Tok::Time | Tok::TimeOpt) {
                        self.emit(Tok::TimeIgn);
                        self.commit = self.pos;
                        continue;
                    }

                    if self.posix {
                        if let Some(tok) = check_reserved_word(
                            &word,
                            quoted,
                            self.last,
                            &mut self.casepat,
                            &mut self.case_needed,
                            &mut self.expect_in,
                            &mut self.expect_in_cmd,
                            &mut self.open_brace,
                            &mut self.cond,
                        ) {
                            self.emit(tok);
                            self.commit = self.pos;
                            continue;
                        }
                    }

                    let eligible = self.alexpnext
                        || (self.cond == 0 && !self.casepat && command_pos(self.last, self.last2));
                    if eligible && !quoted && !self.expanding.iter().any(|name| name == &word) {
                        if let Some((value, expand_next)) = (self.lookup)(&word) {
                            self.splice(ws, end, &word, &value, expand_next, true);
                            self.pos = ws;
                            continue;
                        }
                    }

                    if self.last == Tok::RedirOp {
                        if let Some(strip_tabs) = self.expect_heredoc.take() {
                            self.pending_heredocs
                                .push((dequote_heredoc_delimiter(&word), strip_tabs));
                        }
                        self.emit(Tok::RedirTarget);
                        self.commit = self.pos;
                        continue;
                    }

                    if !self.posix {
                        if let Some(tok) = check_reserved_word(
                            &word,
                            quoted,
                            self.last,
                            &mut self.casepat,
                            &mut self.case_needed,
                            &mut self.expect_in,
                            &mut self.expect_in_cmd,
                            &mut self.open_brace,
                            &mut self.cond,
                        ) {
                            self.emit(tok);
                            self.commit = self.pos;
                            continue;
                        }
                    }
                    if self.cond > 0 {
                        self.emit(Tok::Word);
                        self.commit = self.pos;
                        continue;
                    }
                    if is_assignment_syntax(&word)
                        && command_pos(self.last, self.last2)
                        && !self.casepat
                    {
                        self.emit(Tok::Assign);
                    } else {
                        self.emit(Tok::Word);
                    }
                    self.commit = self.pos;
                }
            }
        }
        if self.compassign > 0 {
            // Stopped inside a compound-assignment word: its text is
            // not final yet, so the committed prefix is not the whole
            // expansion of what was fed.
            self.parked = true;
        }
        if self.parked {
            self.park_pos = Some(self.pos);
            self.park_rescan = rescan_park;
            if rescan_park {
                self.retry_at = retry_deadline(self.buf.len(), self.pos);
            }
        } else {
            self.park_pos = None;
            self.park_rescan = false;
            self.commit = self.pos;
        }
    }

    /// The batch scan's heredoc body consumption (the `'\n'` arm's
    /// inner loop): advance over body lines until each pending
    /// delimiter. With `final_pass` false, a body line whose
    /// terminator has not been fed yet returns false (park signal)
    /// BEFORE the line is consumed — its content could still grow,
    /// and the batch run compares the complete line; with final
    /// semantics the unterminated last line is compared as-is,
    /// exactly like the batch loop.
    fn consume_heredoc_bodies(&mut self, final_pass: bool) -> bool {
        while let Some((delimiter, strip_tabs)) = self.pending_heredocs.first().cloned() {
            let line_start = self.pos;
            let mut line_end = self.pos;
            while line_end < self.buf.len() && self.buf[line_end] != '\n' {
                line_end += 1;
            }
            if line_end >= self.buf.len() && !final_pass {
                return false;
            }
            let line: String = self.buf[line_start..line_end].iter().collect();
            let candidate = if strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line.as_str()
            };
            self.pos = (line_end + 1).min(self.buf.len());
            if candidate == delimiter {
                self.pending_heredocs.remove(0);
            }
            if line_end >= self.buf.len() {
                self.pending_heredocs.clear();
                break;
            }
        }
        true
    }
}

/// The two streaming phases chained: comsub-body pre-pass output
/// feeds the main scan. This is the source gather's alias-live arm
/// engine (rubash#1961): it produces the group's expansion
/// incrementally, line by line, so the completeness verdict can be
/// taken from the same parked machines the non-alias arm uses instead
/// of a whole-group re-expansion plus re-lex per candidate line.
#[derive(Clone)]
pub(crate) struct AliasStreamScanner<'a> {
    lookup: &'a AliasLookup<'a>,
    posix: bool,
    pre: ComsubAliasScanner<'a>,
    main: MainAliasScanner<'a>,
    poisoned: bool,
    /// Everything ever fed (the poisoned finish path re-expands it
    /// with the batch entry point).
    fed: String,
    /// Chars already handed out through take_committed.
    taken: usize,
}

impl<'a> AliasStreamScanner<'a> {
    pub(crate) fn new(lookup: &'a AliasLookup<'a>, posix: bool) -> Self {
        Self {
            lookup,
            posix,
            pre: ComsubAliasScanner::new(lookup, posix),
            main: MainAliasScanner::new(lookup, posix),
            poisoned: false,
            fed: String::new(),
            taken: 0,
        }
    }

    /// Feed one raw line (with its '\n' when it has one) and advance
    /// both phases as far as the fed text decides.
    pub(crate) fn push_line(&mut self, line: &str) {
        self.fed.push_str(line);
        if self.poisoned {
            return;
        }
        self.pre.feed(line);
        self.pre.drive(false);
        if self.pre.poisoned {
            self.poisoned = true;
            return;
        }
        let stage = self.pre.take_output();
        if !stage.is_empty() {
            self.main.feed(&stage);
        }
        self.main.drive(false);
        if self.main.poisoned {
            self.poisoned = true;
        }
    }

    /// Newly committed expansion text since the last call.
    pub(crate) fn take_committed(&mut self) -> String {
        let out = self.main.take_committed();
        self.taken += out.chars().count();
        out
    }

    /// True while the expansion of everything fed so far is not fully
    /// decided (a phase is parked inside a unit, or a phase poisoned):
    /// callers must take completeness verdicts from the batch path.
    pub(crate) fn parked(&self) -> bool {
        self.poisoned || self.pre.parked || self.main.parked
    }

    /// Whether the current park is one where the batch verdict over
    /// the accumulated raw text can still answer "complete" while the
    /// streaming machines cannot see the text yet:
    ///   - a poisoned phase (its buffer may hold a partial rewrite
    ///     only the batch run can judge), or
    ///   - the pre-pass parked on a `$(` / `${ ` unit: the batch run
    ///     expands the truncated body as-is, and an alias value inside
    ///     it can contribute the unit's closer (the documented
    ///     `short='echo ok 8 )'` shape), completing the text early.
    ///   - either phase's park is STALE (park_stale): the park was
    ///     re-armed by the retry throttle without a re-scan, so it
    ///     describes the text as of an earlier feed — the span it
    ///     parked on may have closed in text fed since, and only the
    ///     batch verdict over the accumulated text can tell. Reading
    ///     a stale park as "unterminated by construction" is the
    ///     rubash#2653 defect: the gather swallowed the rest of the
    ///     script into one read unit behind a multi-line alias
    ///     definition whose closing line it never re-scanned.
    /// Every other park is current and leaves an unterminated unit IN
    /// the batch expansion itself (an open quote, backtick, word,
    /// compound assignment, or `((` in the produced text, an operator
    /// or `$` at the very end of input), where the batch needs-more
    /// scan is positive by construction — the caller answers those
    /// candidates "needs more" outright instead of paying for the scan.
    pub(crate) fn park_needs_batch(&self) -> bool {
        self.poisoned
            || (self.pre.parked && self.pre.park_comsub)
            || (self.pre.parked && self.pre.park_stale)
            || (self.main.parked && self.main.park_stale)
    }

    /// Flush with end-of-input semantics and return the expansion
    /// remainder not yet taken. Concatenated with everything
    /// previously taken from take_committed, this is exactly
    /// expand_aliases_in_source over all fed input.
    pub(crate) fn finish(mut self) -> String {
        if self.poisoned {
            // A poisoned phase may have partially rewritten its
            // buffer in ways only the full input can judge; the
            // committed prefix handed out so far is final by the
            // commit contract, so the batch expansion of everything
            // fed, minus that prefix, is the exact remainder.
            let full = expand_aliases_in_source(&self.fed, self.lookup, self.posix);
            return full.chars().skip(self.taken).collect();
        }
        self.pre.drive(true);
        let stage = self.pre.take_output();
        if !stage.is_empty() {
            self.main.feed(&stage);
        }
        self.main.drive(true);
        self.main.rest()
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup_for(
        table: HashMap<&'static str, (&'static str, bool)>,
    ) -> impl Fn(&str) -> Option<(String, bool)> {
        move |word: &str| {
            table
                .get(word)
                .map(|(value, next)| (value.to_string(), *next))
        }
    }

    /// Drive the streaming scanner line by line over `source` and
    /// assert the streaming contract against the batch expander:
    /// committed output is always a prefix of the batch expansion of
    /// the input fed so far; whenever the scanner is not parked it is
    /// EXACTLY that expansion; the final flush completes it.
    fn assert_stream_matches_batch(source: &str, lookup: &AliasLookup<'_>, posix: bool) {
        let mut scanner = AliasStreamScanner::new(lookup, posix);
        let mut committed = String::new();
        let mut fed = String::new();
        for line in source.split_inclusive('\n') {
            scanner.push_line(line);
            committed.push_str(&scanner.take_committed());
            fed.push_str(line);
            let batch = expand_aliases_in_source(&fed, lookup, posix);
            assert!(
                batch.starts_with(&committed),
                "committed {committed:?} is not a prefix of batch {batch:?} after feeding {fed:?}"
            );
            if !scanner.parked() {
                assert_eq!(
                    committed, batch,
                    "unparked committed output must equal the batch expansion after {fed:?}"
                );
            }
        }
        committed.push_str(&scanner.finish());
        assert_eq!(
            committed,
            expand_aliases_in_source(source, lookup, posix),
            "final streaming expansion must equal the batch expansion of {source:?}"
        );
    }

    fn std_table() -> HashMap<&'static str, (&'static str, bool)> {
        HashMap::from([
            ("ll", ("ls -l", false)),
            ("ec", ("echo", false)),
            ("switch", ("case", false)),
            ("foo", ("echo 'Error:", false)),
            ("c", ("< ", false)),
            ("trail", ("echo ", true)),
            ("nums", ("echo 0", false)),
            ("self", ("self -x", false)),
        ])
    }

    #[test]
    fn stream_matches_batch_plain_and_chains() {
        let table = lookup_for(std_table());
        let lookup = &table as &AliasLookup<'_>;
        assert_stream_matches_batch("ll /tmp\nec hi there\n", lookup, false);
        assert_stream_matches_batch("trail ll\nec one; ll two &\n", lookup, false);
        assert_stream_matches_batch("self again\nnums>&2\n", lookup, false);
        assert_stream_matches_batch("echo no aliases here\nplain words stay\n", lookup, false);
    }

    #[test]
    fn stream_matches_batch_values_spanning_lines() {
        let table = lookup_for(std_table());
        let lookup = &table as &AliasLookup<'_>;
        // Unclosed quote inside the value continues into the next line.
        assert_stream_matches_batch("foo bar'\nfoo baz\n", lookup, false);
        // Value-introduced redirection operator takes the next word as target.
        assert_stream_matches_batch("ec a2 c file\n", lookup, false);
    }

    /// rubash#3813: the streaming phases must agree with the batch
    /// expander on the alias-introduced group whose comsub body holds a
    /// `#` comment with an odd number of apostrophes — the batch twin
    /// used to swallow the closing alias `E` behind a phantom quote,
    /// and the streaming pre-pass (which already skips comments via
    /// skip_parenthesized_unit_corrected) must not diverge from it.
    #[test]
    fn stream_matches_batch_comsub_comment_quote() {
        let mut raw = std_table();
        raw.insert("T", ("{ f() {", false));
        raw.insert("E", ("}; }", false));
        let table = lookup_for(raw);
        let lookup = &table as &AliasLookup<'_>;
        assert_stream_matches_batch(
            "T\n  v=$(echo hi # don't\n)\n  echo \"v=[$v]\"\nE\nf\necho done\n",
            lookup,
            false,
        );
        // Funsub twin: the `${ ... }` body with the same comment shape.
        assert_stream_matches_batch(
            "T\n  v=${ echo hi # don't\n}\n  echo \"v=[$v]\"\nE\nf\necho done\n",
            lookup,
            false,
        );
    }

    /// rubash#2653: a multi-line alias DEFINITION read while the
    /// table is live parks the pre-pass on its open quote. The park
    /// must retire once the closing line is fed — a throttle deadline
    /// with a 2048-char floor stranded it for the rest of any shorter
    /// input, and park_needs_batch did not cover the stale park, so
    /// the grouped driver's gather read it as "unterminated by
    /// construction" and swallowed the rest of the script into one
    /// read unit. After the closing line the scanner must either be
    /// unparked or owe the caller a batch verdict, and the released
    /// text must total exactly the batch expansion.
    #[test]
    fn multiline_alias_definition_park_retires_on_closing_line() {
        let mut raw: HashMap<&'static str, (&'static str, bool)> = HashMap::new();
        raw.insert("foo1", ("echo one; echo two", false));
        raw.insert("foo2", ("echo three\necho four", false));
        let table = lookup_for(raw);
        let lookup = &table as &AliasLookup<'_>;
        let mut scanner = AliasStreamScanner::new(lookup, false);
        scanner.push_line("alias foo1='echo one; echo two'\n");
        scanner.push_line("alias foo2='echo three\n");
        assert!(
            scanner.parked(),
            "the open quote of the multi-line definition parks the scanner"
        );
        scanner.push_line("echo four'\n");
        assert!(
            !scanner.parked() || scanner.park_needs_batch(),
            "the closing line retires the park or marks it batch-owed"
        );
        let fed = "alias foo1='echo one; echo two'\nalias foo2='echo three\necho four'\n";
        let mut total = scanner.take_committed();
        total.push_str(&scanner.finish());
        assert_eq!(total, expand_aliases_in_source(fed, lookup, false));
    }

    #[test]
    fn stream_matches_batch_comsub_bodies() {
        let table = lookup_for(std_table());
        let lookup = &table as &AliasLookup<'_>;
        assert_stream_matches_batch("x=$(ec inner)\nec $x\n", lookup, false);
        assert_stream_matches_batch(
            "out=$(switch foo in\n  foo) ec hit ;;\nesac)\n",
            lookup,
            false,
        );
        assert_stream_matches_batch("y=$(ec one\nec two)\nll\n", lookup, false);
        assert_stream_matches_batch("z=${ ec funsub; }\n", lookup, false);
    }

    #[test]
    fn stream_matches_batch_heredocs() {
        let table = lookup_for(std_table());
        let lookup = &table as &AliasLookup<'_>;
        assert_stream_matches_batch(
            "cat <<EOF\nll not expanded in body\n$(ec in body phase)\nEOF\nll after\n",
            lookup,
            false,
        );
        assert_stream_matches_batch("cat <<-'EOT'\n\tbody\n\tEOT\nec done\n", lookup, false);
        assert_stream_matches_batch(
            "ec start <<A && cat <<B\nbody a\nA\nbody b\nB\n",
            lookup,
            false,
        );
    }

    #[test]
    fn stream_matches_batch_compound_assign_and_cond() {
        let table = lookup_for(std_table());
        let lookup = &table as &AliasLookup<'_>;
        assert_stream_matches_batch("arr=(one ll three)\nec ${arr[1]}\n", lookup, false);
        assert_stream_matches_batch("arr=(\n  ec elem\n  two\n)\nll\n", lookup, false);
        assert_stream_matches_batch("[[ ll == ll ]] && ec yes\n", lookup, false);
        assert_stream_matches_batch("case x in\n  a) ec A ;;\n  *) ll ;;\nesac\n", lookup, false);
    }

    #[test]
    fn stream_matches_batch_multiline_units() {
        let table = lookup_for(std_table());
        let lookup = &table as &AliasLookup<'_>;
        // Unclosed quote across lines, continued words, open comsub.
        assert_stream_matches_batch("ec 'one\ntwo'\nll\n", lookup, false);
        assert_stream_matches_batch("ec a \\\n  b\n", lookup, false);
        assert_stream_matches_batch("ec $(nested $(deep)\nspan)\n", lookup, false);
        assert_stream_matches_batch("((arith + 1))\nec after\n", lookup, false);
        assert_stream_matches_batch("(ec sub\nshell)\n", lookup, false);
    }

    #[test]
    fn stream_matches_batch_posix_order() {
        let mut table = std_table();
        table.insert("for", ("echo", false));
        let table = lookup_for(table);
        let lookup = &table as &AliasLookup<'_>;
        assert_stream_matches_batch("for i in a b; do ec $i; done\n", lookup, true);
        assert_stream_matches_batch("for i in a b; do ec $i; done\n", lookup, false);
    }
}
