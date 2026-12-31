//! Resumable residual-scan checkpoints and advance drivers for `GroupScanFeeder`.

use super::*;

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
pub(super) struct ComsubScanCheckpoint {
    pub(super) resume: usize,
    pub(super) snapshot: ComsubResidualState,
}

impl ComsubScanCheckpoint {
    pub(super) fn initial() -> Self {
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
pub(super) struct QuoteScanCheckpoint {
    pub(super) resume: usize,
    pub(super) snapshot: QuotesResidualState,
}

impl QuoteScanCheckpoint {
    pub(super) fn initial() -> Self {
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
pub(super) struct CompoundScanCheckpoint {
    pub(super) resume: usize,
    pub(super) snapshot: CompoundResidualState,
}

impl CompoundScanCheckpoint {
    pub(super) fn initial() -> Self {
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
pub(super) struct ParamScanCheckpoint {
    pub(super) resume: usize,
    pub(super) snapshot: brace_scan::ParamScanState,
}

impl ParamScanCheckpoint {
    pub(super) fn initial() -> Self {
        Self {
            resume: 0,
            snapshot: brace_scan::ParamScanState::default(),
        }
    }
}

impl GroupScanFeeder {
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
    pub(super) fn advance_comsub_scan(&mut self) -> bool {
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
    pub(super) fn advance_quotes_scan(&mut self) -> bool {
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
    pub(super) fn advance_compound_scan(&mut self) -> bool {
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
    pub(super) fn advance_param_scan(&mut self) -> bool {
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
    pub(super) fn rebuild_comsub_mirror(&mut self) {
        self.comsub_chars = self.logical_line.chars().collect();
        self.comsub_checkpoint = None;
        self.quotes_checkpoint = None;
        self.compound_checkpoint = None;
        self.param_checkpoint = None;
    }
}
