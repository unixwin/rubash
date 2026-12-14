//! Lexer Module - Bash Tokenizer
//!
//! Transforms raw input strings into tokens for the parser.

mod alias_stream;
pub(crate) mod ansi;
mod brace_scan;
mod brace_scan_cache;
pub(crate) mod classification;
mod continuation;
pub(crate) mod dolbrace;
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
/// merging the RHS fragments (conditional_command.rs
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

/// One here-document whose body lines have not all arrived yet: the parked
/// remainder of the original pipeline's body-pull loop.
#[derive(Clone)]
struct AwaitingHeredocBody {
    delimiter: HereDocDelimiter,
    body: String,
    continued_body_line: String,
    gather_line: usize,
}

/// rubash#281 companion for the append-only group readers: the ENTIRE
/// pipeline state of the batch tokenizer (`tokenize_with_heredocs`),
/// parked between physical lines so a reader that grows its input one line
/// at a time (the `.` source group driver, `read_next_source_group`)
/// ADVANCES the scan instead of restarting it. GNU reads its input once,
/// token by token (parse.y:3557 read_token); the original loop is this
/// tokenizer's substitute for that streaming model, and re-running it from
/// byte zero after every appended line is the O(group^2) amplifier behind
/// `. ./benchmarks/corpus/nvm.sh` taking minutes (300 lines consumed in
/// 30 s, 98.5% of it inside `tokenize`, measured 2026-09-28). Pausing the
/// SAME loop at line boundaries reproduces its decisions exactly: every
/// carried local (brace cache, boundary checkpoint, quote cache, comsub
/// heredoc headers, lexer parse state) is the state the loop itself keeps
/// across its own line iterations.
///
/// The feeder additionally maintains the `stdin_source_needs_more_posix`
/// token-summary (keyword stack + trailing connector) incrementally: the
/// fresh function re-tokenizes the WHOLE accumulated text per line and
/// folds; the feeder folds each pass's delta. Resumed passes extend the
/// previous token list (r#281 equivalence), full re-lexes restore the
/// snapshot taken at the open logical line's start, and the pass-skipping
/// paths (unclosed quotes / command substitution / compound assignment /
/// the #155 inert-line fast path) cannot change the summary's answer
/// while they are taken: each leaves the cheap text-level checks of
/// `stdin_source_needs_more_posix` TRUE (unclosed quotes / comsub / a
/// close-char construct in the accumulated text) or the keyword stack
/// non-empty (an unclosed `{` group armed the fast path), so the driver's
/// overall completeness answer matches the fresh scan's byte for byte.
/// rubash#292 plan B: the join gate's command-substitution residual
/// checkpoint — where the resumable scan (`comsub_residuals_advance`)
/// continues in `GroupScanFeeder::comsub_chars`, and the scan state at
/// that offset. `resume` only ever advances past a prefix whose forward
/// decisions (unit skips, heredoc terminators, `esac)` lookaheads) the
/// current buffer decided conclusively; an undecided position parks here
/// and is re-derived line by line, exactly reproducing what a full scan
/// of each longer buffer would decide (same soundness discipline as
/// `BraceScanCache`, rubash#241: append-only validity, hard invalidation
/// at every non-append mutation of the logical line).
#[derive(Clone)]
struct ComsubScanCheckpoint {
    resume: usize,
    snapshot: ComsubResidualState,
}

impl ComsubScanCheckpoint {
    fn initial() -> Self {
        Self {
            resume: 0,
            snapshot: ComsubResidualState::default(),
        }
    }
}

/// rubash#292 plan-B shape (perf8): the join gate's unclosed-quote scan
/// checkpoint over the same `comsub_chars` mirror the comsub residual scan
/// uses — `resume` only ever advances past a prefix whose forward decisions
/// (`${` span scans, `$(`/backtick unit skips, `esac)` lookaheads) the
/// current buffer decided conclusively; an undecided position parks here
/// and is re-derived line by line, exactly reproducing what a full scan of
/// each longer buffer would decide. Replaces the old
/// `unclosed_quotes_cache` boolean + `line_is_quote_inert` admission
/// (answer-level caching) with the exact per-prefix state carry.
#[derive(Clone)]
struct QuoteScanCheckpoint {
    resume: usize,
    snapshot: QuotesResidualState,
}

impl QuoteScanCheckpoint {
    fn initial() -> Self {
        Self {
            resume: 0,
            snapshot: QuotesResidualState::default(),
        }
    }
}

/// rubash#292 plan-B shape (perf8): the join gate's compound-assignment
/// scan checkpoint over the same mirror (parks + `forced_closed` early
/// terminals; see `CompoundResidualState`).
#[derive(Clone)]
struct CompoundScanCheckpoint {
    resume: usize,
    snapshot: CompoundResidualState,
}

impl CompoundScanCheckpoint {
    fn initial() -> Self {
        Self {
            resume: 0,
            snapshot: CompoundResidualState::default(),
        }
    }
}

/// perf15: the join gate's parameter-expansion scan checkpoint over the
/// same `comsub_chars` mirror — `resume` only ever advances past a prefix
/// whose forward decisions (quote/comment state transitions, `${` body
/// skips) the current buffer decided conclusively; the single undecided
/// position (a `${` whose body scan failed) parks and is re-derived line
/// by line, exactly reproducing what a full scan of each longer buffer
/// would decide (same soundness discipline as the quotes/compound
/// checkpoints above).
#[derive(Clone)]
struct ParamScanCheckpoint {
    resume: usize,
    snapshot: brace_scan::ParamScanState,
}

impl ParamScanCheckpoint {
    fn initial() -> Self {
        Self {
            resume: 0,
            snapshot: brace_scan::ParamScanState::default(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct GroupScanFeeder {
    input_origin: InputOrigin,
    in_comsub: bool,
    output: Vec<Token>,
    position: usize,
    line_number: usize,
    logical_start_line: usize,
    logical_line: String,
    continued_line: bool,
    last_line_counted: bool,
    noncounting_logical_offsets: Vec<usize>,
    /// Byte offsets in `logical_line` where a `\`-newline continuation
    /// joined two physical lines without a newline separator (the backslash
    /// popped and the next line appended directly). Token positions must
    /// map back to PHYSICAL lines — GNU parse.y read_token_word elides the
    /// `\`+newline but still increments line_number (rubash#411), so a
    /// command starting after the join reports the later physical line,
    /// not the logical line's start.
    continuation_join_columns: Vec<usize>,
    parse_posix: bool,
    /// rubash#1544: a `set -o/+o posix` flip detected while a
    /// complete_command is still open, parked until the unit closes.
    /// GNU's reader parses one complete_command in full before executing
    /// any of it (parse.y read_command; evalstring.c parse_and_execute
    /// cadence), so a `set` inside the unit cannot change the mode the
    /// REST of the unit is read under — the mode flips only for the NEXT
    /// unit, once this one has been read (and, in the live reader,
    /// executed). The batch feeder lexes physical lines ahead of
    /// execution, so the detected flip is parked here instead of applied
    /// mid-unit; `apply_deferred_posix_at_unit_boundary` lands it at the
    /// first commit that leaves no unit open.
    deferred_posix: Option<bool>,
    /// rubash#3205: a `shopt -s/-u extglob` flip detected while a
    /// complete_command is still open, parked until the unit closes —
    /// the extglob twin of `deferred_posix` above. GNU reads the
    /// whole unit under the `extended_glob` value in effect when the
    /// unit STARTED (parse.y:5466 read_token_word consults the flag
    /// per token at read time, and nothing executes while a unit is
    /// being read), so the parked flip lands only at the unit
    /// boundary (`apply_deferred_extglob_at_unit_boundary`). Before
    /// this, the per-line simulation applied the flip the moment its
    /// line was pushed, so a still-open unit's later lines were
    /// lexed under the flipped gate.
    deferred_extglob: Option<bool>,
    /// rubash#1544: this feeder tokenizes ONE compound body that the
    /// parser extracted from a folded token. The whole body was read
    /// (in GNU) as part of the enclosing complete_command, under the
    /// mode stamped on that token (`Token::posix_gate`), so a `set`
    /// inside the body must never land at all within this call — the
    /// parked flip is dropped at `finish()`. Only the parser's
    /// folded-body re-lexes set this; top-level batches and the group
    /// driver leave it false (their flips land at unit boundaries).
    posix_locked: bool,
    extglob_flips_allowed: bool,
    comsub_heredocs: Vec<ComsubHeredocHeader>,
    header_scan_from: usize,
    /// Char mirror of `logical_line` (rubash#292 plan B): the join gate's
    /// command-substitution residual scan runs over this persistent
    /// materialization instead of re-collecting `logical_line.chars()` per
    /// physical line. Extended in lockstep with the append below; rebuilt
    /// from `logical_line` at every non-append mutation (see
    /// `rebuild_comsub_mirror`).
    comsub_chars: Vec<char>,
    /// The residual scan's checkpoint over `comsub_chars` (rubash#292 plan
    /// B): `None` means the next gate call full-scans from char 0. GNU
    /// parse.y:3557 read_token streams token by token and never re-scans
    /// consumed text; this checkpoint is the residual scan's stand-in for
    /// that model — the scan advances over each newly appended line, and
    /// only the still-open construct (a `$(` whose atomic skip has not
    /// decided on the text read so far, or a pending heredoc) is re-derived
    /// per line via the park the advance returns.
    comsub_checkpoint: Option<ComsubScanCheckpoint>,
    /// The unclosed-quote scan's checkpoint over `comsub_chars` (perf8,
    /// rubash#292 plan-B shape): same streaming model for
    /// `quotes_residuals_advance` — per line the scan advances over the
    /// appended tail, and only a still-undecided `${`/`$(`/backtick skip is
    /// re-derived via its park. `None` means full-scan from char 0 (the
    /// mirror was rebuilt after a non-append mutation). This replaces the
    /// pre-perf8 `unclosed_quotes_cache: Option<bool>` +
    /// `line_is_quote_inert` answer cache.
    quotes_checkpoint: Option<QuoteScanCheckpoint>,
    /// The compound-assignment scan's checkpoint over `comsub_chars`
    /// (perf8, rubash#292 plan-B shape): same model for
    /// `compound_residuals_advance`. Before perf8 this gate had no cache at
    /// all — every physical line re-collected and re-scanned the whole
    /// accumulated logical line (nvm.sh: 5749 calls / 4.2 M chars for
    /// `-n`, 15 984 calls / 12.5 M chars for load).
    compound_checkpoint: Option<CompoundScanCheckpoint>,
    lexer_parse_state: LexerParseState,
    brace_cache: BraceScanCache,
    brace_join_active: bool,
    /// rubash#281/perf4 re-land: cached FALSE answer of
    /// `has_unclosed_parameter_expansion` over `logical_line`. The scan's
    /// only `true` exit is a `${` whose body scan failed, so a cached false
    /// plus a `$`-free appended line keeps it false (every arm that can
    /// newly open a `${` requires a literal `$`). Same invalidation set the
    /// residual checkpoints use (perf8): every non-append mutation of
    /// `logical_line` drops it.
    param_open_cache: Option<bool>,
    /// rubash#1955: resumable state of the per-pass `set -o posix` flip
    /// scan (see `line_posix_mode_change`). The scan's answer over an
    /// append-only token list is a running fold: a tail-resumed pass only
    /// has to scan the appended delta (plus re-probe a `set` word whose
    /// argument list was cut off by the previous pass's end). Before this,
    /// every appended line re-scanned the whole accumulated token list —
    /// Θ(tokens) per physical line, Θ(tokens²) per group (defs-wrap-8000
    /// `-n`: 160M token visits). GNU anchor: parse.y:3557 read_token
    /// streams the input once; no per-line whole-list rescan exists there.
    posix_scan: LinePosixScan,
    /// rubash#1955: heredoc-presence watermark over the same append-only
    /// token list. `heredoc_prefix_present` is the `windows(2)` answer
    /// over the first `heredoc_scan_upto` tokens; a tail-resumed pass only
    /// re-checks the straddling pair and the delta pairs. The join
    /// decision needs presence only — the delimiter structs themselves
    /// are still computed by a full `heredoc_delimiters` call, once, on
    /// the commit path (their operator contexts read the final source
    /// text, so caching them across passes could go stale).
    heredoc_scan_upto: usize,
    heredoc_prefix_present: bool,
    /// rubash#1955: byte column of the last bare `{` Keyword token the
    /// summary fold has seen in the CURRENT token list, maintained by
    /// `fold_pass_tokens` (delta-only on tail-resumed passes, rebuilt on
    /// any pass that refolds from the line-start snapshot — the same
    /// passes that rewrite the list). When the join branch stores the
    /// boundary checkpoint, this value is copied into
    /// `innermost_brace_column`: it is exactly the `rposition` answer the
    /// resume gate used to recompute over the whole checkpoint token
    /// list on every `}`-bearing appended line.
    fold_brace_column: Option<usize>,
    /// The `fold_brace_column` snapshot belonging to the token list held
    /// by the CURRENT `boundary` checkpoint; read by the resume gate.
    /// Only written where `boundary` is stored, and only read when a
    /// boundary checkpoint was actually taken, so it can never describe
    /// a different list than the checkpoint's.
    innermost_brace_column: Option<usize>,
    /// The parameter-expansion scan's checkpoint over `comsub_chars`
    /// (perf15, rubash#292 plan-B shape): `param_residuals_advance` follows
    /// the same streaming model as the quotes/compound checkpoints — per
    /// line the scan advances over the appended tail from its snapshot, and
    /// only a still-undecided `${` body (the park) is re-derived. Before
    /// perf15 the gate re-collected the WHOLE accumulated logical line into
    /// a fresh `Vec<char>` and re-scanned it on every `$`-bearing appended
    /// line (nvm.sh `-n`: the one giant logical line re-scanned ~419 MB).
    param_checkpoint: Option<ParamScanCheckpoint>,
    boundary: Option<BoundaryCheckpoint>,
    /// rubash#281 opener-state checkpoint over this open logical line: the
    /// bare `{` group opener's byte offset, the prefix tokens lexed before
    /// it, and the between-token lexer state as of before its emission.
    /// Serves the fold pass (and any pass the boundary checkpoint cannot):
    /// resuming from the opener reproduces the full re-lex byte for byte
    /// while paying only the group's own text. Same invalidation discipline
    /// as `boundary`: every non-append mutation of `logical_line` drops it,
    /// as do posix/extglob gate flips; the line commit clears it.
    opener: Option<BoundaryCheckpoint>,
    awaiting_bodies: Vec<AwaitingHeredocBody>,
    /// keyword-stack summary of `stdin_source_needs_more_posix` over the
    /// tokens emitted so far (committed lines + the open line's last pass).
    keyword_stack: Vec<&'static str>,
    last_significant: Option<TokenKind>,
    /// Tokens of the current open logical line already folded, and the
    /// (stack, last) state at that line's start for full-re-lex refolds.
    open_folded: usize,
    open_snapshot: (Vec<&'static str>, Option<TokenKind>, bool),
    /// Set when the original loop would `break` out of line processing
    /// (heredoc overflow): later pushes are inert, like the loop exit.
    overflowed: bool,
    /// niubash#482: a `)` token that is neither a `(` group close nor a
    /// case-pattern close reached the stream while a compound/group opener
    /// was still unresolved — GNU's reader reports `syntax error near
    /// unexpected token `)'' and abandons the whole group right there
    /// (parse.y yyerror + jump to top level), so the gather must stop
    /// instead of waiting for the opener forever (the PS2 wedge).
    stray_close: bool,
    /// Set when this feeder's per-line shopt simulation detected an
    /// EFFECTIVE extglob toggle in the text (a flip whose value
    /// differs from the gate the unit started under; the flip itself
    /// is parked in `deferred_extglob` and lands at the unit
    /// boundary, rubash#3205). Consumers that want to reuse the
    /// feeder's tokens in place of a fresh whole-text re-lex must
    /// refuse when this is set: the group then takes the caller's
    /// re-lex path, which the caller pins to the group-entry gate
    /// (script_driver's `entry_extended_glob`), so the two paths
    /// agree by construction instead of depending on the streaming
    /// feed and the re-lex replaying the flips identically.
    extglob_toggled: bool,
    /// perf21 feeder/gather battery fusion: this feeder instance is one
    /// gather group's whole life, so "the group text is append-only and
    /// identical to the caller's pending mirror" is one sticky flag. Any
    /// non-append mutation of `logical_line` (backslash-continuation pop,
    /// IFS_GLUE insert, comsub-heredoc rotation) or any heredoc-body line
    /// (consumed out of the mirror) drops it, and the gather's
    /// `GroupTextScans` battery must then keep advancing its own
    /// quotes/comsub machines over the pending mirror.
    group_clean: bool,
    /// perf21: the join gates' answers from the most recent evaluation —
    /// `advance_comsub_scan`'s open answer (including the IFS_GLUE re-scan
    /// arm) and whether that advance parked, and `advance_quotes_scan`'s
    /// open answer. The rubash#155 inert-line fast path returns before the
    /// gates run; its admission proves the line cannot flip either gate,
    /// so the stale values stay true there.
    gate_comsub_open: bool,
    gate_comsub_parked: bool,
    gate_quotes_open: bool,
    gate_quotes_parked: bool,
    /// rubash#463/#564: the most recent push ended inside an open process-
    /// substitution body — word-attached (`word<(`) or operator-position
    /// (`cat <(`) — so the procsub join held the logical line open.
    /// `token_level_needs_more` reports this so the incremental group
    /// reader (script/`-c` execution) keeps appending physical lines even
    /// though the keyword stack and trailing-connector summary see nothing
    /// pending; it clears when a logical line commits.
    procsub_word_join_open: bool,
}

impl GroupScanFeeder {
    pub(crate) fn new(initial_posix: bool) -> Self {
        Self::with_origin(initial_posix, InputOrigin::Direct, 1, false)
    }

    fn with_origin(
        initial_posix: bool,
        input_origin: InputOrigin,
        start_line: usize,
        in_comsub: bool,
    ) -> Self {
        Self::with_origin_locked(initial_posix, input_origin, start_line, in_comsub, false)
    }

    fn with_origin_locked(
        initial_posix: bool,
        input_origin: InputOrigin,
        start_line: usize,
        in_comsub: bool,
        posix_locked: bool,
    ) -> Self {
        let open_snapshot = (Vec::new(), None, false);
        Self {
            input_origin,
            in_comsub,
            output: Vec::new(),
            position: 0,
            line_number: start_line,
            logical_start_line: start_line,
            logical_line: String::new(),
            continued_line: false,
            last_line_counted: true,
            noncounting_logical_offsets: Vec::new(),
            continuation_join_columns: Vec::new(),
            parse_posix: initial_posix,
            deferred_posix: None,
            deferred_extglob: None,
            posix_locked,
            extglob_flips_allowed: true,
            comsub_heredocs: Vec::new(),
            header_scan_from: 0,
            comsub_chars: Vec::new(),
            comsub_checkpoint: Some(ComsubScanCheckpoint::initial()),
            quotes_checkpoint: Some(QuoteScanCheckpoint::initial()),
            compound_checkpoint: Some(CompoundScanCheckpoint::initial()),
            lexer_parse_state: LexerParseState::default(),
            brace_cache: BraceScanCache::default(),
            brace_join_active: false,
            param_open_cache: None,
            posix_scan: LinePosixScan::new(),
            heredoc_scan_upto: 0,
            heredoc_prefix_present: false,
            fold_brace_column: None,
            innermost_brace_column: None,
            param_checkpoint: Some(ParamScanCheckpoint::initial()),
            boundary: None,
            opener: None,
            awaiting_bodies: Vec::new(),
            keyword_stack: Vec::new(),
            last_significant: None,
            open_folded: 0,
            open_snapshot,
            overflowed: false,
            stray_close: false,
            extglob_toggled: false,
            group_clean: true,
            gate_comsub_open: false,
            gate_comsub_parked: false,
            gate_quotes_open: false,
            gate_quotes_parked: false,
            procsub_word_join_open: false,
        }
    }

    /// The tokenize-derived half of `stdin_source_needs_more_posix` for the
    /// accumulated text: keyword stack non-empty, or the last significant
    /// token is a `&&`/`||`/`|`/`|&` connector. Here-doc bodies never
    /// update the last-significant summary in either implementation
    /// (fold_token here, the tail scan in token_walk_verdict): the body
    /// is drained into its redirection at the newline (parse.y:3120),
    /// not a grammar token, so a header line's trailing connector
    /// stays the summary's last token after the drain (rubash#3003).
    /// While bodies are still being awaited this arm reports no
    /// continuation on its own — the gather's own pending list (and,
    /// at real EOF, the batch walk's heredoc_pending stamp) carries
    /// that verdict.
    /// A stray `)` ends the group too (niubash#482): GNU abandons the
    /// whole submission on the token, so "no more needed" is the answer
    /// that hands the offending text to the parser's diagnostic.
    pub(crate) fn token_level_needs_more(&self) -> bool {
        if self.stray_close {
            return false;
        }
        // rubash#1573: a `[[` whose COND_END has not been read holds the
        // group open — the conditional is one command in GNU's reader
        // (parse.y:3654 PST_CONDCMD), so a newline inside it is a token
        // separator, not a command boundary. The scanner's own state
        // machine is the authority (it already implements the #1524/#1553
        // rule that a `]]' absorbed into a still-open `=~' RHS word is
        // word text, never COND_END): without this arm the stdin group
        // was submitted after the `[[` line and reported the EOF shape
        // instead of reading on into the conditional's next line.
        if LexerParseState::cond_command_open(&self.lexer_parse_state) {
            return true;
        }
        // rubash#463: an open word-attached procsub body holds the logical
        // line open (the keyword stack cannot see it — the body's tokens are
        // consumed by the word scanner of the still-unfinished word).
        if self.procsub_word_join_open {
            return true;
        }
        if !self.keyword_stack.is_empty() {
            return true;
        }
        self.awaiting_bodies.is_empty()
            && matches!(
                self.last_significant,
                Some(TokenKind::And)
                    | Some(TokenKind::Or)
                    | Some(TokenKind::Pipe)
                    | Some(TokenKind::PipeErr)
            )
    }

    /// Whether the folded stream has reached a read-time TERMINAL
    /// verdict: a stray `)` / foreign keyword closer / stray
    /// `;;`-family token (the niubash#482 family — see the
    /// `stray_close` field) that GNU's reader rejects on the spot
    /// (parse.y:6724 yyerror: report and reset, never read on).
    /// `token_level_needs_more` already answers false in that state,
    /// but the gather's verdict fusions OR this half with the
    /// text-level half, whose continuation verdict over the same
    /// text (an unclosed function body around the stray close:
    /// `f() {\n)`) would resurrect the dead group. The fusions
    /// therefore consult this channel FIRST — the terminal verdict
    /// overrides, exactly as in the batch composition
    /// (`stdin_source_needs_more_posix`'s `TokenWalkVerdict::
    /// Terminal`), keeping the parked and fresh paths in agreement
    /// (GAP-9 round 2, niubash#863).
    pub(crate) fn token_level_terminal(&self) -> bool {
        self.stray_close
    }

    /// Whether this feeder's line loop EFFECTIVELY toggled the process-global
    /// extglob parse gate (see the field docs). Token-reuse consumers must
    /// fall back to a fresh whole-text re-lex when this is `true`.
    pub(crate) fn extglob_toggled(&self) -> bool {
        self.extglob_toggled
    }

    /// Land a parked `set -o/+o posix` flip (rubash#1544) once the reader
    /// sits at a complete_command boundary: no keyword frame open, no
    /// heredoc body outstanding, and the completeness summary
    /// (`token_level_needs_more`) reporting no continuation. Called at
    /// the commit points — a logical line's acceptance in
    /// `push_main_line` and the last heredoc body's drain in
    /// `feed_awaiting_body`. While a unit is open the parked flip stays
    /// parked, so every pass of the unit lexes under the unit-start
    /// mode: GNU's read-then-execute cadence (parse.y read_command;
    /// evalstring.c parse_and_execute).
    fn apply_deferred_posix_at_unit_boundary(&mut self) {
        // rubash#1544: a locked (folded-body) feeder never lands the
        // flip — the body was read under its fold token's mode in full.
        if self.posix_locked {
            return;
        }
        if self.awaiting_bodies.is_empty() && !self.token_level_needs_more() {
            if let Some(updated) = self.deferred_posix.take() {
                self.parse_posix = updated;
            }
        }
    }

    /// Land a parked `shopt -s/-u extglob` flip (rubash#3205) at the
    /// same complete_command boundary as the posix twin above. The
    /// extglob gate is process-global, so a landing that changes it
    /// also drops the boundary / opener resume checkpoints: they
    /// embed tokenizations produced under the pre-flip gate (the
    /// same drop the pre-#3205 immediate application performed at
    /// detection time).
    fn apply_deferred_extglob_at_unit_boundary(&mut self) {
        if self.awaiting_bodies.is_empty() && !self.token_level_needs_more() {
            if let Some(updated) = self.deferred_extglob.take() {
                if updated != parse_extended_glob() {
                    set_parse_extended_glob(updated);
                    self.boundary = None;
                    self.opener = None;
                }
            }
        }
    }

    /// perf21 battery-fusion gate: the feeder's join gates (quotes +
    /// command substitution, over the append-only `comsub_chars` mirror of
    /// this group's text) prove BOTH of the gather battery's duplicate
    /// quote/substitution questions answered "closed" for the line just
    /// pushed, with no undecided unit parked. When the group text is also
    /// still the pending mirror's append-only twin (`group_clean`), the
    /// battery may skip advancing its own quotes/comsub/balanced machines
    /// over the appended tail: the mirror differs from pending only by the
    /// trailing line terminator, and the '\n' arms of both machines are
    /// inert from a closed, unparked state (they only reset
    /// `comment_start`), so the machines' answers and line-boundary states
    /// over pending equal the feeder's — `QuotesResidualState::default()`
    /// at every line end. GNU anchor: parse.y:3557 read_token streams the
    /// input once; the two parallel batteries are this port's substitute,
    /// and this gate removes their duplication on the provably-identical
    /// prefix.
    pub(crate) fn gates_prove_quotes_comsub_closed(&self) -> bool {
        self.group_clean
            && !self.gate_quotes_open
            && !self.gate_quotes_parked
            && !self.gate_comsub_open
            && !self.gate_comsub_parked
    }

    /// Fold one token into the keyword-stack / last-significant summary,
    /// exactly the loop `stdin_source_needs_more_posix` runs over the fresh
    /// token list. Only STRUCTURAL keywords fold (Token::structural_keyword):
    /// a keyword-spelled word in argument position (`echo if', the `if' in
    /// `command -vkb if && set -o posix' inside a case clause) is a plain
    /// word to GNU's reader (parse.y:3168 CHECK_FOR_RESERVED_WORD), so it
    /// must neither push a phantom frame nor make the clause's `;;' read
    /// as stray against that frame (rubash#1721, modernish bin/modernish).
    fn fold_token(&mut self, token: &Token) {
        // `=~` RHS fragments are word data (token.rs field doc), never
        // grammar tokens — a `)` inside `[[ x =~ (a|b) ]]` is pattern text.
        if token.kind == TokenKind::Word
            && token.raw == token.value
            && matches!(token.value.as_str(), ";;" | ";&" | ";;&")
        {
            if !matches!(self.keyword_stack.last(), Some(&"esac") | Some(&")")) {
                self.stray_close = true;
            }
        } else if token.structural_keyword() && !token.regexp_rhs_fragment {
            match token.value.as_str() {
                "case" => self.keyword_stack.push("esac"),
                "if" => self.keyword_stack.push("fi"),
                "for" | "select" | "while" | "until" => self.keyword_stack.push("done"),
                "{" => self.keyword_stack.push("}"),
                "(" => self.keyword_stack.push(")"),
                ")" => {
                    if self.keyword_stack.last() == Some(&")") {
                        self.keyword_stack.pop();
                    } else if !token.case_pattern_close {
                        // niubash#482: a `)` that closes nothing legal is
                        // GNU's `syntax error near unexpected token `)'' —
                        // more input cannot cure it, so the group ends here.
                        self.stray_close = true;
                    }
                }
                "esac" | "fi" | "done" | "}" => {
                    if self.keyword_stack.last().copied() == Some(token.value.as_str()) {
                        self.keyword_stack.pop();
                    } else if matches!(
                        self.keyword_stack.last(),
                        Some(&"fi") | Some(&"done") | Some(&"}")
                    ) {
                        // A foreign keyword closer under a keyword opener is
                        // the same GNU syntax error as the stray `)` —
                        // but under `(`/`case` frames (`done`/`fi` are legal
                        // arithmetic text and case-body words) it stays a
                        // word and must not end the gather (niubash#482).
                        self.stray_close = true;
                    }
                }
                _ => {}
            }
        }
        // A here-doc body never updates the summary: the reader drains
        // it straight into the pending redirection at the newline
        // (parse.y:3120 gather_here_documents, called from the grammar
        // actions at parse.y:1265-1266), so it is data, not a grammar
        // token. Letting it land here masked the header line's
        // trailing connector once the body drained — `cat <<EOF &&`
        // read as complete at its delimiter line and the parser died
        // on the dangling AND_AND (parse.y:1286) with `syntax error:
        // unexpected end of file` (rubash#3003). The batch twin
        // (token_walk_verdict's tail scan) skips body tokens the
        // same way, keeping the two verdicts in agreement.
        if !(token.kind == TokenKind::Semicolon && token.line_break)
            && token.kind != TokenKind::HereDocBody
        {
            self.last_significant = Some(token.kind.clone());
        }
    }

    fn fold_pass_tokens(&mut self, tokens: &[Token], resumed: bool) {
        if resumed {
            for token in &tokens[self.open_folded.min(tokens.len())..] {
                self.fold_token(token);
                // rubash#1955: keep the last-bare-`{` mirror current over
                // the delta; the prefix part was folded by earlier passes.
                if token.kind == TokenKind::Keyword && token.value == "{" {
                    self.fold_brace_column = Some(token.column);
                }
            }
        } else {
            // Restore (a COPY of) the open line's start snapshot: the same
            // snapshot must survive every future full re-lex of this still
            // open logical line — only emit_line_separator replaces it.
            let snapshot = self.open_snapshot.clone();
            self.keyword_stack = snapshot.0;
            self.last_significant = snapshot.1;
            self.stray_close = snapshot.2;
            // This pass rewrote the token list from the fold point, so the
            // last-bare-`{` mirror is rebuilt by the refold below.
            self.fold_brace_column = None;
            for token in tokens {
                self.fold_token(token);
                if token.kind == TokenKind::Keyword && token.value == "{" {
                    self.fold_brace_column = Some(token.column);
                }
            }
        }
        self.open_folded = tokens.len();
    }

    /// rubash#1955: heredoc presence over the pass's token list, answered
    /// incrementally. Presence is exactly "`windows(2)` holds a pair whose
    /// first token is `TokenKind::HereDoc`" — a pure function of adjacent
    /// token kinds, so over an append-only list the prefix answer survives
    /// and only the pair straddling the watermark plus the delta pairs
    /// are new. A pass that rewrote the list (not tail-resumed) or a
    /// watermark that no longer fits resets to a full scan — the same
    /// cost the old per-pass `heredoc_delimiters` call paid, now paid
    /// only on list-rewriting passes.
    fn heredoc_present_scan(&mut self, tokens: &[Token], tail_resumed: bool) -> bool {
        fn pair_present(pair: &[Token]) -> bool {
            pair[0].kind == TokenKind::HereDoc
        }
        if !tail_resumed || self.heredoc_scan_upto == 0 || self.heredoc_scan_upto > tokens.len() {
            self.heredoc_prefix_present = tokens.windows(2).any(pair_present);
        } else if tokens[self.heredoc_scan_upto - 1..]
            .windows(2)
            .any(pair_present)
        {
            self.heredoc_prefix_present = true;
        }
        self.heredoc_scan_upto = tokens.len();
        self.heredoc_prefix_present
    }

    /// GNU make_cmd.c:602-611: when the `)` closing the command
    /// substitution sits on the heredoc delimiter line (e.g. `EOF)`),
    /// the heredoc is "delimited by end-of-file" and a warning is
    /// issued. Splice the reader's IFS_GLUE record byte before the
    /// first `)` after the delimiter on the physical line just
    /// appended so the substitution's plan can detect the case. The
    /// search is scoped to that appended line: `rfind` on the whole
    /// logical line could land on the pushed-back `)` itself (delim
    /// `)`) or on a `)` from an earlier line. A mid-string rewrite
    /// invalidates every positional scan cache. Returns whether the
    /// buffer was rewritten.
    fn mark_comsub_heredoc_delimiter_paren(
        &mut self,
        line: &str,
        comparable: &str,
        delimiter: &str,
    ) -> bool {
        let line_start = self.logical_line.len() - line.len();
        let delim_end = line_start + (line.len() - comparable.len()) + delimiter.len();
        let Some(rel_pos) = self.logical_line[delim_end..].find(')') else {
            return false;
        };
        self.logical_line
            .insert(delim_end + rel_pos, crate::executor::markers::IFS_GLUE);
        // Mid-string rewrite: positional scan caches invalid.
        self.brace_cache.clear();
        self.param_open_cache = None;
        self.boundary = None;
        self.opener = None;
        self.posix_scan.reset();
        self.heredoc_scan_upto = 0;
        self.heredoc_prefix_present = false;
        self.rebuild_comsub_mirror();
        self.group_clean = false;
        true
    }

    /// Feed one physical line (its raw text without the '\n'). The caller
    /// passes the byte length of the whole accumulated input AFTER this line
    /// was appended: the original loop derives `line_had_terminator` from
    /// its running position against the input length, and the parked feeder
    /// must keep that arithmetic (a final `...\r` line without '\n' counts
    /// as terminated there).
    pub(crate) fn push_line(&mut self, raw_line: &str, total_input_len: usize) {
        self.push_line_counted(raw_line, total_input_len, true);
    }

    /// `counted` answers whether this physical line advances
    /// `line_number`. GNU bumps the counter only when yy_readline_get
    /// fetches a real input line (parse.y:2504); pushed alias text is
    /// consumed by shell_getc without the bump, so a line whose
    /// terminating newline arrived inside alias expansion passes
    /// counted=false (rubash#3605 run-nquote).
    pub(crate) fn push_line_counted(
        &mut self,
        raw_line: &str,
        total_input_len: usize,
        counted: bool,
    ) {
        let tokenize_depth = TOKENIZE_DEPTH.with(|depth| {
            let value = depth.get() + 1;
            depth.set(value);
            value
        });
        if !self.awaiting_bodies.is_empty() {
            self.feed_awaiting_body(raw_line, counted);
            TOKENIZE_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
            return;
        }
        self.push_main_line(raw_line, total_input_len, tokenize_depth, counted);
        TOKENIZE_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }

    /// The parked body-pull loop: one pushed line serves the front awaiting
    /// heredoc (the original pulls body lines one at a time from the same
    /// input stream, in delimiter order).
    fn feed_awaiting_body(&mut self, raw_line: &str, counted: bool) {
        // Body lines never enter the logical-line mirror, so the gather's
        // pending text is no longer the mirror's twin (perf21 battery fusion).
        self.group_clean = false;
        let body_line = if cfg!(windows) {
            raw_line.strip_suffix('\r').unwrap_or(raw_line).to_string()
        } else {
            raw_line.to_string()
        };
        self.position += body_line.len() + 1;
        if counted {
            self.line_number += 1;
        }
        let raw_line = body_line;
        let (found, found_with_warning) = {
            let awaiting = &mut self.awaiting_bodies[0];
            let mut comparable = if awaiting.delimiter.strip_tabs {
                raw_line.trim_start_matches('\t').to_string()
            } else {
                raw_line.clone()
            };
            if !awaiting.delimiter.quoted {
                let trailing_slashes = raw_line.chars().rev().take_while(|ch| *ch == '\\').count();
                if trailing_slashes % 2 == 1 {
                    let mut continued = raw_line;
                    continued.pop();
                    awaiting.continued_body_line.push_str(&continued);
                    return;
                }
                if !awaiting.continued_body_line.is_empty() {
                    awaiting.continued_body_line.push_str(&raw_line);
                    comparable = std::mem::take(&mut awaiting.continued_body_line);
                }
            }
            let value = awaiting.delimiter.value.clone();
            let allow_closing_paren = awaiting.delimiter.allow_closing_paren;
            let strip_suffix_match = comparable
                .strip_suffix(')')
                .is_some_and(|value| *value == awaiting.delimiter.value);
            let mut found = false;
            let mut found_with_warning = false;
            if comparable == value {
                found = true;
            } else if allow_closing_paren
                && (strip_suffix_match
                    || (comparable.starts_with(value.as_str())
                        && comparable[value.len()..].contains(')')))
            {
                found = true;
                found_with_warning = true;
            } else if self.in_comsub
                && comparable.starts_with(value.as_str())
                && crate::executor::markers::strip_ifs_glue(&comparable[value.len()..])
                    .trim()
                    .is_empty()
            {
                // rubash#4141: the residue after the delimiter may carry
                // the reader's IFS_GLUE record byte — the outer reader
                // splices it in front of the closing `)` to record that
                // the substitution closed on this line (make_cmd.c:
                // 602-611), and extraction consumes the `)` itself, so
                // in the re-tokenized body the record is the only trace
                // of GNU's PST_EOFTOKEN terminator (make_cmd.c:606-611).
                // The glue is reader metadata, never body text: a
                // delimiter followed only by glue and whitespace ends
                // the document here, like the exact-line arm above.
                found = true;
            }
            if !found {
                awaiting.body.push_str(&comparable);
                awaiting.body.push('\n');
            }
            (found, found_with_warning)
        };
        if found {
            let mut awaiting = self.awaiting_bodies.remove(0);
            // GNU gather_here_documents (parse.y:3130) passes the parser's
            // advancing line_number into each make_here_document call: after
            // one document's delimiter line is read, the next pending heredoc
            // of the same batch gathers from that same physical line. The
            // queue is a single gather batch (a later command header cannot
            // be lexed until this batch finishes), so carry the boundary into
            // the next awaiting entry instead of reusing the logical command
            // line for every heredoc.
            if let Some(next) = self.awaiting_bodies.first_mut() {
                next.gather_line = self.line_number.saturating_sub(1);
            }
            if found_with_warning {
                awaiting
                    .body
                    .insert(0, crate::executor::markers::HEREDOC_WARNED_BODY_PREFIX);
            }
            if awaiting.delimiter.quoted {
                awaiting.body.insert_str(0, QUOTED_HEREDOC_MARKER);
            }
            let mut token =
                Token::new(TokenKind::HereDocBody, &awaiting.body, awaiting.gather_line);
            // rubash#305: feed_awaiting_body already advanced line_number
            // past the closing-delimiter line (one increment per physical
            // body line, mirroring GNU make_cmd.c:580). rubash's counter
            // tracks "one past the last consumed line" (same convention as
            // gather_line above), so the physical closing line — the line
            // GNU's line_number names for a syntax error on the NEWLINE
            // after gathering (parse.y:3651) — is line_number - 1.
            token.heredoc_end_line = Some(self.line_number.saturating_sub(1));
            // Same fold-before-push move as emit_line_separator: fold_token
            // does not read `output`, so the clone was pure allocator churn.
            self.fold_token(&token);
            self.output.push(token);
            if self.awaiting_bodies.is_empty() {
                self.emit_line_separator();
                // rubash#1544: the drained body completes the unit its
                // header line belonged to — a parked posix flip lands
                // here if that unit is now closed.
                self.apply_deferred_posix_at_unit_boundary();
                // rubash#3205: the parked extglob flip lands at the
                // same boundary, under the same guard.
                self.apply_deferred_extglob_at_unit_boundary();
            }
        }
    }

    fn emit_line_separator(&mut self) {
        let mut separator = Token::new(TokenKind::Semicolon, ";", self.logical_start_line);
        separator.line_break = true;
        // Fold BEFORE the push and move the token in: fold_token reads only
        // the separator and the summary stacks, never `output`, so the
        // order is observationally identical — and the per-line Token
        // clone (three String copies per committed line) is gone
        // (issue #241 attribution).
        self.fold_token(&separator);
        self.output.push(separator);
        // GNU read_token reads this line break as a '\n' token before the
        // next line's first token (reserved_word_acceptable, parse.y:5902);
        // the separator above is emitted downstream of the Lexer, so the
        // carried reader state must record the break itself.
        self.lexer_parse_state.note_line_break();
        // The open logical line is fully committed: the next line starts a
        // fresh one, and a later full re-lex must refold from here.
        self.open_folded = 0;
        self.open_snapshot = (
            self.keyword_stack.clone(),
            self.last_significant.clone(),
            self.stray_close,
        );
    }

    /// The parked main loop: the body of the original `while let
    /// Some(raw_line) = lines.next()` iteration.
    /// rubash#292 plan B: answer the join gate's command-substitution
    /// question from the residual checkpoint instead of full-scanning the
    /// accumulated `logical_line` (and re-collecting its chars) per
    /// physical line. Restoring the snapshot at `resume` and scanning
    /// `comsub_chars[resume..]` reproduces the full scan of the current
    /// buffer bit for bit: everything before `resume` was decided
    /// conclusively on a shorter prefix (monotone forward skips), and the
    /// advance's park covers the still-undecided open construct. The OMB
    /// load paid the full rescan ~984 times per source (2.5 MB re-read);
    /// with the checkpoint each line pays only its own bytes plus the open
    /// construct's re-derivation.
    fn advance_comsub_scan(&mut self) -> bool {
        let (resume, snapshot) = match self.comsub_checkpoint.take() {
            Some(checkpoint) => (checkpoint.resume, checkpoint.snapshot),
            None => (0, ComsubResidualState::default()),
        };
        let mut state = snapshot;
        let park = comsub_residuals_advance(&self.comsub_chars, resume, &mut state);
        let open = state.is_open();
        // perf21: expose the gate answer + park for the gather's battery
        // fusion (see the field docs above).
        self.gate_comsub_open = open;
        self.gate_comsub_parked = park.is_some();
        self.comsub_checkpoint = match park {
            Some(park) => Some(ComsubScanCheckpoint {
                resume: park.pos,
                snapshot: park.snapshot,
            }),
            None => Some(ComsubScanCheckpoint {
                resume: self.comsub_chars.len(),
                snapshot: state,
            }),
        };
        open
    }

    /// rubash#292 plan-B shape (perf8): answer the join gate's
    /// unclosed-quote question from the quotes checkpoint over
    /// `comsub_chars` instead of full-scanning the accumulated
    /// `logical_line` per physical line. Restoring the snapshot at `resume`
    /// and scanning `comsub_chars[resume..]` reproduces the full scan of
    /// the current buffer bit for bit (same contract as
    /// `advance_comsub_scan` above; parks cover the undecided `${`/`$(`/
    /// backtick skips). On nvm.sh `-n` the old per-line full scan walked
    /// 3.6 M chars for a 173 KB script; with the checkpoint each line pays
    /// only its own bytes plus the open construct's re-derivation.
    fn advance_quotes_scan(&mut self) -> bool {
        let (resume, snapshot) = match self.quotes_checkpoint.take() {
            Some(checkpoint) => (checkpoint.resume, checkpoint.snapshot),
            None => (0, QuotesResidualState::default()),
        };
        let mut state = snapshot;
        let park = quotes_residuals_advance(&self.comsub_chars, resume, &mut state);
        let open = state.is_open();
        self.gate_quotes_open = open;
        self.gate_quotes_parked = park.is_some();
        self.quotes_checkpoint = match park {
            Some(park) => Some(QuoteScanCheckpoint {
                resume: park.pos,
                snapshot: park.snapshot,
            }),
            None => Some(QuoteScanCheckpoint {
                resume: self.comsub_chars.len(),
                snapshot: state,
            }),
        };
        open
    }

    /// rubash#292 plan-B shape (perf8): the compound-assignment gate's
    /// checkpoint driver, mirroring `advance_quotes_scan` (parks + the
    /// `forced_closed` early terminal; see `CompoundResidualState`).
    fn advance_compound_scan(&mut self) -> bool {
        let (resume, snapshot) = match self.compound_checkpoint.take() {
            Some(checkpoint) => (checkpoint.resume, checkpoint.snapshot),
            None => (0, CompoundResidualState::default()),
        };
        let mut state = snapshot;
        let park = compound_residuals_advance(&self.comsub_chars, resume, &mut state);
        let open = state.is_open();
        self.compound_checkpoint = match park {
            Some(park) => Some(CompoundScanCheckpoint {
                resume: park.pos,
                snapshot: park.snapshot,
            }),
            None => Some(CompoundScanCheckpoint {
                resume: self.comsub_chars.len(),
                snapshot: state,
            }),
        };
        open
    }

    /// perf15: the parameter-expansion gate's checkpoint driver, mirroring
    /// `advance_quotes_scan`. The park is a single still-undecided `${`
    /// body; `open` (the fresh scan's `true`) is exactly "a park exists".
    fn advance_param_scan(&mut self) -> bool {
        let (resume, snapshot) = match self.param_checkpoint.take() {
            Some(checkpoint) => (checkpoint.resume, checkpoint.snapshot),
            None => (0, brace_scan::ParamScanState::default()),
        };
        let mut state = snapshot;
        match brace_scan::param_residuals_advance(&self.comsub_chars, resume, &mut state) {
            Some(park) => {
                self.param_checkpoint = Some(ParamScanCheckpoint {
                    resume: park,
                    snapshot: state,
                });
                true
            }
            None => {
                self.param_checkpoint = Some(ParamScanCheckpoint {
                    resume: self.comsub_chars.len(),
                    snapshot: state,
                });
                false
            }
        }
    }

    /// Rebuild the char mirror from `logical_line` after a non-append
    /// rewrite (IFS_GLUE insert, comsub-heredoc rotation) and drop every
    /// residual checkpoint: the scans' offsets and every decided prefix
    /// refer to byte positions that no longer exist.
    fn rebuild_comsub_mirror(&mut self) {
        self.comsub_chars = self.logical_line.chars().collect();
        self.comsub_checkpoint = None;
        self.quotes_checkpoint = None;
        self.compound_checkpoint = None;
        self.param_checkpoint = None;
    }

    fn push_main_line(
        &mut self,
        raw_line: &str,
        total_input_len: usize,
        tokenize_depth: usize,
        counted: bool,
    ) {
        if self.overflowed {
            return;
        }
        // niubash #106: a '\r' immediately before the '\n' belongs to the
        // CRLF line terminator, not to the last word — a Windows-native
        // shell must accept CRLF scripts (v1.1.1 did; the shipped
        // oh-my-niu bundle is 100% CRLF). The GNU-fidelity rule this loop
        // documents below still applies to a '\r' NOT followed by '\n':
        // `set ""<CR>` with a bare carriage return keeps $1 = "\r".
        // rubash#140: the tolerance is a Windows product decision
        // (CRT text-mode compensation, niubash#120 family). GNU on unix
        // keeps the '\r' as literal word data — CRLF scripts there fail
        // with `$'getopts\r': command not found` (parse.y read_token /
        // read_secondary_line have no CR stripping) — so gate it.
        let line = if cfg!(windows) {
            raw_line.strip_suffix('\r').unwrap_or(raw_line)
        } else {
            raw_line
        };
        if self.logical_line.is_empty() {
            self.logical_start_line = self.line_number;
            self.continuation_join_columns.clear();
            self.noncounting_logical_offsets.clear();
        }
        if !self.logical_line.is_empty() && !self.continued_line {
            if !self.last_line_counted {
                self.noncounting_logical_offsets
                    .push(self.logical_line.len());
            }
            self.logical_line.push('\n');
            self.comsub_chars.push('\n');
        }
        self.continued_line = false;
        self.logical_line.push_str(line);
        self.comsub_chars.extend(line.chars());
        self.position += line.len() + 1;
        let line_had_terminator = self.position <= total_input_len;
        if counted {
            self.line_number += 1;
        }
        self.last_line_counted = counted;

        // rubash#155 / #130 fast path. GNU reads tokens sequentially
        // (parse.y:3557 read_token): one pass over the input, with the
        // reader state carried token to token. The full-buffer
        // re-tokenization below is this tokenizer's substitute for that
        // streaming model, and re-running it per appended physical line is
        // what made a single `{` group spanning N lines O(N^2) (nvm.sh
        // shape: 4000 lines = 14.3s vs GNU 9.7ms).
        //
        // While the only reason the logical line stays open is the
        // token-level brace-group signal from the previous pass (quotes,
        // command substitutions and compound assignments were all closed —
        // reaching the join `continue` below proves that), a physical line
        // without any quote, escape, expansion, brace, paren, comment,
        // heredoc or `posix` bytes provably cannot change any of the
        // decisions this iteration would recompute (full byte-set
        // justification in the landed r#155/#130 audit). Every other
        // intermediate result is discarded by the join `continue` and
        // recomputed by the final full pass, so the accepted token stream
        // is byte-identical; only the per-line work drops from
        // O(accumulated buffer) to O(this line).
        let fast_line = self.brace_join_active && brace_join_fast_path_line(line);
        if fast_line {
            self.header_scan_from = self.logical_line.len();
            return;
        }

        let comsub_open = self.advance_comsub_scan();
        // Between this scan and the join-gate re-scan further down, the only
        // mutation `self.logical_line` can undergo on a path that reaches
        // that re-scan is the IFS_GLUE insert below (the backslash-
        // continuation pop returns early). GNU parse.y:3557 read_token is a
        // streaming reader — it never re-scans already-read input — so when
        // the buffer is byte-identical the first answer stays valid (the
        // scan is pure over its input) and the re-scan only has to run
        // after the insert actually rewrote the buffer.
        let mut comsub_state_changed = false;
        if !comsub_open {
            // GNU make_cmd.c:602-611: when the `)` closing the command
            // substitution sits on the heredoc delimiter line (e.g. `EOF)`),
            // the heredoc is "delimited by end-of-file" and a warning is
            // issued. Mark the logical line with \x1c before the `)` so
            // command_substitution_heredoc_output_mut_typed can detect this
            // case. Only mark when the current line matches a tracked heredoc
            // delimiter followed by `)` — NOT when `)` is on the header line
            // (e.g. `cat << EOF)`), which is a different case handled by
            // heredoc_header_closes_command_substitution.
            if let Some(front) = self.comsub_heredocs.first().cloned() {
                let comparable = if front.strip_tabs {
                    line.trim_start_matches('\t')
                } else {
                    line
                };
                if comparable.starts_with(front.delimiter.as_str())
                    && comparable[front.delimiter.len()..].contains(')')
                    && self.mark_comsub_heredoc_delimiter_paren(line, comparable, &front.delimiter)
                {
                    comsub_state_changed = true;
                }
            }
            self.comsub_heredocs.clear();
        } else if let Some(front) = self.comsub_heredocs.first().cloned() {
            // The appended line is a heredoc body line inside the open
            // substitution: close the heredoc on an exact delimiter line or
            // on a delimiter-prefixed `)` line (GNU make_cmd.c:602-611).
            let comparable = if front.strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if comparable == front.delimiter {
                self.comsub_heredocs.remove(0);
            } else if comparable.starts_with(front.delimiter.as_str())
                && comparable[front.delimiter.len()..].contains(')')
            {
                // The delimiter line carries the `)` closing THIS
                // substitution and then opens the next one (e.g.
                // `E); w=$(cat <<E`): the record insert applies exactly
                // as in the no-substitution-open arm above, or the
                // earlier substitution's plan never sees the
                // delimiter-line mark and its end-of-file warning is
                // lost (rubash#4169).
                if self.mark_comsub_heredoc_delimiter_paren(line, comparable, &front.delimiter) {
                    comsub_state_changed = true;
                }
                self.comsub_heredocs.remove(0);
            }
        }
        let in_comsub_heredoc_body = comsub_open && !self.comsub_heredocs.is_empty();

        // Admission gate for the whole-buffer backslash scan below: the
        // scan's ONLY `true` exit is the trailing-backslash parity test
        // (continuation.rs `ends_with_unquoted_backslash` epilogue), which
        // requires the buffer's final byte to be `\`; every other exit
        // (comment-to-EOF, innermost-open `'`) returns false regardless of
        // the scan. A logical line not ending in `\` therefore provably
        // answers false without the O(whole logical line) delimiter-stack
        // walk, so gate on the final byte and skip the scan for it
        // (nvm.sh -n: ~5420 calls -> ~120; GNU parse.y:3557 read_token
        // streams and never re-walks consumed text — the scan is this
        // port's substitute and only lines that can answer true need it).
        if line_had_terminator
            && self.logical_line.ends_with('\\')
            && ends_with_unquoted_backslash(&self.logical_line)
            && !in_comsub_heredoc_body
        {
            self.logical_line.pop();
            // GNU parse.y read_token_word on `\` + newline: the pair is
            // elided from the token text but the reader still crosses the
            // physical line (line_number++ in the loop). Record where the
            // elision happened so token positions can map back to physical
            // lines at accept time (rubash#411).
            self.continuation_join_columns.push(self.logical_line.len());
            // The popped byte changes the text every later offset depends
            // on: positional scan caches invalid. The pop also joins the
            // next line WITHOUT a '\n' separator, so a two-character
            // lookahead (`$(`, `<<`, ...) can newly straddle the join —
            // every residual checkpoint must be dropped, not just advanced
            // back (rubash#292; same rule for the quotes/compound
            // checkpoints, perf8).
            self.comsub_chars.pop();
            self.comsub_checkpoint = None;
            self.quotes_checkpoint = None;
            self.compound_checkpoint = None;
            self.param_checkpoint = None;
            self.brace_cache.clear();
            self.param_open_cache = None;
            self.boundary = None;
            self.opener = None;
            self.posix_scan.reset();
            self.heredoc_scan_upto = 0;
            self.heredoc_prefix_present = false;
            self.continued_line = true;
            self.brace_join_active = false;
            self.group_clean = false;
            return;
        }
        // parse.y:5379-5384: a backslash before EOF is NOT removed — GNU's
        // read_token_word ungets EOF and keeps the `\` as a quoted literal
        // (`echo a\` prints `a\`), so no EOF-pop branch exists here. Only
        // `\`+`\n` joins lines (handled above).

        // Fresh header scan once the accumulated text is stable (after the
        // join decision): a header whose delimiter is completed by the next
        // physical line (`cat <<\EOT\` + `4` = delimiter `EOT4`) is only
        // complete after the join, so the scan resumes from the last `<<`.
        if comsub_open && self.comsub_heredocs.is_empty() {
            let slice_from = self.header_scan_from.min(self.logical_line.len());
            let slice = &self.logical_line[slice_from..];
            let (mut headers, consumed) = scan_line_for_comsub_heredoc_headers(slice);
            if consumed == slice.len() || headers.is_empty() {
                self.header_scan_from = self.logical_line.len();
            } else {
                self.header_scan_from = self.logical_line.len() - slice.len() + consumed;
            }
            self.comsub_heredocs.append(&mut headers);
        } else if !comsub_open {
            // Keep pace with consumed text: earlier substitutions' headers are
            // already gathered and must not be rediscovered on the next scan.
            self.header_scan_from = self.logical_line.len();
        }

        // rubash#292 plan-B shape (perf8): the unclosed-quote gate reads the
        // quotes checkpoint over the persistent `comsub_chars` mirror —
        // per line only the appended tail is scanned, plus the re-derivation
        // of any parked `${`/`$(`/backtick skip. This replaces the old
        // `unclosed_quotes_cache` + `line_is_quote_inert` answer cache
        // (which only covered appended lines with no quote-state bytes and
        // full-rescanned every quote-bearing line).
        let hq = self.advance_quotes_scan();
        if hq {
            self.brace_join_active = false;
            return;
        }
        // Join-gate re-scan: reuse the loop-head answer unless the IFS_GLUE
        // insert rewrote the buffer this iteration (`comsub_open || ...` —
        // an open substitution never takes the insert path, and the un-rewritten
        // buffer answer is the loop-head answer by purity). See the comment
        // at the loop-head scan. The insert invalidated the residual
        // checkpoint (rubash#292), so this advance is the rewritten buffer's
        // full scan and re-establishes the checkpoint for the next line.
        if comsub_open || (comsub_state_changed && self.advance_comsub_scan()) {
            self.brace_join_active = false;
            return;
        }
        // A `name=(` compound array assignment keeps reading physical lines
        // until its matching `)` (parse.y; ISSUE #78). rubash#292 plan-B
        // shape (perf8): answered from the compound checkpoint over the
        // mirror, replacing the unconditional whole-buffer rescan per line
        // (perf7 previously gated this on a `=(` byte admission —
        // parse.y:5785-5791 adjacency — which the checkpoint model now
        // subsumes: the opener bytes are carried in the residual state).
        let compound_open = self.advance_compound_scan();
        if compound_open {
            self.brace_join_active = false;
            return;
        }
        // rubash#3229: an extglob pattern group is word-internal, so
        // none of the join gates above can see it — the word reader
        // folds the group into the word even when the pair never
        // closes on the accumulated text (skip_extglob_group has no
        // unclosed marker), and the logical line would be tokenized
        // as complete with the group cut at the newline. GNU
        // read_token_word's matched pair reads across lines
        // (parse.y:5466-5489 -> parse_matched_pair), so while the
        // pair is open the logical line is not finished. The scan is
        // seeded with the parse gate in force at this logical line's
        // start (shopt flips land when a line tokenizes, i.e. after
        // the previous logical line completed — GNU's read-execute
        // cadence); `shopt` lines inside the accumulated text itself
        // are mirrored by the scan.
        if unclosed_extglob_group_line(&self.logical_line, parse_extended_glob()).is_some() {
            self.brace_join_active = false;
            return;
        }
        // GNU parse.y parse_comsub (PST_EOFTOKEN) + print_comsub
        // (parse.y:4632): a `)` on a heredoc header line inside `$(...)`
        // closes the substitution while the still-pending body was gathered
        // from the following input lines, and the substitution text is
        // reprinted with the body inside the closing `)`. Rotate
        // `$(cat <<EOF)\nfoo\nEOF` into `$(cat <<EOF\nfoo\nEOF)` so every
        // downstream consumer sees the GNU reprint order (heredoc7.sub).
        if let Some(rotated) = relocate_comsub_heredoc_paren(&self.logical_line) {
            self.logical_line = rotated;
            // Rotation rewrites the middle of the line: caches invalid.
            self.brace_cache.clear();
            self.param_open_cache = None;
            self.boundary = None;
            self.opener = None;
            self.posix_scan.reset();
            self.heredoc_scan_upto = 0;
            self.heredoc_prefix_present = false;
            self.group_clean = false;
            self.rebuild_comsub_mirror();
        }
        // GNU reads tokens sequentially (parse.y read_token): the reader
        // state feeding reserved_word_acceptable (parse.y:5899) is the state
        // after the tokens BEFORE this logical line — newlines are just
        // whitespace between them. The join loop below re-tokenizes the
        // whole accumulated logical line after each joined physical line,
        // so every retry must replay from the SAME line-start state; the
        // end state of a partial tokenization describes the end of the
        // partial text, not the start of the longer one. Feeding it back
        // made `{)\t: brace ;;` fold after `esac` joined (the previous
        // partial ended with last=esac, so `{` sat in reserved-word
        // position) and swallowed the rest of the function body.
        let mut line_lex_state = self.lexer_parse_state.clone();
        let boundary_taken = self.boundary.take();
        let boundary_was_some = boundary_taken.is_some();

        // rubash#281 resume gate. The blanket rule was "a `}` byte in the
        // appended line refuses the resume" — but the ONLY thing a `}` can
        // change in the already-checkpointed prefix is completing the
        // `{`-arm fold of a still-open brace group (scanner.rs `{` arm:
        // an open group is emitted as a bare `{` Keyword plus body tokens
        // and folds into ONE token in exactly the pass where its matching
        // `}` arrives). Refine the refusal to exactly that case, decided by
        // the same scan the fold itself would run — `skip_brace` from the
        // innermost open `{`, which resumes from the shared BraceScanCache
        // continuation (O(appended tail), rubash#176/#178):
        //   - no bare `{` Keyword in the checkpoint tokens: no pre-offset
        //     opener exists, so no fold can complete — resume is safe;
        //   - the innermost open group's scan says `closed`: this pass
        //     would fold it — refuse, restoring the full re-lex exactly on
        //     fold passes (conservative for heredoc-bearing groups, whose
        //     `{` arm never folds: their scan answer only costs one extra
        //     tail scan);
        //   - not closed (the `}` bytes are quoted, word-glued or inside a
        //     nested construct): braces nest, so while the innermost group
        //     stays open no outer group's depth can return to zero either —
        //     no fold can complete anywhere — resume is safe.
        // GNU anchor: parse.y:3557 read_token reads the input once and
        // never re-lexes consumed text; the blanket `}` refusal was this
        // port's stand-in for "the fold may complete" (nvm.sh -n: 194
        // refused passes re-lexed 1.8MB — 570ms of a 2.2s run — and the
        // fold completes on only a fraction of them).
        let resume_allowed = if !line.contains('}') {
            true
        } else {
            // rubash#1955: the innermost bare `{` of the checkpoint token
            // list is the fold-maintained mirror stored alongside the
            // checkpoint (`innermost_brace_column`), not a fresh
            // `rposition` over the whole list — that scan was Θ(tokens)
            // on every `}`-bearing appended line (the dominant single
            // cost of the defs-wrap shape: ~14s of a ~47s debug run).
            let opener_column = if boundary_taken.is_some() {
                self.innermost_brace_column
            } else {
                None
            };
            match opener_column {
                None => true,
                Some(column) => {
                    let mut probe = Lexer::new_with_cache(
                        &self.logical_line,
                        self.parse_posix,
                        &mut self.brace_cache,
                    );
                    probe.position = column + 1;
                    let closed = probe.skip_brace().closed;
                    !closed
                }
            }
        };
        // Only detach the opener checkpoint when a pass will actually
        // consume it: a tail-resumed pass never revisits the opener (its
        // resume offset is past it), so the stored checkpoint must survive
        // until the fold pass. Detaching unconditionally used to drop it on
        // the first inert appended line and push every fold pass back to
        // the full re-lex.
        let opener_taken = if resume_allowed && boundary_was_some {
            None
        } else {
            self.opener.take()
        };
        let (mut line_tokens, pass_boundary, pass_opener, tail_resumed) = tokenize_with_boundary(
            boundary_taken,
            opener_taken,
            resume_allowed,
            &self.logical_line,
            self.parse_posix,
            &mut line_lex_state,
            &mut self.brace_cache,
            &self.continuation_join_columns,
        );
        // Summary fold BEFORE the join branch moves `line_tokens` into the
        // next boundary checkpoint: a tail-resumed pass extends the previous
        // list (fold only the delta); an opener-resumed pass or a full
        // re-lex rewrites the list from the fold point / line start, so the
        // summary refolds from the open line's start snapshot (the list is
        // byte-identical to a fresh full pass in all three cases).
        let _fold_chars = line_tokens.len() as u64;
        self.fold_pass_tokens(&line_tokens, tail_resumed);
        if let Some(updated) =
            line_posix_mode_change(&mut self.posix_scan, &line_tokens, tail_resumed)
        {
            // rubash#1544: never apply the flip here. This pass may sit
            // inside a still-open complete_command (an accumulating brace
            // group re-lexes its earlier lines on every appended line;
            // if/while/case/subshell bodies commit line by line while
            // their unit is open), and GNU reads the whole unit under the
            // mode in effect when the unit STARTED (parse.y read_command
            // / evalstring.c parse_and_execute cadence) — a mid-unit
            // application re-lexed the unit's later lines under the
            // flipped mode (`{\nset -o posix\ntime -p true\n}` reported
            // `time: command not found`). Park the flip; it lands at the
            // commit that closes the unit
            // (`apply_deferred_posix_at_unit_boundary`). A re-scan of an
            // accumulated line re-detects the same flip, so the parked
            // value always tracks the last `set` seen in the unit so far.
            self.deferred_posix = Some(updated);
        }
        // rubash#131: a top-level `shopt -s/-u extglob` executes before the
        // next line parses in GNU's read-execute loop; mirror that for the
        // parse-time gate. Disabled under -n (nothing executes) and after a
        // top-level `set -n` (GNU executes `set -n` and then only parses).
        // `tokenize_depth == 1` is the outermost script tokenization.
        //
        // rubash#3205: like the posix flip above, the flip is PARKED, not
        // applied. This pass may sit inside a still-open complete_command
        // (a multi-line unit re-lexes its earlier lines on every appended
        // line, and its later lines are first lexed while the unit is
        // open), and GNU reads the whole unit under the gate in effect
        // when the unit STARTED (parse.y read_command; parse.y:5466
        // read_token_word consults the read-time extended_glob per
        // token) — the shopt cannot execute until the unit has been read
        // in full. The parked flip lands at the commit that closes the
        // unit (`apply_deferred_extglob_at_unit_boundary`). A re-scan of
        // an accumulated line re-detects the same flip, so the parked
        // value always tracks the last `shopt` seen in the unit so far.
        // `extglob_toggled` still records the effective toggle at
        // detection time (parked value differs from the gate the unit
        // is being read under): token-reuse consumers refuse such
        // groups and take the caller's entry-pinned re-lex instead.
        if parse_execution_expected() && self.extglob_flips_allowed && tokenize_depth == 1 {
            match line_extglob_mode_change(&line_tokens) {
                ExtglobFlip::Enable => {
                    if !parse_extended_glob() {
                        self.extglob_toggled = true;
                    }
                    self.deferred_extglob = Some(true);
                }
                ExtglobFlip::Disable => {
                    if parse_extended_glob() {
                        self.extglob_toggled = true;
                    }
                    self.deferred_extglob = Some(false);
                }
                ExtglobFlip::ExecutionOff => self.extglob_flips_allowed = false,
                ExtglobFlip::None => {}
            }
        }
        // Record the whitespace run before each token. Token::column stays a
        // byte offset into the logical line (only the position field is
        // overwritten with the line number below), so consecutive columns
        // recover the exact inter-token spacing for raw arithmetic capture.
        let _gap_tokens = line_tokens.len() as u64;
        // issue #241 admission: the leading_ws capture feeds five consumers
        // (arithmetic_command.rs `(( ))` raw text, arithmetic_for.rs
        // `for ((;;))` parts, case_command.rs's offending-line echo,
        // conditional_command.rs's `[[ ]]` body/regexp fragments, and the
        // lexer's own `=~` RHS end decision in record_token, which reads
        // the token stream of the SAME pass), and all five read tokens
        // INSIDE a construct whose opener either contributes literal bytes
        // to the accumulated logical line (`((`, `[[`, `case`) or arrives
        // through per-token alias expansion, where the fold state is the
        // ground truth: fold_pass_tokens has already run for THIS pass (it
        // precedes this capture), so `keyword_stack` holding `esac` proves
        // a case construct is open regardless of how the `case` keyword
        // bytes entered the token stream, and `in_cond_command` (the
        // PST_CONDCMD port) proves the same for `[[`. Every pass that lexes
        // any of those tokens has therefore already appended the opener's
        // line (direct bytes) or folded its opener token (alias-borne), so
        // this gate admits exactly the passes that can ever feed a read
        // site; substring hits over-capture, which is identity for
        // behavior. Under-capture would be a behavior change (adversarial
        // probe: alias-borne `case` + indented offending-line echo lost its
        // four-space indent without the keyword_stack arm — rubash#131
        // reproducer shape). Alias-borne `((` has no feeder-visible state
        // (open_parens is Lexer-internal); the four-shape adversarial
        // matrix (multi-line alias `((` bodies, arith-error raw echoes with
        // multi-space gaps) is byte-identical with the capture disarmed.
        // nvm.sh -n: 5166 capture passes -> 2243 (the `esac` arm holds the
        // capture open across in-case passes whose accumulated line no
        // longer carries the `case` bytes); the capture was 62.8k of
        // the 459k allocations on master (worst per-line allocator after
        // token construction).
        let ws_capture_armed = self.logical_line.contains("((")
            || self.logical_line.contains("[[")
            || self.logical_line.contains("case")
            || self.keyword_stack.contains(&"esac")
            || LexerParseState::cond_command_open(&self.lexer_parse_state);
        if ws_capture_armed {
            let mut previous_end = 0usize;
            for token in line_tokens.iter_mut() {
                let start = token.column.min(self.logical_line.len());
                // Some lexer paths emit tokens whose columns do not advance
                // monotonically through the logical line; skip the gap capture
                // for those instead of slicing an inverted byte range.
                if start >= previous_end {
                    let gap = &self.logical_line[previous_end..start];
                    if gap.chars().all(char::is_whitespace) {
                        token.leading_ws = gap.to_string();
                    }
                }
                previous_end = previous_end
                    .max(start.saturating_add(token.raw.len()))
                    .min(self.logical_line.len());
            }
        }
        // rubash#1955: the join branch below needs only heredoc PRESENCE,
        // which the watermark scan answers over the appended delta alone
        // (presence is a pure `windows(2)` predicate over token kinds).
        // The delimiter structs are computed by the full
        // `heredoc_delimiters` call on the commit path below — once per
        // logical line, against the final source text their operator
        // contexts read (perf21's compute-once, moved to the one path
        // that consumes the Vec).
        let has_heredoc = self.heredoc_present_scan(&line_tokens, tail_resumed);
        // Join forward only on signals the tokens themselves prove: an
        // unclosed reserved-word `{` group (see tokens_open_unclosed_brace_group)
        // or an unterminated `${...}` parameter expansion. The old text-level
        // has_unclosed_brace_group counted `case x in {)`'s pattern brace as a
        // group opener, joining the pattern line to far-away text.
        let brace_group_open = tokens_open_unclosed_brace_group(&line_tokens);
        // Admission + false-answer cache (`param_open_cache`): the scan's
        // only `true` exit is a `${` whose body scan failed, so a `$`-free
        // line admits false outright and a cached false survives a `$`-free
        // appended line (rubash#281/perf4 re-land; GNU anchor: parse.y:3557
        // read_token computes no such rescan — the expansion is consumed
        // with the word that contains it). perf15: the scan itself now runs
        // incrementally from `param_checkpoint` (only the appended tail,
        // plus re-derivation of a still-undecided `${` park), replacing the
        // whole-`logical_line` recollect-and-rescan that every `$`-bearing
        // appended line paid.
        let param_expansion_open = match self.param_open_cache {
            Some(false) if !line.contains('$') => false,
            _ => {
                let value = self.advance_param_scan();
                self.param_open_cache = Some(value);
                value
            }
        };
        let funcheck =
            opens_function_body_after_previous_signature(&self.logical_line, &self.output);
        // rubash#435: GNU parse.y:4904 parse_dparen -> parse.y:4963
        // parse_arith_cmd reads the arithmetic command body through
        // parse_matched_pair (P_ARITH) across physical newlines —
        // read_secondary_line keeps pulling lines while a command-position
        // `((` group is still open. Join the same way: the accumulated
        // logical line ending inside an open `((` group is an incomplete
        // construct, not a command. The walker re-verifies from the text
        // (the `((` byte pair is only the admission prefilter); a dparen
        // join arms no brace fast path because the mid-arith scan has no
        // token checkpoint to resume.
        let dparen_open =
            self.logical_line.contains("((") && dparen_arith_group_open_at_end(&self.logical_line);
        // rubash#463: a word-attached process substitution whose `(...)` body
        // spans physical lines (`echo outer<(` NL `echo inner` NL `)`) is ONE
        // word in GNU (parse.y:5494-5524 read_token_word's shellexp arm +
        // parse_matched_pair's newline-transparent LEX_GTLT body scan,
        // parse.y:4147-4153): read_secondary_line keeps pulling until the
        // matching `)` arrives. The last token of this pass is that word —
        // its scan consumed the `<(`/`>(` introducer and broke at end of
        // line inside the body — so ask its raw span whether the body is
        // still open.
        let procsub_word_open = line_tokens.last().is_some_and(|token| {
            token.kind == TokenKind::Word && word_ends_in_open_process_substitution(&token.raw)
        });
        // rubash#564: the SPACE-SEPARATED form joins too. GNU read_token's
        // procsub check (parse.y:3776-3796) declines to return the `<`/`>`
        // operator when peek_char == '(' and falls into read_token_word —
        // the substitution is ONE word token regardless of what precedes the
        // introducer, and parse_comsub reads its body across physical lines.
        // The old claim that "the parser's procsub target collection bridges
        // the line separators already" is wrong at the reader layer: the
        // logical line commits after the introducer line and the parser sees
        // a bare `<(` (`echo <(echo` NL died with `syntax error near
        // unexpected token `('`). Text-level oracle in the dparen gate's
        // shape (cheap byte admission + span scan), introducer condition the
        // exact complement of the word-attached gate above.
        let procsub_operator_open = (self.logical_line.contains("<(")
            || self.logical_line.contains(">("))
            && line_ends_in_open_operator_process_substitution(&self.logical_line);
        if (brace_group_open
            || param_expansion_open
            || dparen_open
            || procsub_word_open
            || procsub_operator_open)
            && !funcheck
            && !has_heredoc
        {
            // Reaching here proves quotes, command substitutions and
            // compound assignments are all closed: the join stands on the
            // token-level brace-group flag (and/or an open `${...}`, which
            // an inert line cannot close either). Arm the rubash#155 fast
            // path for the next physical line.
            //
            // rubash#281: when the join stands on the brace-group flag
            // ALONE (no open `${...}` — an open expansion means the pass
            // ended inside a word span), the pass ended between tokens and
            // `pass_boundary` is Some: checkpoint its tokens + lexer state
            // so the next pass lexes only the appended tail. The token Vec
            // moves in (the join `return` discards it anyway).
            if brace_group_open {
                // rubash#281: a pass that emitted a bare `{` at a clean
                // between-token boundary re-arms the opener checkpoint (a
                // tail-resumed pass re-emits nothing before its offset and
                // returns None — the stored opener's append-only prefix
                // stays valid). The prefix tokens are the list's head up to
                // the opener, exactly the bytes a fold-pass resume skips
                // re-lexing. If the opener token cannot be located (a
                // capture whose emission point was not the one this list
                // shows), drop the checkpoint: the fold pass falls back to
                // the full re-lex.
                if let Some((brace_offset, state)) = pass_opener {
                    let opener_index = line_tokens.iter().position(|token| {
                        token.kind == TokenKind::Keyword
                            && token.value == "{"
                            && token.column == brace_offset
                    });
                    self.opener = opener_index
                        .map(|index| (brace_offset, line_tokens[..index].to_vec(), state));
                }
            }
            if brace_group_open && !param_expansion_open {
                if let Some(state) = pass_boundary {
                    self.boundary = Some((self.logical_line.len(), line_tokens, state));
                    // rubash#1955: snapshot the fold's last-bare-`{`
                    // mirror for THIS stored list; the resume gate reads
                    // it instead of re-scanning the checkpoint tokens.
                    self.innermost_brace_column = self.fold_brace_column;
                }
            } else if param_expansion_open {
            }
            // rubash#463/#564: a procsub join's pass ended INSIDE a word (the
            // word broke at end of line) or inside an operator-position
            // body, so the tail-resume checkpoint — which only trusts
            // token-boundary ends — must not survive to the longer buffer's
            // pass; a full re-lex is the only sound retry (same reasoning
            // the dparen join documents above).
            if procsub_word_open || procsub_operator_open {
                self.boundary = None;
                self.procsub_word_join_open = true;
            }
            if brace_group_open || param_expansion_open {
                self.brace_join_active = true;
            }
            return;
        }

        // GNU parse.y: a command's reported line is the reader's
        // line_number when its first token was read — the PHYSICAL line
        // the token starts on. A logical line that spans physical lines
        // (brace groups keep their newline separators; backslash-newline
        // continuations are recorded in continuation_join_columns) must
        // therefore stamp each token with its own physical line, not the
        // logical line's start (rubash#411: `readonly RO=1; \`
        // continued onto `RO=2` reports line 2 like GNU, not the
        // flattened line 1).
        if self.logical_line.contains('\n') || !self.continuation_join_columns.is_empty() {
            let joins = &self.continuation_join_columns;
            let logical_line = &self.logical_line;
            let logical_start_line = self.logical_start_line;
            // GNU parse.y line_number is PHYSICAL: one increment per line
            // crossed. The per-token answer "how many newlines precede this
            // token's column" is a prefix count; collecting the newline byte
            // offsets once and binary-searching per token replaces the old
            // per-token prefix re-walk (O(line x tokens) on the accumulated
            // multi-megabyte-capable logical lines) with O(line + tokens x
            // log(line)) — identical counts, byte for byte (nvm.sh -n: the
            // 51 multi-line stamps held ~3 ms of the lextok slice).
            let newline_offsets: Vec<usize> = logical_line
                .match_indices('\n')
                .map(|(offset, _)| offset)
                .filter(|offset| {
                    self.noncounting_logical_offsets
                        .binary_search(offset)
                        .is_err()
                })
                .collect();
            for token in &mut line_tokens {
                let column = token.column.min(logical_line.len());
                token.position = logical_start_line
                    + newline_offsets.partition_point(|&offset| offset < column)
                    + joins.iter().filter(|&&join| join <= column).count();
                // rubash#3028: the token's END line — the same prefix
                // count taken at the token's end column. A join AT the
                // end column counts as crossed: a token whose last byte
                // abuts the join had the backslash-newline inside its
                // own scan (the reader crossed the line before the scan
                // terminated — `foo\<newline>` at EOF finishes the word
                // on line 2), while a token terminated before the join
                // has a delimiter byte in between and ends strictly
                // before it (`foo \<newline>` keeps line 1). This also
                // makes abutting tokens agree: one token's end line is
                // the next token's start line. GNU captures
                // simplecmd_lineno at exactly this point: after the
                // word's scan terminated (parse.y:5849-5851).
                let end_column = column + token.raw.len();
                token.end_position = (logical_start_line
                    + newline_offsets.partition_point(|&offset| offset < end_column)
                    + joins.iter().filter(|&&join| join <= end_column).count())
                .max(token.position);
                // DISCARD-family skips (GNU eval.c:111 — the rest of the
                // current command LIST is abandoned) span the whole logical
                // line; executor skip loops compare this, not `position`,
                // so continuation-joined commands stay comparable.
                token.logical_line = logical_start_line;
            }
        } else {
            for token in &mut line_tokens {
                token.position = self.logical_start_line;
                token.end_position = self.logical_start_line;
                token.logical_line = self.logical_start_line;
            }
        }
        // GNU parse.y push_heredoc (shell.h HEREDOC_MAX 16): the 17th heredoc
        // on one command is a fatal parse error. GNU runs report_syntax_error
        // then exit_shell(EX_BADUSAGE), so the shell dies with status 2 and
        // nothing after the bad command runs. exportfunc1.sub line 14 (18
        // heredocs) relies on that: its golden output has the diagnostic and
        // the sub-shell exits 2, while the parent exportfunc.tests continues.
        //
        // The lexer cannot return an error, so record the fatal condition with
        // its script-relative line and stop tokenizing. `main` converts the
        // recorded flag into the EX_BADUSAGE exit status.
        let delimiters = heredoc_delimiters(&line_tokens, &self.logical_line, self.in_comsub);
        if delimiters.len() > 16 {
            if std::env::var_os("RUBASH_DBG_543").is_some() {
                eprintln!(
                    "DBG543 park at logical_start_line={} delims={} in_comsub={}",
                    self.logical_start_line,
                    delimiters.len(),
                    self.in_comsub
                );
            }
            crate::lexer::record_heredoc_overflow(self.logical_start_line);
            self.overflowed = true;
            return;
        }
        self.output.append(&mut line_tokens);
        // Commit only when the logical line is accepted: the `return`s above
        // discard the partial state so the next, longer retry replays from
        // the same line-start state (see the comment at tokenize_plain).
        self.lexer_parse_state = line_lex_state;
        self.logical_line.clear();
        // The open logical line committed: any held procsub join is closed.
        self.procsub_word_join_open = false;
        self.param_open_cache = None;
        self.boundary = None;
        self.opener = None;
        self.posix_scan.reset();
        self.heredoc_scan_upto = 0;
        self.heredoc_prefix_present = false;
        // Offsets restart for the next logical line: cache invalid. Every
        // residual checkpoint resets to the fresh-scan state (the empty
        // buffer's full scan is `Default`), so the next logical line's
        // first gate call resumes instead of full-scanning (rubash#292;
        // quotes + compound, perf8).
        self.brace_cache.clear();
        self.header_scan_from = 0;
        self.brace_join_active = false;
        // rubash#2309: the compound checkpoint is the one reset that may
        // NOT go back to `initial()` unconditionally. Its case-region
        // state (parse.y:3379/3396 PST_CASEPAT) spans logical lines
        // without holding any join gate open — this commit can sit
        // between `case WORD in` and its first arm line — so when the
        // committed scan ended clean (no park stored: `resume` reached
        // the mirror end, and the end state is not the `forced_closed`
        // terminal), carry the line-boundary state (the snapshot
        // replayed through the line's newline; see
        // `compound_line_boundary_state`) into the next logical line's
        // checkpoint over the cleared mirror. In every other case —
        // parked, forced-closed, or no case open, where the boundary
        // state is observationally the reset — keep today's `initial()`.
        let compound_checkpoint = match self.compound_checkpoint.take() {
            Some(checkpoint)
                if checkpoint.resume == self.comsub_chars.len()
                    && !checkpoint.snapshot.forced_closed
                    && checkpoint.snapshot.case_depth > 0 =>
            {
                CompoundScanCheckpoint {
                    resume: 0,
                    snapshot: continuation::compound_line_boundary_state(&checkpoint.snapshot),
                }
            }
            _ => CompoundScanCheckpoint::initial(),
        };
        self.comsub_chars.clear();
        self.comsub_checkpoint = Some(ComsubScanCheckpoint::initial());
        self.quotes_checkpoint = Some(QuoteScanCheckpoint::initial());
        self.compound_checkpoint = Some(compound_checkpoint);
        self.param_checkpoint = Some(ParamScanCheckpoint::initial());

        for delimiter in delimiters {
            // GNU parse.y:3120-3135 gather_here_documents passes the parser's
            // current line_number to make_here_document for each redirect: the
            // physical line on which the logical command line ended (this
            // line_number is already one past it), advanced by the body lines
            // any earlier heredoc of the same command consumed.  The
            // "here-document at line N" warning reports this gather line, not
            // the `<<` line, so it must travel with the body token.
            let gather_line = self.line_number.saturating_sub(1);
            // Alias reparsing must leave the caller's physical input available:
            // its heredoc body belongs to the outer parse, not this replacement.
            if self.input_origin == InputOrigin::AliasReplacementDeferredHeredoc {
                let body = if delimiter.quoted {
                    QUOTED_HEREDOC_MARKER.to_string()
                } else {
                    String::new()
                };
                let mut token = Token::new(TokenKind::HereDocBody, &body, gather_line);
                // rubash#305: this deferred body never gathers physical
                // lines (the outer parse owns them), so its gathering
                // "ends" on the delimiter line itself.
                token.heredoc_end_line = Some(gather_line);
                self.output.push(token.clone());
                self.fold_token(&token);
                continue;
            }
            self.awaiting_bodies.push(AwaitingHeredocBody {
                delimiter,
                body: String::new(),
                continued_body_line: String::new(),
                gather_line,
            });
        }
        if self.awaiting_bodies.is_empty() {
            self.emit_line_separator();
        }
        // rubash#1544: the committed line may have closed the unit a
        // parked `set -o/+o posix` flip belongs to — land it before the
        // next logical line's first pass.
        self.apply_deferred_posix_at_unit_boundary();
        // rubash#3205: the parked extglob flip lands at the same
        // boundary, under the same guard.
        self.apply_deferred_extglob_at_unit_boundary();
    }

    /// End of input: the original loop's post-loop flush (leftover open
    /// logical line) plus the parked body-pull loops' EOF exits — an
    /// unterminated heredoc keeps the DATA_DOLLAR "not found" marker.
    pub(crate) fn finish(&mut self) -> Vec<Token> {
        if !self.awaiting_bodies.is_empty() {
            while let Some(mut awaiting) = self.awaiting_bodies.pop() {
                awaiting.body.insert(0, DATA_DOLLAR);
                if awaiting.delimiter.quoted {
                    awaiting.body.insert_str(0, QUOTED_HEREDOC_MARKER);
                }
                let mut token =
                    Token::new(TokenKind::HereDocBody, &awaiting.body, awaiting.gather_line);
                // rubash#305: EOF-unterminated gathering ends at the last
                // physical line read (GNU's line_number at EOF, make_cmd.c
                // 580's loop exits on read_secondary_line returning NULL).
                token.heredoc_end_line = Some(self.line_number.saturating_sub(1));
                self.output.push(token.clone());
                self.fold_token(&token);
            }
            self.emit_line_separator();
        }
        if !self.logical_line.is_empty() {
            // GNU parse.y parse_comsub (PST_EOFTOKEN) + print_comsub
            // (parse.y:4632): a `)` on a heredoc header line inside `$(...)`
            // closes the substitution while the still-pending body was gathered
            // from the following input lines, and the substitution text is
            // reprinted with the body inside the closing `)`. Rotate
            // `$(cat <<EOF)\nfoo\nEOF` into `$(cat <<EOF\nfoo\nEOF)` so every
            // downstream consumer sees the GNU reprint order (heredoc7.sub).
            // rubash#2025: when the delimiter line never arrives and input
            // ends inside the header-close shape, GNU still closes at the
            // header `)` and gathers the body to EOF (parse.y:4563-4567 +
            // make_cmd.c:627); complete the line to that reprint instead of
            // reporting an unclosed `(`.
            if let Some(completed) = complete_comsub_heredoc_header_close(&self.logical_line) {
                self.logical_line = completed;
                self.brace_cache.clear();
                self.boundary = None;
                self.opener = None;
                // End of input: no further gate calls read these offsets,
                // but keep the mirror honest anyway (rubash#292).
                self.rebuild_comsub_mirror();
            } else if let Some(rotated) = relocate_comsub_heredoc_paren(&self.logical_line) {
                self.logical_line = rotated;
                self.brace_cache.clear();
                self.boundary = None;
                self.opener = None;
                // End of input: no further gate calls read these offsets,
                // but keep the mirror honest anyway (rubash#292).
                self.rebuild_comsub_mirror();
            }
            // rubash#1554: the flush re-lex below is a full pass over the
            // open logical line, so its tokens are owed the same
            // leading_ws capture push_main_line runs (issue #241
            // admission) — the passes that accumulated this line
            // discarded their token lists at the join returns, so
            // without the capture the flushed tokens reach the
            // conditional classifier with every inter-token gap empty
            // and its near-token walk-back glues across spaces that are
            // really there (`[[ x && ((a ]]' reported near `&((a]]' for
            // GNU's `]]'). The admission is snapshotted BEFORE the
            // re-lex: the pass mutates the very state it reads.
            let ws_capture_armed = self.logical_line.contains("((")
                || self.logical_line.contains("[[")
                || self.logical_line.contains("case")
                || self.keyword_stack.contains(&"esac")
                || LexerParseState::cond_command_open(&self.lexer_parse_state);
            let (mut line_tokens, _, _, _) = tokenize_with_boundary(
                self.boundary.take(),
                self.opener.take(),
                false,
                &self.logical_line,
                self.parse_posix,
                &mut self.lexer_parse_state,
                &mut self.brace_cache,
                &self.continuation_join_columns,
            );
            if ws_capture_armed {
                let mut previous_end = 0usize;
                for token in line_tokens.iter_mut() {
                    let start = token.column.min(self.logical_line.len());
                    // Same monotonicity guard as push_main_line's
                    // capture: skip tokens whose columns do not advance
                    // through the logical line instead of slicing an
                    // inverted byte range.
                    if start >= previous_end {
                        let gap = &self.logical_line[previous_end..start];
                        if gap.chars().all(char::is_whitespace) {
                            token.leading_ws = gap.to_string();
                        }
                    }
                    previous_end = previous_end
                        .max(start.saturating_add(token.raw.len()))
                        .min(self.logical_line.len());
                }
            }
            // The flush's full re-lex replaces the open line's pass results:
            // refold from the line-start snapshot (a fresh scan folds the
            // committed tokens plus this list exactly once).
            self.fold_pass_tokens(&line_tokens, false);
            // GNU parse.y line_number is PHYSICAL: the reader increments it per
            // physical line consumed, and the unclosed-construct EOF diagnostics
            // ("unexpected end of file from `{' command on line N") number both
            // the innermost opener and the EOF position from it. The leftover
            // logical line at end of input spans every physical line the open
            // construct accumulated, so map each token's byte offset (its
            // `column`) back to its physical line instead of stamping the whole
            // run with the first line (`{ </n>cmd1 </n>cmd2` reported the EOF at
            // line 2 where GNU reports line 4, rubash#278).
            // Same physical-line mapping as the accept path, continuation
            // joins included (rubash#411).
            let leftover_spans_lines =
                self.logical_line.contains('\n') || !self.continuation_join_columns.is_empty();
            // Same prefix-count restructure as the accept path: collect the
            // newline byte offsets once, binary-search per token (identical
            // counts; the per-token prefix re-walk was O(line x tokens)).
            let newline_offsets: Vec<usize> = self
                .logical_line
                .match_indices('\n')
                .map(|(offset, _)| offset)
                .filter(|offset| {
                    self.noncounting_logical_offsets
                        .binary_search(offset)
                        .is_err()
                })
                .collect();
            for token in &mut line_tokens {
                token.position = if leftover_spans_lines {
                    let column = token.column.min(self.logical_line.len());
                    self.logical_start_line
                        + newline_offsets.partition_point(|&offset| offset < column)
                        + self
                            .continuation_join_columns
                            .iter()
                            .filter(|&&join| join <= column)
                            .count()
                } else {
                    self.logical_start_line
                };
                // rubash#3028: same end-line stamp as the accept path
                // (see there) — the leftover run's tokens feed the same
                // first-word capture in the parser.
                token.end_position = if leftover_spans_lines {
                    let column = token.column.min(self.logical_line.len());
                    let end_column = column + token.raw.len();
                    (self.logical_start_line
                        + newline_offsets.partition_point(|&offset| offset < end_column)
                        + self
                            .continuation_join_columns
                            .iter()
                            .filter(|&&join| join <= end_column)
                            .count())
                    .max(token.position)
                } else {
                    token.position
                };
                token.logical_line = self.logical_start_line;
            }
            self.output.append(&mut line_tokens);
            let mut separator = Token::new(TokenKind::Semicolon, ";", self.logical_start_line);
            separator.line_break = true;
            self.output.push(separator.clone());
            self.fold_token(&separator);
        }
        std::mem::take(&mut self.output)
    }
}

/// A heredoc opened inside an unclosed command substitution, tracked while
/// the tokenizer accumulates physical lines.
#[derive(Clone)]
pub(crate) struct ComsubHeredocHeader {
    pub(crate) delimiter: String,
    pub(crate) strip_tabs: bool,
}

/// Scan accumulated text for `<<` heredoc headers (skipping quoted text and
/// `$(( ))` arithmetic regions) so the comsub heredoc state machine can keep
/// their body lines verbatim. Returns the headers found plus the consumed
/// byte offset: an incomplete delimiter (one whose raw spelling ends with an
/// unquoted backslash, completed by the next physical line) leaves the scan
/// point at its `<<` so it is re-read after the join.
///
/// Quote state follows the matched-pair discipline of
/// `complete_comsub_heredoc_header_close` (GNU parse.y:4172-4174: a `$(`
/// dispatches to parse_comsub with ~P_DQUOTE, so the nested parse starts
/// with the enclosing double-quote state cleared): a `$(` saves the
/// current `double` flag on `quote_stack` and clears it, the matching
/// `)` restores it (rubash#4128). Without the stack, a `'` inside
/// `"$(...)"` could never open a single-quoted string and a `<<` inside
/// either kind of quoted string inside the substitution was registered
/// as a real heredoc header.
pub(crate) fn scan_line_for_comsub_heredoc_headers(
    line: &str,
) -> (Vec<ComsubHeredocHeader>, usize) {
    let bytes = line.as_bytes();
    let mut headers = Vec::new();
    let mut consumed = 0usize;
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut quote_stack: Vec<bool> = Vec::new();
    // `index` always sits on a char boundary: ASCII tokens step one byte and
    // every other char steps by its UTF-8 length. Widening bytes with
    // `bytes[i] as char` let continuation bytes 0x85/0xa0 (inside e.g.
    // U+60A0 悠 or the U+E0A0 powerline glyph) match is_whitespace and made
    // delimiter slices land mid-char (panic, same class as niubash#92).
    while index < bytes.len() {
        let ch = line[index..].chars().next().expect("index is a boundary");
        match ch {
            '\'' if !double => {
                single = !single;
                index += 1;
            }
            '"' if !single => {
                double = !double;
                index += 1;
            }
            '\\' if !single => {
                index += 1 + char_len_at(line, index + 1);
            }
            '$' if !single
                && bytes.get(index + 1) == Some(&b'(')
                && bytes.get(index + 2) == Some(&b'(') =>
            {
                // Arithmetic region: `<<` there is a shift, not a heredoc.
                index += 2;
                let mut depth = 2usize;
                while index < bytes.len() && depth > 0 {
                    match bytes[index] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    index += 1;
                }
            }
            '$' if !single
                && bytes.get(index + 1) == Some(&b'(')
                && bytes.get(index + 2) != Some(&b'(') =>
            {
                // Command substitution: the nested parse owns its quote
                // state (see the function doc) — save the enclosing
                // double-quote flag and start cleared.
                quote_stack.push(double);
                double = false;
                index += 2;
            }
            '(' if !single && !double && !quote_stack.is_empty() => {
                // A plain group inside the substitution pairs with its
                // `)` the same way (the model in
                // complete_comsub_heredoc_header_close pushes it too),
                // so the `)` that closes the group is not mistaken for
                // the substitution's own closer.
                quote_stack.push(double);
                index += 1;
            }
            ')' if !single && !double && !quote_stack.is_empty() => {
                double = quote_stack.pop().unwrap_or(double);
                index += 1;
            }
            '<' if !single
                && !double
                && bytes.get(index + 1) == Some(&b'<')
                && bytes.get(index + 2) == Some(&b'<') =>
            {
                // `<<<` is the here-string operator, a single token:
                // skip all three bytes. Stepping over only the first
                // `<` lets the remaining `<<` be misread as a heredoc
                // header whose delimiter is the here-string word,
                // which queues a bogus header ahead of the real one
                // and costs the real heredoc its delimiter-line mark
                // (and its end-of-file warning) — rubash#4193.
                index += 3;
            }
            '<' if !single
                && !double
                && bytes.get(index + 1) == Some(&b'<')
                && bytes.get(index + 2) != Some(&b'<') =>
            {
                index += 2;
                let strip_tabs = bytes.get(index) == Some(&b'-');
                if strip_tabs {
                    index += 1;
                }
                while matches!(bytes.get(index), Some(b' ') | Some(b'\t')) {
                    index += 1;
                }
                let start = index;
                // GNU read_token_word: quoting inside the delimiter word
                // makes metacharacters literal — `<< ')'` names `)` as the
                // delimiter, so a quoted `)` (or `;`, `|`, `&`) is delimiter
                // text, not the substitution closer (comsub-posix.tests).
                let mut delimiter_single = false;
                let mut delimiter_double = false;
                while index < bytes.len() {
                    let current = line[index..].chars().next().expect("index is a boundary");
                    match current {
                        '\'' if !delimiter_double => delimiter_single = !delimiter_single,
                        '"' if !delimiter_single => delimiter_double = !delimiter_double,
                        _ if !delimiter_single
                            && !delimiter_double
                            && (current.is_whitespace()
                                || matches!(current, ';' | '|' | '&' | ')')) =>
                        {
                            break;
                        }
                        '\\' if !delimiter_single
                            && !delimiter_double
                            && index + 1 < bytes.len() =>
                        {
                            index += 1 + char_len_at(line, index + 1);
                            continue;
                        }
                        _ => {}
                    }
                    index += current.len_utf8();
                }
                let raw = &line[start..index.min(line.len())];
                let value: String = raw
                    .chars()
                    .filter(|current| !matches!(current, '\'' | '"' | '\\'))
                    .collect();
                let value = if strip_tabs {
                    value.trim_start_matches('\t').to_string()
                } else {
                    value
                };
                if index >= bytes.len() && raw.ends_with('\\') && !raw.ends_with("\\\\") {
                    // The delimiter continues on the next physical line
                    // (`<<\EOT\` + `4`): resume this scan after the join.
                    return (headers, consumed);
                }
                if !value.is_empty() {
                    headers.push(ComsubHeredocHeader {
                        delimiter: value,
                        strip_tabs,
                    });
                }
                consumed = index;
            }
            _ => {
                index += ch.len_utf8();
                consumed = index;
            }
        }
    }
    (headers, consumed)
}

/// UTF-8 length of the char starting at `index`; 1 when `index` is out of
/// range (trailing escape at end of line), matching the old `+= 2` step.
fn char_len_at(line: &str, index: usize) -> usize {
    line.get(index..)
        .and_then(|rest| rest.chars().next())
        .map_or(1, char::len_utf8)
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

/// Rotate the `)`-that-closed-on-the-header-line segment of a command
/// substitution's heredoc past the gathered body, mirroring GNU
/// print_comsub's reprint order. Returns None when the input carries no such
/// pattern.
/// rubash#2025: end-of-input completion for the header-close shape the
/// per-line gates cannot decide. `$(cat <<EOF file)` with no delimiter
/// line anywhere after it leaves the substitution open forever — the gate
/// scanners keep the logical line joining (that is how a TERMINATED
/// header-close gathers its body lines, rubash#1982) and at EOF the
/// driver reports `unexpected EOF while looking for matching ')'`.
/// GNU's reader closes the substitution at the header `)` instead
/// (parse.y:4513/4519 parse_comsub sets PST_EOFTOKEN and
/// `shell_eof_token = close`), then gather_here_documents
/// (parse.y:4563-4567) reads the pending body from the following lines —
/// to end of input here, warning per make_cmd.c:627 — and print_comsub
/// (parse.y:4655, print_cmd.c:164) reprints the command with that body
/// inside the closing `)`.
///
/// This rebuilds that reprint against the accumulated logical line: the
/// header command text, the gathered body lines, a synthesized delimiter
/// line (GNU's gather consumed the body to EOF; the delimiter line gives
/// every downstream text consumer the same body without re-modeling
/// gather-to-EOF), the closing `)` on its own line, and the header line's
/// tail after the `)` (an outer quote's closing `"`) moved to the very
/// end — the consumption order GNU's reader produces. Two IFS_GLUE marks
/// after the `$(` carry the evidence to the expansion-side warning site:
/// one mark is the rubash#1982 header-close record (`command
/// substitution: 1 unterminated here-document`), and the second says the
/// gather ran to end of input (`here-document at line N delimited by
/// end-of-file`, make_cmd.c:627) — a REAL delimiter line would be
/// indistinguishable after the synthesis.
///
/// rubash#2026: the scan also recognizes a `$(` INSIDE a double-quoted
/// word (GNU parse.y:4172-4174 parse_matched_pair dispatches
/// `$(...)` to parse_comsub with `~P_DQUOTE` - the nested parse starts
/// with the outer quote state cleared). The completion then reaches the
/// quoted faces the per-line quotes gate cannot close (its atomic unit
/// skip consumes the outer quote's closing `"`, which sits after the
/// header `)` on line 1, so the gate keeps joining lines to EOF). For a
/// quoted opener the header-line tail after the `)` must contain the
/// closing quote - otherwise the word is genuinely unterminated and the
/// quote machinery's report must stand. A TERMINATED quoted shape
/// (delimiter line present) rebuilds without the synthesized delimiter
/// and carries ONE mark, exactly like the unquoted rotation's record.
///
/// Refusal cases keep today's behavior: no header-line `)`, an open
/// substitution introducer on the header line (perf19's refusal shape),
/// a second `<<` candidate, single quotes still open at EOF, a quoted
/// opener whose closing quote is missing from the header-line tail,
/// nested substitutions opened after the candidate, or a candidate
/// deeper than the outermost substitution. A false refusal only keeps
/// the current unclosed-EOF report; a false completion would rewrite a
/// line GNU errors on, so every ambiguity declines.
fn complete_comsub_heredoc_header_close(input: &str) -> Option<String> {
    if !input.contains("$(") || !input.contains("<<") {
        return None;
    }
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut depth = 0usize;
    // The `$` index plus the double-quote state at entry for each
    // currently open construct. The candidate records the substitution
    // that OWNS the heredoc (the rebuild splices its marks right after
    // that opener); the saved flag is restored when the construct closes
    // and decides the tail-quote requirement for quoted openers
    // (parse.y:4174 `~P_DQUOTE`: the nested parse starts with the outer
    // double-quote state cleared).
    let mut openers: Vec<(usize, bool)> = Vec::new();
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    let mut candidate: Option<(usize, usize, usize, usize, String, bool, bool, bool)> = None;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            index += 1;
            continue;
        }
        match ch {
            '\'' if !double => {
                single = true;
                index += 1;
            }
            '"' if !single => {
                double = !double;
                index += 1;
            }
            '$' if !single
                && chars.get(index + 1) == Some(&'(')
                && chars.get(index + 2) != Some(&'(') =>
            {
                // A `$(` is live inside double quotes (parse.y:4172-4174),
                // and the nested parse owns its quote state: clear the
                // outer double flag for the body, restore it on close.
                depth += 1;
                openers.push((index, double));
                double = false;
                index += 2;
            }
            '(' if depth > 0 && !double => {
                depth += 1;
                openers.push((usize::MAX, double));
                index += 1;
            }
            ')' if depth > 0 && !double => {
                depth = depth.saturating_sub(1);
                if let Some((_, saved_double)) = openers.pop() {
                    double = saved_double;
                }
                index += 1;
            }
            '<' if depth > 0
                && !double
                && chars.get(index + 1) == Some(&'<')
                && chars.get(index + 2) != Some(&'<') =>
            {
                let facts = heredoc_scan::scan_heredoc_header_facts(&chars, index).ok()?;
                if facts.header_close_paren.is_some() && !facts.substitution_on_header && depth == 1
                {
                    if candidate.is_some() {
                        // A second header-close candidate: ambiguous shape.
                        return None;
                    }
                    // The terminator must not already be present: the
                    // terminated shapes are the rotation's (rubash#1982)
                    // and completing them would duplicate the body.
                    let delimiter = facts.delimiter.clone();
                    let mut line_start = facts.body_start;
                    let terminated = loop {
                        if line_start >= chars.len() {
                            break false;
                        }
                        let mut line_end = line_start;
                        while line_end < chars.len() && chars[line_end] != '\n' {
                            line_end += 1;
                        }
                        let line: String = chars[line_start..line_end].iter().collect();
                        let comparable = if facts.strip_tabs {
                            line.trim_start_matches('\t')
                        } else {
                            line.as_str()
                        };
                        if comparable == delimiter
                            || (comparable.starts_with(delimiter.as_str())
                                && comparable[delimiter.len()..].contains(')'))
                        {
                            break true;
                        }
                        if line_end >= chars.len() {
                            break false;
                        }
                        line_start = line_end + 1;
                    };
                    let &(opener, saved_double) = openers.last()?;
                    if opener == usize::MAX {
                        // The innermost opener is a plain `(` group, not a
                        // `$(`: the header `)` would close the group, not a
                        // substitution this completion models.
                        return None;
                    }
                    // the is_some check at the branch head guarantees Some here
                    #[allow(clippy::unnecessary_unwrap)]
                    let paren = facts.header_close_paren.unwrap();
                    if saved_double {
                        // The word is double-quoted around the substitution:
                        // the closing quote must sit in the header-line tail
                        // after the `)`. Without it the word is genuinely
                        // unterminated and the quote machinery's EOF report
                        // is the correct outcome.
                        let tail: String = chars[paren + 1..facts.header_end].iter().collect();
                        if !tail.contains('"') {
                            return None;
                        }
                    }
                    candidate = Some((
                        opener,
                        paren,
                        facts.header_end,
                        depth,
                        facts.delimiter,
                        facts.strip_tabs,
                        saved_double,
                        terminated,
                    ));
                }
                // Resume past the header line either way: its `)` and tail
                // belong to the candidate's accounting, not to a second
                // scan.
                index = facts.body_start.max(index + 1);
            }
            _ => index += 1,
        }
    }
    let (
        opener,
        paren,
        header_end,
        depth_at_candidate,
        delimiter,
        _strip_tabs,
        _quoted,
        terminated,
    ) = candidate?;
    // The candidate must still be what keeps the line open: nothing may
    // have opened (nested substitution, quote) after it, and the
    // substitution itself must never have closed. The double flag rides
    // the opener stack (parse.y:4174 ~P_DQUOTE), so an outer word still
    // open at EOF would surface as `double == true` here only through a
    // non-`$(` route the tail-quote rule already declined.
    if depth != depth_at_candidate || single || double {
        return None;
    }
    let glue = crate::executor::markers::IFS_GLUE;
    let mut out: String = chars[..opener + 2].iter().collect();
    out.push(glue);
    if !terminated {
        // The second mark records the eof gather (make_cmd.c:627); a real
        // delimiter line keeps the single rubash#1982 header-close record.
        out.push(glue);
    }
    out.extend(chars[opener + 2..paren].iter());
    // The gathered body: every physical line after the header line ran
    // into the gather (to end of input, or through the terminator line).
    out.extend(chars[header_end..].iter());
    if !terminated {
        // The synthesized delimiter line: GNU's gather consumed the body
        // to EOF, and the delimiter line gives every downstream text
        // consumer that same body without re-modeling gather-to-EOF.
        out.push('\n');
        out.push_str(&delimiter);
    }
    // The closing `)` on its own line (print_comsub's reprint order).
    out.push('\n');
    out.push(')');
    // The header line's tail after the `)` — an outer word's closing
    // quote and any other literal bytes — resumes the outer word, which
    // is where GNU's reader picks up after the gather.
    out.extend(chars[paren + 1..header_end].iter());
    Some(out)
}

fn relocate_comsub_heredoc_paren(input: &str) -> Option<String> {
    if !input.contains("$(") || !input.contains("<<") {
        return None;
    }
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut depth = 0usize;
    // rubash#1982: the `$` index of each currently open `$(`, so the
    // header-close marker can be spliced next to the substitution
    // that owns the heredoc (see the closure arm).
    let mut openers: Vec<Option<usize>> = Vec::new();
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            index += 1;
            continue;
        }
        match ch {
            '\'' if !double => {
                single = true;
                index += 1;
            }
            '"' if !single => {
                double = !double;
                index += 1;
            }
            '$' if !double
                && chars.get(index + 1) == Some(&'(')
                && chars.get(index + 2) != Some(&'(') =>
            {
                depth += 1;
                openers.push(Some(index));
                index += 2;
            }
            '(' if depth > 0 && !double => {
                depth += 1;
                openers.push(None);
                index += 1;
            }
            ')' if depth > 0 && !double => {
                depth = depth.saturating_sub(1);
                openers.pop();
                index += 1;
            }
            '<' if depth > 0
                && !double
                && chars.get(index + 1) == Some(&'<')
                && chars.get(index + 2) != Some(&'<') =>
            {
                let (next, closure) =
                    heredoc_scan::skip_heredoc_in_chars_with_closure(&chars, index);
                if let Some((paren, header_end)) = closure {
                    // `)` + its header-line tail move past the gathered body:
                    // `$(cat <<EOF)\nbody\nEOF` reads as GNU's reprint
                    // `$(cat <<EOF\nbody\nEOF)`.
                    // rubash#1982: GNU warns for this shape at parse time
                    // (parse.y:4563-4567 "command substitution: 1
                    // unterminated here-document"), but the reprint erases
                    // the very fact it reports — after rotation the source
                    // is indistinguishable from a `)` on its own line.
                    // Splice an IFS_GLUE marker (the same carrier the
                    // delimiter-line insert uses; boundary strips drop
                    // it) immediately after the owning `$(`, so the
                    // extracted source carries the fact on its first
                    // line and the expansion-side warning site can tell
                    // the two apart. The marker must not touch the
                    // delimiter word: the feeder's header re-scan would
                    // read it as part of the delimiter.
                    let owner_end = openers
                        .iter()
                        .rev()
                        .find_map(|opener| *opener)
                        .map(|opener| opener + 2)
                        .filter(|end| *end <= paren);
                    let mut out: String = match owner_end {
                        Some(end) => {
                            let mut out: String = chars[..end].iter().collect();
                            out.push(crate::executor::markers::IFS_GLUE);
                            out.extend(chars[end..paren].iter());
                            out
                        }
                        None => chars[..paren].iter().collect(),
                    };
                    out.extend(chars[header_end..next].iter());
                    out.extend(chars[paren..header_end].iter());
                    out.extend(chars[next..].iter());
                    return Some(out);
                }
                index = next.max(index + 1);
            }
            _ => index += 1,
        }
    }
    None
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
