use crate::executor::markers::{
    ASSIGN_DATA_DQUOTE, CTLESC, DATA_BACKTICK, DATA_DQUOTE, DATA_SQUOTE,
};
use crate::lexer::quotes::{skip_braced_unit_chars, skip_paren_unit_chars, skip_quote_unit_chars};

mod backtick_and_capture;
mod collect_braced;
#[cfg(test)]
pub(in crate::executor) use collect_braced::collect_braced_parameter_name;
pub(in crate::executor) use collect_braced::{
    collect_braced_parameter_body, collect_braced_parameter_body_into,
};

pub(in crate::executor) use backtick_and_capture::{
    command_substitution_words_have_operators, decode_old_style_backtick_source,
    echo_command_substitution_output, trim_capture_terminator_bytes,
    unescape_remaining_shell_escapes, unescape_remaining_shell_escapes_cow, CaptureTerminator,
};

/// Whether a collected `${...}` body ends inside an unterminated
/// single-quoted span, scanned with the same state machine
/// [`collect_braced_parameter_body_into`] uses (plain `'`, `$'...'` with
/// backslash escapes, `"..."`, backslash pairs). GNU subst.c:1954
/// extract_dollar_brace_string: outside the POSIX+compat>42 literal
/// case, a `'` inside `${...}` opens skip_single_quoted — an
/// unterminated span swallows the closing `}` and the extraction fails.
pub(in crate::executor) fn braced_body_ends_in_single_quote(body: &str) -> bool {
    let mut chars = body.chars().peekable();
    let mut single = false;
    let mut double = false;
    let mut ansi_c = false;
    while let Some(ch) = chars.next() {
        if single {
            // DATA_SQUOTE (\u{17}) also closes: it is the lexer's data
            // marking of the span's closing quote (see the match below).
            if ch == '\'' || ch == DATA_SQUOTE {
                single = false;
            }
            continue;
        }
        if ansi_c {
            if ch == '\\' {
                chars.next();
            } else if ch == '\'' {
                ansi_c = false;
            }
            continue;
        }
        if double {
            if ch == '"' {
                double = false;
            } else if ch == '\\' {
                chars.next();
            }
            continue;
        }
        match ch {
            '\\' => {
                chars.next();
            }
            '$' if chars.peek().copied() == Some('\'') => {
                chars.next();
                ansi_c = true;
            }
            '\'' => single = true,
            // DATA_SQUOTE: a quote the lexer already classified as data
            // because its own span scan closed the expansion earlier —
            // for the extraction verdict it is the span's closing quote
            // (rubash#1109 paired form `${uq:-don'}'t}`).
            DATA_SQUOTE => single = !single,
            '"' => double = true,
            _ => {}
        }
    }
    single || ansi_c
}

impl super::Executor {
    /// rubash#1109 (GNU subst.c:1954 extract_dollar_brace_string): when
    /// the POSIX literal-quote gate does NOT apply (not posix, or compat
    /// <= 42), a `'` inside a double-quoted/heredoc `${...}` opens a
    /// skip_single_quoted span; if that span is unterminated the brace
    /// extraction fails with `bad substitution: no closing `}' in
    /// "<word>"` and the word expansion fails (status 1, command
    /// abandoned). Returns true when the verdict was raised — the
    /// caller then contributes no value for this fragment. (The parse
    /// gate, parse.y:4035 compat>41, is the lexer's side; a word that
    /// reaches expansion has already passed it.)
    pub(in crate::executor) fn no_closing_brace_verdict(
        &self,
        body: &str,
        terminated: bool,
        quoted_context: bool,
        word: &str,
    ) -> bool {
        if terminated || !quoted_context {
            return false;
        }
        if self.posix_mode_enabled()
            && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 42
        {
            return false;
        }
        if !braced_body_ends_in_single_quote(body) {
            return false;
        }
        self.write_diagnostic_fd2(
            format!(
                "{}bad substitution: no closing `}}' in {}\n",
                self.diagnostic_prefix(),
                word
            )
            .as_bytes(),
        );
        // Not the parameter_bad_substitution latch: that one takes
        // FORCE_EOF in a noninteractive POSIX shell (subst.c:10288),
        // but the extract_dollar_brace_string failure is an
        // expand_word_error with DISCARD semantics in every mode (GNU
        // 5.3.20 probe: compat42+posix `echo "C=${uq:-don't}"` reports
        // the error, abandons the command with status 1, and the next
        // line runs). The dedicated latch is consumed next to the
        // bad-substitution checks with ExpansionFailure(1).
        self.no_closing_brace_failure.set(true);
        true
    }

    /// rubash#2441 (GNU subst.c extract_delimited_string failure site,
    /// reported via extract_arithmetic_subst): a `$[...]` span whose
    /// extraction finds no closing `]` is `bad substitution: no closing
    /// `]' in <string>` and the command is discarded with status 1
    /// (exp_jump_to_top_level(DISCARD) — every mode, like the brace
    /// verdict above, so it shares the no_closing_brace_failure latch
    /// and its consumers). <string> is the whole string handed to that
    /// expansion level (segment content for a double-quoted word, the
    /// whole heredoc body for a heredoc walk). Prints at most once per
    /// command: GNU jumps at the first failing word/span, so a latch
    /// already set means an earlier verdict owns the diagnostic.
    /// Returns true when the verdict applies — the caller contributes
    /// no value for this span.
    pub(in crate::executor) fn no_closing_bracket_verdict(&self, string: &str) -> bool {
        if !self.no_closing_brace_failure.replace(true) {
            self.write_diagnostic_fd2(
                format!(
                    "{}bad substitution: no closing `]' in {}\n",
                    self.diagnostic_prefix(),
                    string
                )
                .as_bytes(),
            );
        }
        true
    }
}

/// rubash#2441/rubash#2227: the <string> GNU names for a failed `$[...]`
/// extraction in a non-heredoc walk. GNU expand_word_internal
/// (subst.c:11692-11723) hands each double-quoted segment
/// (string_extract_double_quoted, subst.c:852) to a recursive expansion
/// level, so extract_arithmetic_subst's failing scan runs against THE
/// SEGMENT and `bad substitution: no closing `]' in <string>`
/// (subst.c:1505) names the segment — not the whole word prefix. The
/// cookers re-emit the doomed segment's opening `"` (quotes.rs
/// reopen_doomed_segment), so the segment is the one still open at the
/// failing `$[` when GNU's segment machine is replayed over the word
/// prefix (see open_segment_content_start), through the `$[` plus the
/// collector's consumed body. `tail` is the walker iterator's
/// unconsumed remainder at the verdict — with it the span's end in the
/// word is exact (the segment-bounded collector stops at the cut
/// quote and leaves the post-cut text unconsumed).
pub(in crate::executor) fn dollar_bracket_no_closing_string(
    word: &str,
    expression: &str,
    tail: &str,
) -> String {
    let total = word.chars().count();
    let span_end = total.saturating_sub(expression.chars().count() + tail.chars().count());
    let prefix: Vec<char> = word.chars().take(span_end).collect();
    // Start just past the opener of the segment still open at the span
    // — the doomed segment's re-emitted opener (raw `"` in the generic
    // channels, E302 in the assignment hoist channel). Outside every
    // segment the level string is the whole prefix.
    let start = open_segment_content_start(&prefix).unwrap_or(0);
    let mut string: String = prefix[start..]
        .iter()
        .map(|&ch| decode_verdict_name_carrier(ch))
        .collect();
    let mut previous_was_backslash = false;
    for ch in expression.chars() {
        // The generic channels' collector stops before the cut quote, so
        // the expression rarely reaches one; the assignment hoist
        // channel's collector is not segment-bounded and consumes its
        // E302 cut survivor as an unterminated quote unit — stop there.
        if !previous_was_backslash && matches!(ch, '"' | '\'' | '`' | ASSIGN_DATA_DQUOTE) {
            break;
        }
        string.push(decode_verdict_name_carrier(ch));
        previous_was_backslash = ch == '\\' && !previous_was_backslash;
    }
    string
}

/// GNU's diagnostic prints the expansion-level string with its quoting
/// carriers resolved: the CTLESC that marked an escaped quote is not
/// itself printed (subst.c:1505 names the string the level received).
/// rubash's cooked word spells that escaped quote DATA_DQUOTE (0x18),
/// so the verdict name decodes it back to `"` (rubash#2227 n16: GNU
/// names `a"b=$[`; the carrier byte leaked into the name raw).
fn decode_verdict_name_carrier(ch: char) -> char {
    if ch == DATA_DQUOTE {
        '"'
    } else {
        ch
    }
}

/// Char index just past the opener of the double-quoted segment still
/// open at the end of `prefix` (the cooked word prefix through the
/// failing `$[`), or None when the span sits outside every segment.
/// The replay follows GNU's word walk: expand_word_internal
/// (subst.c:11692-11723) hands each segment to its own expansion
/// level, and skip_double_quoted (subst.c:1014) delimits a segment —
/// backquote and $( ) / ${ } units are skipped whole, so a quote
/// inside such a unit can neither close the segment nor open a new
/// one. (A "last raw quote wins" scan misread exactly that: in
/// `"a=${x:-"} "} $["1"] b"` the ${ } unit skip consumes
/// `${x:-"} "}` whole, the segment opened at the word's first quote
/// is still open at the span, and GNU names it whole — rubash#2227
/// w1.) Segment delimiters are the raw `"` of the generic channels or
/// the E302 carrier of the assignment hoist channel; DATA carriers
/// (DATA_DQUOTE 0x18 etc.) are data and never delimit — GNU's segment
/// machine passes an escaped quote by (subst.c:989).
fn open_segment_content_start(prefix: &[char]) -> Option<usize> {
    let mut index = 0usize;
    let mut content_start: Option<usize> = None;
    while index < prefix.len() {
        if content_start.is_some() {
            match dquote_segment_close(prefix, index) {
                Some(close) => {
                    content_start = None;
                    index = close + 1;
                }
                // The segment runs to the span: still open.
                None => break,
            }
            continue;
        }
        match prefix[index] {
            '"' | ASSIGN_DATA_DQUOTE => {
                content_start = Some(index + 1);
                index += 1;
            }
            '`' | DATA_BACKTICK => {
                index = skip_quote_unit_chars(prefix, index, &['`', DATA_BACKTICK], true);
            }
            '$' if prefix.get(index + 1) == Some(&'(') => {
                index = skip_paren_unit_chars(prefix, index + 1);
            }
            '$' if prefix.get(index + 1) == Some(&'{') => {
                index = skip_braced_unit_chars(prefix, index + 1);
            }
            _ => index += 1,
        }
    }
    content_start
}

/// Index of the quote closing the segment whose content starts at
/// `start` in `prefix`, or None when the segment is unterminated.
/// Mirrors quotes.rs dquote_segment_end_chars (subst.c:1014
/// skip_double_quoted: a backslash passes the next byte, backquote and
/// $( ) / ${ } units are skipped whole, `$[` is NOT special so a bare
/// quote after it closes the segment), with the assignment channel's
/// E302 carrier admitted as the closer spelling.
fn dquote_segment_close(prefix: &[char], start: usize) -> Option<usize> {
    let mut index = start;
    while index < prefix.len() {
        match prefix[index] {
            '\\' | CTLESC => index += 2,
            '`' | DATA_BACKTICK => {
                index = skip_quote_unit_chars(prefix, index, &['`', DATA_BACKTICK], true)
            }
            '$' if prefix.get(index + 1) == Some(&'(') => {
                index = skip_paren_unit_chars(prefix, index + 1);
            }
            '$' if prefix.get(index + 1) == Some(&'{') => {
                index = skip_braced_unit_chars(prefix, index + 1);
            }
            '"' | ASSIGN_DATA_DQUOTE => return Some(index),
            _ => index += 1,
        }
    }
    None
}
