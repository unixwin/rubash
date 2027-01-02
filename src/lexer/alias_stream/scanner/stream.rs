use super::*;

/// The two streaming phases chained: comsub-body pre-pass output
/// feeds the main scan. This is the source gather's alias-live arm
/// engine (rubash#1961): it produces the group's expansion
/// incrementally, line by line, so the completeness verdict can be
/// taken from the same parked machines the non-alias arm uses instead
/// of a whole-group re-expansion plus re-lex per candidate line.
#[derive(Clone)]
pub(crate) struct AliasStreamScanner<'a> {
    lookup: &'a AliasLookup<'a>,
    posix: bool,
    pre: ComsubAliasScanner<'a>,
    main: MainAliasScanner<'a>,
    poisoned: bool,
    /// Everything ever fed (the poisoned finish path re-expands it
    /// with the batch entry point).
    fed: String,
    /// Chars already handed out through take_committed.
    taken: usize,
}

impl<'a> AliasStreamScanner<'a> {
    pub(crate) fn new(lookup: &'a AliasLookup<'a>, posix: bool) -> Self {
        Self {
            lookup,
            posix,
            pre: ComsubAliasScanner::new(lookup, posix),
            main: MainAliasScanner::new(lookup, posix),
            poisoned: false,
            fed: String::new(),
            taken: 0,
        }
    }

    /// Feed one raw line (with its '\n' when it has one) and advance
    /// both phases as far as the fed text decides.
    pub(crate) fn push_line(&mut self, line: &str) {
        self.fed.push_str(line);
        if self.poisoned {
            return;
        }
        self.pre.feed(line);
        self.pre.drive(false);
        if self.pre.poisoned {
            self.poisoned = true;
            return;
        }
        let stage = self.pre.take_output();
        if !stage.is_empty() {
            self.main.feed(&stage);
        }
        self.main.drive(false);
        if self.main.poisoned {
            self.poisoned = true;
        }
    }

    /// Newly committed expansion text since the last call.
    pub(crate) fn take_committed(&mut self) -> String {
        let out = self.main.take_committed();
        self.taken += out.chars().count();
        out
    }

    /// True while the expansion of everything fed so far is not fully
    /// decided (a phase is parked inside a unit, or a phase poisoned):
    /// callers must take completeness verdicts from the batch path.
    pub(crate) fn parked(&self) -> bool {
        self.poisoned || self.pre.parked || self.main.parked
    }

    /// Whether the current park is one where the batch verdict over
    /// the accumulated raw text can still answer "complete" while the
    /// streaming machines cannot see the text yet:
    ///   - a poisoned phase (its buffer may hold a partial rewrite
    ///     only the batch run can judge), or
    ///   - the pre-pass parked on a `$(` / `${ ` unit: the batch run
    ///     expands the truncated body as-is, and an alias value inside
    ///     it can contribute the unit's closer (the documented
    ///     `short='echo ok 8 )'` shape), completing the text early.
    ///   - either phase's park is STALE (park_stale): the park was
    ///     re-armed by the retry throttle without a re-scan, so it
    ///     describes the text as of an earlier feed — the span it
    ///     parked on may have closed in text fed since, and only the
    ///     batch verdict over the accumulated text can tell. Reading
    ///     a stale park as "unterminated by construction" is the
    ///     rubash#2653 defect: the gather swallowed the rest of the
    ///     script into one read unit behind a multi-line alias
    ///     definition whose closing line it never re-scanned.
    ///
    /// Every other park is current and leaves an unterminated unit IN
    /// the batch expansion itself (an open quote, backtick, word,
    /// compound assignment, or `((` in the produced text, an operator
    /// or `$` at the very end of input), where the batch needs-more
    /// scan is positive by construction — the caller answers those
    /// candidates "needs more" outright instead of paying for the scan.
    pub(crate) fn park_needs_batch(&self) -> bool {
        self.poisoned
            || (self.pre.parked && self.pre.park_comsub)
            || (self.pre.parked && self.pre.park_stale)
            || (self.main.parked && self.main.park_stale)
    }

    /// Flush with end-of-input semantics and return the expansion
    /// remainder not yet taken. Concatenated with everything
    /// previously taken from take_committed, this is exactly
    /// expand_aliases_in_source over all fed input.
    pub(crate) fn finish(mut self) -> String {
        if self.poisoned {
            // A poisoned phase may have partially rewritten its
            // buffer in ways only the full input can judge; the
            // committed prefix handed out so far is final by the
            // commit contract, so the batch expansion of everything
            // fed, minus that prefix, is the exact remainder.
            let full = expand_aliases_in_source(&self.fed, self.lookup, self.posix);
            return full.chars().skip(self.taken).collect();
        }
        self.pre.drive(true);
        let stage = self.pre.take_output();
        if !stage.is_empty() {
            self.main.feed(&stage);
        }
        self.main.drive(true);
        self.main.rest()
    }
}
