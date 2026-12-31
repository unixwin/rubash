use super::{parse, CommandSubstitutionNode};

/// rubash#2789: the read-time screen's extraction entry — the same
/// scan as `command_substitutions_in_word`, but the opener search
/// replays the word's lexical state (parse.y:5305 read_token_word):
/// an opener inside single quotes or behind a backslash is literal
/// text, never a substitution, while openers inside double quotes
/// stay live. The plain scan above cannot tell (it fires on any
/// `$`+`(` byte pair), which would let the read-time screen kill
/// legal units like `echo '$(a |)'` or `echo \$(a |)`. Openers that
/// ARE live are handed to the same span extractors, whose own quote
/// tracking consumes the body, so quoted spans inside a live body
/// are never re-judged by this outer state machine.
pub(super) fn command_substitutions_in_word_live(word: &str) -> Vec<CommandSubstitutionNode> {
    if !word.contains('$') && !word.contains('`') {
        return Vec::new();
    }

    let chars = word.chars().collect::<Vec<_>>();
    let mut substitutions = Vec::new();
    let mut index = 0;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        match ch {
            '\\' if !single => {
                escaped = true;
                index += 1;
            }
            '\'' if !double => {
                single = !single;
                index += 1;
            }
            '"' if !single => {
                double = !double;
                index += 1;
            }
            '`' if !single => {
                if let Some((substitution, next_index)) =
                    backtick_command_substitution(&chars, index)
                {
                    substitutions.push(substitution);
                    index = next_index;
                } else {
                    index += 1;
                }
            }
            '$' if !single
                && chars.get(index + 1) == Some(&'(')
                && chars.get(index + 2) != Some(&'(') =>
            {
                if let Some((substitution, next_index)) = dollar_command_substitution(&chars, index)
                {
                    substitutions.push(substitution);
                    index = next_index;
                } else {
                    index += 1;
                }
            }
            '$' if !single && chars.get(index + 1) == Some(&'{') => {
                if let Some((substitution, next_index)) = braced_command_substitution(&chars, index)
                {
                    substitutions.push(substitution);
                    index = next_index;
                } else {
                    index += 1;
                }
            }
            _ => {
                index += 1;
            }
        }
    }
    substitutions
}

pub(super) fn command_substitutions_in_word(word: &str) -> Vec<CommandSubstitutionNode> {
    // Provably-empty admission (rubash#117 whitelist discipline): every
    // production this scan can find requires the trigger byte below, so its
    // absence proves the empty answer and skips the char collect + walk.
    // GNU anchor: parse.y:5305 read_token_word reads a word once; GNU runs
    // NO per-word expansion scans at parse time at all (subst.c analyzes at
    // execution) — this port's scans are the executor-facing metadata
    // source, and the gate only skips scans that cannot match.
    if !word.contains('$') && !word.contains('`') {
        return Vec::new();
    }

    let chars = word.chars().collect::<Vec<_>>();
    let mut substitutions = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '$'
            && chars.get(index + 1) == Some(&'(')
            && chars.get(index + 2) != Some(&'(')
        {
            if let Some((substitution, next_index)) = dollar_command_substitution(&chars, index) {
                substitutions.push(substitution);
                index = next_index;
                continue;
            }
        }

        if chars[index] == '$' && chars.get(index + 1) == Some(&'{') {
            if let Some((substitution, next_index)) = braced_command_substitution(&chars, index) {
                substitutions.push(substitution);
                index = next_index;
                continue;
            }
        }

        if chars[index] == '`' {
            if let Some((substitution, next_index)) = backtick_command_substitution(&chars, index) {
                substitutions.push(substitution);
                index = next_index;
                continue;
            }
        }

        index += 1;
    }
    substitutions
}

fn dollar_command_substitution(
    chars: &[char],
    start: usize,
) -> Option<(CommandSubstitutionNode, usize)> {
    let mut index = start + 2;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    let mut ansi_single = false;
    let mut escaped = false;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    // `case WORD in' chain + PST_CASEPAT pattern-region state
    // (rubash#380): see update_command_substitution_case_depth.
    let mut case_in_stage = 0u8;
    let mut case_pattern_region = false;
    // rubash#2789: pattern-content bookkeeping for the in-field
    // unclosed-case reclassification at the `)` arm below. While the
    // pattern region is armed, a `)` that arrives with NO pattern
    // content yet seen cannot be a pattern closer (there is no
    // pattern to close), so it closes the substitution itself
    // (parse.y:4519-4521: `)` is the substitution's shell_eof_token)
    // and the truncated body (`case x in`) reaches the body parser,
    // whose grammar verdict the read-time screen reports — instead of
    // the extractor scanning off the end of the word and classifying
    // the shape as an unclosed EOF.
    let mut case_pattern_content = false;
    let mut case_pattern_paren_depth = 0usize;
    let mut case_pattern_opener_available = true;
    let mut case_pattern_region_seen = false;
    // rubash#2789: completion latch for the SPACED empty preamble
    // (`$(case x in )`). When `in` completes at a blank, the
    // reserved-word machine's stage bookkeeping collapses before
    // the pattern region can arm (its word-boundary preempt zeroes
    // the stage), so none of the close arm's three conditions can
    // see the shape. The latch remembers "an `in` word just
    // completed and nothing has been consumed since": it is set at
    // the completion char, cleared by any pattern-content char and
    // when the region disarms, and it lets the `)` that follows
    // close the substitution like its glued twin `in)`.
    let mut case_in_completed_empty = false;
    // rubash#3605: paren depth of a `$(` nested inside the case context
    // (`$(case $(w) in e) ...`). The `(`/`)` match arms below do not
    // count parens while `case_depth > 0` (pattern parens belong to the
    // case machinery), so without this tracker the `)` ending the inner
    // substitution reaches the truncated-case close arm and the outer
    // substitution ends early at `$(w` — GNU parse_comsub instead lets
    // the nested substitution's own reader consume its `)`.
    let mut nested_case_subst = 0usize;
    // rubash#3306: paren depth opened INSIDE a case context while the
    // pattern region is disarmed (clause body, or the `case … in`
    // preamble). GNU's `)` is the substitution's shell_eof_token only
    // at body paren depth zero (parse.y:4519-4521); `(b)`/`((…))`
    // groups in the body own their own `)` first, exactly like the
    // pattern-paren tracker above owns pattern parens.
    let mut case_body_paren_depth = 0usize;
    // rubash#3306: a `;;`/`;&`/`;;&` seen while the pattern region is
    // still armed is fatal in GNU's grammar — a clause terminator is
    // only legal after a clause BODY (region disarmed). Once seen the
    // case can never complete, so the next top-level `)` closes the
    // substitution for the body parser's verdict no matter what the
    // pattern bookkeeping makes of it (`$(case x in a;; echo hi)`).
    let mut case_clause_terminator_in_pattern = false;
    // rubash#3834: previous significant unquoted char fed to the case
    // word machine — the `esac` pattern-text witness (parse.y:3181/3183,
    // `last_read_token == '|' or '('`), arm-for-arm with the skip.rs /
    // embedded_mutations machines (rubash#380).
    let mut prev_sig: Option<char> = None;
    // GNU read_token (parse.y:3630-3643): `#` introduces a comment only at
    // a token boundary — after whitespace, a separator (`;&|()<>`), or at
    // the start. `word_boundary`/`word.is_empty()` are wrong: `$`, quotes
    // and other non-alphanumeric word characters never reach `word`, so
    // `$(echo $#)` and `$(echo a # )` both misjudge `#`.
    let mut token_boundary = true;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            token_boundary = false;
            index += 1;
            continue;
        }
        if ansi_single {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                ansi_single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            // An escaped character inside an armed pattern region is
            // pattern content (rubash#2789 bookkeeping).
            if case_depth > 0 && case_pattern_region && !double {
                case_pattern_content = true;
            }
            token_boundary = false;
            index += 1;
            continue;
        }
        if ch == '$' && !single && !double && chars.get(index + 1) == Some(&'\'') {
            ansi_single = true;
            token_boundary = false;
            index += 2;
            continue;
        }
        if ch == '#' && !single && !double && token_boundary {
            while index + 1 < chars.len() && chars[index + 1] != '\n' {
                index += 1;
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            index += 1;
            continue;
        }
        if ch == '`' && !single {
            // A backquote unit inside an armed pattern region is
            // pattern content (rubash#2789 bookkeeping).
            if case_depth > 0 && case_pattern_region && !double {
                case_pattern_content = true;
            }
            if let Some((_, next_index)) = backtick_command_substitution(chars, index) {
                index = next_index;
                token_boundary = false;
                continue;
            }
        }
        // Inside double quotes, `$(...)` is a nested command substitution
        // (GNU parse.y `xparse_dolparen` / subst.c `extract_command_substitution`):
        // a `"` inside the nested `$(...)` does NOT close the outer double
        // quote.  Recursively skip the nested `$(...)` as a unit so the
        // outer `double` state is preserved.  Without this,
        // `$(echo "foo$(echo ")")")` misparses the inner `"` as the close of
        // the outer quote, truncating the substitution body.
        //
        // The same unit skip applies UNQUOTED (parse.y:4173: `$(` hands the
        // whole nested text to parse_comsub, whose `)` owns the inner
        // substitution, never the enclosing case machinery). Without it the
        // inner `)` reaches the case-subject bookkeeping as if it were
        // glued to the subject word — `$(case $(ls) in *) ... ;; esac)` cut
        // the body at `case $(ls`, and the trailing ` in *) ... ` `)` then
        // surfaced as the read-time `unexpected token `)'`. The `\u{1}`
        // placeholder marks the skipped span as one word unit, exactly how
        // the `\\` arm keeps `c\ase` out of the reserved-word machine, so a
        // `$(...)` case subject still completes the `case WORD` stage
        // (stage 1 -> 2) and lets `in` arm the pattern region. A `$(` span
        // inside an armed pattern region is pattern content — same
        // bookkeeping the backquote arm above applies.
        // `$((` is included: arithmetic or `$(` + subshell, the recursive
        // span ends at the same `))`/` ) ` boundary, and its `)` belongs to
        // the nested unit either way (`$(case $((1)) in *) ... ;; esac)`
        // cut at `case $((1)` for the same reason).
        if ch == '$' && !single && chars.get(index + 1) == Some(&'(') {
            if let Some((_, next_index)) = dollar_command_substitution(chars, index) {
                index = next_index;
                if !double {
                    word.push('\u{1}');
                    if case_depth > 0 && case_pattern_region {
                        case_pattern_content = true;
                        case_in_completed_empty = false;
                    }
                }
                token_boundary = false;
                continue;
            }
        }
        // rubash#4442: a `${...}` parameter expansion is likewise
        // one word unit (parse_matched_pair): its interior
        // operators (`+`, `-`, `:`, `/`, ...) must never reach the
        // case word machine as word completions -- `$(case
        // ${A+d}${B+F} in d) ...` completed a "word" at the `+`
        // inside the first expansion, and that second completion
        // zeroed the case stage before `in` arrived, so the
        // pattern region never armed and the pattern's `)` was
        // misread as the end of the substitution. The funsub
        // spellings (`${ `, `${|`, `${;`) are NOT parameter expansions;
        // the match arm below owns them via skip_funsub_body.
        if ch == '$'
            && !single
            && chars.get(index + 1) == Some(&'{')
            && !chars
                .get(index + 2)
                .copied()
                .is_some_and(crate::lexer::is_funsub_char)
        {
            let (end, _, closed) = crate::lexer::skip_braced_unit_scan(chars, index + 1);
            if closed {
                index = end;
                if !double {
                    word.push('\u{1}');
                    if case_depth > 0 && case_pattern_region {
                        case_pattern_content = true;
                        case_in_completed_empty = false;
                    }
                }
                token_boundary = false;
                continue;
            }
        }
        // Heredoc bodies are opaque to command-substitution delimiter matching.
        if ch == '<' && !single && !double && chars.get(index + 1) == Some(&'<') {
            if let Some((next_index, header_close)) =
                skip_command_substitution_heredoc(chars, index)
            {
                if let Some((paren, header_end)) = header_close {
                    // GNU parse.y parse_comsub:4564 + print_comsub
                    // (parse.y:4632): the `)` on the heredoc header line
                    // closes the substitution while the pending body is
                    // gathered from the following input lines and reprinted
                    // inside the word (`echo $(cat << EOF)` + `foo`/`bar`/
                    // `EOF` lines yields `foo bar`).  Rebuild the inner
                    // source the same way: header text up to the `)`, then
                    // the gathered body lines.
                    let mut source: String = chars[start + 2..paren].iter().collect();
                    source.extend(chars[header_end..next_index].iter());
                    let mut text = String::from("$(");
                    text.push_str(&source);
                    text.push(')');
                    return Some((
                        command_substitution_node(text, source, false, None),
                        next_index,
                    ));
                }
                index = next_index;
                // A heredoc terminator ends on its own line, so the next
                // character begins a fresh token.
                token_boundary = true;
                continue;
            }
        }
        // rubash#2789 bookkeeping (see the state declarations above):
        // track whether the armed pattern region has seen pattern
        // content yet. The captures are the pre-update values the
        // close arm below judges by.
        let region_before = case_pattern_region;
        let content_before = case_pattern_content;
        let stage_before = case_in_stage;
        let word_before = word.clone();
        let sig_before = prev_sig;
        // rubash#2789: note the `in` completion (see the declaration
        // above); the latch itself is applied after the region
        // bookkeeping at the bottom of the loop, so the disarm-clear
        // there cannot erase it in its own iteration. The completing
        // char itself is not `)` — the glued form is condition (b)
        // at the close arm, not the latch.
        let in_completed_here =
            word_before == "in" && stage_before == 2 && ch != ')' && !single && !double;
        if case_depth > 0 && region_before && !single && !double {
            match ch {
                '(' => {
                    // The pattern-list opener is available only as the
                    // first content of a pattern; any other `(` nests.
                    if case_pattern_paren_depth == 0
                        && !case_pattern_content
                        && case_pattern_opener_available
                    {
                        case_pattern_opener_available = false;
                    } else {
                        case_pattern_paren_depth += 1;
                        case_pattern_content = true;
                        case_in_completed_empty = false;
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
                    if chars.get(index.wrapping_sub(1)) != Some(&';') {
                        case_pattern_content = true;
                        case_in_completed_empty = false;
                    }
                }
                ';' => {
                    // rubash#3306: `;;`/`;&`/`;;&` while the pattern
                    // region is armed is a clause terminator in pattern
                    // position — fatal in GNU's grammar (the terminator
                    // is only legal after a clause body). Latch it: the
                    // case can never complete, so the next top-level `)`
                    // closes the substitution for the body verdict.
                    if case_pattern_paren_depth == 0
                        && matches!(chars.get(index + 1), Some(';') | Some('&'))
                    {
                        case_clause_terminator_in_pattern = true;
                    }
                }
                c if c.is_whitespace() => {}
                _ => {
                    case_pattern_content = true;
                    case_in_completed_empty = false;
                }
            }
        }
        update_command_substitution_case_depth(
            chars,
            index,
            ch,
            single,
            double,
            &mut word,
            &mut case_depth,
            &mut word_boundary,
            &mut current_word_boundary,
            &mut case_in_stage,
            &mut case_pattern_region,
            prev_sig,
        );
        // rubash#380 witness feed (skip.rs:2176 / quotes.rs:1325
        // convention): only unquoted punctuation updates the previous-
        // token witness; word chars and whitespace never do. This loop
        // has no early single/double arm — quoted bytes reach the call
        // above — so the feed is gated explicitly.
        if !single && !double && crate::lexer::esac_prev_token_char(ch) {
            prev_sig = Some(ch);
        }
        // `$(` nested inside the case context: its `)` belongs to the
        // inner substitution, never to the case-close arm below. The
        // counter is a paren DEPTH inside the nested substitution, so
        // a subshell group inside it (`$(a (b) c)`) consumes its own
        // `)` first instead of mis-closing the `$(`.
        if !single
            && !double
            && case_depth > 0
            && ch == '('
            && (nested_case_subst > 0 || chars.get(index.wrapping_sub(1)) == Some(&'$'))
        {
            nested_case_subst += 1;
        }
        let closes_nested_subst = ch == ')' && !single && !double && nested_case_subst > 0;
        if closes_nested_subst {
            nested_case_subst -= 1;
        }
        // rubash#2789: a `)` that cannot close anything inside the
        // case — no pattern content in the armed region (the pattern
        // never started, e.g. right after `in` or after a `;;`), the
        // `)` glued to the `in` word itself, or the `)` glued to the
        // case subject — closes the substitution at the substitution's
        // own depth (parse.y:4519-4521), yielding the truncated body
        // for the body parser's grammar verdict. Pattern closers
        // (content seen), nested-paren closers, nested `$(` closers
        // and quoted `)` never reach this arm.
        let case_close_candidate =
            ch == ')' && !single && !double && depth == 1 && case_depth > 0 && !closes_nested_subst;
        if case_close_candidate
            && ((region_before && !content_before)
                || (word_before == "in" && stage_before == 2)
                || (case_in_stage == 2
                    && !region_before
                    && !word_before.is_empty()
                    && case_body_paren_depth == 0)
                || case_in_completed_empty)
        {
            let text = chars[start..=index].iter().collect();
            // rubash#3306: an empty-pattern `()` fire keeps the `)` in
            // the body source — `case x in ()` parses to the NEAR `)'`
            // marker GNU's body parser raises on the empty pattern
            // (the `)` IS the token that offends), where the excluded
            // form `case x in (` reports a newline offender instead.
            let source: String = if region_before && !content_before && sig_before == Some('(') {
                chars[start + 2..=index].iter().collect()
            } else {
                chars[start + 2..index].iter().collect()
            };
            return Some((
                command_substitution_node(text, source, false, None),
                index + 1,
            ));
        }
        // rubash#3306: a `)` that GNU's parser takes as the
        // substitution's shell_eof_token also arrives with the pattern
        // region disarmed — in a clause body or the `case … in`
        // preamble — and inside a case already doomed by a
        // pattern-position clause terminator. Body parens own their
        // `)` first (case_body_paren_depth); the truncated body
        // reaches the body parser, whose verdict the read-time screen
        // reports (parse.y:4519-4521, 6858-6865), instead of the
        // extractor scanning off the end of the word.
        if case_close_candidate
            && case_body_paren_depth == 0
            && (!region_before || case_clause_terminator_in_pattern)
        {
            let text = chars[start..=index].iter().collect();
            let source = chars[start + 2..index].iter().collect();
            return Some((
                command_substitution_node(text, source, false, None),
                index + 1,
            ));
        }
        match ch {
            '$' if chars.get(index + 1) == Some(&'{')
                && chars
                    .get(index + 2)
                    .copied()
                    .is_some_and(crate::lexer::is_funsub_char) =>
            {
                if let Some(end) = crate::lexer::skip_funsub_body(chars, index + 1) {
                    word.push('\u{1}');
                    token_boundary = false;
                    index = end;
                    continue;
                }
            }
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double && case_depth == 0 => depth += 1,
            '(' if !single && !double && case_depth > 0 && !region_before => {
                case_body_paren_depth += 1;
            }
            ')' if !single && !double && case_depth == 0 => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let text = chars[start..=index].iter().collect();
                    let source = chars[start + 2..index].iter().collect();
                    return Some((
                        command_substitution_node(text, source, false, None),
                        index + 1,
                    ));
                }
            }
            ')' if !single && !double && case_depth > 0 && !region_before => {
                case_body_paren_depth = case_body_paren_depth.saturating_sub(1);
            }
            _ => {}
        }
        // Quoted characters are word text handled by the quote state
        // arms; the boundary only tracks characters the live tokenizer
        // sees.
        if !single && !double {
            token_boundary =
                ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        }
        // rubash#2789: a freshly armed pattern region (at `in`, or
        // re-armed at a clause terminator) starts with empty pattern
        // bookkeeping; a disarmed region re-arms the reset.
        if case_pattern_region {
            if !case_pattern_region_seen {
                case_pattern_content = false;
                case_pattern_paren_depth = 0;
                case_pattern_opener_available = true;
                case_pattern_region_seen = true;
            }
        } else {
            case_pattern_region_seen = false;
            // A disarmed region means the case moved past the empty
            // preamble (or ended): the completion latch is stale.
            case_in_completed_empty = false;
        }
        if in_completed_here {
            case_in_completed_empty = true;
        }
        index += 1;
    }
    None
}

mod helpers;
use helpers::{
    backtick_command_substitution, braced_command_substitution, command_substitution_node,
    skip_command_substitution_heredoc, update_command_substitution_case_depth,
};
