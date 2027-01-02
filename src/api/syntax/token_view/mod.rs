//! Lexer-projected token view (`TokenView`) and role-folding state machine.

// ----------------------------------------------------------------
// Token view (GAP-9)
// ----------------------------------------------------------------

mod fold;
use fold::Fold;
mod spans;
use spans::*;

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
