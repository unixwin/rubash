use std::borrow::Cow;

use super::function_body_opener_signature;
use crate::lexer::{tokenize, Token, TokenKind};

pub fn stdin_source_needs_more(source: &str) -> bool {
    stdin_source_needs_more_posix(source, false)
}

/// The 1-based line (within `text`) on which the OUTERMOST keyword
/// compound that is still open at the end of `text` began, if any. The
/// keyword stack mirrors `stdin_source_needs_more_posix`'s discipline
/// (same push/pop pairs); token positions carry physical lines. Used by
/// the unclosed-diagnostics route in `run_source_impl` to find where
/// the FAILED command starts: a matched-pair construct (quote, `$(`,
/// ...) that dies at EOF inside an unclosed `if`/`while`/`{`/... makes
/// the whole compound the failed command in GNU's reader (parse.y
/// read_token fails inside the compound's own token read), so none of
/// the compound — and nothing else on its opening line — ever runs,
/// and the compound-EOF diagnostic is never printed (rubash#1589).
pub(crate) fn unclosed_compound_open_line(text: &str) -> Option<usize> {
    let tokens = tokenize(text);
    let mut stack: Vec<(&str, usize)> = Vec::new();
    for token in &tokens {
        // rubash#1721: structural keywords only (see
        // Token::structural_keyword) — an argument-position keyword
        // word is not an open compound.
        if !token.structural_keyword() {
            continue;
        }
        match token.value.as_str() {
            "case" => stack.push(("esac", token.position)),
            "if" => stack.push(("fi", token.position)),
            "for" | "select" | "while" | "until" => stack.push(("done", token.position)),
            "{" => stack.push(("}", token.position)),
            "(" => stack.push((")", token.position)),
            ")" => {
                if stack.last().map(|(closer, _)| *closer) == Some(")") {
                    stack.pop();
                }
            }
            "esac" | "fi" | "done" | "}"
                if stack.last().map(|(closer, _)| *closer) == Some(token.value.as_str()) =>
            {
                stack.pop();
            }
            _ => {}
        }
    }
    stack.first().map(|(_, line)| *line)
}

/// Advance an open `=~` parse_matched_pair scan depth over one token
/// (see the scan tracking in `stdin_source_needs_more_posix`). Keyword
/// `(`/`)` are the lexer's split points; an unquoted word's unescaped
/// parens count too (a `(' glued inside a word still opens the pair,
/// parse.y:5443); a quoted token's parens are data — the same admission
/// `merge_pattern_rhs_fragments`' unquoted_paren_delta uses. The depth
/// saturates at zero: once no pair is open, a `)' is word data.
fn advance_regexp_scan_depth(depth: isize, token: &crate::lexer::Token) -> isize {
    if token.kind == TokenKind::Keyword {
        return match token.value.as_str() {
            "(" => depth + 1,
            ")" => depth.saturating_sub(1),
            _ => depth,
        };
    }
    if token.raw != token.value {
        return depth;
    }
    let mut depth = depth;
    let mut escaped = false;
    for ch in token.raw.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}

/// POSIX-aware variant: `set -o posix` changes `'` scanning inside
/// `"${...}"` (Interp 221), which decides whether the input is complete.
pub fn stdin_source_needs_more_posix(source: &str, posix: bool) -> bool {
    // GAP-9 round 2 (niubash#863; captain adjudication): the
    // composition has a TERMINAL channel. The token walk's terminal
    // verdicts (stray `)`, foreign keyword closers, stray
    // `;;`-family) are GNU's read-time syntax errors — parse.y:6724
    // yyerror reports the token and resets the parser; the reader
    // does not read on in hope of a cure — so they override the text
    // half's continuation verdicts: `f() {\n)` is textually an
    // unclosed function body, but the stray `)` already ended the
    // read, and gathering more lines into the dead group only
    // buries the diagnostic (the niubash#482 wedge). Genuine
    // continuation signals from either half still yield needs-more
    // below; the parked-feeder fusion makes the same cut (see
    // GroupScanFeeder::token_level_terminal), keeping the two paths
    // in agreement.
    let verdict = token_walk_verdict(source);
    if verdict == TokenWalkVerdict::Terminal {
        return false;
    }
    if stdin_source_text_needs_more(source, posix) {
        return true;
    }
    // rubash#1573: an unterminated `[[` holds the group open (the
    // conditional is one command; see GroupScanFeeder::
    // token_level_needs_more for the parked-feeder arm of this rule —
    // both halves of the completeness test ask the scanner's PST_CONDCMD
    // state so their answers agree).
    if crate::lexer::source_ends_in_cond_command(source, posix) {
        return true;
    }
    verdict == TokenWalkVerdict::NeedsMore
}

/// The token-level half of `stdin_source_needs_more_posix` over one
/// whole text, in the three channels the composition keeps apart:
/// what the fresh token stream says about the text's completeness.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TokenWalkVerdict {
    /// Nothing open, nothing terminal: a complete unit.
    Complete,
    /// A construct is still open (keyword stack, `=~` scan,
    /// trailing connector, unread here-doc body): read on.
    NeedsMore,
    /// A token GNU's reader rejects at read time (stray `)`,
    /// foreign keyword closer, stray `;;`-family): the group is
    /// finished — as an error — however open the text still looks.
    Terminal,
}

fn token_walk_verdict(source: &str) -> TokenWalkVerdict {
    let tokens = tokenize(source);
    let mut stack = Vec::new();
    // parse.y:3119 gather_here_documents: at the newline the reader
    // drains every queued here-doc's body from the input stream
    // before the command counts as read (the calls ride the grammar
    // actions, parse.y:1266/1344/1362/1377), so a body the lexer
    // stamps unterminated means this read is still inside the body.
    // Body tokens are data, never grammar: they fold nothing, and
    // their text must never reach the stray-close arms below.
    let mut heredoc_pending = false;
    // parse.y:5443-5461 read_token_word under PST_REGEXP: once an
    // unquoted `(' opens parse_matched_pair inside a `=~' RHS word, the
    // reader consumes raw text until the balancing `)' — every following
    // token (a `]]' the lexer still emits, later lines' keywords, plain
    // words) is regex data, so the command cannot be complete while the
    // scan is open (rubash#1290 residual: the stdin group was submitted
    // after the `[[` line and the EOF diagnostic landed on the group's
    // own last line instead of the stream's EOF line). The lexer flags
    // the RHS fragments and counts only keyword parens for its own state
    // (it resets at a data `]]'), so the scan depth is re-derived here
    // from the fragment stream and then tracked across whatever follows.
    let mut regexp_scan_depth = 0isize;
    for token in &tokens {
        if token.kind == TokenKind::HereDocBody {
            if token.is_unterminated_heredoc_body() {
                heredoc_pending = true;
            }
            continue;
        }
        if regexp_scan_depth > 0 {
            regexp_scan_depth = advance_regexp_scan_depth(regexp_scan_depth, token);
            continue;
        }
        // `=~` RHS fragments are word data, never grammar tokens.
        if token.regexp_rhs_fragment {
            regexp_scan_depth = advance_regexp_scan_depth(0, token);
            continue;
        }
        // `;;`/`;&`/`;;;&` tokenize as Word: legal only inside a `case` or
        // an arithmetic `( (` frame; anywhere else GNU's grammar rejects
        // them at read time — same terminal verdict as the stray `)`.
        if token.kind == TokenKind::Word
            && token.raw == token.value
            && matches!(token.value.as_str(), ";;" | ";&" | ";;&")
        {
            if !matches!(stack.last(), Some(&"esac") | Some(&")")) {
                return TokenWalkVerdict::Terminal;
            }
            continue;
        }
        // rubash#1721: only structural keywords fold — a keyword-spelled
        // argument word (`echo if', `command -vkb if' in a case clause)
        // is not a reserved word to GNU's reader (parse.y:3168
        // CHECK_FOR_RESERVED_WORD via parse.y:5899
        // reserved_word_acceptable; PST_CASEPAT parse.y:3177-3186), so
        // it pushes no phantom frame here either. Mirror of
        // GroupScanFeeder::fold_token.
        if !token.structural_keyword() {
            continue;
        }
        match token.value.as_str() {
            "case" => stack.push("esac"),
            "if" => stack.push("fi"),
            "for" | "select" | "while" | "until" => stack.push("done"),
            // `{` at command position opens a brace group that must see
            // its `}` — GNU reads until the closing brace (parse.y
            // brace_group), so a multi-line `{ ... }` keeps the group open.
            "{" => stack.push("}"),
            "(" => stack.push(")"),
            ")" => {
                if stack.last() == Some(&")") {
                    stack.pop();
                } else if !token.case_pattern_close {
                    // niubash#482: a `)` that closes no `(` and is not a
                    // case-pattern terminator is GNU's `syntax error near
                    // unexpected token `)'' at that token — the reader
                    // abandons the whole group (yyerror), so gathering can
                    // never produce a legal completion: the group ends here
                    // and the parser reports the stray close.
                    return TokenWalkVerdict::Terminal;
                }
            }
            "esac" | "fi" | "done" | "}" => {
                if stack.last() == Some(&token.value.as_str()) {
                    stack.pop();
                } else if matches!(stack.last(), Some(&"fi") | Some(&"done") | Some(&"}")) {
                    // Same family as the stray `)`: a foreign keyword
                    // closer under a keyword opener is GNU's read-time
                    // syntax error, never a future completion. Under
                    // `(`/case frames `done`/`fi`/`esac` are legal text
                    // (arithmetic, patterns) — keep gathering
                    // (niubash#482).
                    return TokenWalkVerdict::Terminal;
                }
            }
            _ => {}
        }
    }
    if regexp_scan_depth > 0 || !stack.is_empty() || heredoc_pending {
        return TokenWalkVerdict::NeedsMore;
    }
    // GNU parse.y grammar consumes the newline AFTER a binary connector as
    // part of the same production — `list1: list1 AND_AND newline_list
    // list1` (parse.y:1286), `... OR_OR newline_list ...` (parse.y:1288),
    // `pipeline: pipeline '|' newline_list pipeline` (parse.y:1471) and
    // BAR_AND (parse.y:1473-1474) — so input whose last significant token
    // is `&&`, `||`, `|`, or `|&` is an INCOMPLETE command: the reader
    // keeps reading (PS2) instead of submitting the truncated text, whose
    // parse would die with `syntax error: unexpected end of file`
    // (rubash#255: ble.sh line 28570, the file's first line-spanning `&&`).
    // `&` and `;` do NOT continue — they terminate the command
    // (parse.y:1290 `list1 '&' newline_list list1` completes $1 first).
    // tokenize emits one Semicolon with line_break=true per physical line,
    // so skip those trailing separators before inspecting the last token.
    // HereDocBody tokens are skipped too: the walk above already treats
    // body tokens as data that folds nothing (they are drained into the
    // redirection at the newline, parse.y:3120 gather_here_documents),
    // and a body sitting physically after a header line's trailing
    // connector (`cat <<EOF &&` + body + delimiter) must not mask that
    // connector — the AND_AND production is still open at the
    // delimiter line (rubash#3003). GroupScanFeeder::fold_token skips
    // body tokens the same way, keeping the two verdicts in agreement.
    let last_significant = tokens
        .iter()
        .rev()
        .find(|token| {
            !(token.kind == TokenKind::Semicolon && token.line_break)
                && token.kind != TokenKind::HereDocBody
        })
        .map(|token| token.kind.clone());
    if matches!(
        last_significant,
        Some(TokenKind::And)
            | Some(TokenKind::Or)
            | Some(TokenKind::Pipe)
            | Some(TokenKind::PipeErr)
    ) {
        TokenWalkVerdict::NeedsMore
    } else {
        TokenWalkVerdict::Complete
    }
}

/// The text-level (non-tokenizing) half of `stdin_source_needs_more_posix`:
/// the completeness signals computable without the token stream. The
/// incremental group reader pairs this with a parked `GroupScanFeeder`
/// (src/lexer/mod.rs), which maintains the token-level half's keyword
/// stack and trailing-connector answer across appended lines.
pub fn stdin_source_text_needs_more(source: &str, posix: bool) -> bool {
    if crate::lexer::has_unclosed_input_syntax_posix(source, posix) {
        return true;
    }
    // rubash#3229: an unclosed extglob pattern group keeps the reader
    // open (parse.y:5466-5489). Seeded closed here — `shopt` lines
    // inside the text itself open the scan's mirror; the parked
    // gather (GroupTextScans) seeds it with the executed state.
    if crate::lexer::unclosed_extglob_group_line(source, false).is_some() {
        return true;
    }
    // parse.y:5379-5384: trailing unquoted backslash keeps the physical line
    // open (PS2 continuation) -- the joined line is assembled later by the
    // lexer logical-line loop, which removes the backslash-newline pair.
    if crate::lexer::stdin_line_ends_with_continuation(source) {
        return true;
    }
    if stdin_source_is_function_signature(source) {
        return true;
    }
    if stdin_source_has_unclosed_function_body(source) {
        return true;
    }
    false
}

/// Net open-paren count for one command line, ignoring quoted spans and
/// comments (parse.y:3922: while LEX_INCOMMENT, "don't bother counting
/// parens" — a `#` at word start runs to EOL). Used by the history driver
/// to keep a group open across a heredoc declared inside a process
/// substitution.
pub fn line_paren_delta(line: &str) -> i64 {
    // perf21: both counted bytes must be present for a non-zero delta; a
    // byte-gate admission turns the quote-aware walk into a memcmp-speed
    // scan for the majority of lines (GNU parse.y:3557 read_token streams
    // the input once; the walk below is this port's substitute).
    let bytes = line.as_bytes();
    if !bytes.contains(&b'(') && !bytes.contains(&b')') {
        return 0;
    }
    let mut scan = CommentAwareScan::new();
    let mut depth = 0i64;
    for c in line.chars() {
        if scan.active(c) {
            if c == '(' {
                depth += 1;
            } else if c == ')' {
                depth -= 1;
            }
        }
    }
    depth
}

/// Net heredoc bodies still unread after processing `text`, which may span
/// multiple physical lines (an alias value can carry an entire heredoc:
/// `alias 'heredoc=cat <<EOF\nhello\nworld\nEOF'` — GNU reads the pushed
/// text on the same input stream, so the body lines inside it satisfy the
/// declaration and the next SOURCE line is normal input, parse.y:2055
/// push_string + here_document_to_fd). Lines consumed as body text are
/// never scanned for `<<` operators.
pub fn stdin_heredoc_declarations(text: &str) -> Vec<(String, bool)> {
    let mut state = HeredocScanState::default();
    stdin_heredoc_declarations_with_state(text, &mut state)
}

/// stdin_heredoc_declarations with the caller's scan state: the
/// line-at-a-time drivers (interactive reader, stdin script reader) pass a
/// state that lives as long as their pending group, so a quote or
/// substitution opened on one line still suppresses `<<` on the
/// continuation lines (rubash#3962).
pub(super) fn stdin_heredoc_declarations_with_state(
    text: &str,
    state: &mut HeredocScanState,
) -> Vec<(String, bool)> {
    let mut pending: Vec<(String, bool)> = Vec::new();
    for line in text.split('\n') {
        if let Some((delimiter, strip_tabs)) = pending.first().cloned() {
            let candidate = if strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if candidate == delimiter {
                pending.remove(0);
            }
            continue;
        }
        pending.extend(scan_heredoc_operators_with_state(line, state));
    }
    pending
}

/// rubash#351 oracle: the first line of `input` whose heredoc delimiter word
/// leaves a quote open, with that quote character and the 1-based line.
pub fn heredoc_delimiter_unclosed_quote(input: &str) -> Option<(char, usize)> {
    let mut state = HeredocScanState::default();
    for (line_index, line) in input.split('\n').enumerate() {
        let (_, unclosed) = scan_heredoc_operators_full(line, &mut state);
        if let Some(quote) = unclosed {
            return Some((quote, line_index + 1));
        }
    }
    None
}

/// Cross-line lexical context for the heredoc-declaration scan. GNU
/// read_token lexes `<<` at token level only — the `case '<'` arm
/// (parse.y:3692-3701) returning LESS_LESS / LESS_LESS_MINUS /
/// LESS_LESS_LESS, each later registered by push_heredoc (parse.y:3106).
/// Inside a word, quote or substitution body — the state read_token_word
/// (parse.y:5305) carries across a physical line — `<<` is literal text
/// and declares nothing. The scan previously carried only the `((`/`$((`
/// arithmetic depth, so a `<<` on a line that began inside an open
/// `"`/`'`/`$(`/`` ` ``/`${` span declared a phantom heredoc whose body
/// never arrived, gluing the rest of the file into one incomplete group
/// (rubash#3962).
#[derive(Clone, Debug, Default)]
pub struct HeredocScanState {
    /// Open contexts at the current scan point, innermost last. Empty is
    /// token-level state, where `<<` is a redirection operator.
    contexts: Vec<HeredocScanContext>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeredocScanContext {
    /// `'…` or `$'…` body. `ansi` marks the ANSI-C form, whose `\` escapes
    /// the next char (parse.y:3992 LEX_PASSNEXT under P_ALLOWESC), so
    /// `\'` does not close.
    SingleQuote { ansi: bool },
    /// `"…` or `$"…` body: `\` escapes the next char (the CBSDQUOTE table
    /// behind parse.y:5384-5387) and `$(` / `${` / `` ` `` open live
    /// nested contexts (read_token_word's dstack recursion through
    /// parse_matched_pair, parse.y:3877).
    DoubleQuote,
    /// `` ` `` … `` ` `` body: collected verbatim for the inner reparse —
    /// a `<<` inside belongs to that reparse, never to this reader.
    Backquote,
    /// `$(`, `<(`, `>(` or bare `(` … `)`: operator-live — a `<<` inside
    /// is a real redirection whose body gathers from this same input
    /// stream (parse.y:3120 gather_here_documents).
    Live,
    /// `${` … `}` body: expansion word text — `<<` inside is data
    /// (parse.y:3877 parse_matched_pair); nested `$(`/`${`/quotes/`` ` ``
    /// still nest.
    Brace,
    /// `((` / `$((` … `))` body at the carried paren depth: `<<` inside
    /// is the shift operator (parse.y:3727-3728 parse_dparen).
    Arith(i64),
}

/// One physical line of the driver's heredoc-declaration scan, carrying the
/// lexical contexts a multi-line `((`/quote/substitution leaves open so a
/// continuation line is judged by its real context, not as token-level
/// text.
pub fn stdin_heredoc_line_declarations(
    line: &str,
    state: &mut HeredocScanState,
) -> Vec<(String, bool)> {
    scan_heredoc_operators_with_state(line, state)
}

fn scan_heredoc_operators_with_state(
    line: &str,
    state: &mut HeredocScanState,
) -> Vec<(String, bool)> {
    scan_heredoc_operators_full(line, state).0
}

/// scan_heredoc_operators_with_state plus the unterminated-quote signal of
/// the delimiter word (rubash#351): GNU read_token_word (parse.y:5419-5437)
/// reads the here-document delimiter as an ordinary WORD, so a quote that
/// never closes keeps the read open to EOF — no heredoc is declared and the
/// parser dies with `unexpected EOF while looking for matching `q''.
/// Whether the quote char at `pos` is `$'`-prefixed (ANSI-C quoting): a
/// `$` immediately before it that is not itself escaped — an odd `\` run
/// before the `$` escapes it instead (parse.y:5366-5398 backslash arm).
fn dollar_quote_prefix(chars: &[char], pos: usize) -> bool {
    if pos == 0 || chars[pos - 1] != '$' {
        return false;
    }
    let mut dollars = 0usize;
    let mut j = pos;
    while j > 0 && chars[j - 1] == '$' {
        dollars += 1;
        j -= 1;
    }
    let mut backslashes = 0usize;
    while j > 0 && chars[j - 1] == '\\' {
        backslashes += 1;
        j -= 1;
    }
    let effective_dollars = if backslashes % 2 == 1 {
        dollars.saturating_sub(1)
    } else {
        dollars
    };
    effective_dollars % 2 == 1
}

fn quote_context(chars: &[char], pos: usize) -> HeredocScanContext {
    if chars[pos] == '"' {
        HeredocScanContext::DoubleQuote
    } else {
        HeredocScanContext::SingleQuote {
            ansi: dollar_quote_prefix(chars, pos),
        }
    }
}

fn scan_heredoc_operators_full(
    line: &str,
    state: &mut HeredocScanState,
) -> (Vec<(String, bool)>, Option<char>) {
    // perf21 byte admission: an empty context stack plus a line with no
    // byte that can declare `<<` or open a context cannot move the state,
    // so skip the char materialization entirely (GNU read_token streams
    // the input once; this walk is the gather's per-line substitute).
    if state.contexts.is_empty()
        && !line
            .bytes()
            .any(|b| matches!(b, b'<' | b'(' | b'\'' | b'"' | b'`' | b'$'))
    {
        return (Vec::new(), None);
    }
    // GNU read_token_word (parse.y:5419-5437) reads the heredoc delimiter
    // as an ordinary WORD: a quote that never closes keeps reading lines
    // until EOF, where the word read FAILS with `unexpected EOF while
    // looking for matching `q'' and NO heredoc is ever declared — the
    // redirection never gathers a body (rubash#351: `cat <<'E` + line `E`
    // was silently accepted as delimiter E with an EOF warning). An
    // unterminated quote in the delimiter therefore suppresses the
    // declaration and is reported for the EOF diagnostic.
    let mut unclosed_delimiter_quote: Option<char> = None;
    let chars: Vec<char> = line.chars().collect();
    let mut declarations = Vec::new();
    let mut expect_delim: Option<bool> = None;
    let mut i = 0usize;
    // Command-position tracking for the `((` dispatch, mirroring GNU
    // parse_dparen's reserved_word_acceptable gate: a line start, an
    // operator boundary, or a command keyword puts a following `((` in
    // command position.
    let mut at_command = true;
    'line: while i < chars.len() {
        // Resume inside whatever an earlier line (or span of this line)
        // left open: `<<` is an operator only at token level
        // (parse.y:3692-3701); every other context consumes its span
        // without declarations (rubash#3962).
        match state.contexts.last().copied() {
            Some(HeredocScanContext::SingleQuote { ansi }) => {
                while i < chars.len() {
                    let ch = chars[i];
                    i += 1;
                    if ch == '\'' {
                        state.contexts.pop();
                        break;
                    }
                    if ansi && ch == '\\' {
                        i += 1;
                    }
                }
                continue 'line;
            }
            Some(HeredocScanContext::DoubleQuote) => {
                while i < chars.len() {
                    match chars[i] {
                        '"' => {
                            state.contexts.pop();
                            i += 1;
                            break;
                        }
                        '\\' => i += 2,
                        '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                            state.contexts.push(HeredocScanContext::Arith(2));
                            i += 3;
                            break;
                        }
                        '$' if chars.get(i + 1) == Some(&'(') => {
                            state.contexts.push(HeredocScanContext::Live);
                            i += 2;
                            break;
                        }
                        '$' if chars.get(i + 1) == Some(&'{') => {
                            state.contexts.push(HeredocScanContext::Brace);
                            i += 2;
                            break;
                        }
                        '`' => {
                            state.contexts.push(HeredocScanContext::Backquote);
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                continue 'line;
            }
            Some(HeredocScanContext::Backquote) => {
                while i < chars.len() {
                    let ch = chars[i];
                    i += 1;
                    if ch == '`' {
                        state.contexts.pop();
                        break;
                    }
                    if ch == '\\' {
                        i += 1;
                    }
                }
                continue 'line;
            }
            Some(HeredocScanContext::Brace) => {
                while i < chars.len() {
                    match chars[i] {
                        '}' => {
                            state.contexts.pop();
                            i += 1;
                            break;
                        }
                        '\\' => i += 2,
                        '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                            state.contexts.push(HeredocScanContext::Arith(2));
                            i += 3;
                            break;
                        }
                        '$' if chars.get(i + 1) == Some(&'(') => {
                            state.contexts.push(HeredocScanContext::Live);
                            i += 2;
                            break;
                        }
                        '$' if chars.get(i + 1) == Some(&'{') => {
                            state.contexts.push(HeredocScanContext::Brace);
                            i += 2;
                            break;
                        }
                        '`' => {
                            state.contexts.push(HeredocScanContext::Backquote);
                            i += 1;
                            break;
                        }
                        '\'' | '"' => {
                            state.contexts.push(quote_context(&chars, i));
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                continue 'line;
            }
            Some(HeredocScanContext::Arith(_)) => {
                // Arithmetic body: parens nest the span; `<<` is the
                // shift operator, never a heredoc. Quotes, `` ` ``,
                // `$(`/`${`/`$((` open real nested contexts (a `<<`
                // inside `$(` is live — its body gathers from this
                // stream).
                while i < chars.len() {
                    match chars[i] {
                        '\\' => i += 2,
                        '(' => {
                            if let Some(HeredocScanContext::Arith(d)) = state.contexts.last_mut() {
                                *d += 1;
                            }
                            i += 1;
                        }
                        ')' => {
                            let depth = match state.contexts.last_mut() {
                                Some(HeredocScanContext::Arith(d)) => {
                                    *d -= 1;
                                    *d
                                }
                                _ => 0,
                            };
                            i += 1;
                            if depth == 0 {
                                state.contexts.pop();
                                at_command = true;
                                break;
                            }
                        }
                        '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                            // Nested `$((` is still shift-suppressed
                            // arithmetic: fold it into this depth.
                            if let Some(HeredocScanContext::Arith(d)) = state.contexts.last_mut() {
                                *d += 2;
                            }
                            i += 3;
                        }
                        '$' if chars.get(i + 1) == Some(&'(') => {
                            state.contexts.push(HeredocScanContext::Live);
                            i += 2;
                            break;
                        }
                        '$' if chars.get(i + 1) == Some(&'{') => {
                            state.contexts.push(HeredocScanContext::Brace);
                            i += 2;
                            break;
                        }
                        '`' => {
                            state.contexts.push(HeredocScanContext::Backquote);
                            i += 1;
                            break;
                        }
                        '\'' | '"' => {
                            state.contexts.push(quote_context(&chars, i));
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                continue 'line;
            }
            Some(HeredocScanContext::Live) | None => {}
        }
        // Token level — also inside a Live context, where `<<` is a real
        // heredoc operator whose body this reader gathers.
        match chars[i] {
            ' ' | '\t' => i += 1,
            '#' => break,
            '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                // `$((` arithmetic expansion at token boundary: the body
                // is arithmetic text (parse.y read_token_word ->
                // parse_matched_pair), so `<<` there never declares.
                state.contexts.push(HeredocScanContext::Arith(2));
                i += 3;
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                // `$(` command substitution: operator-live — a `<<`
                // inside declares a heredoc gathered from this input
                // (parse.y:3120 gather_here_documents).
                state.contexts.push(HeredocScanContext::Live);
                i += 2;
                at_command = true;
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                state.contexts.push(HeredocScanContext::Brace);
                i += 2;
            }
            '(' if chars.get(i + 1) == Some(&'(') && at_command => {
                // Command-position `((` arithmetic command: parse_dparen
                // consumes the whole body before read_token's redirection
                // branch ever runs (parse.y:3727-3728).
                state.contexts.push(HeredocScanContext::Arith(2));
                i += 2;
            }
            '(' => {
                // Subshell `(`, procsub `<(`/`>(` (the `<`/`>` already
                // scanned) or function-header parens: the `)` closer
                // tracks the context so text after it scans token-level
                // again.
                state.contexts.push(HeredocScanContext::Live);
                i += 1;
                at_command = true;
            }
            ')' => {
                if matches!(state.contexts.last(), Some(HeredocScanContext::Live)) {
                    state.contexts.pop();
                }
                i += 1;
                at_command = true;
            }
            '<' => {
                if chars.get(i + 1) == Some(&'<') {
                    match chars.get(i + 2) {
                        Some(&'<') => i += 3, // <<< herestring: no body
                        Some(&'-') => {
                            expect_delim = Some(true);
                            i += 3;
                        }
                        _ => {
                            expect_delim = Some(false);
                            i += 2;
                        }
                    }
                } else {
                    i += 1;
                }
                at_command = false;
            }
            '>' | '|' | '&' | ';' => {
                i += 1;
                at_command = true;
            }
            _ => {
                // One word, honoring quoting; comparison text is dequoted.
                let mut word = String::new();
                'word: while i < chars.len() {
                    match chars[i] {
                        ' ' | '\t' | '<' | '>' | '|' | '&' | ';' | '(' | ')' => break,
                        '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                            // `$((` arithmetic expansion is one atomic word
                            // piece (read_token_word -> parse_matched_pair):
                            // consume the whole span into the word so its
                            // shift operators never lex as `<<` redirections
                            // (parse.y:3727 keeps the body away from
                            // read_token's redirection branch). A span still
                            // open at end of line propagates its depth into
                            // the carried state so continuation lines keep
                            // the suppression; a nested `$(`/`${`/quote
                            // left open propagates as its own context.
                            let mut depth = 2i64;
                            word.push('$');
                            i += 1;
                            while i < chars.len() && depth > 0 {
                                match chars[i] {
                                    '\\' => {
                                        word.push(chars[i]);
                                        i += 1;
                                        if i < chars.len() {
                                            word.push(chars[i]);
                                            i += 1;
                                        }
                                    }
                                    '\'' | '"' | '`' => {
                                        let q = chars[i];
                                        let q_pos = i;
                                        word.push(q);
                                        i += 1;
                                        let mut closed = false;
                                        while i < chars.len() {
                                            let ch = chars[i];
                                            word.push(ch);
                                            i += 1;
                                            if ch == q {
                                                closed = true;
                                                break;
                                            }
                                            if q != '\'' && ch == '\\' && i < chars.len() {
                                                word.push(chars[i]);
                                                i += 1;
                                            }
                                        }
                                        if !closed {
                                            state.contexts.push(HeredocScanContext::Arith(depth));
                                            state.contexts.push(if q == '`' {
                                                HeredocScanContext::Backquote
                                            } else {
                                                quote_context(&chars, q_pos)
                                            });
                                            break 'word;
                                        }
                                    }
                                    '$' if chars.get(i + 1) == Some(&'(')
                                        && chars.get(i + 2) != Some(&'(') =>
                                    {
                                        // `$(` inside arith nests a live
                                        // command substitution — stack it
                                        // so its `<<` still declares.
                                        state.contexts.push(HeredocScanContext::Arith(depth));
                                        state.contexts.push(HeredocScanContext::Live);
                                        i += 2;
                                        break 'word;
                                    }
                                    '$' if chars.get(i + 1) == Some(&'{') => {
                                        state.contexts.push(HeredocScanContext::Arith(depth));
                                        state.contexts.push(HeredocScanContext::Brace);
                                        i += 2;
                                        break 'word;
                                    }
                                    '(' => {
                                        depth += 1;
                                        word.push(chars[i]);
                                        i += 1;
                                    }
                                    ')' => {
                                        depth -= 1;
                                        word.push(chars[i]);
                                        i += 1;
                                    }
                                    _ => {
                                        word.push(chars[i]);
                                        i += 1;
                                    }
                                }
                            }
                            if depth > 0 {
                                state.contexts.push(HeredocScanContext::Arith(depth));
                                break 'word;
                            }
                        }
                        '$' if chars.get(i + 1) == Some(&'{') => {
                            // `${` inside a word — one atomic word piece;
                            // a `<<` inside is expansion text
                            // (parse.y:3877 parse_matched_pair). Nested
                            // `${` and quoted/`` ` `` spans consume into
                            // the word; a nested `$(` is operator-live so
                            // it stacks under the brace context, and a
                            // span still open at end of line carries as
                            // a context.
                            word.push('$');
                            word.push('{');
                            i += 2;
                            let mut depth = 1i64;
                            while i < chars.len() && depth > 0 {
                                match chars[i] {
                                    '\\' => {
                                        word.push(chars[i]);
                                        i += 1;
                                        if i < chars.len() {
                                            word.push(chars[i]);
                                            i += 1;
                                        }
                                    }
                                    '$' if chars.get(i + 1) == Some(&'{') => {
                                        word.push('$');
                                        word.push('{');
                                        depth += 1;
                                        i += 2;
                                    }
                                    '$' if chars.get(i + 1) == Some(&'(')
                                        && chars.get(i + 2) != Some(&'(') =>
                                    {
                                        state.contexts.push(HeredocScanContext::Brace);
                                        state.contexts.push(HeredocScanContext::Live);
                                        i += 2;
                                        break 'word;
                                    }
                                    '}' => {
                                        depth -= 1;
                                        word.push(chars[i]);
                                        i += 1;
                                    }
                                    '\'' | '"' | '`' => {
                                        let q = chars[i];
                                        let q_pos = i;
                                        word.push(q);
                                        i += 1;
                                        let mut closed = false;
                                        while i < chars.len() {
                                            let ch = chars[i];
                                            word.push(ch);
                                            i += 1;
                                            if ch == q {
                                                closed = true;
                                                break;
                                            }
                                            if q != '\'' && ch == '\\' && i < chars.len() {
                                                word.push(chars[i]);
                                                i += 1;
                                            }
                                        }
                                        if !closed {
                                            state.contexts.push(HeredocScanContext::Brace);
                                            state.contexts.push(if q == '`' {
                                                HeredocScanContext::Backquote
                                            } else {
                                                quote_context(&chars, q_pos)
                                            });
                                            break 'word;
                                        }
                                    }
                                    _ => {
                                        word.push(chars[i]);
                                        i += 1;
                                    }
                                }
                            }
                            if depth > 0 {
                                state.contexts.push(HeredocScanContext::Brace);
                                break 'word;
                            }
                        }
                        '`' => {
                            // Backquote body: verbatim text for the inner
                            // reparse — a `<<` inside is that reparse's
                            // operator, never an outer declaration.
                            word.push('`');
                            i += 1;
                            let mut closed = false;
                            while i < chars.len() {
                                let ch = chars[i];
                                word.push(ch);
                                i += 1;
                                if ch == '`' {
                                    closed = true;
                                    break;
                                }
                                if ch == '\\' && i < chars.len() {
                                    word.push(chars[i]);
                                    i += 1;
                                }
                            }
                            if !closed {
                                state.contexts.push(HeredocScanContext::Backquote);
                                break 'word;
                            }
                        }
                        '\\' => {
                            i += 1;
                            if i < chars.len() {
                                word.push(chars[i]);
                                i += 1;
                            }
                        }
                        '\'' | '"' => {
                            let q = chars[i];
                            let q_pos = i;
                            i += 1;
                            while i < chars.len() && chars[i] != q {
                                if q == '"' && chars[i] == '\\' && i + 1 < chars.len() {
                                    i += 1;
                                }
                                word.push(chars[i]);
                                i += 1;
                            }
                            // Only the DELIMITER word (expect_delim still
                            // pending) carries the heredoc contract; an
                            // unclosed quote in any other word is the
                            // generic quote oracle's business (heredoc
                            // bodies are literal data).
                            if i >= chars.len() && expect_delim.is_some() {
                                unclosed_delimiter_quote = Some(q);
                            }
                            if i >= chars.len() {
                                // The quote keeps the WORD open across
                                // the line — carry its context so the
                                // continuation is not judged at token
                                // level (rubash#3962).
                                state.contexts.push(quote_context(&chars, q_pos));
                            }
                            i += 1;
                        }
                        _ => {
                            word.push(chars[i]);
                            i += 1;
                        }
                    }
                }
                // A following `((` is in command position only after these
                // keywords (GNU reserved_word_acceptable word set).
                at_command = i >= chars.len()
                    || matches!(
                        word.as_str(),
                        "if" | "then"
                            | "else"
                            | "elif"
                            | "while"
                            | "until"
                            | "do"
                            | "in"
                            | "case"
                            | "!"
                            | "time"
                            | "coproc"
                            | "function"
                    );
                if let Some(strip_tabs) = expect_delim.take() {
                    if !word.is_empty() && unclosed_delimiter_quote.is_none() {
                        declarations.push((word, strip_tabs));
                    }
                }
            }
        }
    }
    (declarations, unclosed_delimiter_quote)
}

/// Extract the NAME from the operand of a `function` keyword header.
/// parse.y:1056-1061 `function_def`: `FUNCTION WORD`, `FUNCTION WORD '(' ')'`
/// — the operand is the WORD plus at most the optional whitespace-separated
/// parens pair, so `function f()` / `function f ()` are headers awaiting a
/// body exactly like `function f` (parse.y:1058). Any trailing content
/// after the name or parens is not part of a bare header.
pub(super) fn function_keyword_operand_name(operand: &str) -> &str {
    let operand = operand.trim();
    match operand.strip_suffix(')') {
        Some(before) => before
            .trim_end()
            .strip_suffix('(')
            .map(str::trim_end)
            .unwrap_or(operand),
        None => operand,
    }
}

/// Strip every word-initial unquoted `#` comment SPAN — from the `#`
/// through end of line, the newline kept as the line separator — from a
/// function-head candidate text. GNU read_token's comment rule (the `#`
/// branch of read_token's fetch loop, parse.y:3631-3644: a `#` read at
/// token start, `!interactive || interactive_comments`, discards until
/// EOL) and read_token_word's word-start test (parse.y:3937-3940:
/// `retind == 0` or the previous word char is a newline or shellblank)
/// keep `function NAME<TAB># note` a function head awaiting its body —
/// the comment never becomes a token, so the group-completeness scanners
/// must not let it defeat the signature predicate (rubash#388).
///
/// Word-initial means token-initial: after IFS blanks AND after each
/// shell metacharacter `; & | ( ) < >` (every one of those is its own
/// single-character token in read_token's dispatch, so the next `#` is
/// fetched at token start — verified `f()# c` defines f, and
/// `echo a;#b` comments, on GNU 5.3.0 script files). A `#` glued into a
/// word (`d#x`) is name text; quote interiors are inert.
///
/// Spans are cut PER LINE, never to end of text: a head line's comment
/// hides only its own line, so a complete definition whose head carries
/// a comment still fails the head-only shape once its body lines
/// follow (cutting to end of text would glue the whole script into one
/// group — `function d # c\n{ :; }\nread x` must close at `}` so the
/// trailing `read` consumes the next script line like GNU).
pub(super) fn strip_word_initial_comment_spans(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut word_start = true;
    let mut stripped: Option<String> = None;
    let mut copy_from = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if escaped {
            escaped = false;
            word_start = false;
            index += 1;
            continue;
        }
        if single {
            if byte == b'\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            match byte {
                b'"' => double = false,
                b'\\' => escaped = true,
                _ => {}
            }
            index += 1;
            continue;
        }
        match byte {
            b'\\' => {
                escaped = true;
                word_start = false;
            }
            b'\'' => {
                single = true;
                word_start = false;
            }
            b'"' => {
                double = true;
                word_start = false;
            }
            b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|' | b'(' | b')' | b'<' | b'>' => {
                word_start = true
            }
            b'#' if word_start => {
                let out = stripped.get_or_insert_with(|| String::with_capacity(text.len()));
                out.push_str(&text[copy_from..index]);
                // The comment runs through EOL (parse.y:3634
                // discard_until('\n')); the newline itself stays as the
                // line separator.
                let mut end = index + 1;
                while end < bytes.len() && bytes[end] != b'\n' {
                    end += 1;
                }
                copy_from = end;
                index = end;
                continue;
            }
            _ => word_start = false,
        }
        index += 1;
    }
    match stripped {
        Some(mut out) => {
            out.push_str(&text[copy_from..]);
            Cow::Owned(out)
        }
        None => Cow::Borrowed(text),
    }
}

pub(super) fn stdin_source_is_function_signature(source: &str) -> bool {
    let stripped = strip_word_initial_comment_spans(source);
    let trimmed = stripped.trim();
    // `name ()` / `name()` signature: peel the trailing parens with
    // optional whitespace (`'a b c' ( )' is still a signature — GNU's
    // grammar accepts any WORD; validity is judged at exec time). A
    // `function f()` header also peels here, but `function f` is not a
    // single WORD — fall through to the keyword-form check below instead
    // of returning (parse.y:1056 FUNCTION WORD '(' ')' newline_list
    // function_body).
    if let Some(before_close) = trimmed.strip_suffix(')') {
        if let Some(name) = before_close.trim_end().strip_suffix('(') {
            if is_stdin_function_name(name.trim_end()) {
                return true;
            }
        }
    }

    // Keyword form: `function NAME`, `function NAME()`, `function NAME ()`.
    trimmed
        .strip_prefix("function ")
        .map(function_keyword_operand_name)
        .is_some_and(is_stdin_function_keyword_name)
}

fn stdin_source_has_unclosed_function_body(source: &str) -> bool {
    stdin_source_has_unclosed_function_delimited_body(source, '{')
        || stdin_source_has_unclosed_function_delimited_body(source, '(')
}

pub(super) fn stdin_source_has_unclosed_function_delimited_body(
    source: &str,
    delimiter: char,
) -> bool {
    let Some(open_delimiter) = first_unquoted_function_body_delimiter(source, delimiter) else {
        return false;
    };
    if unquoted_delimiter_depth(&source[open_delimiter..], delimiter) == 0 {
        return false;
    }

    let signature = source[..open_delimiter].trim_end();
    // Shared with the incremental FnBody scanner (perf9): the peeled
    // `name ()` form or the `function NAME` keyword form.
    function_body_opener_signature(signature)
}

/// `name ()` signature form: GNU accepts non-identifier words
/// (`11111 () { ...; }' is legal non-posix), but an `=`-bearing word is an
/// assignment-shaped token, not a name (`a=2 ()` is a syntax error).
/// `<( ... )` is lexed as one WORD in GNU (parse.y scans the
/// process-substitution shape inside a word), so `<( : ) () { }' is a
/// function named `<(:)' — allow the spaced form as a signature too;
/// validity is judged later by the executor.
pub(super) fn is_stdin_function_name(name: &str) -> bool {
    if name == "!!" || (name.starts_with("<(") && name.ends_with(')')) {
        return true;
    }
    // A fully quoted name is one WORD in GNU's grammar (`'a b c' () { }'
    // parses as a definition and is rejected by the executor).
    if name.len() > 1
        && (name.starts_with('\'') && name.ends_with('\'')
            || name.starts_with('"') && name.ends_with('"'))
    {
        return true;
    }
    !name.is_empty()
        && !name.chars().any(|ch| {
            ch.is_whitespace() || matches!(ch, '(' | ')' | '{' | '}' | ';' | '&' | '|' | '=')
        })
}

/// `function WORD` signature form: GNU function_def takes a single WORD
/// verbatim, so `=` and digit-leading names are legal (`function a=2`,
/// `function 11111`); only shell metacharacters end the word.
pub(super) fn is_stdin_function_keyword_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|ch| ch.is_whitespace() || matches!(ch, '(' | ')' | '{' | '}' | ';' | '&' | '|'))
}

/// Quote/comment-aware character classification for the text-layer
/// completeness scanners (`first_unquoted_char`,
/// `unquoted_delimiter_depth`, `line_paren_delta`).
///
/// GNU never lets comment text enter quote state: an unquoted `#` at the
/// start of a word discards the rest of the line (parse.y:3630 shell_getc
/// comment branch — `#` when `!interactive || interactive_comments` sets
/// PST_COMMENT and discards until EOL), and read_token_word only enters
/// LEX_INCOMMENT when the `#` begins a word (`retind == 0` or the previous
/// word char is a newline or shellblank, parse.y:3937-3940) — while
/// LEX_INCOMMENT is set, "don't bother counting parens or doing anything
/// else" (parse.y:3922-3931), so quote characters inside comments are
/// inert. Scanning raw text without that rule lets an apostrophe inside a
/// comment (`# DragonflyBSD's ...`, `# it's known`) toggle single-quote
/// state and corrupt the brace/paren depth — a complete function body is
/// then misjudged as an unclosed group (rubash#282: modernish _IN/sig).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CommentAwareScan {
    single: bool,
    double: bool,
    escaped: bool,
    in_comment: bool,
    prev: Option<char>,
}

impl CommentAwareScan {
    pub(super) fn new() -> Self {
        CommentAwareScan {
            single: false,
            double: false,
            escaped: false,
            in_comment: false,
            prev: None,
        }
    }

    /// Feed the next character; `true` when it is ACTIVE — unquoted,
    /// unescaped, and outside comment text — so the scanner may count it
    /// as a delimiter. Comment state ends at the newline itself, which is
    /// fed through normally on the next call.
    pub(super) fn active(&mut self, ch: char) -> bool {
        if self.in_comment {
            if ch == '\n' {
                self.in_comment = false;
                self.prev = Some('\n');
            }
            return false;
        }
        if self.escaped {
            self.escaped = false;
            self.prev = Some(ch);
            return false;
        }
        if self.single {
            if ch == '\'' {
                self.single = false;
            }
            self.prev = Some(ch);
            return false;
        }
        if ch == '\\' {
            self.escaped = true;
            self.prev = Some(ch);
            return false;
        }
        // parse.y:3937: `#` opens a comment only at word start.
        if ch == '#' && !self.double && self.prev.is_none_or(|p| p == '\n' || p == ' ' || p == '\t')
        {
            self.in_comment = true;
            self.prev = Some(ch);
            return false;
        }
        match ch {
            '\'' if !self.double => self.single = true,
            '"' if !self.double => self.double = true,
            '"' => self.double = false,
            _ => {}
        }
        let active = !self.single && !self.double && ch != '\'' && ch != '"';
        self.prev = Some(ch);
        active
    }
}

pub(super) fn first_unquoted_char(source: &str, target: char) -> Option<usize> {
    let mut scan = CommentAwareScan::new();
    for (index, ch) in source.char_indices() {
        if scan.active(ch) && ch == target {
            return Some(index);
        }
    }
    None
}

pub(super) fn first_unquoted_function_body_delimiter(source: &str, target: char) -> Option<usize> {
    let mut search_from = 0usize;
    while let Some(relative_index) = first_unquoted_char(&source[search_from..], target) {
        let index = search_from + relative_index;
        if target == '('
            && source[index + target.len_utf8()..]
                .trim_start()
                .starts_with(')')
        {
            search_from = index + target.len_utf8();
            continue;
        }
        return Some(index);
    }
    None
}

pub(super) fn unquoted_delimiter_depth(source: &str, open: char) -> usize {
    let close = match open {
        '{' => '}',
        '(' => ')',
        _ => return 0,
    };
    let mut scan = CommentAwareScan::new();
    let mut depth = 0usize;
    for ch in source.chars() {
        if scan.active(ch) {
            if ch == open {
                depth += 1;
            } else if ch == close {
                depth = depth.saturating_sub(1);
            }
        }
    }
    depth
}
