use super::*;
pub(super) use comsub_case_depth::case_pattern_starts_with_esac_rest;
pub(crate) use comsub_case_depth::{esac_prev_token_char, update_command_substitution_case_depth};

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
mod comsub_case_depth;
mod unit_scans;
pub use unit_scans::skip_braced_unit_scan;
pub(crate) use unit_scans::BracedUnitScan;
pub(crate) use unit_scans::{
    skip_arith_substitution_corrected, skip_backtick_corrected, skip_parenthesized_unit_corrected,
};
