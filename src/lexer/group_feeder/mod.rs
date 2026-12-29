mod push_main_line;

use super::*;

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

#[derive(Clone, Default)]
struct StdinWalk {
    /// The walk over the committed tokens and the open line's last pass.
    current: crate::script_driver::TokenWalk,
    /// The walk at the start of the open logical line, for full re-lexes.
    line_start: crate::script_driver::TokenWalk,
    /// The last push lexed the open logical line through its end.
    lexed_to_end: bool,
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
    /// The stdin reader's parked token walk (`StdinReadScan`); `None` for
    /// every other feeder.
    stdin_walk: Option<Box<StdinWalk>>,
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

    pub(super) fn with_origin_locked(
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
            stdin_walk: None,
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

    /// A feeder that also parks the stdin reader's token walk. It lexes
    /// every line it can, without the rubash#155 fast path, so that the
    /// walk sees each line's tokens as the line arrives.
    pub(crate) fn for_stdin_walk() -> Self {
        let mut feeder = Self::new(false);
        feeder.stdin_walk = Some(Box::default());
        feeder
    }

    /// The parked walk and whether here-doc bodies are still outstanding,
    /// or `None` when part of the open logical line has not been lexed.
    pub(crate) fn stdin_walk(&self) -> Option<(&crate::script_driver::TokenWalk, bool)> {
        let walk = self.stdin_walk.as_deref()?;
        let lexed = self.logical_line.is_empty() || walk.lexed_to_end;
        lexed.then_some((&walk.current, !self.awaiting_bodies.is_empty()))
    }

    /// Make the next pass lex the open logical line from its start. A pass
    /// that ends inside an open construct can leave a resume point there,
    /// and lexing on from it reads the construct's closer as a token of
    /// its own, which lexing the whole line does not.
    pub(crate) fn drop_resume_points(&mut self) {
        self.boundary = None;
        self.opener = None;
    }

    pub(crate) fn has_resume_point(&self) -> bool {
        self.boundary.is_some() || self.opener.is_some()
    }

    pub(crate) fn overflowed(&self) -> bool {
        self.overflowed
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
        if let Some(walk) = &mut self.stdin_walk {
            walk.current.fold(token);
        }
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
            if let Some(walk) = &mut self.stdin_walk {
                walk.current = walk.line_start.clone();
            }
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
        if let Some(walk) = &mut self.stdin_walk {
            walk.lexed_to_end = false;
        }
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
        let (found, found_with_warning) = {
            let awaiting = &mut self.awaiting_bodies[0];
            let mut comparable = body_line;
            if !awaiting.delimiter.quoted {
                let trailing_slashes = comparable
                    .chars()
                    .rev()
                    .take_while(|ch| *ch == '\\')
                    .count();
                if trailing_slashes % 2 == 1 {
                    comparable.pop();
                    awaiting.continued_body_line.push_str(&comparable);
                    return;
                }
                if !awaiting.continued_body_line.is_empty() {
                    awaiting.continued_body_line.push_str(&comparable);
                    comparable = std::mem::take(&mut awaiting.continued_body_line);
                }
            }
            // parse.y:2197 read_a_line joins continuations before
            // make_cmd.c:512 make_here_document strips initial tabs.
            let comparable = if awaiting.delimiter.strip_tabs {
                comparable.trim_start_matches('\t')
            } else {
                comparable.as_str()
            };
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
                awaiting.body.push_str(comparable);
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
        if let Some(walk) = &mut self.stdin_walk {
            walk.line_start = walk.current.clone();
        }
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
