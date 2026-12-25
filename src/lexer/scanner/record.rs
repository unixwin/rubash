//! Lexer token-position predicates and post-token state machine updates.

use super::state::{token_is_redirection, token_is_word_element};
use super::*;

impl<'a> Lexer<'a> {
    /// GNU parse.y:5899 reserved_word_acceptable: whether a reserved word
    /// (here `{`) may appear after the previously emitted token.
    pub(super) fn reserved_word_position(&self) -> bool {
        let Some((kind, value)) = &self.parse_state.last_token else {
            return true;
        };
        // ARITH_CMD / COND_END predecessors (parse.y:5899-5940): the
        // recorded (kind, value) pair matches no arm below for either
        // token, so record_token carries the two facts as state bits
        // (rubash#3203/#3204).
        if self.parse_state.last_token_arith_cmd || self.parse_state.last_token_cond_end {
            return true;
        }
        match kind {
            TokenKind::Semicolon
            | TokenKind::Pipe
            | TokenKind::PipeErr
            | TokenKind::And
            | TokenKind::Or
            | TokenKind::Background
            // DOLPAREN / DOLBRACE in the GNU list.
            | TokenKind::CommandSubst
            | TokenKind::Variable => true,
            TokenKind::Keyword => matches!(
                value.as_str(),
                "(" | ")"
                    | "{"
                    | "}"
                    | "!"
                    | "do"
                    | "done"
                    | "elif"
                    | "else"
                    | "esac"
                    | "fi"
                    | "if"
                    | "then"
                    | "time"
                    | "while"
                    | "until"
                    | "coproc"
            ),
            // `;;`, `;&`, `;;&` tokenize as Word (SEMI_SEMI family are in the
            // GNU list); a word after `function`/`coproc` also qualifies;
            // TIMEOPT/TIMEIGN (`time -p' / `time --') are in the GNU list
            // too (parse.y:5929-5930).
            TokenKind::Word => {
                matches!(value.as_str(), ";;" | ";&" | ";;&")
                    || self.parse_state.last_was_time_option
                    || matches!(&self.parse_state.token_before_that,
                        Some((TokenKind::Keyword, v)) if v == "function" || v == "coproc")
            }
            _ => false,
        }
    }

    /// GNU parse.y:3163 assignment_acceptable(token) =
    /// command_token_position(token) && !PST_CASEPAT, where
    /// command_token_position (parse.y:3157-3161) holds when the
    /// previous token was ASSIGNMENT_WORD, when a redirection list is
    /// open before the command word (PST_REDIRLIST), or when
    /// reserved_word_acceptable holds. This is the position gate for
    /// read_token_word's `[` span consumption (parse.y:5636): only in
    /// this position may a subscript span swallow whitespace into the
    /// word. Inside a conditional command no assignment statement can
    /// appear, so PST_CONDCMD stands the gate down as well.
    pub(in crate::lexer) fn assignment_word_position(&self) -> bool {
        if self.parse_state.case_pattern || self.parse_state.in_cond_command {
            return false;
        }
        // GNU parsing_redirection(last_read_token) != 0 (parse.y:3147):
        // the previous token is a redirection operator, so the word
        // about to be scanned is that redirection's TARGET. The target
        // is consumed by the redirection reader, not read in command
        // position, and command_token_position's PST_REDIRLIST arm is
        // explicitly closed while parsing_redirection holds
        // (parse.y:3159-3160) — no assignment span arms here, for the
        // operator class or for whitespace (`> a[1 2]` splits in GNU).
        if self
            .parse_state
            .last_token
            .as_ref()
            .is_some_and(|(kind, _)| token_is_redirection(kind))
        {
            return false;
        }
        match &self.parse_state.last_token {
            None => true,
            Some((TokenKind::Assignment, _)) => true,
            // PST_REDIRLIST arm (parse.y:3157-3161): a redirection list
            // is open ahead of this command's first word element, so a
            // word read after a completed redirection + target is still
            // in command position (`> /dev/null a[64|3]=A`).
            _ if self.parse_state.redirlist_open => true,
            _ => self.reserved_word_position(),
        }
    }

    /// Track the GNU reader state that affects `{` handling:
    /// reserved-word acceptability (last two tokens) and PST_CASEPAT.
    pub(super) fn record_token(&mut self, token: &mut Token) {
        // rubash#1871: the reserved-word verdict for THIS token in the
        // state in which it was READ — captured before any of this
        // token's own state updates below (notably the
        // last_was_time_option rewrite, which describes the NEXT
        // token's window). The history demotion at the bottom must use
        // this value: recomputing reserved_word_position() after the
        // rewrite demoted a keyword read inside the time-option window
        // (`time -p coproc C { ...; }`: reading `coproc' cleared
        // last_was_time_option, so the recomputation called its
        // position non-reserved and recorded (Word, "coproc") — two
        // tokens later the `{` after the coproc NAME then failed the
        // token_before_that == coproc arm and never became a group
        // opener). GNU's CHECK_FOR_RESERVED_WORD (parse.y:3168) judges
        // the token by last_read_token as it stood when the token was
        // read, which is exactly this capture (and the value the
        // reserved_position stamp above derives from).
        let read_time_reserved_position = self.reserved_word_position();
        // The same read-time capture for the assignment classification
        // below: assignment_word_position() judged against the state
        // in which THIS token was read (last_token still names the
        // previous token here), exactly as GNU's read_token_word
        // consults assignment_acceptable(last_read_token) while the
        // word is being read (parse.y:5792).
        let read_time_assignment_position = self.assignment_word_position();
        // rubash#1721: stamp the reserved-word verdict for word-path
        // keyword tokens from the reader state in which the token was
        // READ (before this token updates it below) — the same state
        // the history demotion at the bottom of this function uses.
        // GNU CHECK_FOR_RESERVED_WORD (parse.y:3168) recognizes a
        // reserved word only when reserved_word_acceptable (parse.y:
        // 5899) holds for the previous token, and under PST_CASEPAT
        // (parse.y:3177-3186) only `esac' is recognized, and not after
        // `|' (Posix grammar rule 4). Completeness scans fold the
        // token's `reserved_position` stamp instead of its bare kind,
        // so an argument-position `if' (`command -vkb if' in a case
        // clause) no longer opens a phantom compound frame there.
        if token.kind == TokenKind::Keyword && is_keyword(&token.value) {
            token.reserved_position = if self.parse_state.case_pattern {
                // parse.y:3181-3184 (CHECK_FOR_RESERVED_WORD under
                // PST_CASEPAT): an `esac' directly after `|' (Posix grammar
                // rule 4) or `(' (the phantom rule) is pattern text, never
                // the terminator — it is not a reserved word there.
                token.value == "esac"
                    && !matches!(
                        &self.parse_state.last_token,
                        Some((TokenKind::Pipe, _)) | Some((TokenKind::PipeErr, _))
                    )
                    && !matches!(
                        &self.parse_state.last_token,
                        Some((TokenKind::Keyword, v)) if v == "("
                    )
            } else {
                self.reserved_word_position()
            };
        }
        let keyword_is = |v: &str| token.kind == TokenKind::Keyword && token.value == v;
        let word_is = |v: &str| token.kind == TokenKind::Word && token.value == v;
        // rubash#1721: a keyword-spelled case word (`case if in',
        // `case in in', `case esac in') IS the operand — GNU's grammar
        // takes a WORD there and recognizes no reserved word in that
        // slot, and the parser's collect_case_word likewise accepts a
        // Keyword token as the subject. Excluding Keyword here left
        // case_expect_in unarmed, the `in' unrecognized, and the first
        // clause's PST_CASEPAT state (case_pattern / case_pattern_close
        // / the reserved_position CASEPAT branch) lost with it.
        let is_case_operand = matches!(
            token.kind,
            TokenKind::Word
                | TokenKind::Variable
                | TokenKind::CommandSubst
                | TokenKind::Assignment
                | TokenKind::BraceExpand
                | TokenKind::Keyword
        ) && !word_is(";;")
            && !word_is(";&")
            && !word_is(";;&");

        // `case` is a reserved word only in command position; counting it
        // unconditionally would turn `echo case x in {)` into pattern state.
        // parse.y:3177-3178: inside PST_CASEPAT only `esac' is recognized,
        // so a pattern-list `case' (`(case|...)`) is pattern text — it must
        // not open a nested case frame (rubash#3000: it inflated
        // case_stmt_depth, so a later terminator left the depth wrong).
        if !self.parse_state.case_pattern && self.reserved_word_position() && keyword_is("case") {
            self.parse_state.case_stmt_depth += 1;
            self.parse_state.case_expect_word = true;
        } else if self.parse_state.case_expect_word {
            // GNU expecting_in_command == CASE: the operand must be a word
            // token (parse.y:3370 token_before_that == CASE && "in").
            self.parse_state.case_expect_word = false;
            if is_case_operand {
                self.parse_state.case_expect_in = true;
            }
        } else if self.parse_state.case_expect_in {
            // parse.y:3390: `in` is also recognized after a newline
            // following the case word.
            if keyword_is("in") || word_is("in") {
                self.parse_state.case_pattern = true;
                self.parse_state.case_expect_in = false;
            } else if token.kind != TokenKind::Semicolon {
                self.parse_state.case_expect_in = false;
            }
        }
        if self.parse_state.case_pattern && keyword_is(")") {
            // parse.y:3787-3788: the `)` ending a pattern list leaves
            // PST_CASEPAT; `;;`/family below re-enter it for the next clause.
            // Stamp the closer on the token (niubash#482): completeness
            // readers must not report this `)` as a stray close.
            token.case_pattern_close = true;
            self.parse_state.case_pattern = false;
        }
        if self.parse_state.case_stmt_depth > 0
            && (word_is(";;") || word_is(";&") || word_is(";;&"))
        {
            self.parse_state.case_pattern = true;
        }
        // GNU CHECK_FOR_RESERVED_WORD (parse.y:3168-3177): inside PST_CASEPAT
        // only an UNQUOTED `esac' terminates the case. A backslash-quoted
        // `\esac' (Word, raw `\esac') is pattern text, as is an `esac'
        // directly after `|' (Posix grammar rule 4, parse.y:3181-3182) or
        // `(' (parse.y:3183-3184) — the parser side already carries this
        // shape (is_case_end_keyword). The one Word-`esac' that DOES
        // terminate is the empty case's (parse.y:3433-3441
        // special_case_tokens): `case x in esac' lexes `esac' as a Word
        // (reserved_word_position is false after `in'), so a Word `esac'
        // while the pattern state the header `in' just armed is still live
        // — the header consumed (case_expect_in clear, so not the subject
        // `in' of `case in esac'), directly after that `in' (so not a
        // pattern `in' after `|' / `(') — closes the case. A Word `esac'
        // in a clause body (`foo in esac') is an argument, never a
        // terminator: case_pattern is false there.
        let terminates_case = self.parse_state.case_stmt_depth > 0
            && ((keyword_is("esac")
                && !(self.parse_state.case_pattern
                    && (matches!(
                        &self.parse_state.last_token,
                        Some((TokenKind::Pipe, _)) | Some((TokenKind::PipeErr, _))
                    ) || matches!(
                        &self.parse_state.last_token,
                        Some((TokenKind::Keyword, v)) if v == "("
                    ))))
                || (word_is("esac")
                    && self.parse_state.case_pattern
                    && !self.parse_state.case_expect_in
                    && matches!(&self.parse_state.last_token, Some((_, v)) if v == "in")
                    && !matches!(
                        &self.parse_state.token_before_that,
                        Some((TokenKind::Pipe, _)) | Some((TokenKind::PipeErr, _))
                    )
                    && !matches!(
                        &self.parse_state.token_before_that,
                        Some((TokenKind::Keyword, v)) if v == "("
                    )));
        if terminates_case {
            self.parse_state.case_stmt_depth -= 1;
            self.parse_state.case_pattern = false;
            self.parse_state.case_expect_in = false;
        }

        // GNU PST_CONDCMD/PST_REGEXP port. `[[' opens the conditional
        // (parse.y:3654), `]]' closes it — but only the depth-zero `]]':
        // under PST_REGEXP the reader absorbs an open `(' group into the
        // ONE RHS word via parse_matched_pair (parse.y:5443-5461), so a
        // `]]' met while the group is open is word text, never COND_END,
        // and PST_CONDCMD stays armed until the group closes and the
        // real closer arrives. Resetting at the data `]]' (rubash#1524)
        // disarmed the state mid-construct: the deferred-close line then
        // failed the tokenize driver's leading_ws admission (which reads
        // the pass-start state), the conditional fragments lost their
        // inter-token spacing, and the parser merged the rest of the
        // construct into the RHS word, swallowing the syntax error.
        // The `=~' operator arms the
        // regexp RHS word (parse.y:5169) which stays ONE GNU word —
        // read_token_word absorbs `('/`)'/`|' and everything between via
        // parse_matched_pair (parse.y:5443-5461) — until whitespace at
        // paren depth zero ends it (parse.y:5212 clears the bits after the
        // RHS token returns). Rubash splits that word into several tokens;
        // these fields track whether the word is still open so the `#'
        // branch below can keep a token-initial `#' as DATA the way GNU
        // does (read_token's `#' comment branch, parse.y:3607, never sees
        // the inside of the RHS word).
        let cond_paren_delta = |token: &Token| -> i32 {
            if token.kind == TokenKind::Keyword {
                match token.value.as_str() {
                    "(" => 1,
                    ")" => -1,
                    _ => 0,
                }
            } else {
                0
            }
        };
        let token_end = token.position + token.raw.len();
        // rubash#3203: whether THIS token is a genuine COND_END — set
        // only by the PST_CONDCMD reset arm below, the one place the
        // reader state proves the token closed a conditional. Synced
        // into parse_state at the last_token rewrite at the bottom.
        let mut token_is_cond_end = false;
        if self.reserved_word_position() && (keyword_is("[[") || word_is("[[")) {
            self.parse_state.in_cond_command = true;
            self.parse_state.cond_rhs_regexp = false;
            self.parse_state.cond_rhs_started = false;
            self.parse_state.cond_rhs_paren_depth = 0;
        } else if self.parse_state.in_cond_command
            && (keyword_is("]]") || word_is("]]"))
            && self.parse_state.cond_rhs_paren_depth <= 0
            // rubash#1553: a depth-zero `]]' that ABUTS the still-open
            // regexp RHS word is word text, not COND_END — the group
            // having closed only means parse_matched_pair returned; the
            // word itself ends at whitespace (parse.y:5443-5461 absorbs
            // the pair INTO the word, and `]' is not a word-break
            // character). `(b)]]' therefore leaves PST_CONDCMD armed:
            // resetting here disarmed the NEXT line's leading_ws capture
            // admission (which reads the pass-start state), and the
            // following line's tokens lost their spacing, gluing the
            // parser's near token (`echoa' for GNU's `echo'). The
            // fragment branch below owns this token when the reset is
            // suppressed. Abutment is the position test the `#'-in-word
            // branch below already uses (token start == previous
            // fragment end): `leading_ws' cannot serve here — it is
            // only filled by the feeder's post-pass capture, so it is
            // empty for every token record_token ever sees.
            && !(self.parse_state.cond_rhs_regexp
                && self.parse_state.cond_rhs_started
                && token.position == self.parse_state.cond_rhs_last_token_end)
        {
            self.parse_state.in_cond_command = false;
            self.parse_state.cond_rhs_regexp = false;
            self.parse_state.cond_rhs_started = false;
            self.parse_state.cond_rhs_paren_depth = 0;
            token_is_cond_end = true;
        } else if self.parse_state.in_cond_command && word_is("=~") {
            self.parse_state.cond_rhs_regexp = true;
            self.parse_state.cond_rhs_started = false;
            self.parse_state.cond_rhs_paren_depth = 0;
        } else if self.parse_state.cond_rhs_regexp {
            if !self.parse_state.cond_rhs_started {
                // The first fragment after `=~' begins the RHS word
                // regardless of leading whitespace (GNU's read_token skips
                // it before read_token_word starts).
                self.parse_state.cond_rhs_started = true;
                self.parse_state.cond_rhs_paren_depth += cond_paren_delta(token);
                token.regexp_rhs_fragment = true;
            } else if !token.leading_ws.is_empty() && self.parse_state.cond_rhs_paren_depth <= 0 {
                // Whitespace at depth zero: the GNU RHS word ended before
                // this token (parse.y:5212).
                self.parse_state.cond_rhs_regexp = false;
                self.parse_state.cond_rhs_started = false;
                self.parse_state.cond_rhs_paren_depth = 0;
            } else {
                self.parse_state.cond_rhs_paren_depth += cond_paren_delta(token);
                // A fragment abutting the previous one (or continuing an
                // open `(' group) is still inside the ONE GNU word:
                // parse.y:3663 `if (parser_state & PST_REGEXP) goto
                // tokword' — reserved-word recognition never happens
                // inside it (rubash#461: `while [[ x =~ x|case ]]; do'
                // must not open a phantom `case' frame that swallows the
                // `do').
                token.regexp_rhs_fragment = true;
            }
        }
        self.parse_state.cond_rhs_last_token_end = token_end;

        // TIMEOPT/TIMEIGN recognition (parse.y:3470-3479): `-p' after the
        // `time' keyword and `--' after `time'/`time -p' are dedicated
        // tokens, not plain words — computed against the PREVIOUS token
        // before last_token shifts.
        self.parse_state.last_was_time_option = token.kind == TokenKind::Word
            && matches!(
                (token.value.as_str(), &self.parse_state.last_token),
                ("-p", Some((TokenKind::Keyword, kw))) if kw == "time"
            )
            || token.kind == TokenKind::Word
                && token.value == "--"
                && matches!(
                    &self.parse_state.last_token,
                    Some((TokenKind::Keyword, kw)) if kw == "time"
                )
            || token.kind == TokenKind::Word
                && token.value == "--"
                && matches!(
                    &self.parse_state.last_token,
                    Some((TokenKind::Word, prev)) if prev == "-p"
                );

        // rubash#1370: GNU produces a reserved-word TOKEN (COPROC,
        // TIME, IF, ...) only when the word is read where a reserved
        // word is acceptable — CHECK_FOR_RESERVED_WORD (parse.y:3168)
        // runs read_token_word's result through
        // reserved_word_acceptable(last_read_token) (parse.y:5899);
        // anywhere else the reader returns a plain WORD, and it is the
        // PRODUCED token that last_read_token then names. Rubash's word
        // path marks every keyword-VALUED word TokenKind::Keyword and
        // lets the parser demote it, so the reader HISTORY must record
        // the same demotion: a word-path keyword token that was not
        // itself read in a reserved position is recorded as a Word.
        // Without this, `command coproc C { ...; }` left
        // (Keyword, "coproc") in token_before_that,
        // reserved_word_position() treated the `{` after the coproc
        // NAME as a group opener and folded the group into one word —
        // GNU keeps `{`/`}` as word text there and syntax-errors on
        // the stray `}`.
        //
        // The demotion is restricted to word-path keywords
        // (classification::is_keyword — exactly the set GNU produces
        // through read_token_word + CHECK_FOR_RESERVED_WORD). The
        // earlier 830774bd attempt demoted EVERY Keyword token,
        // including the dedicated-branch `(`/`)` tokens after a
        // function NAME: the recorded (Word, ")") broke the reserved
        // chain for the body `{`, the group opener stopped folding,
        // and the parser's brace-end fallback mis-sliced a later
        // definition — an ordinary `f() { ...; }` followed by a
        // function definition inside a subshell died with a spurious
        // syntax error. Structural tokens (`{`, `}`, `(`, `)`, folded
        // groups) are produced by dedicated scan branches whose kind
        // never depends on the word-position check, so their history
        // kind is recorded verbatim. `!` is the one exception
        // (rubash#3639): it is a dedicated-branch token too, but GNU
        // produces it through read_token_word + CHECK_FOR_RESERVED_WORD
        // exactly like the word-path keywords (word_token_alist
        // parse.y:2378 `{"!", BANG}`) — BANG only where
        // reserved_word_acceptable holds — so an argument `!` is a
        // WORD in GNU's reader history and must be recorded as one
        // here, or the `{` after it folds into one word
        // (`printf '! { }'` reports one `{ }` word).
        // GNU's TIME exception rides on the same classification:
        // time_command_acceptable (parse.y:3286) has no `|' case, so
        // a `time' read where a pipe connector opened this command
        // position is produced as a plain WORD even though `|' is in
        // reserved_word_acceptable's general set — and it is that
        // WORD that last_read_token then names, which is why a
        // following `{' is word text there, not a group opener
        // (rubash#1839: `echo hi | time { echo x; }` — GNU's error
        // is the stray `}' after the `;', not a folded group).
        // The predecessor walk is GNU's own ';'/'\n' step to
        // token_before_that, at the same two-token width the
        // reader history keeps: newline separators are recorded
        // as Semicolon here, and a real `;' directly after a pipe
        // is input the grammar has already rejected before this
        // token's classification can matter.
        let time_after_pipe = token.value == "time" && {
            let mut chain = [
                self.parse_state.last_token.as_ref(),
                self.parse_state.token_before_that.as_ref(),
            ]
            .into_iter()
            .flatten();
            loop {
                match chain.next() {
                    Some((TokenKind::Pipe | TokenKind::PipeErr, _)) => break true,
                    Some((TokenKind::Semicolon, _)) => continue,
                    _ => break false,
                }
            }
        };
        let history_kind = if token.kind == TokenKind::Keyword
            && is_keyword(&token.value)
            && (!read_time_reserved_position || time_after_pipe)
        {
            TokenKind::Word
        } else if token.kind == TokenKind::Keyword
            && token.value == "!"
            && !read_time_reserved_position
        {
            // rubash#3639: the `!` exception to the verbatim-history
            // rule above (parse.y:3168 + :2378). A genuine BANG —
            // command position, after `time`, after `(`/`;`/etc. —
            // keeps its Keyword history, so the fold for a negated
            // group (`! { ...; }`) still fires.
            TokenKind::Word
        } else if token_is_word_element(&token.kind)
            && read_time_assignment_position
            && is_assignment_word(&token.raw)
        {
            // GNU parse.y:5846: read_token returns ASSIGNMENT_WORD
            // only when the word carries both W_ASSIGNMENT and
            // W_NOSPLIT. W_ASSIGNMENT is general.c:480 assignment()
            // on the raw token — bracket arm included, so the
            // array-element form counts (is_assignment_word) — and
            // W_NOSPLIT is set only when the word was read in
            // assignment-acceptable position (parse.y:5789-5796).
            // last_read_token therefore names ASSIGNMENT_WORD after
            // a command-position assignment word, scalar or element,
            // which is what keeps command_token_position
            // (parse.y:3157-3161) armed across a whole assignment
            // prefix: in `> /dev/null a[64|3]=A b[64|3]=B` the first
            // element word closes PST_REDIRLIST, so only this
            // ASSIGNMENT_WORD arm can arm the second word's span
            // (rubash#2605 round 3). The token-stream kind is
            // untouched — element words keep riding the parser's
            // array-element channel; only the reader history is
            // classified the way GNU's reader classifies it.
            TokenKind::Assignment
        } else if token.kind == TokenKind::Assignment && !read_time_assignment_position {
            // The demotion half of the same parse.y:5846 rule: an
            // assignment-shaped scalar word read OUTSIDE assignment
            // position (an argument, a redirect target) is a WORD
            // in GNU's reader history, however the token stream
            // classifies it — so it cannot arm a following word's
            // subscript span either (`echo x=1 a[1 2]=B` splits).
            TokenKind::Word
        } else {
            token.kind.clone()
        };
        // PST_REDIRLIST bookkeeping (make_cmd.c:483 sets the flag when a
        // simple command is created, make_cmd.c:489 clears it when the
        // first word element joins, make_cmd.c:816 clears it at command
        // end). Judge by the token's effective kind (history_kind: the
        // demotion above is exactly what GNU's last_read_token names)
        // and by the PREVIOUS token, still in last_token here: a
        // word-element token recorded directly after a redirection
        // operator is that redirection's TARGET — consumed by the
        // redirection production, not a word element — so it leaves
        // both flags untouched, while any other word element latches
        // word_element_seen and closes the list. A redirection operator
        // opens the list only before the first word element; any other
        // token is a command boundary and resets both.
        let was_redirect_target = token_is_word_element(&history_kind)
            && self
                .parse_state
                .last_token
                .as_ref()
                .is_some_and(|(kind, _)| token_is_redirection(kind));
        if token_is_redirection(&history_kind) {
            if !self.parse_state.word_element_seen {
                self.parse_state.redirlist_open = true;
            }
        } else if token_is_word_element(&history_kind) {
            if !was_redirect_target {
                self.parse_state.word_element_seen = true;
                self.parse_state.redirlist_open = false;
            }
        } else {
            self.parse_state.word_element_seen = false;
            self.parse_state.redirlist_open = false;
        }
        self.parse_state.token_before_that = self.parse_state.last_token.take();
        self.parse_state.last_token = Some((history_kind, TokStr::from(token.value.as_str())));
        // The ARITH_CMD / COND_END predecessor bits for the token just
        // recorded (rubash#3203/#3204): cond_end comes from the
        // PST_CONDCMD reset arm above, never from the word value;
        // arith_cmd from the folded token's value shape — kind Keyword
        // with the whole `((…))' text, whose only producer is the
        // scanner's parse_dparen fold branch (single `('/`)' word
        // tokens carry one-character values and never match).
        self.parse_state.last_token_cond_end = token_is_cond_end;
        self.parse_state.last_token_arith_cmd = token.kind == TokenKind::Keyword
            && token.value.starts_with("((")
            && token.value.ends_with("))");
    }
}
