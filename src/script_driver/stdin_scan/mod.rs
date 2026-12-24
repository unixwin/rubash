mod function_scan;
mod heredoc;

pub(super) use function_scan::*;
pub use heredoc::*;

use super::GroupTextScans;
use crate::lexer::{tokenize, GroupScanFeeder, Token, TokenKind};
use function_scan::stdin_source_has_unclosed_function_body;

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
pub(crate) enum TokenWalkVerdict {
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
    let mut walk = TokenWalk::default();
    for token in &tokenize(source) {
        walk.fold(token);
    }
    walk.verdict(walk.last_significant.as_ref())
}

/// The fold `token_walk_verdict` runs over a token stream, held as a value
/// so the stdin reader can keep it parked between physical lines
/// (`StdinReadScan`) instead of re-walking the whole group for each one.
#[derive(Clone, Default)]
pub(crate) struct TokenWalk {
    stack: Vec<&'static str>,
    // parse.y:3119 gather_here_documents: at the newline the reader
    // drains every queued here-doc's body from the input stream
    // before the command counts as read (the calls ride the grammar
    // actions, parse.y:1266/1344/1362/1377), so a body the lexer
    // stamps unterminated means this read is still inside the body.
    // Body tokens are data, never grammar: they fold nothing, and
    // their text must never reach the stray-close arms below.
    heredoc_pending: bool,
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
    regexp_scan_depth: isize,
    /// Sticky: the walk stops at the first terminal token.
    terminal: bool,
    /// Kind of the last token that is neither a line-break separator nor
    /// a here-doc body.
    last_significant: Option<TokenKind>,
    /// `last_significant` as it was before the newest token, when that
    /// token is a `;`. `tokenize` drops one trailing `;` from its result,
    /// so a walk parked on an untrimmed stream reads this instead.
    before_trailing_semicolon: Option<Option<TokenKind>>,
}

impl TokenWalk {
    pub(crate) fn fold(&mut self, token: &Token) {
        self.before_trailing_semicolon =
            (token.kind == TokenKind::Semicolon).then(|| self.last_significant.clone());
        if self.terminal {
            return;
        }
        // HereDocBody tokens are skipped for the trailing connector: a
        // body sitting physically after a header line's trailing
        // connector (`cat <<EOF &&` + body + delimiter) must not mask that
        // connector — the AND_AND production is still open at the
        // delimiter line (rubash#3003). tokenize emits one Semicolon with
        // line_break=true per physical line, so those are skipped too.
        if !(token.kind == TokenKind::Semicolon && token.line_break)
            && token.kind != TokenKind::HereDocBody
        {
            self.last_significant = Some(token.kind.clone());
        }
        if token.kind == TokenKind::HereDocBody {
            if token.is_unterminated_heredoc_body() {
                self.heredoc_pending = true;
            }
            return;
        }
        if self.regexp_scan_depth > 0 {
            self.regexp_scan_depth = advance_regexp_scan_depth(self.regexp_scan_depth, token);
            return;
        }
        // `=~` RHS fragments are word data, never grammar tokens.
        if token.regexp_rhs_fragment {
            self.regexp_scan_depth = advance_regexp_scan_depth(0, token);
            return;
        }
        // `;;`/`;&`/`;;;&` tokenize as Word: legal only inside a `case` or
        // an arithmetic `( (` frame; anywhere else GNU's grammar rejects
        // them at read time — same terminal verdict as the stray `)`.
        if token.kind == TokenKind::Word
            && token.raw == token.value
            && matches!(token.value.as_str(), ";;" | ";&" | ";;&")
        {
            if !matches!(self.stack.last(), Some(&"esac") | Some(&")")) {
                self.terminal = true;
                return;
            }
            return;
        }
        // rubash#1721: only structural keywords fold — a keyword-spelled
        // argument word (`echo if', `command -vkb if' in a case clause)
        // is not a reserved word to GNU's reader (parse.y:3168
        // CHECK_FOR_RESERVED_WORD via parse.y:5899
        // reserved_word_acceptable; PST_CASEPAT parse.y:3177-3186), so
        // it pushes no phantom frame here either. Mirror of
        // GroupScanFeeder::fold_token.
        if !token.structural_keyword() {
            return;
        }
        match token.value.as_str() {
            "case" => self.stack.push("esac"),
            "if" => self.stack.push("fi"),
            "for" | "select" | "while" | "until" => self.stack.push("done"),
            // `{` at command position opens a brace group that must see
            // its `}` — GNU reads until the closing brace (parse.y
            // brace_group), so a multi-line `{ ... }` keeps the group open.
            "{" => self.stack.push("}"),
            "(" => self.stack.push(")"),
            ")" => {
                if self.stack.last() == Some(&")") {
                    self.stack.pop();
                } else if !token.case_pattern_close {
                    // niubash#482: a `)` that closes no `(` and is not a
                    // case-pattern terminator is GNU's `syntax error near
                    // unexpected token `)'' at that token — the reader
                    // abandons the whole group (yyerror), so gathering can
                    // never produce a legal completion: the group ends here
                    // and the parser reports the stray close.
                    self.terminal = true;
                }
            }
            "esac" | "fi" | "done" | "}" => {
                if self.stack.last() == Some(&token.value.as_str()) {
                    self.stack.pop();
                } else if matches!(self.stack.last(), Some(&"fi") | Some(&"done") | Some(&"}")) {
                    // Same family as the stray `)`: a foreign keyword
                    // closer under a keyword opener is GNU's read-time
                    // syntax error, never a future completion. Under
                    // `(`/case frames `done`/`fi`/`esac` are legal text
                    // (arithmetic, patterns) — keep gathering
                    // (niubash#482).
                    self.terminal = true;
                }
            }
            _ => {}
        }
    }

    fn verdict(&self, last_significant: Option<&TokenKind>) -> TokenWalkVerdict {
        if self.terminal {
            return TokenWalkVerdict::Terminal;
        }
        if self.regexp_scan_depth > 0 || !self.stack.is_empty() || self.heredoc_pending {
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
}

#[cfg(test)]
thread_local! {
    /// Lines `StdinReadScan` answered with the whole-text function.
    pub(crate) static WHOLE_TEXT_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `stdin_source_needs_more_posix` for a group that grows line by line
/// (the stdin reader), with the same answer: the token walk is parked
/// over a `GroupScanFeeder`, which lexes only the appended line when its
/// view of the open logical line allows it; every other line (inside an
/// open quote, substitution or parenthesis, after a backslash
/// continuation, after an extglob gate flip) takes the whole-text
/// function.
pub(crate) struct StdinReadScan {
    feeder: GroupScanFeeder,
    extglob_entry: bool,
    seen: String,
    posix: bool,
    input: GroupTextScans,
    disabled: bool,
}

impl StdinReadScan {
    pub(crate) fn new(posix: bool) -> Self {
        Self {
            feeder: GroupScanFeeder::for_stdin_walk(),
            extglob_entry: crate::lexer::parse_extended_glob(),
            seen: String::new(),
            posix,
            input: GroupTextScans::new(posix),
            disabled: false,
        }
    }

    pub(crate) fn needs_more(&mut self, pending: &str, posix: bool) -> bool {
        let more = self.answer(pending, posix);
        if !more {
            // The reader runs the group; the next one starts afresh.
            *self = Self::new(posix);
        }
        more
    }

    fn answer(&mut self, pending: &str, posix: bool) -> bool {
        let Some(verdict) = self.walk_verdict(pending, posix) else {
            #[cfg(test)]
            WHOLE_TEXT_CALLS.with(|calls| calls.set(calls.get() + 1));
            return stdin_source_needs_more_posix(pending, posix);
        };
        debug_assert!(
            verdict == token_walk_verdict(pending),
            "parked token walk differs on {pending:?}"
        );
        match verdict {
            TokenWalkVerdict::Terminal => false,
            TokenWalkVerdict::NeedsMore => true,
            TokenWalkVerdict::Complete => {
                stdin_source_text_needs_more(pending, posix)
                    || crate::lexer::source_ends_in_cond_command(pending, posix)
            }
        }
    }

    fn walk_verdict(&mut self, pending: &str, posix: bool) -> Option<TokenWalkVerdict> {
        let extended_glob = crate::lexer::parse_extended_glob();
        // A new group, a line fed before its newline arrived, or a changed
        // parse gate: lex from the start again.
        let extends =
            pending.starts_with(&self.seen) && (self.seen.is_empty() || self.seen.ends_with('\n'));
        if !extends || extended_glob != self.extglob_entry || posix != self.posix {
            *self = Self::new(posix);
        }
        if self.disabled {
            self.seen.push_str(&pending[self.seen.len()..]);
            return None;
        }
        let appended = &pending[self.seen.len()..];
        let mut input_open = false;
        for raw in appended.split_inclusive('\n') {
            let line = raw.strip_suffix('\n').unwrap_or(raw);
            self.feeder.push_line(line, pending.len());
            self.seen.push_str(raw);
            self.input.push_raw_line(raw);
            if self.seen.len() == pending.len() || self.feeder.has_resume_point() {
                input_open = self.input.input_open(&self.seen);
                if input_open {
                    self.feeder.drop_resume_points();
                }
            }
        }
        if self.feeder.extglob_toggled() || self.feeder.overflowed() {
            crate::lexer::set_parse_extended_glob(extended_glob);
            self.disabled = true;
            return None;
        }
        if input_open {
            return None;
        }
        let (walk, open_heredoc) = self.feeder.stdin_walk()?;
        if open_heredoc {
            // `tokenize` stamps the outstanding body unterminated, which
            // keeps the command open unless a terminal token preceded it.
            return Some(if walk.terminal {
                TokenWalkVerdict::Terminal
            } else {
                TokenWalkVerdict::NeedsMore
            });
        }
        let last = walk
            .before_trailing_semicolon
            .as_ref()
            .unwrap_or(&walk.last_significant);
        Some(walk.verdict(last.as_ref()))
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
