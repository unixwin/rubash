//! Lexer-projected token view (`TokenView`) and role-folding state machine.

// ----------------------------------------------------------------
// Token view (GAP-9)
// ----------------------------------------------------------------

use crate::lexer::{tokenize_with_initial_posix, Token, TokenKind};

/// The kind of one [`TokenSpan`], projected from the engine
/// lexer's token kinds onto public names. `Comment` has no lexer
/// counterpart: the lexer drops comments, so the projection
/// synthesizes comment spans from the text between tokens (see
/// [`TokenView`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKindView {
    /// An ordinary word.
    Word,
    /// A word carrying a reserved-word spelling, in whatever
    /// position — structural or demoted to a plain word by the
    /// grammar. [`TokenSpan::role`] carries the distinction.
    Keyword,
    /// An `name=value`-shaped word. The lexer stamps this kind in
    /// argument position too, so the kind alone never proves a
    /// command prefix — the role does.
    Assignment,
    /// A `$name` / `${name}` / positional / special parameter.
    Variable,
    /// A `$( )` / `` ` ` `` / `$(( ))` substitution. The lexer
    /// folds the whole substitution into one token; its interior
    /// is not projected.
    CommandSubst,
    /// A brace-expansion word.
    BraceExpand,
    /// `|`
    Pipe,
    /// `|&`
    PipeErr,
    /// `;` — including the line-break separator the lexer reports
    /// for a physical newline.
    Semicolon,
    /// `&`
    Background,
    /// `&&`
    And,
    /// `||`
    Or,
    /// `>`
    RedirectOut,
    /// `<`
    RedirectIn,
    /// `>>`
    Append,
    /// The `2>` family; an fd prefix rides inside the span text.
    RedirectErr,
    /// The `2>>` family.
    RedirectErrAppend,
    /// The `<<` / `<<-` operator.
    HereDoc,
    /// The `<<<` operator.
    HereString,
    /// A here-doc body: the lines between the operator line and
    /// the delimiter line. The span covers the body lines as fed
    /// (for `<<-`, leading tabs included — the lexer's raw body
    /// has them stripped; the input slice is the truth).
    HereDocBody,
    /// A `#` comment, synthesized from inter-token text.
    Comment,
}

impl TokenKindView {
    /// Whether spans of this kind can be the word under a cursor:
    /// the word-shaped kinds (words, keywords, assignments,
    /// variables, substitutions, brace expansions).
    pub fn is_word_shaped(self) -> bool {
        matches!(
            self,
            TokenKindView::Word
                | TokenKindView::Keyword
                | TokenKindView::Assignment
                | TokenKindView::Variable
                | TokenKindView::CommandSubst
                | TokenKindView::BraceExpand
        )
    }

    /// Whether spans of this kind separate one command segment
    /// from the next (`;`, newline, `&`, `&&`, `||`, `|`, `|&`).
    pub fn is_separator(self) -> bool {
        matches!(
            self,
            TokenKindView::Semicolon
                | TokenKindView::Background
                | TokenKindView::And
                | TokenKindView::Or
                | TokenKindView::Pipe
                | TokenKindView::PipeErr
        )
    }
}

/// What a span is doing in its command, folded at projection time
/// from the lexer's own stamps (the reserved-word table it stamps
/// kinds and positions with, the case-pattern close stamp) and
/// the engine's builtin table
/// (`Executor::builtin_command_names`). Only word-shaped spans
/// carry a non-`Plain` role; operators, separators, here-doc
/// bodies and comments are always `Plain`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenRole {
    /// A structural reserved word in the position the grammar
    /// gives it (`if`, `then`, `do`, `{`, a case `in`, …).
    Reserved,
    /// A word in command position naming an engine builtin.
    Builtin,
    /// An assignment word in a command's prefix.
    Assignment,
    /// The word a redirection operator takes as its target.
    RedirectTarget,
    /// Everything else: command names that are not builtins,
    /// arguments, case patterns and their subjects, function
    /// names, `for` variables and their word lists, here-doc
    /// delimiters, and every non-word span.
    Plain,
}

/// One projected token over the input text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenSpan {
    /// Absolute byte offset of the span's first byte in the input
    /// as fed.
    pub start: usize,
    /// Absolute byte offset one past the span's last byte.
    pub end: usize,
    /// The span's projected kind.
    pub kind: TokenKindView,
    /// The span's raw source slice, verbatim from the input.
    pub text: String,
    /// The span's dequoted value for word-shaped kinds: quote
    /// removal over the raw slice, the same removal the engine's
    /// completion machinery performs (`dequote_word` below).
    /// Derived from the raw slice alone — the lexer's token
    /// values carry in-band carrier bytes for quoting state and
    /// never cross this surface. For non-word kinds, the raw text
    /// itself.
    pub value: String,
    /// Whether the span stands where a command word may stand:
    /// the first word of a command segment, its assignment
    /// prefixes, and the structural keywords that occupy that
    /// position. Always false for non-word spans.
    pub command_position: bool,
    /// The span's folded role.
    pub role: TokenRole,
    /// The lexer's case-pattern close stamp, verbatim: true for
    /// the `)` that closes a `case` pattern list. Consumers
    /// re-deriving case structure from the flat span stream need
    /// exactly this bit; it is carried, not folded, because the
    /// fold already consumed it.
    pub case_pattern_close: bool,
}

/// The lexer projected onto a caller-fed text: a flat, ordered
/// span stream covering the text's tokens, with the derivations
/// line-editor consumers (highlighting, completion) otherwise
/// each re-implement with a private scanner.
///
/// Recorded difference from this module's other views (GAP-3/4):
/// those capture session *state*; this one's input is caller
/// *text*, tokenized on demand in the session's posix mode
/// (`Session::token_view`). Spans carry absolute byte offsets
/// over the input as fed.
///
/// What the projection adds over the raw token stream:
///
/// - **Comment spans.** The lexer drops comments entirely; a
///   span is synthesized for each `#` comment found in the text
///   between tokens (a `#` at a word-start position in a gap —
///   gap text holds only whitespace, continuations and comments,
///   so every `#` in a gap qualifies).
/// - **Command position and roles**, folded from the tokens'
///   stamps and engine tables (see [`TokenRole`]). Nothing in
///   `src/lexer/` changes for this view: every fact is derived
///   at projection time.
/// - **Dequoted values** built from the raw source slices (see
///   [`TokenSpan::value`]).
/// - **Brace-group interiors.** A complete brace group reaches
///   the lexer as one folded token; the projection descends into
///   it (recursively, for nested groups), so a group's interior
///   words carry their own spans, positions and roles — the
///   painting the host's character scanner produces today.
///   Command substitutions are NOT descended: they are
///   word-shaped units, and the view mirrors the token stream.
///
/// Two lexer shapes set the span arithmetic. A line-break
/// separator's position stamps are meaningless (the lexer reports
/// line 1, column 1): its span is the newline byte it stands for,
/// found by anchoring forward from the previous span. A here-doc
/// body's stamps likewise do not address the input (its raw text
/// is post-processed — markers prefixed, `<<-` tabs stripped):
/// its span is computed from the body's line extent, which the
/// lexer does record (gather-start line, delimiter line).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenView {
    /// The spans, in source order.
    pub tokens: Vec<TokenSpan>,
}

impl TokenView {
    /// Project `text` through the engine lexer. `posix` is the
    /// session's posix mode: tokenization derives in it, exactly
    /// as `Session::parse` derives (one recorded delta: in posix
    /// mode `time` is not a reserved word).
    pub(crate) fn project(text: &str, posix: bool) -> TokenView {
        let tokens = tokenize_with_initial_posix(text, posix);
        let line_starts = line_start_offsets(text);
        let mut spans: Vec<TokenSpan> = Vec::new();
        let mut fold = Fold::default();
        let mut placed_end = 0usize;
        let mut heredoc_cursor = 0usize;
        for token in &tokens {
            if token.kind == TokenKind::Eof {
                continue;
            }
            let (start, end) =
                place_token(text, token, &line_starts, placed_end, &mut heredoc_cursor);
            push_comment_spans(text, placed_end, start, &mut spans);
            let kind = token_kind_view(&token.kind);
            let raw_text = &text[start..end];
            let value = span_value(kind, raw_text);
            let (command_position, role) = fold.apply(token, kind, &value);
            if is_folded_brace_group(token, raw_text) {
                push_brace_group_spans(text, start, end, posix, command_position, role, &mut spans);
            } else {
                spans.push(TokenSpan {
                    start,
                    end,
                    kind,
                    text: raw_text.to_string(),
                    value,
                    command_position,
                    role,
                    case_pattern_close: token.case_pattern_close,
                });
            }
            placed_end = end;
        }
        push_comment_spans(text, placed_end, text.len(), &mut spans);
        TokenView { tokens: spans }
    }

    /// The word-shaped span the cursor is completing: the span
    /// with `start < cursor <= end`. `None` at a span start, on
    /// whitespace, on an operator, and everywhere else no word is
    /// under the cursor — the same verdict the host's segment scan
    /// reaches for a segment ending in unescaped whitespace.
    pub fn word_at(&self, cursor: usize) -> Option<&TokenSpan> {
        self.tokens
            .iter()
            .find(|span| span.kind.is_word_shaped() && span.start < cursor && cursor <= span.end)
    }

    /// The word-shaped spans of the cursor's command segment that
    /// start before the cursor, in source order: the segment is
    /// the text after the last separator before the cursor. A
    /// span straddling the cursor counts (it starts before it) —
    /// a completer trimming the in-progress word off the end of
    /// this list gets the words strictly before it.
    pub fn segment_words_before(&self, cursor: usize) -> Vec<&TokenSpan> {
        let segment_start = self
            .last_separator_before(cursor)
            .map(|span| span.end)
            .unwrap_or(0);
        self.tokens
            .iter()
            .filter(|span| {
                span.kind.is_word_shaped() && span.start >= segment_start && span.start < cursor
            })
            .collect()
    }

    /// The last separator span ending at or before the cursor.
    pub fn last_separator_before(&self, cursor: usize) -> Option<&TokenSpan> {
        self.tokens
            .iter()
            .rev()
            .find(|span| span.kind.is_separator() && span.end <= cursor)
    }
}

/// Whether `token` is the lexer's folded form of a complete
/// brace group: `{ ...; }` reaches the projection as ONE
/// `Keyword` token whose raw text is the whole group (a function
/// definition's body folds the same way). The fold is the lexer's
/// own completeness judgment, and it is what makes the descent in
/// `push_brace_group_spans` sound: a group whose interior declares
/// a here-doc is never folded (the body is gathered from the
/// surrounding stream — inside the group or after it — never from
/// inside a fold), so a folded interior is self-contained text the
/// projection may re-tokenize on its own, and no span it emits can
/// claim text outside the group.
fn is_folded_brace_group(token: &Token, raw_text: &str) -> bool {
    token.kind == TokenKind::Keyword
        && token.structural_keyword()
        && raw_text.len() > 1
        && raw_text.starts_with('{')
        && raw_text.ends_with('}')
}

/// Emit the spans of one folded brace group: the `{` span
/// (carrying the folded token's own folded position and role),
/// the interior projected recursively over the interior slice —
/// a command list in its own right, folded from a fresh command
/// position, nested groups descending again — and the `}` span.
/// Every emitted span stays an honest slice of the input: the
/// interior projection's spans are slices of the interior text,
/// shifted by the interior's offset in the whole.
fn push_brace_group_spans(
    text: &str,
    start: usize,
    end: usize,
    posix: bool,
    command_position: bool,
    role: TokenRole,
    spans: &mut Vec<TokenSpan>,
) {
    let kind = TokenKindView::Keyword;
    let open = &text[start..start + 1];
    spans.push(TokenSpan {
        start,
        end: start + 1,
        kind,
        text: open.to_string(),
        value: span_value(kind, open),
        command_position,
        role,
        case_pattern_close: false,
    });
    let interior_base = start + 1;
    let interior = TokenView::project(&text[interior_base..end - 1], posix);
    for mut span in interior.tokens {
        span.start += interior_base;
        span.end += interior_base;
        spans.push(span);
    }
    let close = &text[end - 1..end];
    spans.push(TokenSpan {
        start: end - 1,
        end,
        kind,
        text: close.to_string(),
        value: span_value(kind, close),
        command_position: false,
        role: TokenRole::Reserved,
        case_pattern_close: false,
    });
}

/// Map one lexer kind onto its public projection. `Eof` never
/// reaches here (the projection skips it); it maps to `Word` only
/// to keep the match exhaustive.
fn token_kind_view(kind: &TokenKind) -> TokenKindView {
    match kind {
        TokenKind::Word => TokenKindView::Word,
        TokenKind::Keyword => TokenKindView::Keyword,
        TokenKind::Assignment => TokenKindView::Assignment,
        TokenKind::Variable => TokenKindView::Variable,
        TokenKind::CommandSubst => TokenKindView::CommandSubst,
        TokenKind::BraceExpand => TokenKindView::BraceExpand,
        TokenKind::Pipe => TokenKindView::Pipe,
        TokenKind::PipeErr => TokenKindView::PipeErr,
        TokenKind::Semicolon => TokenKindView::Semicolon,
        TokenKind::Background => TokenKindView::Background,
        TokenKind::And => TokenKindView::And,
        TokenKind::Or => TokenKindView::Or,
        TokenKind::RedirectOut => TokenKindView::RedirectOut,
        TokenKind::RedirectIn => TokenKindView::RedirectIn,
        TokenKind::Append => TokenKindView::Append,
        TokenKind::RedirectErr => TokenKindView::RedirectErr,
        TokenKind::RedirectErrAppend => TokenKindView::RedirectErrAppend,
        TokenKind::HereDoc => TokenKindView::HereDoc,
        TokenKind::HereString => TokenKindView::HereString,
        TokenKind::HereDocBody => TokenKindView::HereDocBody,
        TokenKind::Eof => TokenKindView::Word,
    }
}

/// Byte offset of the start of 1-based `line` in `text`, from the
/// precomputed line-start table; the end of the text when the
/// line is past the last one.
fn line_start(line_starts: &[usize], line: usize, text_len: usize) -> usize {
    line.checked_sub(1)
        .and_then(|index| line_starts.get(index).copied())
        .unwrap_or(text_len)
}

/// The byte offset of every line start in `text`.
fn line_start_offsets(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

/// Place one token over the input: the `(start, end)` byte span
/// its raw text occupies, in stream order (never before
/// `placed_end`). See [`TokenView`] for the two stamp-defying
/// shapes (line-break separators, here-doc bodies).
fn place_token(
    text: &str,
    token: &Token,
    line_starts: &[usize],
    placed_end: usize,
    heredoc_cursor: &mut usize,
) -> (usize, usize) {
    if token.kind == TokenKind::HereDocBody {
        // The body's first line follows the line the gather
        // started on; a later body on the same operator line
        // starts after the previous body's delimiter line.
        let after_operator_line = line_start(line_starts, token.position + 1, text.len());
        let start = after_operator_line.max(*heredoc_cursor);
        let end = if token.is_unterminated_heredoc_body() {
            text.len()
        } else if let Some(delimiter_line) = token.heredoc_end_line {
            line_start(line_starts, delimiter_line, text.len())
        } else {
            text.len()
        };
        *heredoc_cursor = match token.heredoc_end_line {
            Some(delimiter_line) => line_start(line_starts, delimiter_line + 1, text.len()),
            None => text.len(),
        };
        return (start, end.max(start));
    }
    if token.line_break && token.kind == TokenKind::Semicolon {
        // The line-break separator: its stamps are meaningless
        // (line 1, column 1); it stands for the next newline byte
        // at or after the previous span.
        return match text[placed_end..].find('\n') {
            Some(offset) => (placed_end + offset, placed_end + offset + 1),
            None => (placed_end, placed_end),
        };
    }
    // The common case: the column is a byte offset within the
    // token's logical line, whose start the table gives.
    let candidate = line_start(line_starts, token.logical_line, text.len()) + token.column;
    if candidate >= placed_end
        && text.get(candidate..candidate + token.raw.len()) == Some(token.raw.as_str())
    {
        return (candidate, candidate + token.raw.len());
    }
    // Anything the stamps cannot address (defensive; not observed
    // for sound token streams): anchor on the raw text itself,
    // forward from the previous span.
    if let Some(offset) = text[placed_end..].find(token.raw.as_str()) {
        let start = placed_end + offset;
        return (start, start + token.raw.len());
    }
    let start = candidate.max(placed_end).min(text.len());
    (start, (start + token.raw.len()).min(text.len()))
}

/// Synthesize comment spans for the `#` comments in the gap
/// `text[from..to]` between two placed tokens (or a text edge).
/// Gap text holds only whitespace, backslash-newline continuations
/// and comments, so a `#` at a word-start position in the gap —
/// after whitespace, a newline, a continuation, or the gap start —
/// always opens a comment, which runs to the next newline.
fn push_comment_spans(text: &str, from: usize, to: usize, spans: &mut Vec<TokenSpan>) {
    if from >= to {
        return;
    }
    let bytes = text.as_bytes();
    let mut index = from;
    let mut word_start = true;
    while index < to {
        match bytes[index] {
            b'#' if word_start => {
                let mut end = index;
                while end < to && bytes[end] != b'\n' {
                    end += 1;
                }
                let raw = &text[index..end];
                spans.push(TokenSpan {
                    start: index,
                    end,
                    kind: TokenKindView::Comment,
                    text: raw.to_string(),
                    value: raw.to_string(),
                    command_position: false,
                    role: TokenRole::Plain,
                    case_pattern_close: false,
                });
                index = end;
                word_start = false;
            }
            b'\n' | b' ' | b'\t' | b'\r' => {
                word_start = true;
                index += 1;
            }
            b'\\' => {
                // A continuation glues lines; a `#` after it keeps
                // the word position it had before it.
                index += 1;
            }
            _ => {
                word_start = false;
                index += 1;
            }
        }
    }
}

/// The span value for one span: quote removal over the raw slice
/// for word-shaped kinds, the raw text itself otherwise.
fn span_value(kind: TokenKindView, raw_text: &str) -> String {
    if kind.is_word_shaped() {
        dequote_word(raw_text)
    } else {
        raw_text.to_string()
    }
}

/// Quote removal over one word, in the shape the host's editor
/// consumers are built on: quotes group and vanish, a backslash
/// quotes the next character literally everywhere except inside
/// single quotes (inside double quotes it likewise yields the
/// next character verbatim — the host-shaped rule, which differs
/// from GNU's execution dequote only for `\` before a non-special
/// character inside double quotes, where GNU keeps the backslash).
/// This is the same state machine as the engine's completion
/// dequote (`builtins::complete::dequote_completion_word`,
/// rubash#1087, itself over GNU's completion word handling —
/// `subst.c:4807 dequote_string()` is the execution-side owner),
/// ported here because that one is private to its builtin.
/// A trailing lone backslash survives, as does an unterminated
/// quote's content.
/// True when `ch` is a Windows path-segment character that keeps a
/// preceding unquoted backslash literal under the rubash#2919 contract
/// (matching `lexer::quotes`: ASCII alphanumeric, `.`, or `_`).
#[inline]
fn is_windows_path_segment_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_')
}

/// True when `s` is an assignment prefix (`name=` or `name+=`), so a
/// leading `\\` immediately after it counts as a UNC word start under
/// rubash#2919.
#[inline]
fn is_assignment_prefix(s: &str) -> bool {
    let b = s.as_bytes();
    let Some(eq) = b.iter().position(|&c| c == b'=') else {
        return false;
    };
    if eq != b.len() - 1 {
        return false;
    }
    let mut name = &b[..eq];
    if name.last() == Some(&b'+') {
        name = &name[..name.len() - 1];
    }
    !name.is_empty()
        && (name[0] == b'_' || name[0].is_ascii_alphabetic())
        && name.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_')
}

fn dequote_word(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.char_indices();
    let mut quote: Option<char> = None;
    while let Some((idx, ch)) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    out.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    match chars.next() {
                        Some((_, next)) => out.push(next),
                        None => out.push('\\'),
                    }
                } else {
                    out.push(ch);
                }
            }
            _ => match ch {
                '\'' | '"' => quote = Some(ch),
                '\\' => match chars.next() {
                    // rubash#4763 / rubash#2919: keep unquoted Windows path
                    // separators and leading UNC `\\` intact in token values
                    // so host/engine path completers see the separators.
                    Some((_, '\\')) => {
                        let unc_leading = (idx == 0 || is_assignment_prefix(&word[..idx]))
                            && chars
                                .clone()
                                .next()
                                .is_some_and(|(_, after)| is_windows_path_segment_char(after));
                        out.push('\\');
                        if unc_leading {
                            out.push('\\');
                        }
                    }
                    Some((_, next)) if is_windows_path_segment_char(next) => {
                        out.push('\\');
                        out.push(next);
                    }
                    Some((_, next)) => out.push(next),
                    None => out.push('\\'),
                },
                _ => out.push(ch),
            },
        }
    }
    out
}

/// Whether the engine's builtin table names `name`.
fn is_builtin_name(name: &str) -> bool {
    crate::executor::Executor::builtin_command_names()
        .binary_search(&name)
        .is_ok()
}

/// The folded position/role state over one projection. See
/// [`TokenRole`] for the sources; the transitions mirror the
/// grammar the lexer itself stamps (a structural keyword is one
/// whose stamp says so — the same stamp the parser consumes).
struct Fold {
    /// The next word may be a command word (segment start, after
    /// a separator or an opening keyword). True at the start of
    /// the text.
    expect_command: bool,
    /// The next word-shaped span is a redirection target.
    redirect_target: bool,
    /// The next word-shaped span is a function name (after the
    /// `function` keyword).
    function_name_next: bool,
    /// After a structural `time`: its dash-options ride before
    /// the command word.
    time_prefix: bool,
    /// The `for` / `select` variable-and-list walk.
    for_phase: ForPhase,
    /// Open `case` clauses, innermost last.
    case_stack: Vec<CaseFrame>,
}

impl Default for Fold {
    fn default() -> Self {
        Fold {
            expect_command: true,
            redirect_target: false,
            function_name_next: false,
            time_prefix: false,
            for_phase: ForPhase::None,
            case_stack: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum ForPhase {
    #[default]
    None,
    /// The loop variable is next.
    Variable,
    /// The word list (including the demoted `in`) runs to `do`
    /// or a separator.
    List,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CasePhase {
    /// The subject word, then the structural `in`.
    Head,
    /// Pattern words and `|` alternation, to the close stamp.
    Patterns,
    /// The clause body, to its `;;`-family terminator or `esac`.
    Body,
}

struct CaseFrame {
    phase: CasePhase,
    subject_seen: bool,
}

/// A `case` clause terminator as the lexer emits it: a plain word
/// (the terminators are not operators in the token stream).
fn is_case_terminator(raw: &str) -> bool {
    matches!(raw, ";;" | ";&" | ";;&")
}

impl Fold {
    /// Fold one token into the state; returns its
    /// `(command_position, role)`.
    fn apply(&mut self, token: &Token, kind: TokenKindView, value: &str) -> (bool, TokenRole) {
        // Redirection operators: the next word-shaped span is the
        // target, whatever position the command is in.
        if matches!(
            kind,
            TokenKindView::RedirectOut
                | TokenKindView::RedirectIn
                | TokenKindView::Append
                | TokenKindView::RedirectErr
                | TokenKindView::RedirectErrAppend
                | TokenKindView::HereDoc
                | TokenKindView::HereString
        ) {
            self.redirect_target = true;
            return (false, TokenRole::Plain);
        }
        // Here-doc bodies are inert data.
        if kind == TokenKindView::HereDocBody {
            return (false, TokenRole::Plain);
        }
        let word_shaped = kind.is_word_shaped();
        if self.redirect_target {
            self.redirect_target = false;
            if word_shaped {
                return (false, TokenRole::RedirectTarget);
            }
            // A non-word after a redirect operator is malformed
            // input; fall through and classify it on its own feet.
        }
        // `case` phases intercept before the general fold.
        if !self.case_stack.is_empty() {
            let top = self.case_stack.len() - 1;
            match self.case_stack[top].phase {
                CasePhase::Head => {
                    if word_shaped && !self.case_stack[top].subject_seen {
                        self.case_stack[top].subject_seen = true;
                        return (false, TokenRole::Plain);
                    }
                    if kind == TokenKindView::Keyword
                        && token.structural_keyword()
                        && token.raw == "in"
                    {
                        self.case_stack[top].phase = CasePhase::Patterns;
                        return (false, TokenRole::Reserved);
                    }
                }
                CasePhase::Patterns => {
                    if token.case_pattern_close {
                        self.case_stack[top].phase = CasePhase::Body;
                        self.expect_command = true;
                        return (false, TokenRole::Plain);
                    }
                    if kind == TokenKindView::Keyword && token.structural_keyword() {
                        if token.raw == "(" {
                            return (false, TokenRole::Reserved);
                        }
                        // A structural keyword is not a pattern:
                        // `esac` (which pops the frame) and a
                        // nested `case` fall through to the
                        // general fold below.
                    } else if kind == TokenKindView::Pipe || word_shaped {
                        return (false, TokenRole::Plain);
                    }
                }
                CasePhase::Body => {
                    if word_shaped && is_case_terminator(&token.raw) {
                        self.case_stack[top].phase = CasePhase::Patterns;
                        return (false, TokenRole::Plain);
                    }
                    // `esac` and nested constructs fall through.
                }
            }
        }
        match kind {
            TokenKindView::Semicolon
            | TokenKindView::Background
            | TokenKindView::And
            | TokenKindView::Or
            | TokenKindView::Pipe
            | TokenKindView::PipeErr => {
                self.expect_command = true;
                self.for_phase = ForPhase::None;
                self.time_prefix = false;
                self.function_name_next = false;
                (false, TokenRole::Plain)
            }
            TokenKindView::Keyword if token.structural_keyword() => {
                self.structural_keyword(&token.raw)
            }
            _ if word_shaped => self.word(value, kind, &token.raw),
            _ => (false, TokenRole::Plain),
        }
    }

    /// The structural-keyword arm: `role` is `Reserved`, command
    /// position is the position the keyword itself stands in, and
    /// the state transition is the grammar's.
    fn structural_keyword(&mut self, raw: &str) -> (bool, TokenRole) {
        let command_position = self.expect_command;
        match raw {
            "if" | "while" | "until" => {
                self.expect_command = true;
            }
            "then" | "do" | "else" | "elif" => {
                self.expect_command = true;
                self.for_phase = ForPhase::None;
            }
            "fi" | "done" => {
                self.expect_command = false;
            }
            "for" | "select" => {
                self.expect_command = false;
                self.for_phase = ForPhase::Variable;
            }
            "case" => {
                self.case_stack.push(CaseFrame {
                    phase: CasePhase::Head,
                    subject_seen: false,
                });
                self.expect_command = false;
            }
            "esac" => {
                self.case_stack.pop();
                self.expect_command = false;
            }
            "function" => {
                self.function_name_next = true;
                self.expect_command = false;
            }
            "time" => {
                self.time_prefix = true;
                self.expect_command = true;
            }
            "coproc" => {
                self.expect_command = true;
            }
            "{" if raw.len() > 1 => {
                // A folded brace group is one complete command.
                self.expect_command = false;
            }
            "(" => {
                // A subshell `(` stands at command position
                // itself (the state already expects a command, so
                // nothing changes); a `(` after a command word is
                // a function definition's parameter list and opens
                // no command position.
            }
            "{" | "!" => {
                self.expect_command = true;
            }
            "}" | ")" => {
                self.expect_command = false;
            }
            _ => {}
        }
        (command_position, TokenRole::Reserved)
    }

    /// The word arm (word-shaped kinds, demoted keywords
    /// included).
    fn word(&mut self, value: &str, kind: TokenKindView, raw: &str) -> (bool, TokenRole) {
        if self.function_name_next {
            self.function_name_next = false;
            return (false, TokenRole::Plain);
        }
        match self.for_phase {
            ForPhase::Variable => {
                self.for_phase = ForPhase::List;
                return (false, TokenRole::Plain);
            }
            ForPhase::List => return (false, TokenRole::Plain),
            ForPhase::None => {}
        }
        if self.time_prefix && raw.starts_with('-') {
            // `time`'s own options ride before the command word.
            return (false, TokenRole::Plain);
        }
        self.time_prefix = false;
        if self.expect_command {
            if kind == TokenKindView::Assignment {
                // A prefix assignment: the command word is still
                // to come, so command position stays open.
                return (true, TokenRole::Assignment);
            }
            self.expect_command = false;
            let role = if is_builtin_name(value) {
                TokenRole::Builtin
            } else {
                TokenRole::Plain
            };
            (true, role)
        } else {
            (false, TokenRole::Plain)
        }
    }
}
