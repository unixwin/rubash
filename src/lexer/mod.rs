//! Lexer Module - Bash Tokenizer
//!
//! Transforms raw input strings into tokens for the parser.

mod alias_stream;
pub(crate) mod ansi;
mod brace_scan;
mod brace_scan_cache;
pub(crate) mod classification;
mod comsub_heredoc;
mod continuation;
pub(crate) mod dolbrace;
mod group_feeder;
mod heredoc;
mod heredoc_scan;
mod number_redirect;
pub(crate) mod quotes;
mod scanner;
mod skip;
mod token;
mod word;

#[cfg(test)]
mod tests;

use comsub_heredoc::{complete_comsub_heredoc_header_close, relocate_comsub_heredoc_paren};
pub(crate) use comsub_heredoc::{scan_line_for_comsub_heredoc_headers, ComsubHeredocHeader};
pub(crate) use group_feeder::GroupScanFeeder;

use brace_scan::{opens_function_body_after_previous_signature, tokens_open_unclosed_brace_group};
pub(crate) use classification::{is_assignment, is_keyword};
use continuation::{compound_residuals_advance, ends_with_unquoted_backslash, has_unclosed_quotes};
pub(crate) use continuation::{
    comsub_residuals_advance, quotes_residuals_advance, CompoundResidualState, ComsubResidualState,
    QuotesResidualState, UnclosedInput,
};
pub(crate) use heredoc_scan::dequote_heredoc_delimiter;

#[cfg(test)]
pub(crate) use alias_stream::expand_aliases_in_source;
pub(crate) use alias_stream::{
    expand_aliases_in_source_marked_with_comsubs, AliasLookup, AliasStreamScanner,
};
use brace_scan_cache::BraceScanCache;
pub(crate) use continuation::has_unclosed_command_substitution;
pub(crate) use continuation::line_ends_in_open_operator_process_substitution;
pub(crate) use continuation::unclosed_command_substitution_depth;
pub(crate) use continuation::unclosed_input_close_char_posix;
pub(super) use continuation::word_ends_in_open_process_substitution;
// perf9 (#292B third wave): the parked text scanners of the group driver's
// candidate-line completeness battery (script_driver.rs GroupTextScans).
pub(crate) use continuation::balanced_residuals_advance;
pub(crate) use continuation::close_char_residuals_advance;
pub(crate) use continuation::subscript_residuals_advance;
pub(crate) use continuation::BalancedResidualState;
pub(crate) use continuation::CloseCharResidualState;
pub(crate) use continuation::SubscriptResidualState;
use heredoc::{heredoc_delimiters, HereDocDelimiter};
use scanner::{Lexer, LexerBoundaryState, LexerParseState};
pub(crate) use skip::arraysub_span_len;
pub(crate) use skip::arraysub_span_len_str;
pub(crate) use skip::command_substitutions_balanced;
pub(crate) use skip::dollar_double_paren_is_arithmetic;
pub(crate) use skip::dollar_word_group_len;
pub(crate) use skip::extglob_pattern_group_len;
pub(crate) use skip::skip_arith_substitution_corrected;
pub(crate) use skip::skip_backtick_corrected;
pub(crate) use skip::skip_extglob_group_chars;
pub(crate) use skip::skip_parenthesized_unit_corrected;
pub(crate) use skip::ExtglobScan;
pub use skip::{
    skip_braced_unit_scan, unclosed_comsub_eof_shape, unclosed_funsub_body_start,
    UnclosedComsubShape,
};

use crate::executor::markers::DATA_DOLLAR;
pub(crate) use ansi::decode_ansi_c_quoted;
pub(crate) use quotes::remove_double_quoted_into_cursor;
pub(crate) use quotes::remove_shell_quotes;
pub(crate) use quotes::with_lex_extquote_pin;
pub(crate) use quotes::{
    escape_decoded_ansi_c_quotes, escape_decoded_ansi_c_quotes_unprotected, ANSI_C_DQUOTE_MARKER,
    ANSI_C_QUOTE_MARKER, PARAM_NAME_END_MARKER,
};
pub use token::{Token, TokenKind};
pub(crate) use word::{raw_has_ansi_u_escape, raw_has_dolbrace_ansi_c, word_value_from_raw};

pub(crate) const QUOTED_HEREDOC_MARKER: &str = crate::executor::markers::QUOTED_HEREDOC_MARKER;

/// Set when a command carries more than `HEREDOC_MAX` (16) here-documents.
/// GNU treats that as a fatal parse error: it reports
/// `maximum here-document count exceeded` and calls `exit_shell(EX_BADUSAGE)`
/// (bash exits 2). The lexer only returns tokens, so the condition is parked
/// here for `main` to turn into the EX_BADUSAGE exit status. Holds the line
/// number to print in the diagnostic.
static HEREDOC_OVERFLOW_LINE: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Record a here-document overflow on `line` (1-based). Keeps the first line
/// reported, matching GNU's already-fatal parse state.
pub(crate) fn record_heredoc_overflow(line: usize) {
    use std::sync::atomic::Ordering;
    let _ = HEREDOC_OVERFLOW_LINE.compare_exchange(0, line, Ordering::SeqCst, Ordering::SeqCst);
}

/// Returns the recorded here-document overflow line, if any, and clears it.
/// ${THIS_SH} scripts run in-process (external_finish.rs
/// execute_direct_shell_script), so a consumed flag must not leak into a
/// later tokenize in the same process.
pub fn heredoc_overflow_line() -> Option<usize> {
    use std::sync::atomic::Ordering;
    match HEREDOC_OVERFLOW_LINE.swap(0, Ordering::SeqCst) {
        0 => None,
        line => {
            if std::env::var_os("RUBASH_DBG_543").is_some() {
                eprintln!(
                    "DBG543 consume line={line}\n{}",
                    std::backtrace::Backtrace::force_capture()
                );
            }
            Some(line)
        }
    }
}

/// Non-consuming read of the parked here-document overflow, for callers
/// that must react without clearing the condition the driver still has to
/// report (GNU parse.y:3105 push_heredoc is fatal inside a command
/// substitution's own parse level too — parse.y:4524 resets the pending
/// counter at entry, the cap still applies within it).
pub(crate) fn heredoc_overflow_pending() -> bool {
    HEREDOC_OVERFLOW_LINE.load(std::sync::atomic::Ordering::SeqCst) != 0
}

/// Parse-time `extended_glob` (rubash#131).
///
/// GNU gates extglob pattern operators (`?(`, `*(`, `+(`, `@(`, `!(`) on the
/// runtime `extended_glob` variable inside `read_token_word`
/// (parse.y:5466 `if MBTEST(extended_glob && PATTERN_CHAR (character))`),
/// which `reset_parser` syncs from the `extglob` shopt flag (parse.y:3502
/// `extended_glob = extglob_flag`) and the shopt builtin updates live
/// (builtins/shopt.def). Bash 5.3 defaults to
/// `shell_compatibility_level` 53 (version.c DEFAULT_COMPAT_LEVEL =
/// `${dist_major}${dist_minor}`), so parse.y:4538's parse_comsub forcing
/// (`shell_compatibility_level <= 51`) does NOT apply: `$(` command
/// substitution bodies are gated by the shopt too (verified: GNU 5.3.0
/// rejects `r=$(case x in ?(a)) :;; esac)` with rc 2). The only exception
/// is the `[[ ... ]]` pattern/regexp right-hand side
/// (parse.y:5203-5210 parse_cond_command forces extended_glob under
/// PST_EXTPAT), which rubash's conditional parser already handles by
/// merging the RHS fragments (conditional_command/args_expr.rs
/// merge_pattern_rhs_fragments).
///
/// Rubash tokenizes a whole script before anything executes, so this static
/// stands in for GNU's variable: the tokenizer's line loop flips it when it
/// sees a top-level `shopt -s/-u extglob` (mirroring GNU's parse-execute
/// cadence, the same granularity `line_posix_mode_change` uses for
/// `set -o posix`), and the shopt builtin keeps it current as commands
/// execute. Initialized off: `extglob` is off by default in GNU.
static PARSE_EXTENDED_GLOB: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Whether the commands of the script being tokenized will actually
/// execute. Under `-n` (noexec) GNU still parses every command but never
/// runs the `shopt` builtin, so a top-level `shopt -s extglob` line must
/// NOT open the parse gate for later lines (verified: GNU 5.3.0 `bash -n`
/// on `shopt -s extglob` + `case x in ?(a)) ...` fails with rc 2).
static PARSE_EXECUTION_EXPECTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(true);

/// Current parse-time extglob gate (see `PARSE_EXTENDED_GLOB`).
pub(crate) fn parse_extended_glob() -> bool {
    PARSE_EXTENDED_GLOB.load(std::sync::atomic::Ordering::Relaxed)
}

/// Set the parse-time extglob gate. Called by the shopt builtin when
/// `extglob` is turned on or off (GNU builtins/shopt.def updates
/// extglob_flag, and reset_parser parse.y:3502 propagates it to
/// extended_glob).
pub(crate) fn set_parse_extended_glob(enabled: bool) {
    PARSE_EXTENDED_GLOB.store(enabled, std::sync::atomic::Ordering::Relaxed);
}

/// Record whether the current shell invocation will execute commands
/// (`-n` means it will not; GNU shell.c reader_loop still parses).
pub fn set_parse_execution_expected(expected: bool) {
    PARSE_EXECUTION_EXPECTED.store(expected, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the line-loop shopt simulation may run (see
/// `PARSE_EXECUTION_EXPECTED`).
pub(crate) fn parse_execution_expected() -> bool {
    PARSE_EXECUTION_EXPECTED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Identifies where lexer input came from; alias handling is reserved for later.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum InputOrigin {
    #[default]
    Direct,
    AliasReplacementDeferredHeredoc,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TokenizeOptions {
    pub initial_posix: bool,
    pub input_origin: InputOrigin,
    /// True when the input is a command-substitution body: heredoc body
    /// lines then end at delimiter-prefixed `)` lines (GNU make_cmd.c:602-611
    /// with PST_EOFTOKEN set), not only at exact delimiter matches.
    pub in_command_substitution: bool,
}

pub fn tokenize(input: &str) -> Vec<Token> {
    tokenize_with_options(input, TokenizeOptions::default())
}

/// Whether a fresh tokenize pass over `input` ends inside a `[[ ... ]]`
/// conditional (PST_CONDCMD still armed — the COND_END `]]` was never
/// read, including the rubash#1553 shape where a `]]` glued to a `=~`
/// RHS group is word text). The fresh-scan mirror of the group
/// completeness test (`stdin_source_needs_more_posix`) asks this of the
/// scanner's own state machine rather than re-deriving it from the
/// token list, so the feeder and fresh-scan answers cannot drift
/// (rubash#1573).
pub(crate) fn source_ends_in_cond_command(input: &str, posix: bool) -> bool {
    let mut parse_state = LexerParseState::default();
    let mut brace_cache = BraceScanCache::default();
    let _ = tokenize_plain(input, posix, &mut parse_state, &mut brace_cache, &[]);
    LexerParseState::cond_command_open(&parse_state)
}

pub fn tokenize_with_options(input: &str, options: TokenizeOptions) -> Vec<Token> {
    tokenize_with_initial_posix_and_origin(input, options.initial_posix, options.input_origin)
}

/// Tokenize with an initial POSIX parse mode. GNU Bash parses commands
/// lazily, so a runtime `set -o posix` changes the parse rules only for
/// commands read afterwards. Batch input is tokenized ahead of execution, so
/// the line loop below approximates that by flipping the parse mode when it
/// sees a top-level `set -o posix` / `set +o posix` command.
pub fn tokenize_with_initial_posix(input: &str, posix: bool) -> Vec<Token> {
    tokenize_with_initial_posix_and_origin(input, posix, InputOrigin::Direct)
}

/// Tokenize a substitution body whose text was extracted from a larger
/// script. `start_line` is the 1-based script line where the body begins, so
/// tokens (and the diagnostics they produce) carry original script line
/// numbers instead of restarting at 1 (GNU parse.y keeps in-place line
/// counters for command substitutions).
pub fn tokenize_with_initial_posix_and_line(
    input: &str,
    posix: bool,
    start_line: usize,
) -> Vec<Token> {
    tokenize_comsub_body(input, posix, start_line, false)
}

/// `tokenize_with_initial_posix` plus `noncounting_newlines` — see
/// `tokenize_comsub_body_with_origin_marked` (rubash#3605 run-nquote).
pub(crate) fn tokenize_with_initial_posix_marked(
    input: &str,
    posix: bool,
    noncounting_newlines: &[usize],
) -> Vec<Token> {
    tokenize_comsub_body_with_origin_marked(
        input,
        posix,
        1,
        InputOrigin::Direct,
        false,
        false,
        noncounting_newlines,
    )
}

/// Tokenize a command-substitution body with the in-substitution heredoc
/// rules enabled (GNU parses these with PST_EOFTOKEN set).
pub fn tokenize_comsub_body(
    input: &str,
    posix: bool,
    start_line: usize,
    in_comsub: bool,
) -> Vec<Token> {
    tokenize_comsub_body_with_origin(
        input,
        posix,
        start_line,
        InputOrigin::Direct,
        in_comsub,
        false,
    )
}

/// `tokenize_comsub_body` plus `noncounting_newlines` (rubash#3838).
pub(crate) fn tokenize_comsub_body_marked(
    input: &str,
    posix: bool,
    start_line: usize,
    in_comsub: bool,
    noncounting_newlines: &[usize],
) -> Vec<Token> {
    tokenize_comsub_body_with_origin_marked(
        input,
        posix,
        start_line,
        InputOrigin::Direct,
        in_comsub,
        false,
        noncounting_newlines,
    )
}

pub fn tokenize_comsub_body_with_origin(
    input: &str,
    posix: bool,
    start_line: usize,
    input_origin: InputOrigin,
    in_comsub: bool,
    posix_locked: bool,
) -> Vec<Token> {
    tokenize_comsub_body_with_origin_marked(
        input,
        posix,
        start_line,
        input_origin,
        in_comsub,
        posix_locked,
        &[],
    )
}

/// `tokenize_comsub_body_with_origin` plus `noncounting_newlines`:
/// ascending byte offsets of `\n` characters in `input` that alias
/// expansion introduced — line separators that must NOT advance the
/// physical line counter (GNU's line_number only bumps on a real input
/// fetch in yy_readline_get, parse.y:2504; pushed alias text is consumed
/// by shell_getc). Callers get the set from
/// `expand_aliases_in_source_marked` / `expand_group_aliases_marked`
/// (rubash#3605 run-nquote).
pub(crate) fn tokenize_comsub_body_with_origin_marked(
    input: &str,
    posix: bool,
    start_line: usize,
    input_origin: InputOrigin,
    in_comsub: bool,
    posix_locked: bool,
    noncounting_newlines: &[usize],
) -> Vec<Token> {
    if input.trim().is_empty() {
        return Vec::new();
    }

    let mut tokens = tokenize_with_heredocs(
        input,
        posix,
        input_origin,
        noncounting_newlines,
        start_line,
        in_comsub,
        posix_locked,
    );
    if tokens
        .last()
        .is_some_and(|token| token.kind == TokenKind::Semicolon)
    {
        tokens.pop();
    }
    tokens
}

pub fn tokenize_with_initial_posix_and_origin(
    input: &str,
    posix: bool,
    input_origin: InputOrigin,
) -> Vec<Token> {
    tokenize_comsub_body_with_origin(input, posix, 1, input_origin, false, false)
}

/// rubash#1544: re-tokenize a compound body the parser extracted from
/// a folded token. The body was read as part of the enclosing
/// complete_command under the fold token's mode (`Token::posix_gate`),
/// so the mode is LOCKED for the whole call: a `set -o/+o posix`
/// inside the body cannot flip the body's own lexing (GNU reads the
/// whole unit before executing any of it — parse.y read_command).
pub fn tokenize_locked_body_with_initial_posix_and_line(
    input: &str,
    posix: bool,
    start_line: usize,
) -> Vec<Token> {
    tokenize_comsub_body_with_origin(input, posix, start_line, InputOrigin::Direct, false, true)
}

/// The line-agnostic form of the locked folded-body re-lex, for the
/// body sites that historically used `tokenize` (start line 1).
pub fn tokenize_locked_body(input: &str, posix: bool) -> Vec<Token> {
    tokenize_locked_body_with_initial_posix_and_line(input, posix, 1)
}

fn tokenize_with_heredocs(
    input: &str,
    initial_posix: bool,
    input_origin: InputOrigin,
    noncounting_newlines: &[usize],
    start_line: usize,
    in_comsub: bool,
    posix_locked: bool,
) -> Vec<Token> {
    let mut feeder = GroupScanFeeder::with_origin_locked(
        initial_posix,
        input_origin,
        start_line,
        in_comsub,
        posix_locked,
    );
    // The feeder's per-push TOKENIZE_DEPTH entry/exit reproduces the
    // original call-long bump: nothing observes the depth between pushes.
    let mut pieces = input.split('\n').peekable();
    // Byte offset of the current piece's start, for locating its
    // terminating newline in `noncounting_newlines` (ascending byte
    // offsets of '\n' characters the alias expansion introduced —
    // GNU consumes pushed text through shell_getc without the
    // yy_readline_get line_number bump, parse.y:2504).
    let mut piece_start = 0usize;
    while let Some(piece) = pieces.next() {
        // str::lines() drops the trailing empty string that split('\n')
        // produces when the input ends with '\n'; the parked feeder never
        // sees that phantom piece, exactly like the loop's peek() break.
        if piece.is_empty() && pieces.peek().is_none() {
            break;
        }
        let counted = noncounting_newlines
            .binary_search(&(piece_start + piece.len()))
            .is_err();
        feeder.push_line_counted(piece, input.len(), counted);
        piece_start += piece.len() + 1;
    }
    feeder.finish()
}

pub fn has_unclosed_input_syntax(input: &str) -> bool {
    has_unclosed_input_syntax_posix(input, false)
}

/// rubash#380: shared `esac` previous-token witness predicate (see
/// skip.rs) — re-exported for the executor's copies of the case word
/// machine.
pub(crate) use alias_stream::{skip_funsub_body, skip_funsub_body_byte_len};
pub(crate) use skip::esac_prev_token_char;
pub(crate) use skip::update_command_substitution_case_depth;

/// POSIX-aware variant: `set -o posix` changes how `'` inside `"${...}"`
/// scans (Interp 221), so the unclosed-delimiter probe must know the mode.
pub fn unclosed_array_subscript_line(input: &str) -> Option<(usize, bool)> {
    skip::unclosed_array_subscript_line(input)
}

/// rubash#390 q2: subscript-EOF diagnostic router — closer char and report
/// line follow parse_matched_pair's quote recursion (parse.y:4040-4051,
/// 3901-3912): an unterminated `'`/`"`/`$'` inside the `[` scan reports the
/// QUOTE at its open line instead of `]' at the `[` line. The third member
/// is the `[` construct's own line (the prefix cut for complete-command
/// execution stops there).
pub fn unclosed_array_subscript_eof(input: &str) -> Option<(usize, char, usize, bool)> {
    skip::unclosed_array_subscript_eof(input)
}

/// rubash#3229: same router with the walk's `extended_glob` mirror
/// seeded from the reader's executed gate state (a grouped run's
/// `shopt` line is an earlier group, invisible in this group's text).
pub fn unclosed_array_subscript_eof_seeded(
    input: &str,
    extglob_seed: bool,
) -> Option<(usize, char, usize, bool)> {
    skip::unclosed_array_subscript_eof_seeded(input, extglob_seed)
}

/// rubash#3229: the line an unclosed extglob pattern group opened on,
/// when the read-time matched-pair EOF (parse.y:5466-5489 ->
/// 3901-3912) owns the diagnostic; see
/// skip::unclosed_extglob_group_line for the walk and its ownership
/// boundaries.
pub fn unclosed_extglob_group_line(input: &str, extglob_seed: bool) -> Option<usize> {
    skip::unclosed_extglob_group_line(input, extglob_seed)
}

/// rubash#390 q1: `((` P_ARITH-group probe for the unclosed-command-`(`
/// diagnostic router (see skip.rs).
pub fn dparen_arith_group_never_closes(input: &str, open_line: usize) -> bool {
    skip::dparen_arith_group_never_closes(input, open_line)
}

/// rubash#435 feeder gate: does the accumulated logical line end inside an
/// open command-position `((` arithmetic group? See
/// `skip::dparen_arith_group_open_at_end` for the GNU anchors.
pub(crate) fn dparen_arith_group_open_at_end(input: &str) -> bool {
    skip::dparen_arith_group_open_at_end(input)
}

/// rubash#390 q1 class B: the `((` nested-subshell reinterpretation whose
/// reparse dies with parse_compound_assignment's clean-EOF report (see
/// skip.rs).
pub fn dparen_subshell_reparse_compound_eof(input: &str, open_line: usize) -> bool {
    skip::dparen_subshell_reparse_compound_eof(input, open_line)
}

pub fn has_unclosed_input_syntax_posix(input: &str, posix: bool) -> bool {
    has_unclosed_quotes(input)
        || (has_unclosed_command_substitution(input)
            && !skip::command_substitutions_balanced(input))
        // GNU parse.y:5635-5643: an unclosed array subscript `[` swallows
        // the rest of the input ahead of any other matched-pair construct
        // (`x=([a` reports `]`, not `)`) — check it before the generic
        // close-char scan (rubash#221).
        || skip::unclosed_array_subscript_line(input).is_some()
        // A bare `(`/`{`-class delimiter can also keep a command open:
        // `ddd=(aaa` array lists and `( cmd` subshells continue on the
        // next line (GNU parse.y reads until the matching close).
        || unclosed_input_close_char_posix(input, posix).is_some()
        // rubash#543: an unterminated `$[` legacy-arithmetic construct keeps
        // the reader open exactly like `${`/`$(` (parse.y:5494-5527 shellexp
        // arm -> parse_matched_pair '[', ']' P_ARITH).
        || skip::unclosed_dollar_bracket_eof(input).is_some()
}

/// rubash#543: unterminated `$[` (legacy arithmetic) verdict — see
/// `skip::unclosed_dollar_bracket_eof` for the GNU anchors.
pub fn unclosed_dollar_bracket_eof(input: &str) -> Option<skip::DollarBracketEof> {
    skip::unclosed_dollar_bracket_eof(input)
}

/// parse.y:5379-5384 read_token_word: a backslash before the newline is
/// removed with it ("ignored in all cases except when quoted with single
/// quotes"), so a physical line ending in an unquoted backslash is an
/// unfinished token -- the incremental stdin driver must keep reading (PS2),
/// not submit the line with the backslash dropped. Drivers accumulate with
/// the newline attached, so probe the text before it; a retained CR (CRLF
/// line) then correctly reads as an ESCAPED carriage return, which GNU also
/// does not treat as a continuation. On Windows the lexer's own line split
/// has already removed that CR by the time the text is lexed
/// (push_main_line), so the probe mirrors the strip there -- see the
/// niubash#1153 note in the body.
pub fn stdin_line_ends_with_continuation(input: &str) -> bool {
    let text = input.strip_suffix('\n').unwrap_or(input);
    // niubash#1153: on Windows the lexer strips a CR immediately before
    // the newline when it splits lines (push_main_line, rubash#140), so
    // a backslash-CRLF line IS a continuation once lexed. This verdict
    // runs over the raw accumulated text, so it must mirror that rule or
    // the grouped/source gather closes the group one line early and the
    // continuation line runs as its own command. Gate it exactly like
    // the lexer: on Unix the CR stays an escaped carriage return (GNU
    // parity, #731), so the strip is cfg!(windows)-only. Only the
    // verdict changes -- the accumulated text keeps its original bytes.
    let text = if cfg!(windows) {
        text.strip_suffix('\r').unwrap_or(text)
    } else {
        text
    };
    // Same admission as the feeder's per-line gate: the scan's only `true`
    // exit is the trailing-backslash parity epilogue, so a final byte other
    // than `\` provably answers false without the whole-buffer walk.
    text.ends_with('\\') && ends_with_unquoted_backslash(text)
}

/// rubash#155 / #130: whether a physical line appended to a logical line
/// whose only open construct is the token-level brace-group join provably
/// cannot change any lexer decision the join iteration recomputes.
///
/// The line must contain no byte that any consumer between the append and
/// the join `continue` can react to: quote characters (has_unclosed_quotes,
/// and quoting state inside every scanner), backslash (line continuations,
/// escapes), `$` (parameter/command/arithmetic substitution openers),
/// `{`/`}` (brace-group depth: a `}` could fold the group and end the join),
/// `(`/`)` (compound assignments, subshells), `` ` `` (backtick
/// substitutions), `#` (comments), `<` (heredoc operators and delimiters).
/// The `posix` substring check keeps the per-pass `set -o posix` detection
/// (`line_posix_mode_change`) exact: without quoting or escaping bytes the
/// `posix` word token implies this contiguous substring in the line, and
/// with it the slow path runs and computes the real answer.
///
/// This is an admission whitelist, not a symptom blacklist (rubash#117
/// rule): a false negative only costs the O(buffer) slow path that the
/// unchanged code below already implements; every admitted line is proven
/// inert for the decisions listed in the fast-path comment in
/// `tokenize_with_heredocs`.
fn brace_join_fast_path_line(line: &str) -> bool {
    if line.bytes().any(|b| {
        matches!(
            b,
            b'\'' | b'"' | b'`' | b'$' | b'{' | b'}' | b'(' | b')' | b'#' | b'<' | b'\\'
        )
    }) {
        return false;
    }
    !line.contains("posix")
}

thread_local! {
    static TOKENIZE_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a top-level line's tokens say about the parse-time extglob gate.
enum ExtglobFlip {
    None,
    /// `shopt -s extglob` seen: later lines parse with the gate open.
    Enable,
    /// `shopt -u extglob` seen: later lines parse with the gate closed.
    Disable,
    /// A top-level `set -n` executed: from here on GNU parses without
    /// executing, so shopt lines must stop flipping the gate.
    ExecutionOff,
}

/// Detect a top-level `shopt -s/-u extglob` (or `set -n`) command in a
/// tokenized logical line. `shopt` commands nested inside a compound
/// (function body, brace group, subshell, if/while/for/case) do not count:
/// GNU parses the whole enclosing definition before any of its body
/// commands could execute (verified: GNU 5.3.0 rejects
/// `g() { shopt -s extglob; case x in ?(a)) :;; esac; }` with rc 2).
fn line_extglob_mode_change(tokens: &[Token]) -> ExtglobFlip {
    let mut result = ExtglobFlip::None;
    let mut command_start = true;
    // Compound opener stack (innermost last). A closer pops only when it
    // matches the top, so a case-clause `)` inside `case ... esac` never
    // pops the case frame, and a folded `{ ... }' keyword token (a complete
    // compound in one token) neither opens nor closes a frame.
    let mut compound: Vec<&'static str> = Vec::new();
    let mut index = 0usize;
    while index < tokens.len() {
        let token = &tokens[index];
        let is_separator = token.line_break
            || matches!(
                token.kind,
                TokenKind::Semicolon
                    | TokenKind::And
                    | TokenKind::Or
                    | TokenKind::Background
                    | TokenKind::Pipe
                    | TokenKind::PipeErr
            );
        if is_separator {
            command_start = true;
            index += 1;
            continue;
        }
        if token.kind == TokenKind::Keyword {
            let closes = match token.value.as_str() {
                "}" => Some("}"),
                ")" => Some(")"),
                "fi" => Some("fi"),
                "done" => Some("done"),
                "esac" => Some("esac"),
                "]]" => Some("]]"),
                _ => None,
            };
            let opens = match token.value.as_str() {
                "{" => Some("}"),
                "(" => Some(")"),
                "if" => Some("fi"),
                "while" | "until" | "for" | "select" => Some("done"),
                "case" => Some("esac"),
                "[[" => Some("]]"),
                _ => None,
            };
            if let Some(closer) = closes {
                if compound.last() == Some(&closer) {
                    compound.pop();
                }
            } else if let Some(closer) = opens {
                if !token.value.starts_with('{') || token.value.trim() == "{" {
                    compound.push(closer);
                }
            }
        }
        if command_start && compound.is_empty() {
            if token.kind == TokenKind::Word && token.value == "shopt" {
                if let Some(enabled) = shopt_extglob_change(&tokens[index + 1..]) {
                    result = if enabled {
                        ExtglobFlip::Enable
                    } else {
                        ExtglobFlip::Disable
                    };
                }
            } else if token.kind == TokenKind::Word
                && token.value == "set"
                && tokens[index + 1..]
                    .iter()
                    .take_while(|next| next.kind == TokenKind::Word)
                    .any(|next| next.value == "-n")
            {
                result = ExtglobFlip::ExecutionOff;
            }
        }
        command_start = false;
        index += 1;
    }
    result
}

/// `shopt` argument scan: does this command turn `extglob` on or off?
/// Mirrors the argument walk of GNU `shopt_builtin`
/// (builtins/shopt.def:292-340) and `toggle_shopts` (shopt.def:469-485):
/// internal_getopt consumes the `-p/-s/-u/-o/-q` flags, then EVERY
/// remaining word is an option NAME — each recognized name is set or unset,
/// and an unrecognized name only fails that one entry (shopt_error,
/// shopt.def:472-476) while the walk continues. So `shopt -s nullglob
/// extglob` DOES turn extglob on for later parses (shopt.def:640 propagates
/// extglob_flag to the parser's extended_glob; read_token_word then accepts
/// `@(` at parse.y:5464-5466) — the printf.tests line-358 form. Two GNU
/// error paths set nothing and must report no flip: `-s` and `-u` together
/// ("cannot set and unset shell options simultaneously", shopt.def:327-330)
/// and an unknown flag letter (builtin_usage, shopt.def:317-318). A `-o`
/// invocation routes extglob through set_shopt_o_options, where it is not
/// a -o option name and is never set (shopt.def:337-341) — also no flip.
fn shopt_extglob_change(args: &[Token]) -> Option<bool> {
    // The single mode GNU collects from the flags (-s/-u; both = error).
    let mut mode = None;
    // `shopt -o(-s|-u) ...` sets only -o option names, never extglob.
    let mut o_names_only = false;
    let mut flags_ended = false;
    for token in args {
        if token.kind != TokenKind::Word {
            // A redirection (`shopt -s extglob 2>/dev/null`) is not part of
            // the builtin's WORD_LIST (GNU loptend skips it), so it only
            // ENDS the scan here — an `extglob' name already seen still
            // counts.
            break;
        }
        if !flags_ended && token.value.starts_with('-') && token.value != "-" {
            if token.value == "--" {
                flags_ended = true;
                continue;
            }
            for flag in token.value[1..].chars() {
                match flag {
                    's' => {
                        if mode == Some(false) {
                            // -s and -u together: GNU fails the whole builtin.
                            return None;
                        }
                        mode = Some(true);
                    }
                    'u' => {
                        if mode == Some(true) {
                            return None;
                        }
                        mode = Some(false);
                    }
                    'o' => o_names_only = true,
                    'p' | 'q' => {}
                    // Unknown flag letter: GNU prints usage and sets nothing.
                    _ => return None,
                }
            }
            continue;
        }
        match token.value.as_str() {
            "extglob" => return if o_names_only { None } else { mode },
            // Any other word is one more option NAME for the same mode;
            // GNU continues past names it does not recognize.
            _ => continue,
        }
    }
    None
}

/// One checkpoint over an accumulating logical line: byte offset + the
/// prefix tokens lexed before it + the between-token lexer state at it.
type BoundaryCheckpoint = (usize, Vec<Token>, LexerBoundaryState);

/// The pass result the feeder consumes: token list, the end-of-pass
/// between-token checkpoint (when the pass ended between tokens), the
/// bare-`{` opener snapshot (rubash#281, when the pass emitted one at a
/// clean boundary), and whether the list came from a TAIL resume (the
/// caller folds only the token delta in that case; an opener resume or a
/// full pass rewrites the list from the fold point, so the summary refolds
/// from the line-start snapshot).
type TokenizePass = (
    Vec<Token>,
    Option<LexerBoundaryState>,
    Option<(usize, LexerBoundaryState)>,
    bool,
);

/// GNU parse.y:3286 `time_command_acceptable()`, consulted from
/// `CHECK_FOR_RESERVED_WORD` (parse.y:3179) at the moment the `time`
/// token is read: when POSIX mode is in effect for the reader unit
/// being read AND the next token in the current input line begins with
/// `-`, `time` is not returned as the TIME reserved word (POSIX interp
/// 267). The decision belongs to read time, under the mode the unit
/// STARTED under — a `set -o posix` executed later in the same unit
/// cannot reach back into it (rubash#1520). Freeze it into the token
/// stream here, in the feeder's two pass engines (the sole producers
/// of command token streams): under a POSIX pass, a keyword `time`
/// directly followed by a dash word is reclassified as a plain word,
/// which every downstream consumer already honours — the parser's
/// `is_keyword` folds stay closed and the recorded `word_kinds[0]`
/// tells the executor the head was an ordinary command name. The
/// rubash#1218 execution-time recheck consulted the LIVE mode and so
/// let a same-unit `set` leak into the decision.
fn freeze_posix_time_dash_tokens(tokens: &mut [Token], posix: bool) {
    if !posix {
        return;
    }
    for index in 0..tokens.len() {
        let is_time_keyword =
            tokens[index].kind == TokenKind::Keyword && tokens[index].value == "time";
        if !is_time_keyword {
            continue;
        }
        // GNU's peek is character-level over the raw input line: skip
        // blanks, then look at the next character. The next token's raw
        // spelling is exactly that character run — a quoted or escaped
        // dash (`'-p'`, `\-p`) does NOT trigger the rule, an unquoted
        // one does, however short (`time -` included).
        let dash_follows = tokens
            .get(index + 1)
            .is_some_and(|next| next.kind == TokenKind::Word && next.raw.starts_with('-'));
        if dash_follows {
            tokens[index].kind = TokenKind::Word;
        }
    }
}

fn tokenize_plain(
    input: &str,
    posix: bool,
    parse_state: &mut LexerParseState,
    brace_cache: &mut BraceScanCache,
    join_columns: &[usize],
) -> TokenizePass {
    let mut lexer = Lexer::new_with_cache(input, posix, brace_cache);
    lexer.set_join_columns(join_columns);
    lexer.extended_glob = parse_extended_glob();
    // parse.y keeps a single parser_state for the whole input — resume the
    // PST_CASEPAT / last_read_token state left by the previous logical line.
    lexer.restore_parse_state(parse_state.clone());
    let mut tokens = Vec::new();
    for token in &mut lexer {
        if token.kind == TokenKind::Eof {
            break;
        }
        tokens.push(token);
    }
    freeze_posix_time_dash_tokens(&mut tokens, posix);
    *parse_state = lexer.take_parse_state();
    let boundary = lexer.boundary_state();
    let opener = lexer
        .opener_snapshot
        .take()
        .map(|snapshot| (snapshot.brace_offset, snapshot.state));
    (tokens, boundary, opener, false)
}

/// Run the lexer from `offset` with `state`, extending `tokens` (the
/// checkpointed prefix the full pass would have lexed before `offset`).
/// Shared by the boundary resume and the opener resume: both are the same
/// deterministic-scanner argument (see `tokenize_with_boundary`'s docs).
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
fn tokenize_resume_from(
    mut tokens: Vec<Token>,
    input: &str,
    posix: bool,
    brace_cache: &mut BraceScanCache,
    offset: usize,
    state: &LexerBoundaryState,
    parse_state: &mut LexerParseState,
    join_columns: &[usize],
    // True for the BOUNDARY tail resume (the list strictly extends the
    // checkpointed prefix, so the caller folds only the token delta into
    // the keyword-stack summary); false for the OPENER resume (the list is
    // rewritten from the fold point, so the caller refolds the summary
    // from the line-start snapshot — the list is byte-identical to a full
    // pass either way).
    tail_resume: bool,
) -> TokenizePass {
    let mut lexer = Lexer::new_resumed_at(input, posix, brace_cache, offset, state);
    lexer.set_join_columns(join_columns);
    lexer.extended_glob = parse_extended_glob();
    for token in &mut lexer {
        if token.kind == TokenKind::Eof {
            break;
        }
        tokens.push(token);
    }
    // The checkpointed prefix came from an earlier pass over this same
    // logical line under this same mode (a mode flip invalidates the
    // checkpoints), so re-applying the freeze is idempotent; it also
    // covers a `time` / dash pair straddling the resume offset.
    freeze_posix_time_dash_tokens(&mut tokens, posix);
    *parse_state = lexer.take_parse_state();
    let boundary = lexer.boundary_state();
    let opener = lexer
        .opener_snapshot
        .take()
        .map(|snapshot| (snapshot.brace_offset, snapshot.state));
    (tokens, boundary, opener, tail_resume)
}

/// rubash#281 complete-command-boundary resume: when a checkpoint from the
/// previous pass over this logical line is valid (append-only growth, see
/// the `boundary` declaration), continue lexing from the checkpoint offset
/// with the captured between-token state instead of re-lexing the whole
/// accumulated buffer. The produced token list and the final
/// `LexerParseState` are identical to a full `tokenize_plain` pass by
/// construction: the checkpointed prefix tokens ARE the full pass's prefix
/// results, and the lexer is a deterministic scanner over
/// (position, state, remaining text) — GNU's own read_token model
/// (parse.y:3557).
///
/// `resume_allowed` carries the one whole-class safety gate the caller
/// owns: the appended physical line must contain no `}` byte. A `{` group
/// still open in the prefix is emitted as a bare `{` Keyword plus
/// individually-lexed body tokens (scanner.rs scan_token `{` arm), and it
/// FOLDS into one token in the exact pass where its `}` arrives — a fold
/// the resumed lexer cannot perform for a `{` that sits before the
/// checkpoint offset (it never re-visits the opener). Every fold
/// completion needs a `}` byte in the appended text, so refusing to
/// resume when the line carries one restores full re-lexing exactly on
/// the fold passes (once per group close); false positives (`}` inside a
/// comment or string) only cost the full pass.
///
/// rubash#281 opener-state resume: on a pass the boundary checkpoint
/// cannot serve (every fold pass, and any pass whose boundary was dropped
/// by a non-append mutation while the group stayed open), the OPENER
/// checkpoint taken at the bare `{` emission serves instead: the stored
/// prefix tokens plus a lex from the opener offset with the pre-`{` state
/// reproduce the full pass byte for byte by the same deterministic-scanner
/// argument — including the fold itself, which the re-visited `{` arm now
/// completes over the group's whole (appended-to) text. Only the cost
/// class changes: the re-lex starts at the opener instead of byte 0, so a
/// group's fold pass pays the group's own text once instead of every byte
/// accumulated before it.
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
fn tokenize_with_boundary(
    checkpoint: Option<BoundaryCheckpoint>,
    opener: Option<BoundaryCheckpoint>,
    resume_allowed: bool,
    input: &str,
    posix: bool,
    parse_state: &mut LexerParseState,
    brace_cache: &mut BraceScanCache,
    join_columns: &[usize],
) -> TokenizePass {
    if resume_allowed {
        if let Some((offset, tokens, state)) = checkpoint {
            if offset <= input.len() {
                return tokenize_resume_from(
                    tokens,
                    input,
                    posix,
                    brace_cache,
                    offset,
                    &state,
                    parse_state,
                    join_columns,
                    true,
                );
            }
        }
    }
    // Fold pass (resume refused), a pass whose boundary checkpoint was
    // dropped by a non-append mutation, or an out-of-range offset: the
    // opener checkpoint still serves when it exists (see the docs above).
    if let Some((offset, tokens, state)) = opener {
        if offset <= input.len() {
            return tokenize_resume_from(
                tokens,
                input,
                posix,
                brace_cache,
                offset,
                &state,
                parse_state,
                join_columns,
                false,
            );
        }
    }
    if resume_allowed {
        // resume was allowed but no checkpoint existed: full re-lex under
        // the ALLOWED stat (tail = whole input).
        return tokenize_plain(input, posix, parse_state, brace_cache, join_columns);
    }
    tokenize_plain(input, posix, parse_state, brace_cache, join_columns)
}

/// Detect top-level `set -o posix` / `set +o posix` commands in a tokenized
/// logical line, returning the POSIX mode that should apply to later lines.
/// rubash#1955: resumable state of the `set -o posix` flip scan over one
/// accumulating logical line's token list. The scan is a left-to-right
/// fold whose only non-local step is the argument probe after a
/// command-start `set` word; that probe is decisive unless it runs off
/// the end of the list (an argument list cut by the pass boundary), in
/// which case `pending_set` parks the `set` word's index and the next
/// pass re-probes from there before folding the appended delta. The
/// running `result` therefore equals the from-scratch scan's answer over
/// the tokens folded so far, on every pass.
#[derive(Clone)]
pub(super) struct LinePosixScan {
    result: Option<bool>,
    command_start: bool,
    pending_set: Option<usize>,
    upto: usize,
}

impl LinePosixScan {
    fn new() -> Self {
        LinePosixScan {
            result: None,
            command_start: true,
            pending_set: None,
            upto: 0,
        }
    }

    fn reset(&mut self) {
        *self = LinePosixScan::new();
    }
}

fn line_posix_mode_change(
    scan: &mut LinePosixScan,
    tokens: &[Token],
    tail_resumed: bool,
) -> Option<bool> {
    if !tail_resumed || scan.upto > tokens.len() {
        scan.reset();
    }
    // A parked `set` word is re-probed first: it sits at a command start,
    // and the tokens after it up to the old watermark were all Words (the
    // probe consumed them), so re-entering the fold at its index with
    // `command_start` set replays the from-scratch scan exactly.
    let mut index = match scan.pending_set {
        Some(set_index) => {
            scan.command_start = true;
            set_index
        }
        None => scan.upto,
    };
    while index < tokens.len() {
        let token = &tokens[index];
        let is_separator = token.line_break
            || matches!(
                token.kind,
                TokenKind::Semicolon
                    | TokenKind::And
                    | TokenKind::Or
                    | TokenKind::Background
                    | TokenKind::Pipe
                    | TokenKind::PipeErr
            );
        if is_separator {
            scan.command_start = true;
            index += 1;
            continue;
        }
        if scan.command_start && token.kind == TokenKind::Word && token.value == "set" {
            match set_command_posix_probe(&tokens[index + 1..]) {
                SetPosixProbe::Flip(enabled) => scan.result = Some(enabled),
                SetPosixProbe::Decided => {}
                SetPosixProbe::Undecided => {
                    scan.pending_set = Some(index);
                    scan.command_start = false;
                    scan.upto = tokens.len();
                    return scan.result;
                }
            }
        }
        scan.command_start = false;
        index += 1;
    }
    scan.pending_set = None;
    scan.upto = tokens.len();
    scan.result
}

/// The `set` argument probe, classified. `Decided` covers every outcome
/// the pre-#1955 `set_command_posix_change` reached without exhausting
/// the token slice (including "no flip"); `Undecided` is exactly the
/// exhaustion outcomes — all-Word arguments with no verdict, or a
/// trailing `-o`/`+o` whose option name has not been lexed yet — where
/// appended tokens can still change the answer.
enum SetPosixProbe {
    Flip(bool),
    Decided,
    Undecided,
}

fn set_command_posix_probe(tokens: &[Token]) -> SetPosixProbe {
    let mut index = 0usize;
    while index < tokens.len() {
        let token = &tokens[index];
        if token.kind != TokenKind::Word {
            return SetPosixProbe::Decided;
        }
        let value = token.value.as_str();
        if value == "--" {
            return SetPosixProbe::Decided;
        }
        if value == "-o" || value == "+o" {
            let Some(next) = tokens.get(index + 1) else {
                return SetPosixProbe::Undecided;
            };
            if next.kind == TokenKind::Word && next.value == "posix" {
                return SetPosixProbe::Flip(value == "-o");
            }
            return SetPosixProbe::Decided;
        }
        if value.starts_with('-') || value.starts_with('+') {
            index += 1;
            continue;
        }
        return SetPosixProbe::Decided;
    }
    SetPosixProbe::Undecided
}
