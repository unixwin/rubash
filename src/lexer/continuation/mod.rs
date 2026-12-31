use super::heredoc_scan::skip_heredoc_top_level;

mod close_char_residuals;
mod delim_helpers;
mod open_procsub;
mod residuals;
#[cfg(test)]
mod tests;

pub(crate) use close_char_residuals::{
    balanced_residuals_advance, close_char_residuals_advance, subscript_residuals_advance,
    BalancedResidualState, CloseCharResidualState, SubscriptResidualState,
};
use close_char_residuals::{
    close_char_operator_context, update_command_substitution_case_depth_staged_chars,
};
pub(super) use open_procsub::has_unclosed_quotes;
pub(crate) use open_procsub::{
    line_ends_in_open_operator_process_substitution, word_ends_in_open_process_substitution,
};
pub(super) use residuals::compound_line_boundary_state;
#[cfg(test)]
use residuals::has_unclosed_compound_assignment;
pub(crate) use residuals::{
    compound_residuals_advance, comsub_residuals_advance, has_unclosed_command_substitution,
    quotes_residuals_advance, unclosed_command_substitution_depth, CompoundResidualState,
    ComsubResidualState, QuotesResidualState,
};

use delim_helpers::*;
pub(super) use delim_helpers::{ends_with_unquoted_backslash, nested_compassign_opener};
pub(crate) use delim_helpers::{UnclosedDelim, UnclosedInput};

/// Returns the innermost pending construct's verdict for `input`, or None
/// when every matched-pair construct is closed.
pub(crate) fn unclosed_input_close_char_posix(input: &str, posix: bool) -> Option<UnclosedInput> {
    let chars: Vec<char> = input.chars().collect();
    let mut stack: Vec<UnclosedDelim> = Vec::new();
    // Word-level state for funsub-flagged delimiters, parallel to their
    // stack order: parse.y:5899 reserved_word_acceptable is a TOKEN-level
    // predicate — `term_ready` alone sees only the last character class,
    // so a body ending in a compound command spelled by reserved words
    // (`... fi`, `... done`, `... esac`, `... ]]`) needs the word itself
    // classified (the same FunsubWordTracker extract_funsub_body_tail
    // carries; rubash#4017).
    let mut funsub_words: Vec<crate::lexer::classification::FunsubWordTracker> = Vec::new();
    let mut line = 1usize;
    let mut comment_start = true;
    // GNU parse.y: a bare `(` only opens a subshell/array-list when the
    // parser expects a command (start, after a separator, after a command
    // keyword like `if`/`in`) or directly follows `=` in an assignment
    // word (`ddd=(aaa` spans lines). A `(` mid-command is an immediate
    // syntax error, not a continuation — tracking this keeps `echo (`
    // from swallowing the following lines into a dead group.
    let mut at_command = true;
    let mut cur_word = String::new();
    // rubash#4132: quote state local to an open backquote body. While a
    // backquote holds the stack top no quote frames are pushed (the body
    // is atomic for the stack, rubash#1184), but the heredoc opacity arm
    // below still reads the body's raw bytes — and a `<<` inside the
    // body's own quotes is word data to the body's re-lex
    // (parse.y:5305 read_token_word), never an operator. These flags
    // track the body's own quote toggles so the heredoc arm can gate on
    // them; escape pairs are consumed by the loop-top escape arm before
    // a flag can see the escaped char, exactly as the frame's own
    // consumption sees them. The flags reset with the frame.
    let mut backquote_single = false;
    let mut backquote_double = false;
    // perf19 case-pattern tracking — the same word machine the parked
    // close-char scan carries (`close_char_operator_context`,
    // update_command_substitution_case_depth; GNU parse.y:1037 case
    // grammar: a pattern's `)` is a case token, not the enclosing
    // subshell/`$(` closer).
    let mut case_word = String::new();
    let mut case_depth = 0usize;
    let mut case_word_boundary = true;
    let mut case_current_word_boundary = true;
    let mut case_in_stage = 0u8;
    // parse.y:29 PST_CASEPAT (set at :3379/3396, cleared at :3787-3788):
    // inside a pattern list reserved words are word data — the region bit
    // keeps a pattern-position `case` from inflating case_depth (rubash#380).
    let mut case_pattern_region = false;
    // rubash#2784: pattern-content witness (mirror of the skip.rs
    // oracle's in skip_parenthesized_unit_corrected): a `)` arriving
    // while a case preamble is unfinished closes the enclosing unit
    // for the body parser (GNU parse_comsub, parse.y:4451) instead of
    // being held as case syntax to EOF.
    let mut case_pattern_seen = false;
    // rubash#2789: pattern-content bookkeeping for the pop arm's
    // reclassification predicate — the mirror of the parser arm's
    // locals in dollar_command_substitution (same names, same
    // meaning). The #2784 witness above only resets at clause
    // terminators; this bookkeeping additionally tracks each
    // pattern list separately (`|` reset, pattern-list opener,
    // nested pattern parens), which is what the parser arm judges.
    let mut case_pattern_content = false;
    let mut case_pattern_paren_depth = 0usize;
    let mut case_pattern_opener_available = true;
    let mut case_pattern_region_seen = false;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        let top = stack.last().copied();
        if ch == '\n' {
            line += 1;
        }
        // rubash#2789: pre-update snapshot for the pop arm's
        // reclassification predicate. The case-depth update below
        // completes the subject/`in` words and disarms the region
        // at a pattern `)`, so the pop arm judges by the values in
        // force BEFORE this char's update — the same capture the
        // parser arm takes in dollar_command_substitution.
        let region_before = case_pattern_region;
        let content_before = case_pattern_content;
        let stage_before = case_in_stage;
        let word_before = case_word.clone();
        // Would the comment arms below consume this `#`? Comment
        // text is never pattern content (the parser arm's comment
        // arm continues before its bookkeeping; mirrored here).
        let comment_consumes = ch == '#'
            && comment_start
            && match top {
                None => true,
                Some(d) => {
                    (d.close == ')' || d.funsub)
                        && !(d.close == ')' && d.report_open && !d.array_list)
                }
            };
        // rubash#2789 bookkeeping advance (mirror of the parser
        // arm's per-char match): track whether the armed pattern
        // region has seen pattern content yet. Same gate as the
        // case-depth update (operator context — the gate's own
        // quote tracking). A `\` or backquote in the region falls
        // to the catch-all, exactly the parser arm's escape and
        // backquote arms setting content there.
        if case_depth > 0 && region_before && close_char_operator_context(top) && !comment_consumes
        {
            match ch {
                '(' => {
                    // The pattern-list opener is available only as
                    // the first content of a pattern; any other `(`
                    // nests.
                    if case_pattern_paren_depth == 0
                        && !case_pattern_content
                        && case_pattern_opener_available
                    {
                        case_pattern_opener_available = false;
                    } else {
                        case_pattern_paren_depth += 1;
                        case_pattern_content = true;
                    }
                }
                '|' if case_pattern_paren_depth == 0 => {
                    // Pattern separator: the next pattern starts empty.
                    case_pattern_content = false;
                    case_pattern_opener_available = true;
                }
                ')' if case_pattern_paren_depth > 0 => {
                    case_pattern_paren_depth -= 1;
                }
                '&' => {
                    // `;&` is a clause terminator, not pattern content.
                    if chars.get(i.wrapping_sub(1)) != Some(&';') {
                        case_pattern_content = true;
                    }
                }
                ';' => {}
                c if c.is_whitespace() => {}
                _ => case_pattern_content = true,
            }
        }
        if close_char_operator_context(top) {
            update_command_substitution_case_depth_staged_chars(
                &chars,
                i,
                ch,
                &mut case_word,
                &mut case_depth,
                &mut case_word_boundary,
                &mut case_current_word_boundary,
                &mut case_in_stage,
                &mut case_pattern_region,
            );
        } else if top.is_some_and(|d| d.close == '\'' || d.close == '"') {
            case_word.clear();
            case_word_boundary = false;
        }
        // rubash#2789: a freshly armed pattern region (at `in`, or
        // re-armed at a clause terminator) starts with empty
        // pattern bookkeeping; a disarmed region re-arms the reset
        // (mirror of the parser arm's region_seen tracking).
        if case_pattern_region {
            if !case_pattern_region_seen {
                case_pattern_content = false;
                case_pattern_paren_depth = 0;
                case_pattern_opener_available = true;
                case_pattern_region_seen = true;
            }
        } else {
            case_pattern_region_seen = false;
        }
        // rubash#2784 pattern-content witness advance (mirror of the
        // skip.rs oracle's advance).
        if case_depth == 0
            || (ch == ';'
                && chars
                    .get(i + 1)
                    .is_some_and(|next| *next == ';' || *next == '&')
                && case_pattern_region)
        {
            case_pattern_seen = false;
        } else if case_in_stage == 3
            && case_pattern_region
            && (!case_word.is_empty() || (!ch.is_whitespace() && ch != ')'))
        {
            case_pattern_seen = true;
        }
        // perf19: heredoc body opacity (make_cmd.c:512 make_here_document
        // reads the body raw; parse.y:3120 gather_here_documents, and
        // parse.y:3557 read_token streams past the terminator). Same arm
        // and context gate as the parked scan; the jumped newlines still
        // advance the diagnostic line counter.
        if ch == '<'
            && chars.get(i + 1) == Some(&'<')
            && chars.get(i + 2) != Some(&'<')
            && close_char_operator_context(top)
            && !(top.is_some_and(|d| d.close == '`') && (backquote_single || backquote_double))
        {
            if let Some((next, _terminator_found)) = skip_heredoc_top_level(&chars, i) {
                line += chars[i..next].iter().filter(|c| **c == '\n').count();
                comment_start = true;
                cur_word.clear();
                case_word.clear();
                case_word_boundary = true;
                if let Some(d) = stack.last_mut() {
                    if d.funsub {
                        if let Some(w) = funsub_words.last_mut() {
                            w.finish_into(&mut d.term_ready);
                        }
                        d.term_ready = true;
                    }
                } else {
                    at_command = true;
                }
                i = next;
                continue;
            }
        }
        // `<<<` here-string (parse.y:3690-3706): one operator, consumed
        // atomically so its second `<` is never a `<<` opener.
        if ch == '<'
            && chars.get(i + 1) == Some(&'<')
            && chars.get(i + 2) == Some(&'<')
            && close_char_operator_context(top)
        {
            if let Some(d) = stack.last_mut() {
                if d.funsub {
                    if let Some(w) = funsub_words.last_mut() {
                        w.finish_into(&mut d.term_ready);
                    }
                    d.term_ready = false;
                }
            }
            comment_start = true;
            cur_word.clear();
            i += 3;
            continue;
        }
        if let Some(d) = top {
            if d.escapes && ch == '\\' {
                // An escaped character is word text everywhere. An
                // escaped newline is still a physical line: GNU's reader
                // counts it, so a construct after a line continuation
                // inside a body reports its physical line (the
                // stack-empty arm below counts the same pair).
                comment_start = false;
                // The pair is consumed whole below, so the funsub word
                // tracker never sees either char: an escape makes the
                // word quoted — never a reserved word
                // (parse.y:3170 CHECK_FOR_RESERVED_WORD's `quoted` gate).
                // Only a funsub top owns body text here; a nested unit's
                // escapes stay word material for its parent's tracker,
                // which the pop arm's poison_active already covers.
                if d.funsub {
                    if let Some(w) = funsub_words.last_mut() {
                        w.poison(d.term_ready);
                    }
                    if let Some(top_d) = stack.last_mut() {
                        top_d.term_ready = false;
                    }
                }
                if chars.get(i + 1) == Some(&'\n') {
                    line += 1;
                }
                i += 2;
                continue;
            }
            // perf19: a `)` while a case clause is open is a PATTERN
            // terminator (parse.y:1037), not this delimiter's closer —
            // unless the case preamble is unfinished (rubash#2784: no
            // `in` yet, or `in` with no pattern seen), where GNU's body
            // parser owns the paren and it closes this delimiter.
            let case_preamble_unfinished =
                matches!(case_in_stage, 1 | 2) || (case_in_stage == 3 && !case_pattern_seen);
            // rubash#2789: the reclassification predicate, judged by
            // the pre-update snapshot (mirror of the parser arm's
            // close conditions in dollar_command_substitution): the
            // `)` cannot be a case token — the armed pattern region
            // has no content yet, or it is glued to the `in` word,
            // or glued to the case subject — so it closes this
            // delimiter for the body parser (parse.y:4519-4521)
            // instead of being held as case syntax to EOF. The
            // per-pattern bookkeeping is what the #2784 witness
            // cannot express: it stays set across a `|` separator
            // and knows nothing of the pattern-list opener (stage
            // 4), and it can be polluted by an OUTER case's pattern
            // where the snapshot's `in`-glued arm still judges the
            // inner preamble correctly. The detention boundary is
            // unchanged: only a case opened INSIDE this delimiter
            // (case_depth > case_depth_at_push) is judged at all.
            let case_body_close = (region_before && !content_before)
                || (word_before == "in" && stage_before == 2)
                || (case_in_stage == 2 && !region_before && !word_before.is_empty());
            // parse.y:5407-5416 + 5899-5947: the funsub `}' special case
            // fires when reserved_word_acceptable(last_read_token) — the
            // scanner's term_ready — OR the FUNCTION/COPROC-name
            // fallback (parse.y:5940-5943) holds for this position.
            let funsub_close_ready = !d.funsub
                || d.term_ready
                || funsub_words.last().is_some_and(|w| w.name_ctx_fallback());
            if ch == d.close
                && funsub_close_ready
                && (d.pattern_paren
                    || !(d.close == ')'
                        && case_depth > d.case_depth_at_push
                        && !case_preamble_unfinished
                        && !case_body_close))
            {
                let popped_funsub = d.funsub;
                let popped_command = d.command;
                stack.pop();
                if d.close == '`' {
                    // rubash#4132: the body-local quote flags die with
                    // the backquote frame (see backquote_single above).
                    backquote_single = false;
                    backquote_double = false;
                }
                if popped_funsub {
                    funsub_words.pop();
                }
                // A closed subshell or brace group is a complete command:
                // an enclosing function substitution's `}' may now close.
                // Any other closed unit (quote, `$(`/`${`, backquote) is
                // word material: it makes an in-progress funsub word
                // unclean so it can never read as a reserved word
                // (parse.y:3170 CHECK_FOR_RESERVED_WORD's quoted gate).
                if let Some(parent) = stack.last_mut() {
                    if parent.funsub {
                        if !popped_command {
                            if let Some(w) = funsub_words.last_mut() {
                                w.poison_active();
                            }
                        } else {
                            parent.term_ready = true;
                        }
                    }
                }
                // `)` is a shell separator: a following `#` starts a
                // comment (`x=$(a)#c`). Quote/`}` closes stay mid-word.
                comment_start = d.close == ')';
                // A completed '...'/"..." span is WORD MATERIAL for the
                // at_command tracker (rubash#322): read_token returns one
                // WORD token for `"#F"`, so the whitespace after it marks
                // a non-command position exactly like a bare word does —
                // otherwise `[[ "#F" =~ (a #c) ]]` kept at_command through
                // the quoted LHS and the regexp `(` opened a phantom
                // subshell whose `#` commented out the closing `) ]]`.
                if d.close == '"' || d.close == '\'' {
                    cur_word.push('"');
                }
                i += 1;
                continue;
            }
            if d.close == '\'' {
                // Literal context: nothing else is special inside '...'.
                i += 1;
                continue;
            }
            // Inside `$(...)` / `( ... )` / `${ cmds; }` (report_open false —
            // the `$((` inner paren reports open and is arithmetic text
            // where `#` is the base operator, never a comment) a `#` at a
            // token boundary comments through end of line, so the `)` in
            // `$(# c )` cannot close the substitution (comsub-posix). An
            // array list (`name=(`, also report_open — parse_matched_pair's
            // start_lineno report) is element text where `#` IS a comment:
            // a `)` inside the comment must not close the list (probe
            // 2026-09-27: `declare -a x=(\n 1 # c )` at EOF → GNU reports
            // "unexpected EOF while looking for matching `)'" + exit 1).
            if d.close == ')' || d.funsub {
                if !(d.close == ')' && d.report_open && !d.array_list) && ch == '#' && comment_start
                {
                    while i < chars.len() && chars[i] != '\n' {
                        i += 1;
                    }
                    continue;
                }
                comment_start =
                    ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
            }
            if d.funsub {
                // Track command-terminator state: `${ cmd }' without a
                // separator before `}' never terminates (parse_comsub).
                // parse.y:5899 reserved_word_acceptable is token-level:
                // compound-command keywords and closers (`fi`, `done`,
                // `esac`, `]]`, a bare `)`, `(`/`{`) leave command
                // position ready for `}' exactly like `;' does — the
                // word tracker recovers the last token's class.
                if let Some(d) = stack.last_mut() {
                    if let Some(w) = funsub_words.last_mut() {
                        match ch {
                            ';' | '&' | '|' | '\n' => {
                                w.finish_into(&mut d.term_ready);
                                w.note_hard_token();
                                d.term_ready = true;
                            }
                            c if c.is_whitespace() => w.finish_into(&mut d.term_ready),
                            // `(`/`)` are in reserved_word_acceptable
                            // (parse.y:5907-5920); `{` is handled by its own
                            // arm below (whole-token + open-context gate).
                            '(' | ')' => {
                                w.finish_into(&mut d.term_ready);
                                w.note_hard_token();
                                d.term_ready = true;
                            }
                            // A lone `{` opens a brace group at command
                            // position, at the FUNCTION/COPROC-name fallback
                            // position, or under PST_ALLOWOPNBRC after
                            // `function` (parse.y:3444-3451 `{'.tokstr ==
                            // "{"' whole-token gate + parse.y:5940-5943);
                            // `{x`-glued or mid-word `{` stays word text.
                            '{' if !w.word_active()
                                && (d.term_ready || w.brace_open_ctx())
                                && crate::lexer::classification::brace_token_boundary_next(
                                    chars.get(i + 1).copied(),
                                ) =>
                            {
                                w.finish_into(&mut d.term_ready);
                                w.note_brace_open();
                                d.term_ready = true;
                            }
                            // A `}' that reached here did not close
                            // (term_ready was false and no name fallback):
                            // it is word text.
                            '}' => w.push('}', d.term_ready),
                            // Redirect operators are not in
                            // reserved_word_acceptable: the word after them
                            // is the redirect target.
                            '<' | '>' => {
                                w.finish_into(&mut d.term_ready);
                                w.note_hard_token();
                                d.term_ready = false;
                            }
                            // Quote/expansion openers are word material.
                            '\'' | '"' | '`' | '$' | '\\' => {
                                w.poison(d.term_ready);
                                d.term_ready = false;
                            }
                            _ => {
                                w.push(ch, d.term_ready);
                                d.term_ready = false;
                            }
                        }
                    } else {
                        match ch {
                            ';' | '&' | '|' | '\n' => d.term_ready = true,
                            c if !c.is_whitespace() => d.term_ready = false,
                            _ => {}
                        }
                    }
                }
            }
        } else {
            // Top-level `\` quotes the next character as literal word text
            // (parse.y read_token_word): an escaped `(` in `\<...` must not
            // open a paren delimiter. `\<newline>` is a continuation that
            // joins the word across lines.
            if ch == '\\' && i + 1 < chars.len() {
                if chars[i + 1] == '\n' {
                    line += 1;
                } else if chars[i + 1] != '=' {
                    cur_word.push(chars[i + 1]);
                }
                comment_start = false;
                i += 2;
                continue;
            }
            // Top-level comment: a word-initial '#' consumes to EOL
            // (parse.y read_token -> parse_comment).
            if ch == '#' && comment_start {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            comment_start = ch.is_whitespace()
                || matches!(ch, ';' | '&' | '|' | '(' | ')' | '{' | '}' | '<' | '>');
            match ch {
                // `(` is excluded: the push arm below gates on the state
                // BEFORE it — a mid-command `(` must not mark itself as
                // command position. `)` likewise: a stray `)` is a parse
                // error left to the parser, but after it a command follows.
                '\n' | ';' | '&' | '|' | ')' | '{' | '}' => {
                    at_command = true;
                    cur_word.clear();
                }
                '<' | '>' => {
                    // Redirect operator: a filename word follows, so `>(` is
                    // not command position.
                    cur_word.clear();
                    // rubash#564: an ADJACENT `(` makes this the process-
                    // substitution introducer, not an operator — GNU
                    // read_token's procsub check (parse.y:3776-3796) declines
                    // to return the `<`/`>` character when peek_char == '('
                    // and falls through to read_token_word (`tokword:`),
                    // whose shellexp arm (parse.y:5494-5524, syntax.h:84
                    // `shellexp(c) == '$' || '<' || '>'`) consumes the
                    // `(...)` body via parse_comsub (parse.y:4451). The body
                    // is command text where newlines are ordinary separators
                    // (the #564 probe: `cat <(echo` NL `echo hi2` NL `)` runs
                    // BOTH lines), so the reader crosses physical lines until
                    // the matching `)`. Push the body's `)` matched pair:
                    // EOF inside takes the yyerror route — `unexpected EOF
                    // while looking for matching `)'` at the EOF line, never
                    // "from `(' command" (the nested `(` arm's procsub rule,
                    // #551 C6). Quoted introducers never reach this arm (a
                    // quote delimiter holds the stack); the extra `i += 1`
                    // consumes the introducer's own `(` so the push arm
                    // below never sees it as a subshell.
                    if chars.get(i + 1) == Some(&'(') {
                        stack.push(UnclosedDelim {
                            close: ')',
                            open_line: line,
                            escapes: true,
                            report_open: false,
                            funsub: false,
                            command: false,
                            term_ready: false,
                            case_depth_at_push: case_depth,
                            array_list: false,
                            pattern_paren: false,
                            // Not a P_ARITH body: GNU reads the `<(`/`>(`
                            // body through parse_comsub's P_COMMAND mode
                            // (parse.y:5515 -> :5523, reached from the
                            // shellexp arm parse.y:5494 via read_token's
                            // procsub fall-through parse.y:3794-3798),
                            // where a `${` inside the body nests as
                            // ordinary command text — the
                            // parameter-brace suppression the `arith` mark
                            // drives (rubash#533, P_ARITH matched-pair
                            // scan) must stay off.
                            arith: false,
                        });
                        comment_start = true;
                        i += 1;
                    }
                }
                c if c.is_whitespace() => {
                    if !cur_word.is_empty() {
                        at_command = matches!(
                            cur_word.as_str(),
                            "if" | "then"
                                | "else"
                                | "elif"
                                | "while"
                                | "until"
                                | "do"
                                | "in"
                                | "!"
                                | "time"
                                | "coproc"
                                | "case"
                        );
                        cur_word.clear();
                    }
                }
                c if c.is_alphanumeric() || c == '_' || (c == '=' && !cur_word.is_empty()) => {
                    cur_word.push(c)
                }
                // parse.y read_token's last_read_token==WORD rule: every other
                // word character (`[`, `]`, `?`, `.`, `/`, ...) makes the
                // token a WORD too, so a `(` right after it is the
                // function-definition `(' — a parse error site, never a
                // subshell continuation (`[ ( 1` waits for nothing, #551 C4).
                // `(` itself stays excluded: the push arm below gates on the
                // state BEFORE it (is_subshell needs the empty word).
                _ if ch != '(' => cur_word.push(ch),
                _ => {}
            }
        }
        let in_double = top.is_some_and(|d| d.close == '"');
        // rubash#1184 f6, layer 1 (authorized captain-file change): GNU
        // delimits a backquote body atomically. The reader hands a
        // backquote to parse_matched_pair with open == close == '`'
        // (parse.y:4159), whose grouping branch runs only when
        // open != close (parse.y:4039-4042 — "Could also check
        // open == '`' if we want to parse grouping constructs inside
        // old-style command substitution", i.e. it deliberately does
        // not): quotes and `$` constructs inside the body are ordinary
        // characters that neither nest nor close anything, a bare
        // backtick ends the body (the loop-top close arm — parse.y:
        // 3974-3975 `ch == close` precedes the nested-begin branches),
        // and an escape pair is consumed by the loop-top escape arm.
        // Gate every push arm below while a backquote holds the stack
        // top, by shadowing the scrutinee with a sentinel that lands
        // in the inert `_` arm. The body bytes still flow through
        // every loop-top tracker above (case machine, heredoc
        // opacity, comment/word state) and the line counter, so no
        // tracker diverges; and since nothing can stack above it, a
        // pending backquote is automatically the verdict's stack top
        // (parse.y:3908-3912 reports it at its start_lineno). The
        // extracted body is parsed as its own input by the executor —
        // body-internal balance is that layer's question, not this
        // scan's (the mirror gate in close_char_residuals_advance
        // keeps the two scans in lockstep).
        // rubash#4132: advance the backquote-body quote flags (see the
        // declaration above). This point is past every arm that consumes
        // the char whole (escape pairs, the heredoc skip, the close arm
        // for the closing backquote itself), so a flag flip here is
        // exactly the state the body's re-lex would carry into the next
        // char — which is where the heredoc arm reads it.
        if top.is_some_and(|d| d.close == '`') {
            match ch {
                '\'' if !backquote_double => backquote_single = !backquote_single,
                '"' if !backquote_single => backquote_double = !backquote_double,
                _ => {}
            }
        }
        let ch = if top.is_some_and(|d| d.close == '`') {
            '\0'
        } else {
            ch
        };
        match ch {
            '\'' if !in_double => {
                // POSIX + Interp 221: `'` inside `"${...}"` is literal.
                if posix && squote_is_literal_in_posix_braced_dquote(&stack) {
                    comment_start = false;
                    i += 1;
                    continue;
                }
                // parse_matched_pair reports start_lineno for quotes.
                stack.push(UnclosedDelim {
                    close: '\'',
                    open_line: line,
                    escapes: false,
                    report_open: true,
                    funsub: false,
                    command: false,
                    term_ready: false,
                    case_depth_at_push: 0,
                    array_list: false,
                    pattern_paren: false,
                    arith: false,
                });
            }
            '"' => {
                stack.push(UnclosedDelim {
                    close: '"',
                    open_line: line,
                    escapes: true,
                    report_open: true,
                    funsub: false,
                    command: false,
                    term_ready: false,
                    case_depth_at_push: 0,
                    array_list: false,
                    pattern_paren: false,
                    arith: false,
                });
            }
            '`' => {
                // rubash#4132: a fresh backquote body starts unquoted.
                backquote_single = false;
                backquote_double = false;
                stack.push(UnclosedDelim {
                    close: '`',
                    open_line: line,
                    escapes: true,
                    report_open: true,
                    funsub: false,
                    command: false,
                    term_ready: false,
                    case_depth_at_push: 0,
                    array_list: false,
                    pattern_paren: false,
                    arith: false,
                });
            }
            '$' => {
                match chars.get(i + 1) {
                    Some('{') => {
                        // parse.y:5506: `${' followed by a FUNSUB_CHAR is a
                        // function substitution parsed as commands; a
                        // parameter expansion takes parse_matched_pair
                        // (yyerror path: EOF line either way).
                        // Extend parser.h:85 with `;` for 5.4. The `(`
                        // spelling remains excluded (it appears only in
                        // the `#if 0' arm at parser.h:83), so
                        // `${(M)x}' is a parameter brace whose first
                        // unquoted `}' closes (P_FIRSTCLOSE).
                        //
                        // parse.y:4126-4136 parse_matched_pair P_ARITH: inside
                        // `$(( ))` a non-funsub `${` is ORDINARY arithmetic
                        // text — no pair is pushed, so EOF names the
                        // arithmetic `)' (`$((1+${${x` reports `)', not `}',
                        // 2026-10-12 WSL GNU 5.3.0 probe, #551 C3). A funsub
                        // still recurses (parse_dollar_word).
                        // The `arith` mark covers every P_ARITH body push:
                        // the `$((` inner pair, the `$[ ]` legacy form and
                        // the adjacent-`((` dparen inner paren (#551 C3 +
                        // rubash#533/540 family).
                        let in_arith_pair = top.is_some_and(|d| d.arith);
                        let funsub = chars
                            .get(i + 2)
                            .copied()
                            .is_some_and(crate::lexer::is_funsub_char);
                        // Skip the push ONLY for a non-funsub `${` inside an
                        // arithmetic pair; a funsub recurses even there
                        // (parse.y:4134 FUNSUB_CHAR arm), and every `${`
                        // outside arithmetic pushes as before.
                        if !(in_arith_pair && !funsub) {
                            stack.push(UnclosedDelim {
                                close: '}',
                                open_line: line,
                                escapes: true,
                                // `${param` is a parse_matched_pair: EOF names
                                // the `${` line. The `${ ' funsub variant is a
                                // command context and reports the EOF line.
                                report_open: !funsub,
                                funsub,
                                command: false,
                                // The body opens at command position
                                // (parse.y:1115 funsub -> compound_list):
                                // `}' is recognizable from the first token,
                                // which is also what makes a leading
                                // reserved word (`[[`, `if`, `!`) classify.
                                term_ready: funsub,
                                case_depth_at_push: 0,
                                array_list: false,
                                pattern_paren: false,
                                arith: false,
                            });
                            if funsub {
                                funsub_words.push(
                                    crate::lexer::classification::FunsubWordTracker::default(),
                                );
                            }
                        }
                        if funsub {
                            comment_start = true;
                            // P380FIX (captain diff): the funsub body is a
                            // command context (parse.y:5506 — `${ cmds; }'),
                            // so its first word sits at command position like
                            // `$(`'s does; the `{` was consumed here without
                            // feeding the word machine and the FUNSUB_CHAR
                            // whitespace never restores the boundary.
                            case_word_boundary = true;
                        }
                        i += 1;
                    }
                    Some('(') => {
                        // $( EOF takes the yyerror path: line_number at EOF.
                        // `$((` is a single arithmetic construct parsed by
                        // parse_matched_pair instead: EOF names the `$(`
                        // line even when only the inner `)` was closed.
                        stack.push(UnclosedDelim {
                            close: ')',
                            open_line: line,
                            escapes: true,
                            report_open: chars.get(i + 2) == Some(&'('),
                            funsub: false,
                            command: false,
                            term_ready: false,
                            case_depth_at_push: case_depth,
                            array_list: false,
                            pattern_paren: false,
                            arith: false,
                        });
                        // A fresh substitution body starts at a token
                        // boundary: `$(#c` is a comment.
                        comment_start = true;
                        // P380FIX (captain diff): the comsub body is a fresh
                        // command stream (subst.c:7143 command_substitute ->
                        // parse_and_execute; parse.y:4451 parse_comsub), so
                        // its first word sits at command position and IS a
                        // reserved word — `$(case y in ...)` must open the
                        // case-depth machine. The `(` is consumed here
                        // without feeding the word machine, and the `$` feed
                        // cleared the boundary, so restore it explicitly
                        // (skip_cmd_subst enters after `$(` with
                        // word_boundary=true — same invariant). rubash#380.
                        if chars.get(i + 2) != Some(&'(') {
                            case_word_boundary = true;
                        }
                        if chars.get(i + 2) == Some(&'(') {
                            // $(( ... )) arithmetic nests a second ')' and is
                            // parsed by parse_matched_pair: start_lineno.
                            // The body is P_ARITH text: a `$`-`{` inside is
                            // literal (rubash#533).
                            stack.push(UnclosedDelim {
                                close: ')',
                                open_line: line,
                                escapes: true,
                                report_open: true,
                                funsub: false,
                                command: false,
                                term_ready: false,
                                case_depth_at_push: case_depth,
                                array_list: false,
                                pattern_paren: false,
                                arith: true,
                            });
                            i += 1;
                        }
                        i += 1;
                    }
                    Some('[') => {
                        // `$[ ]` is the legacy arithmetic form: read_token_word
                        // reads it through parse_matched_pair (P_ARITH,
                        // start_lineno), and its body takes the same
                        // literal-`$`-`{` rule as `$(( ` (rubash#533).
                        // Inside a dparen envelope (`$(( `/`(( ` — the
                        // adjacent inner paren pushed with arith+`)') the
                        // envelope's own parse_matched_pair(`(',`)') scan
                        // consumes the text before any inner `$[` scan could
                        // report (parse.y:4970 -> 3908-3915), so the `$[` is
                        // opaque arith text here and the group's `)' verdict
                        // stands (rubash#543 a1/a3, WSL GNU probes). The bare
                        // `echo $[1+2` hunt keeps its `]'.
                        if !top.is_some_and(|d| d.arith && d.close == ')') {
                            stack.push(UnclosedDelim {
                                close: ']',
                                open_line: line,
                                escapes: true,
                                report_open: true,
                                funsub: false,
                                command: false,
                                term_ready: false,
                                case_depth_at_push: case_depth,
                                array_list: false,
                                pattern_paren: false,
                                arith: true,
                            });
                        }
                        i += 1;
                    }
                    Some('$') => {
                        // rubash#4634: consume `$$` as a 2-char special
                        // parameter so the second `$` never pairs with `'...'`
                        // to open an escape-aware ANSI-C quote (`$$'a\'`).
                        i += 1;
                    }
                    Some('\'')
                        if top
                            .is_none_or(|d| d.close == '}' || d.close == ')' || d.close == '`') =>
                    {
                        // ANSI-C $'...': single-quote close, escapes live.
                        // parse.y:4062-4068 parse_matched_pair: inside a
                        // grouping construct ($(...), ${...}, subshell,
                        // backtick) a `$'` opens a nested P_ALLOWESC unit —
                        // its \' escapes stay inside and the enclosing
                        // construct's quote state never sees them
                        // (rubash#222/t0286: `${foo/$a/$''}` must not read
                        // as an unclosed `'`). Double quotes stay excluded:
                        // `"` is not in the guard set.
                        stack.push(UnclosedDelim {
                            close: '\'',
                            open_line: line,
                            escapes: true,
                            report_open: true,
                            funsub: false,
                            command: false,
                            term_ready: false,
                            case_depth_at_push: 0,
                            array_list: false,
                            pattern_paren: false,
                            arith: false,
                        });
                        i += 1;
                    }
                    _ => {}
                }
            }
            '(' if top.is_none()
                && super::parse_extended_glob()
                && matches!(cur_word.chars().last(), Some('@' | '*' | '+' | '?' | '!'))
                && !(cur_word == "!" && at_command) =>
            {
                // rubash#2680: with extended_glob live, a `(` directly
                // after a word-final PATTERN_CHAR (syntax.h:92) is an
                // extglob group opener: read_token_word hands the whole
                // balanced group to parse_matched_pair
                // (parse.y:5466-5489), so a CLOSED group is word text —
                // and when the pair never closes, GNU's reader dies
                // inside parse_matched_pair (parse.y:3901-3912) before
                // the command list containing it executes anything.
                // Claim the pending pair so the driver suppresses the
                // whole opener line instead of streaming its earlier
                // `;`-segments into execution. Exception: a word that
                // is exactly `!` at command position is the negation
                // keyword — its `(` is a subshell opener and keeps the
                // generic arm below.
                match super::skip::skip_extglob_group_chars(&chars, i) {
                    Some(end) => {
                        line += chars[i..end].iter().filter(|c| **c == '\n').count();
                        i = end - 1;
                    }
                    None => {
                        stack.push(UnclosedDelim {
                            close: ')',
                            open_line: line,
                            escapes: true,
                            report_open: true,
                            funsub: false,
                            command: false,
                            term_ready: false,
                            case_depth_at_push: case_depth,
                            array_list: false,
                            pattern_paren: false,
                            arith: false,
                        });
                    }
                }
            }
            '(' if top.is_none() => {
                // Command-position `(` opens a subshell; `name=(` in an
                // assignment word opens an array list (`declare -a ddd=(aaa`
                // continues on the next line). A `(` elsewhere is a parse
                // error for the parser, not a pending delimiter.
                // The pending word is an assignment only when it ends in
                // `=` (`name=`, `name+=`); any other command-position word
                // (`!`, a bare command name) opens a subshell grouping, not
                // an array list. The old `!is_subshell` reading classified
                // `!(` (extglob/negation) as an array list, so the EOF
                // status split read a false-positive `array_list` bit
                // (rubash#3903: issue3229 case-position extglob flipped
                // 2 -> 1).
                let is_assignment = cur_word.len() > 1 && cur_word.ends_with('=');
                if at_command || is_assignment {
                    let is_subshell = !is_assignment;
                    let is_array_list = is_assignment;
                    stack.push(UnclosedDelim {
                        close: ')',
                        open_line: line,
                        escapes: true,
                        // Array lists take parse_matched_pair's start_lineno
                        // report (`ddd=(aaa` EOF names the `(` line); a
                        // command-position subshell reports the EOF line.
                        report_open: !is_subshell,
                        funsub: false,
                        // GNU yyerror "from `(' command" applies only to a
                        // command-position subshell; `name=(...` is an
                        // array-list matched pair ("matching `)'"). The
                        // `at_command` flag is only refreshed at word
                        // boundaries, so a pending `name=` word means this
                        // `(` is array text, not a subshell.
                        command: is_subshell,
                        term_ready: false,
                        case_depth_at_push: case_depth,
                        array_list: is_array_list,
                        pattern_paren: false,
                        arith: false,
                    });
                }
                comment_start = true;
                at_command = true;
                cur_word.clear();
            }
            '(' if top.is_some_and(|d| d.close == ')' || (d.close == '}' && d.funsub)) => {
                // Subshell nested inside `$(...)`/`( ... )`/`${ ...; }`:
                // the body is command context where `(` is legal. An
                // immediately adjacent `(` (`((x`) is the arithmetic
                // construct's inner paren — a matched pair, not a command.
                //
                // A word-attached `<(`/`>(` (parse.y:5494-5524 read_token_word
                // shellexp arm) opens parse_comsub for its body: EOF inside it
                // takes the yyerror route — "matching `)'" at the EOF line,
                // never the "from `(' command" wording (`v=(<(echo` reports
                // the EOF line, #551 C6, 2026-10-12 WSL GNU 5.3.0 probe).
                let procsub = i > 0 && matches!(chars[i - 1], '<' | '>');
                // rubash#2404: a bare `(` inside a P_ARITH body is a
                // grouping paren of the SAME arithmetic matched pair —
                // parse_matched_pair (parse.y:3877) only counts it toward
                // the pair that opened at the arithmetic opener, whose
                // start_lineno (parse.y:3908-3915) is the EOF report line.
                // It opens no command context: the pushed frame keeps the
                // pair's open line with report_open set and stays arith
                // text, instead of posing as a command subshell whose
                // yyerror report lands on the EOF line.
                let arith_group = !procsub && top.is_some_and(|d| d.arith);
                // rubash#3905: a `name=(` in command position inside the
                // body is a compound assignment, not a nested subshell:
                // GNU hands it to parse_compound_assignment (parse.y:5653),
                // whose EOF report is the matched-pair one at the list's
                // line (parse.y:7151-7152) with EXECUTION_FAILURE
                // (parse.y:7167-7169) — the split the array_list bit
                // drives, exactly like the top-level arm's array frame.
                // The word machine is not fed inside a body, so the shape
                // is judged from the raw text (nested_compassign_opener).
                // Inside an array list the same text is element text (the
                // token-error family, #3904 A29), and a case pattern
                // admits no assignment (PST_CASEPAT, parse.y:3163) — both
                // keep the subshell reading.
                let compassign = !arith_group
                    && !procsub
                    && !top.is_some_and(|d| d.array_list)
                    && !(case_depth > 0 && case_pattern_region)
                    && nested_compassign_opener(&chars, i);
                stack.push(UnclosedDelim {
                    close: ')',
                    open_line: if arith_group {
                        top.map_or(line, |d| d.open_line)
                    } else {
                        line
                    },
                    escapes: true,
                    // `((x` arithmetic takes parse_matched_pair's
                    // start_lineno report like `$((` does; a real nested
                    // subshell reports the EOF line (yyerror).
                    report_open: compassign
                        || arith_group
                        || (!procsub && i > 0 && chars[i - 1] == '('),
                    funsub: false,
                    command: !compassign
                        && !arith_group
                        && !procsub
                        && !(i > 0 && chars[i - 1] == '('),
                    term_ready: false,
                    case_depth_at_push: case_depth,
                    array_list: compassign,
                    pattern_paren: case_depth > 0 && case_pattern_region,
                    arith: arith_group || (!procsub && i > 0 && chars[i - 1] == '('),
                });
                comment_start = true;
            }
            '{' if top.is_some_and(|d| {
                d.close == '}'
                    && d.funsub
                    && d.term_ready
                    && crate::lexer::classification::brace_token_boundary_next(
                        chars.get(i + 1).copied(),
                    )
            }) =>
            {
                // `{ cmd; }' group inside a function substitution: `}' only
                // closes after a command terminator, same rule. A command
                // follows the opening brace, so the group opens at command
                // position like the funsub body itself. The term_ready +
                // whole-token gates mirror the tracker arm above: `{x`
                // glued text and mid-word `{` are word characters, never
                // group openers (parse.y:3444-3451).
                stack.push(UnclosedDelim {
                    close: '}',
                    open_line: line,
                    escapes: true,
                    report_open: false,
                    funsub: true,
                    command: true,
                    term_ready: true,
                    case_depth_at_push: 0,
                    array_list: false,
                    pattern_paren: false,
                    arith: false,
                });
                funsub_words.push(crate::lexer::classification::FunsubWordTracker::default());
            }
            _ => {}
        }
        i += 1;
    }
    let d = *stack.last()?;
    // GNU parse.y:6883 yyerror path reports `line_number` at EOF. The lexer
    // consumes the final physical line before seeing EOF, so the reported
    // line is the last content line + 1: for input ending in '\n' `line`
    // already counts the (empty) next line; without a trailing newline the
    // pending last line still has to be stepped past.
    let eof_line = if input.ends_with('\n') {
        line
    } else {
        line + 1
    };
    Some(UnclosedInput {
        close: d.close,
        open_line: d.open_line,
        eof_line,
        report_open: d.report_open,
        command: d.command,
        array_list: stack.iter().any(|d| d.array_list),
        outermost_line: stack.first().map(|d| d.open_line).unwrap_or(d.open_line),
    })
}
