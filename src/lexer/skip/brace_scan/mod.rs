use super::*;

/// Outer-loop state of `skip_brace`, kept in a struct so an interrupted
/// scan can be resumed after more physical lines are appended (rubash#176).
#[derive(Clone)]
pub(super) struct SkipBraceScan {
    pub(super) depth: usize,
    pub(super) case_depth: usize,
    pub(super) word: String,
    pub(super) word_boundary: bool,
    pub(super) current_word_boundary: bool,
    /// True when the scan stopped inside an unterminated `#' comment.
    pub(super) pending_comment: bool,
    /// The scan starts just past the opening `{', which is itself a word
    /// start, so the character at hand is mid-word: `{#note' is one word in
    /// GNU (a `#' comments only at a word start), and the whitespace
    /// branches of the scan raise this again for `{ # note'.
    pub(super) comment_start: bool,
    pub(super) comment_at: Option<usize>,
    pub(super) saw_top_level_whitespace: bool,
    pub(super) ansi_single: bool,
    pub(super) escaped: bool,
    /// GNU parse.y:3465-3469: a `}' closes the group only when the
    /// previous token can end a list — reserved_word_acceptable
    /// (parse.y:5899) at the lexical level means `;', `&', a newline,
    /// `)', `{'/`}', or a completed `fi'/`done'/`esac'. A `}' after an
    /// ordinary word is WORD text (`{ foo } }; }' — the first two `}` are
    /// arguments of `foo'; `f() { echo } ; }' — the first `}` is echo's
    /// argument; rubash#222).
    pub(super) prev_accepts_close: bool,
    /// The next character begins a new word (previous char was whitespace
    /// or an operator token). A `}' with this false is glued into the
    /// current word (`hi}') and is word text (syntax.h:30: `}' is not in
    /// shell_break_chars).
    pub(super) word_start: bool,
    /// The current word is pure unquoted identifier text so far; any
    /// quote, substitution, backslash or metacharacter makes the finished
    /// word ineligible as the reserved word that accepts a close.
    pub(super) word_plain: bool,
    /// Whether the word now accumulating can still be the NAME word of
    /// a `function NAME' definition. GNU's grammar reads that name as
    /// an ordinary WORD (parse.y:1056 `function_def: FUNCTION WORD
    /// function_body'), so its characters are NOT limited to the
    /// identifier set `word_plain' demands: `a/b', `a:b', `a.b' and
    /// `a-b' are all single words and all legal definition names.
    /// `word_plain' is the wrong gate for the chain's stage 2 — it
    /// drops at the first `/`, so `{ function a/b { ... } }' never
    /// armed stage 2: the body's `{' was not counted as a nested
    /// opener while its `}' (after a `;') still counted as a closer,
    /// the enclosing group folded one `}' early, and the parser
    /// blamed the function body's `{' as unclosed at EOF
    /// (niubash#1182). Only structure-changing bytes disqualify:
    /// quotes, backtick, `$' and backslash (they open spans the
    /// tracker handles structurally) and the redirect operators
    /// `<`/`>' (they END the word in GNU's reader, so an unquoted
    /// name cannot contain one).
    pub(super) word_name: bool,
    /// Close-acceptability tracker's own word accumulator (`_' letters,
    /// digits and `]' — enough to spell `fi' or `]]'), cleared whenever a
    /// word completes.
    pub(super) close_word: String,
    /// `function NAME` chain for the nested keyword-form definition inside a
    /// scanned group: 0 = idle, 1 = the plain word `function' completed, 2 =
    /// the definition NAME completed after it. GNU's grammar reads the
    /// body's `{' as a compound_command at COMMAND position (parse.y:1056
    /// function_def: FUNCTION WORD function_body) — NOT gated by
    /// reserved_word_acceptable(last_read_token), which is false after the
    /// WORD. Without this chain the inner `{' is not counted as a nested
    /// opener while the body's `}' (after `;') still counts as a closer, so
    /// `{ function i { :; } }' closed one `}' early and the enclosing
    /// definition's close was misattributed (rubash#465, mirkop.sh).
    pub(super) function_chain: u8,
    /// `coproc NAME` chain, the `function NAME' chain's sibling for
    /// the coproc productions (parse.y:1125-1175 `COPROC [WORD]
    /// shell_command`): 0 = idle, 1 = the plain word `coproc'
    /// completed at a command position, 2 = the NAME word completed
    /// after it. The body's `{' is a group opener at command
    /// position, but reserved_word_acceptable is false after the
    /// NAME word, so without this chain the scan treats the body's
    /// `{' as word text while its `}' still counts as a closer —
    /// `{ coproc FC2 { cat; }; ... }' folded one `}' early and the
    /// enclosing group's close was stolen (rubash#1625). Stage 1 is
    /// gated on `word_began_acceptable`: GNU produces COPROC only
    /// where a reserved word is acceptable (parse.y:5899
    /// CHECK_FOR_RESERVED_WORD), so an argument-position `coproc'
    /// (`echo coproc FC2 {') arms nothing.
    pub(super) coproc_chain: u8,
    /// Whether the word now accumulating began at a close-acceptable
    /// position (the `prev_accepts_close` value in force at its
    /// first character). Refreshed at every word boundary.
    pub(super) word_began_acceptable: bool,
}

impl SkipBraceScan {
    pub(super) fn new() -> Self {
        Self {
            depth: 1,
            case_depth: 0,
            word: String::new(),
            word_boundary: true,
            current_word_boundary: true,
            pending_comment: false,
            comment_start: false,
            comment_at: None,
            saw_top_level_whitespace: false,
            ansi_single: false,
            escaped: false,
            prev_accepts_close: true,
            // The scan starts just past the opening `{' token: the next
            // character begins the group's first word.
            word_start: true,
            word_plain: true,
            word_name: true,
            close_word: String::new(),
            function_chain: 0,
            coproc_chain: 0,
            word_began_acceptable: true,
        }
    }

    pub(super) fn from_resume(resume: BraceScanResume) -> Self {
        Self {
            depth: resume.depth,
            case_depth: resume.case_depth,
            word: resume.word,
            word_boundary: resume.word_boundary,
            current_word_boundary: resume.current_word_boundary,
            pending_comment: resume.pending_comment,
            comment_start: resume.comment_start,
            comment_at: resume.comment_at,
            saw_top_level_whitespace: resume.saw_top_level_whitespace,
            ansi_single: resume.ansi_single,
            escaped: resume.escaped,
            prev_accepts_close: resume.prev_accepts_close,
            word_start: resume.word_start,
            word_plain: resume.word_plain,
            word_name: resume.word_name,
            close_word: resume.close_word,
            function_chain: resume.function_chain,
            coproc_chain: resume.coproc_chain,
            word_began_acceptable: resume.word_began_acceptable,
        }
    }

    pub(super) fn into_resume(self, pos: usize) -> BraceScanResume {
        BraceScanResume {
            pos,
            depth: self.depth,
            case_depth: self.case_depth,
            word: self.word,
            word_boundary: self.word_boundary,
            current_word_boundary: self.current_word_boundary,
            pending_comment: self.pending_comment,
            comment_start: self.comment_start,
            comment_at: self.comment_at,
            saw_top_level_whitespace: self.saw_top_level_whitespace,
            ansi_single: self.ansi_single,
            escaped: self.escaped,
            prev_accepts_close: self.prev_accepts_close,
            word_start: self.word_start,
            word_plain: self.word_plain,
            word_name: self.word_name,
            close_word: self.close_word,
            function_chain: self.function_chain,
            coproc_chain: self.coproc_chain,
            word_began_acceptable: self.word_began_acceptable,
        }
    }
}

/// Whether the text after a candidate closing `}' starts a new command (so
/// the `}' ends the group) — the reserved-word check of the compact-group
/// close. Returns `(answer, decided)`: `decided` is false when the answer
/// relied on the input ending (an exact reserved-word match at
/// end-of-input), which a later append could change.
pub(super) fn brace_close_followed_by_reserved_word(rest: &str) -> (bool, bool) {
    const RESERVED: &[&str] = &["do", "done", "elif", "else", "esac", "fi", "then"];

    let mut answer = false;
    let mut decided = false;
    for word in RESERVED {
        if let Some(tail) = rest.strip_prefix(word) {
            match tail.chars().next() {
                Some(ch) => {
                    if ch.is_whitespace() || matches!(ch, ';' | '|' | '&' | '<' | '>' | ')' | '(') {
                        answer = true;
                        decided = true;
                    }
                }
                None => {
                    // The reserved word ends the input: `true' today, but an
                    // appended separator or word byte decides differently.
                    answer = true;
                }
            }
        }
    }
    (answer, decided)
}

pub(super) fn update_brace_group_case_depth(
    ch: char,
    word: &mut String,
    case_depth: &mut usize,
    word_boundary: &mut bool,
    current_word_boundary: &mut bool,
    rest: &str,
    lookahead_truncated: &mut bool,
) {
    if ch == '_' || ch.is_ascii_alphanumeric() {
        if word.is_empty() {
            *current_word_boundary = *word_boundary;
        }
        word.push(ch);
        return;
    }

    if word.is_empty() {
        if brace_group_separator_allows_reserved_word(ch) {
            *word_boundary = true;
        } else if !ch.is_whitespace() {
            *word_boundary = false;
        }
        return;
    }

    let reserved_word_allows_next = update_brace_group_reserved_word_depth(
        word,
        *current_word_boundary,
        case_depth,
        ch,
        rest,
        lookahead_truncated,
    );
    word.clear();
    *word_boundary = reserved_word_allows_next || brace_group_separator_allows_reserved_word(ch);
}

pub(super) fn update_brace_group_reserved_word_depth(
    word: &str,
    word_boundary: bool,
    case_depth: &mut usize,
    delimiter: char,
    rest: &str,
    lookahead_truncated: &mut bool,
) -> bool {
    if !word_boundary {
        return false;
    }

    match word {
        "case" => {
            *case_depth += 1;
            false
        }
        "esac" => {
            let (esac_is_pattern, truncated) = case_pattern_starts_with_esac_rest(delimiter, rest);
            if truncated {
                *lookahead_truncated = true;
            }
            if !esac_is_pattern {
                *case_depth = case_depth.saturating_sub(1);
                true
            } else {
                false
            }
        }
        "for" | "select" | "while" | "until" | "then" | "do" | "else" | "elif" | "in" | "fi"
        | "done" => true,
        _ => false,
    }
}

pub(super) fn brace_group_separator_allows_reserved_word(ch: char) -> bool {
    matches!(ch, ';' | '&' | '|' | '(' | '{' | '\n')
}

/// Words whose reserved-word token is in GNU's reserved_word_acceptable
/// list (parse.y:5903-5933), so a following standalone `}' (or `{' opener)
/// is a token rather than word text. NOTE: `in', `case', `for', `select'
/// and `function' are NOT in that list.
pub(super) fn brace_close_acceptable_word(word: &str) -> bool {
    matches!(
        word,
        "if" | "then"
            | "elif"
            | "else"
            | "fi"
            | "while"
            | "until"
            | "do"
            | "done"
            | "esac"
            | "time"
            | "coproc"
            | "]]"
    )
}

/// Stage tracker for the `case WORD in' chain, mirroring GNU
/// special_case_tokens (parse.y:3365):
///
/// - 0: idle.
/// - 1: `case' was recognized at a word boundary; the next word that
///   completes is the case SUBJECT (GNU: `reserved_word_acceptable(CASE)` is
///   false, parse.y:5899-5946 — the subject is a plain WORD).
/// - 2: the subject completed. GNU special_case_tokens rule 6
///   (parse.y:3369-3386): a word exactly `in' completing now is the IN token
///   (`last_read_token == WORD && token_before_that == CASE`), even though
///   the subject is not a reserved-word position.
/// - 3: directly after that IN. GNU parse.y:3433-3441: a word exactly `esac'
///   completing now is ESAC unconditionally ("case word in esac, which is a
///   legal construct" — the empty case; `esacs_needed_count` +
///   `last_read_token == IN`). Without this chain, `$(case z in esac)` never
///   balances its `)` because the `)` after `esac` is held back for a case
///   pattern list that the empty case never opens (rubash#284).
///
/// Only the same-line whitespace-separated chain is modeled: `case x\nin`
/// already reaches IN through the newline separator granting a boundary
/// (reserved_word_acceptable('\n'), parse.y:5903).
// `pub(crate)`: besides the lexer quote walkers, the executor's
// IFS-marking simulator (`command_prepare.rs`) replays the same machine so
// its verbatim `$(...)` copy finds the true span end (rubash#880).
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(crate) fn update_command_substitution_case_depth(
    ch: char,
    single: bool,
    double: bool,
    word: &mut String,
    case_depth: &mut usize,
    word_boundary: &mut bool,
    current_word_boundary: &mut bool,
    next: Option<char>,
    case_in_stage: &mut u8,
    case_pattern_region: &mut bool,
    prev_sig: Option<char>,
) {
    if single || double {
        word.clear();
        *word_boundary = false;
        return;
    }

    // rubash#4442: `$`, `{` and `}` are word-internal punctuation:
    // a case subject such as `${A}${B}` or `$x$y` is ONE word in
    // GNU grammar, however many expansion segments it contains.
    // Feeding these chars through the completion path below
    // completes one "word" per segment, and the second completion
    // (stage already 2) zeroes the stage before `in` arrives --
    // `in` is then never recognized, the pattern region never
    // arms, and the pattern's `)` is misread as the end of the
    // command substitution, leaving the clause's `;;` outside it
    // (syntax error near unexpected token `;;').
    if matches!(ch, '$' | '{' | '}') {
        if word.is_empty() {
            *current_word_boundary = *word_boundary;
        }
        word.push('\u{1}');
        return;
    }

    if ch == '_' || ch.is_ascii_alphanumeric() {
        if word.is_empty() {
            *current_word_boundary = *word_boundary;
        }
        word.push(ch);
        return;
    }

    if word.is_empty() {
        if *case_depth > 0 {
            if ch == ')' && *case_pattern_region {
                // parse.y:3787-3788: `)` closes the pattern list.
                *case_pattern_region = false;
            } else if ch == ';' && matches!(next, Some(';') | Some('&')) {
                // parse.y:3710/3759: `;;`, `;&`, `;;&` start the next
                // pattern list.
                *case_pattern_region = true;
            }
            if *case_pattern_region && *case_in_stage == 3 && matches!(ch, '(' | '|') {
                *case_in_stage = 4;
            }
        }
        if command_substitution_separator_allows_reserved_word(ch) {
            *word_boundary = true;
        } else if !ch.is_whitespace() {
            *word_boundary = false;
        }
        return;
    }

    // The word completing while `case' awaits its subject IS the subject
    // (stage 1 -> 2); specific arms below may then rewrite the stage.
    let completing_after_case = *case_in_stage == 1;
    if completing_after_case {
        *case_in_stage = 2;
    }
    let in_pattern_region = *case_pattern_region;
    let reserved_word_allows_next = match word.as_str() {
        "case" if *current_word_boundary && !in_pattern_region => {
            *case_depth += 1;
            *case_in_stage = 1;
            *case_pattern_region = false;
            false
        }
        "in" if *case_in_stage == 2 => {
            // GNU special_case_tokens rule 6 (parse.y:3369-3386): this `in'
            // follows the case subject, so it is the IN token even off a
            // reserved-word boundary (`in` after `case SUBJECT `).
            *case_in_stage = 3;
            // parse.y:3379/3396: the IN of a case arms the pattern region.
            *case_pattern_region = true;
            true
        }
        "esac" if *case_in_stage == 3 => {
            // GNU parse.y:3433-3441: `esac' directly after IN is ESAC —
            // the empty case `case WORD in esac'. Unconditional there, so
            // no case_pattern_starts_with_esac_rest guard on this arm: the
            // `)` right after `esac` is a stray top-level token, exactly
            // how GNU reports `case x in esac) echo hi;; esac` (syntax
            // error near unexpected token `)', verified vs WSL GNU 5.3.0).
            *case_depth = case_depth.saturating_sub(1);
            *case_in_stage = 0;
            *case_pattern_region = false;
            true
        }
        "esac" if *current_word_boundary => {
            // rubash#380 / parse.y:3177-3186 CHECK_FOR_RESERVED_WORD:
            // `esac' is pattern text ONLY when the previous token is `|'
            // (Posix rule 4) or the pattern-list `(' (phantom rule 4) —
            // witnessed by `prev_sig`, the last significant unquoted char
            // fed to this machine. Every other boundary `esac' (after
            // `;;', at a clause-body start) is the ESAC keyword. This
            // replaces the `)`-then-evidence FORWARD lookahead, whose
            // evidence could come from a construct outside the case
            // (`;; esac)` in a nested comsub).
            if matches!(prev_sig, Some('|') | Some('(')) {
                *case_in_stage = 0;
                false
            } else {
                *case_depth = case_depth.saturating_sub(1);
                *case_in_stage = 0;
                *case_pattern_region = false;
                true
            }
        }
        "for" | "select" | "while" | "until" | "then" | "do" | "else" | "elif" | "in" | "fi"
        | "done"
            if *current_word_boundary && !in_pattern_region =>
        {
            *case_in_stage = 0;
            true
        }
        _ => {
            // rubash#4440: stage 2 (subject seen, awaiting `in`) is
            // exempt. A case SUBJECT is one word token, but it can
            // complete in several pieces the machine sees separately
            // (`${a+b}` fragments, adjacent `${a}${b}` units, the
            // opaque-unit placeholder): the first piece rides
            // completing_after_case into stage 2, and resetting on a
            // later piece loses the preamble, so `in` never arms the
            // pattern region and the first pattern `)` closes the
            // substitution early. A truncated preamble is still
            // bounded: the caller's close arm closes the substitution
            // at a `)` while stage is 1 or 2.
            if !completing_after_case && *case_in_stage != 2 {
                *case_in_stage = 0;
            }
            false
        }
    };
    // PST_CASEPAT port, word-completion half (parse.y:3787-3788): the
    // unquoted `)` terminates the pattern list even when it is GLUED to
    // the last pattern word (`case k in x) body`) — the word-empty branch
    // above never sees this `)` because it completes the word. Without
    // clearing here the pattern region leaks into the clause body, the
    // reserved-word arms (`for`..`done`, `!in_pattern_region`) stop
    // matching, their completing SPACE clears word_boundary, and the real
    // closing `esac` is never recognized as the keyword — the comsub scan
    // then runs past its closer and swallows the rest of the line
    // (rubash#405: `$(case k in x) for f in 1 2; do printf x; done esac)`
    // lost everything after the comsub). Same tail re-check as
    // parser/command_substitution.rs and the embedded_mutations region
    // machine; every continuation.rs twin already has it. The `;;`/`;&`
    // re-arm uses `next` — this tail's `;` is the FIRST char of the pair,
    // so the word-empty branch's second `;` alone would re-arm too late
    // for a `case`-text pattern right after `;;` (`(case|d)` would push a
    // phantom nested case when the region is still clear).
    if *case_depth > 0 {
        if ch == ')' && *case_pattern_region {
            *case_pattern_region = false;
        } else if ch == ';' && matches!(next, Some(';') | Some('&')) {
            *case_pattern_region = true;
        }
    }
    word.clear();
    *word_boundary =
        reserved_word_allows_next || command_substitution_separator_allows_reserved_word(ch);
}

pub(super) fn command_substitution_separator_allows_reserved_word(ch: char) -> bool {
    matches!(ch, ';' | '&' | '|' | '(' | ')' | '\n')
}

/// rubash#380: the char counts as the PREVIOUS-TOKEN witness for the
/// `esac` pattern-text rule (parse.y:3181/3183, `last_read_token == '|'
/// or '('`). Word characters belong to the CURRENT token — GNU's
/// last_read_token is the previous completed token — so only operator /
/// separator characters (non-word, non-whitespace) update the witness.
pub(crate) fn esac_prev_token_char(ch: char) -> bool {
    !ch.is_whitespace() && !ch.is_ascii_alphanumeric() && ch != '_'
}

pub(super) fn case_pattern_starts_with_esac_rest(delimiter: char, rest: &str) -> (bool, bool) {
    if !matches!(delimiter, ')' | '|') {
        return (false, false);
    }

    let chars = std::iter::once(delimiter)
        .chain(rest.chars())
        .collect::<Vec<_>>();
    let mut close = 0usize;
    while close < chars.len() {
        match chars[close] {
            ')' => break,
            ';' | '\n' => return (false, false),
            _ => close += 1,
        }
    }
    if chars.get(close) != Some(&')') {
        // No `)` before the end of input: the answer was decided by EOF,
        // and more appended text could still supply the closer.
        return (false, true);
    }

    let mut scan = close + 1;
    let mut word = String::new();
    let mut word_boundary = true;
    while scan < chars.len() {
        let ch = chars[scan];
        if ch == ';' && chars.get(scan + 1) == Some(&';') {
            // `;;` right after `esac)` can be either a case-list separator
            // (esac is a pattern) or an arithmetic-for separator that lives
            // *outside* the command substitution (esac is the keyword and `)`
            // closes the `$(...)`).  GNU arith-for.tests:
            //   for (( $(case x in x) esac);; )); do break; done
            // After `;;`, a `)` (possibly following whitespace/newlines) closes
            // an enclosing `$(...)` or `(( ))`; that cannot be a case-list
            // context, so `esac` is the keyword, not a pattern.
            let mut after = scan + 2;
            while after < chars.len() && chars[after].is_whitespace() {
                after += 1;
            }
            if chars.get(after) == Some(&')') {
                return (false, false);
            }
            // Whitespace running to the end of input leaves the `)` check
            // undecided until more text arrives.
            return (true, after >= chars.len());
        }
        if ch == '_' || ch.is_ascii_alphanumeric() {
            word.push(ch);
            scan += 1;
            continue;
        }
        if word == "esac" && word_boundary {
            return (true, false);
        }
        if ch == ')' {
            return (false, false);
        }
        if word.is_empty() {
            if command_substitution_separator_allows_reserved_word(ch) {
                word_boundary = true;
            } else if !ch.is_whitespace() {
                word_boundary = false;
            }
            scan += 1;
            continue;
        }
        let reserved_word_allows_next =
            word_boundary && command_substitution_reserved_word_allows_next(&word);
        word.clear();
        word_boundary =
            reserved_word_allows_next || command_substitution_separator_allows_reserved_word(ch);
        scan += 1;
    }
    // The trailing word ends at end-of-input: a longer input could extend
    // it into `esac' (or past it), so this answer is EOF-based.
    (word == "esac" && word_boundary, true)
}

pub(super) fn command_substitution_reserved_word_allows_next(word: &str) -> bool {
    matches!(
        word,
        "for"
            | "select"
            | "while"
            | "until"
            | "then"
            | "do"
            | "else"
            | "elif"
            | "in"
            | "fi"
            | "done"
            | "esac"
    )
}

// ---------------------------------------------------------------------------
// Corrected command-substitution balance check
//
// `has_unclosed_command_substitution` (continuation.rs, captain-exclusive) has
// a false positive for `$(case x in x) esac)` when `esac)` is followed by `;;`
// outside the command substitution: the case-depth tracker thinks `esac` is a
// case pattern, not the keyword, so the closing `)` is never found.  The
// actual tokenizer (`skip_cmd_subst` above) uses the corrected
// `case_pattern_starts_with_esac_rest` and tokenizes the input correctly.
//
// These standalone functions provide a secondary balance check using the same
// corrected case-depth tracking, so `has_unclosed_input_syntax` (mod.rs) can
// override the continuation.rs false positive without editing continuation.rs.
// ---------------------------------------------------------------------------

mod unit_scans;
pub use unit_scans::skip_braced_unit_scan;
pub(crate) use unit_scans::BracedUnitScan;
pub(crate) use unit_scans::{
    skip_arith_substitution_corrected, skip_backtick_corrected, skip_parenthesized_unit_corrected,
};
