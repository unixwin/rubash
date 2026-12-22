//! Persistent lexer parse/boundary state snapshots carried across logical lines.

use super::*;

/// GNU reader state that survives across logical lines: parse.y keeps a
/// single parser_state for the whole input, so last_read_token and
/// PST_CASEPAT naturally span physical/logical line boundaries. Rubash
/// re-lexes each logical line, so the state is carried explicitly.
#[derive(Clone, Default)]
pub(in crate::lexer) struct LexerParseState {
    /// GNU parse.y last_read_token / token_before_that, kept as
    /// (kind, value) so `reserved_word_position` can reproduce
    /// reserved_word_acceptable (parse.y:5899) for the `{` fold decision.
    /// The last two (kind, value) pairs, kept value-side as `TokStr`: the
    /// reader state is cloned up to five times per feeder pass (restore +
    /// take + line mirror + boundary/opener snapshots), and every reader
    /// here compares against short literals — the inline arm makes those
    /// copies allocation-free (issue #241 attribution: ~30k of the 459k
    /// allocations on `nvm.sh -n` were these clones).
    pub(super) last_token: Option<(TokenKind, TokStr)>,
    pub(super) token_before_that: Option<(TokenKind, TokStr)>,
    /// GNU PST_CASEPAT (parser.h:29): inside a case pattern list reserved
    /// words are ordinary word text (parse.y:3177 suppresses every reserved
    /// word except a pattern-position esac), so `{` is a pattern character,
    /// not a group opener.
    pub(super) case_pattern: bool,
    /// Depth of open `case` statements so `;;`/`;&`/`;;&` re-enter pattern
    /// state for the next clause (parse.y:3710/3759 set PST_CASEPAT).
    pub(super) case_stmt_depth: usize,
    /// `case` just read: the grammar expects the operand word next
    /// (parse.y expecting_in_command == CASE).
    pub(super) case_expect_word: bool,
    /// `case WORD` read: an `in` (or newline then `in`) enters pattern state
    /// (parse.y:3370-3396).
    pub(super) case_expect_in: bool,
    /// GNU lexes `-p' directly after `time' as TIMEOPT and `--' after
    /// `time'/`time -p' as TIMEIGN (parse.y:3470-3479); both are in
    /// reserved_word_acceptable's list (parse.y:5929-5930), so
    /// `time -p { echo; }' keeps `{' a group opener. True when last_token
    /// was such an option word.
    pub(super) last_was_time_option: bool,
    /// GNU ARITH_CMD as last_read_token: reserved_word_acceptable
    /// (parse.y:5899-5940) names ARITH_CMD among the predecessors after
    /// which a reserved word — and an assignment word, via
    /// assignment_acceptable (parse.y:3163) — is acceptable, but the
    /// folded arithmetic token's (kind, value) history entry matches no
    /// arm of that test: its value is the whole `((…))' text, not a
    /// keyword literal. This bit records, for the token currently in
    /// `last_token`, whether it was that folded ARITH_CMD token (the
    /// fold branch in the scanner is the value shape's only producer).
    /// Maintained by record_token alongside the last_token rewrite and
    /// cleared by note_line_break (rubash#3203/#3204).
    pub(super) last_token_arith_cmd: bool,
    /// GNU COND_END as last_read_token: the same reserved_word_acceptable
    /// predecessor set names COND_END, but a genuine `]]' closer is
    /// recorded as an ordinary (kind, value) pair that no arm matches
    /// either. This bit is set ONLY by record_token's PST_CONDCMD reset
    /// arm — the exact point where the reader state proves the token
    /// closed a conditional — never by the word VALUE `]]': an
    /// argument-position `]]' is ordinary word text and must not arm
    /// compound-after treatment for what follows (rubash#3203).
    pub(super) last_token_cond_end: bool,
    /// GNU PST_CONDCMD (parser.h:33): set while the conditional command's
    /// tokens are being read (parse.y:3654 on `[[', cleared by `]]').
    pub(super) in_cond_command: bool,
    /// GNU PST_REGEXP (parser.h:38): armed after the `=~' operator word of
    /// a conditional (parse.y:5169) and cleared once the RHS word has been
    /// read (parse.y:5212). Rubash's tokenizer splits that one GNU word
    /// into several tokens (`(', fragments, `)'); these three fields model
    /// the still-open RHS word: whether its first fragment was consumed,
    /// the open `('/`)' depth inside it, and where the previous token ended
    /// (a fragment directly abutting the previous token at depth 0 still
    /// belongs to the word — `[[ a =~ (b)#c ]]' keeps `#c' data).
    pub(super) cond_rhs_regexp: bool,
    pub(super) cond_rhs_started: bool,
    pub(super) cond_rhs_paren_depth: i32,
    pub(super) cond_rhs_last_token_end: usize,
    /// GNU PST_REDIRLIST (parser.h): set by make_simple_command when a
    /// simple command is created (make_cmd.c:483) and cleared when its
    /// first WORD element joins (make_cmd.c:489) — redirection elements
    /// never clear it, and clean_simple_command drops it at command end
    /// (make_cmd.c:816). While set, a redirection list is open AHEAD of
    /// the command word, which is the PST_REDIRLIST arm of
    /// command_token_position (parse.y:3157-3161): a word read in this
    /// state is still in command position even though the previous
    /// token is a completed redirection's target (`> /dev/null
    /// a[64|3]=A` keeps its subscript span). Maintained by record_token:
    /// a redirection operator recorded before any word element sets it;
    /// the first non-target word element clears it (and latches
    /// `word_element_seen`, so a redirection list opened after the
    /// command word can never set it again for this command); any
    /// command-boundary token resets both.
    pub(super) redirlist_open: bool,
    /// Whether a word element (command name, argument, or assignment
    /// word — GNU's ELEMENT { word }) has joined the current simple
    /// command. A redirection TARGET is not a word element: it is
    /// consumed by the redirection production, so recording one leaves
    /// both redirlist flags untouched.
    pub(super) word_element_seen: bool,
}

impl LexerParseState {
    /// PST_CONDCMD port reader: the feeder's leading_ws admission keeps the
    /// capture armed on `[[ ]]` continuation lines while a conditional is
    /// open (issue #241).
    pub(in crate::lexer) fn cond_command_open(state: &Self) -> bool {
        state.in_cond_command
    }
}

/// The token kinds GNU's parsing_redirection (parse.y:3147) recognizes
/// as `last_read_token`: every redirection operator. The word scanned
/// immediately after one of these is that redirection's target.
pub(in crate::lexer) fn token_is_redirection(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::RedirectOut
            | TokenKind::RedirectIn
            | TokenKind::Append
            | TokenKind::RedirectErr
            | TokenKind::RedirectErrAppend
            | TokenKind::HereDoc
            | TokenKind::HereString
    )
}

/// The token kinds that join a simple command as a word ELEMENT (GNU
/// make_simple_command's element.word: command name, arguments and
/// assignment words). A redirection target is NOT one of these — it is
/// consumed by the redirection production — but it arrives wearing one
/// of these kinds, so record_token tells the two apart by whether the
/// previous token was a redirection operator.
pub(super) fn token_is_word_element(kind: &TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Word
            | TokenKind::Assignment
            | TokenKind::Variable
            | TokenKind::CommandSubst
            | TokenKind::BraceExpand
    )
}

/// Snapshot of every cross-token Lexer field at a byte offset where a pass
/// over an accumulating logical line ended BETWEEN tokens (rubash#281
/// complete-command-boundary checkpoint). GNU reads its input once, token
/// by token (parse.y:3557 read_token): the reader state after the tokens
/// of a prefix is exactly the state a longer input continues from. The
/// batch tokenizer's per-join full re-lex is the deviation; resuming a
/// Lexer from this snapshot reproduces the tail tokens the full pass
/// would emit, provided the prefix ended at a clean token boundary.
///
/// Boundary cleanliness is decided by the producer (tokenize loop in
/// `mod.rs`): quotes, command substitutions, compound assignments and
/// parameter expansions all closed, no open `(`/`((` group, no pending
/// extglob split (every one of those states means the final token was
/// flushed mid-scan at end-of-input and would tokenize differently in the
/// longer text), and the logical line has only grown by appends since.
#[derive(Clone)]
pub(in crate::lexer) struct LexerBoundaryState {
    parse_state: LexerParseState,
    last_token_end: Option<usize>,
    last_token_was_open_paren: bool,
}

/// rubash#281 opener-state checkpoint: the between-token state as of JUST
/// BEFORE a bare `{` group opener was emitted as its own Keyword token
/// (scanner.rs `{` arm, unclosed-group path). The pass that first emits the
/// opener proves the prefix before it is final (the join only stands when
/// quotes, command substitutions, compound assignments and parameter
/// expansions are all closed — the same cleanliness the boundary checkpoint
/// requires, decided at the `{` emission point by `boundary_state()`), so on
/// the pass where the group's `}` arrives the fold can be reproduced by
/// RESUMING from the opener offset with this state instead of re-lexing the
/// whole accumulated buffer (the full re-lex this replaces re-scanned every
/// already-emitted body token of the group; nvm.sh -n: 19 fold passes over
/// 270 KB of the 445 KB total re-lexed bytes). The lexer is a deterministic
/// scanner over (position, state, remaining text) — GNU's read_token model
/// (parse.y:3557) — so prefix-tokens + resumed tail is byte-identical to the
/// full pass by construction.
#[derive(Clone)]
pub(in crate::lexer) struct OpenerSnapshot {
    /// Byte offset of the `{` in the logical line.
    pub(in crate::lexer) brace_offset: usize,
    /// Between-token state as of before the `{` was recorded.
    pub(in crate::lexer) state: LexerBoundaryState,
}

impl<'a> Lexer<'a> {
    /// Snapshot the between-token state, or `None` when the lexer stopped
    /// inside an open construct (see the struct docs).
    pub(in crate::lexer) fn boundary_state(&self) -> Option<LexerBoundaryState> {
        if !self.open_parens.is_empty() || self.extglob_split_pending {
            return None;
        }
        Some(LexerBoundaryState {
            parse_state: self.parse_state.clone(),
            last_token_end: self.last_token_end,
            last_token_was_open_paren: self.last_token_was_open_paren,
        })
    }

    /// Resume scanning `input` at byte `position` with a previously
    /// captured between-token state (same discipline as
    /// `restore_parse_state`, plus the intra-line `(`-adjacency fields).
    pub(in crate::lexer) fn new_resumed_at(
        input: &'a str,
        posix: bool,
        brace_cache: &'a mut BraceScanCache,
        position: usize,
        state: &LexerBoundaryState,
    ) -> Self {
        let mut lexer = Self::new_with_cache(input, posix, brace_cache);
        lexer.position = position.min(input.len());
        lexer.parse_state = state.parse_state.clone();
        lexer.last_token_end = state.last_token_end;
        lexer.last_token_was_open_paren = state.last_token_was_open_paren;
        lexer
    }
}

impl LexerParseState {
    /// GNU read_token reads the newline that ends a logical line as a real
    /// '\n' token, so the first token of the next line is lexed with
    /// last_read_token == '\n' — which reserved_word_acceptable
    /// (parse.y:5902) accepts: `{ echo; }` after a complete command on the
    /// previous line is a group. The per-line tokenizer's synthetic `;`
    /// separator is emitted downstream of the Lexer, so the line break must
    /// be folded into the carried state explicitly; without it the state
    /// kept the previous line's last word and `{` degraded to word text.
    ///
    /// The same '\n' also terminates the current list in the parser, so
    /// the simple command that was open is complete: its PST_REDIRLIST
    /// bit is dropped at command end (make_cmd.c:816) and the word-element
    /// latch is a property of that same command's lifecycle
    /// (make_cmd.c:483 sets the bit on creation, make_cmd.c:489 clears it
    /// when the first element joins) — neither survives into the next
    /// command, whose own make_simple_command starts the pair fresh. A
    /// boundary token INSIDE one tokenize pass reaches record_token and
    /// resets the pair there, but the break between two committed logical
    /// lines never does, so this fold must reset them too: without it the
    /// latch outlived its command, the next line's first redirection
    /// operator found `word_element_seen` already set and never opened
    /// the list, and every subscript word on that line split
    /// (rubash#2605 round 4).
    pub(in crate::lexer) fn note_line_break(&mut self) {
        let previous = self.last_token.take();
        self.token_before_that = previous;
        self.last_token = Some((TokenKind::Semicolon, TokStr::from(";")));
        self.redirlist_open = false;
        self.word_element_seen = false;
        // The ARITH_CMD / COND_END bits describe the token folded into
        // token_before_that above; the `;' that replaces it in
        // last_token is neither, so both clear with the fold
        // (rubash#3203/#3204).
        self.last_token_arith_cmd = false;
        self.last_token_cond_end = false;
    }
}
