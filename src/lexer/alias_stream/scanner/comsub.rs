use super::*;

/// Streaming form of expand_comsub_alias_bodies: same scan, fed in
/// pieces. `chars` accumulates every fed char (splice positions stay
/// absolute); output is released from the commit watermark.
#[derive(Clone)]
pub(super) struct ComsubAliasScanner<'a> {
    lookup: &'a AliasLookup<'a>,
    posix: bool,
    chars: Vec<char>,
    pos: usize,
    in_double: bool,
    commit: usize,
    released: usize,
    pub(super) parked: bool,
    pub(super) poisoned: bool,
    /// Span-proportional retry throttle for span-rescan parks: the
    /// position of the unit the last drive parked on, whether
    /// retrying it costs O(span) (a quote/substitution extent
    /// re-scan), and the input length at which it may be retried
    /// (see retry_deadline). Without this, a unit spanning N lines
    /// is re-scanned from its start on every line — the O(span^2)
    /// shape rubash#1961 exists to remove. Retrying late is safe for
    /// the commit contract (the scanner simply stays parked and
    /// releases nothing), but the re-armed park is stale — see
    /// park_stale.
    park_pos: Option<usize>,
    park_rescan: bool,
    retry_at: usize,
    /// The current park is on a `$(` / `${ ` unit whose extent is not
    /// decidable yet — the one park class where the batch verdict over
    /// the accumulated text can still answer "complete" (an alias
    /// value inside the truncated body contributing its closer), so
    /// the caller owes it the batch check (see AliasStreamScanner).
    pub(super) park_comsub: bool,
    /// The current park was re-armed WITHOUT re-scanning the
    /// accumulated text (the retry throttle fired, or the poison
    /// latch re-armed): it describes the input as of the last real
    /// scan and cannot testify that the text is still unterminated —
    /// the span it parked on may have closed in text fed since. Set
    /// by a throttled drive, cleared by any drive that actually
    /// scans. AliasStreamScanner::park_needs_batch surfaces it, so
    /// the grouped driver's gather never reads a stale park as "the
    /// group stays open by construction" (rubash#2653).
    pub(super) park_stale: bool,
    /// Shell_getc token-boundary state for `#' comment recognition
    /// (parse.y:3631): true after the input start, a blank, a newline, or
    /// an operator; false inside a word. Kept in lockstep with the batch
    /// walker in expand_comsub_alias_bodies.
    at_word_start: bool,
}

impl<'a> ComsubAliasScanner<'a> {
    pub(super) fn new(lookup: &'a AliasLookup<'a>, posix: bool) -> Self {
        Self {
            lookup,
            posix,
            chars: Vec::new(),
            pos: 0,
            in_double: false,
            commit: 0,
            released: 0,
            parked: false,
            poisoned: false,
            park_pos: None,
            park_rescan: false,
            retry_at: 0,
            park_comsub: false,
            park_stale: false,
            at_word_start: true,
        }
    }

    pub(super) fn feed(&mut self, text: &str) {
        self.chars.extend(text.chars());
    }

    /// Release the committed output not yet handed out.
    pub(super) fn take_output(&mut self) -> String {
        let out: String = self.chars[self.released..self.commit].iter().collect();
        self.released = self.commit;
        out
    }

    pub(super) fn drive(&mut self, final_pass: bool) {
        self.parked = false;
        if self.poisoned {
            self.parked = true;
            self.park_stale = true;
            return;
        }
        if !final_pass
            && self.park_rescan
            && self.park_pos == Some(self.pos)
            && self.chars.len() < self.retry_at
        {
            self.parked = true;
            self.park_stale = true;
            return;
        }
        self.park_stale = false;
        let mut rescan_park = false;
        let mut comsub_park = false;
        while self.pos < self.chars.len() {
            let pos = self.pos;
            // The `$` arms below read one and two chars ahead; a `$` at
            // the very edge of the fed text has no decidable arm yet.
            if self.chars[pos] == '$'
                && !final_pass
                && (pos + 1 >= self.chars.len()
                    || (self.chars[pos + 1] == '{' && pos + 2 >= self.chars.len()))
            {
                self.parked = true;
                break;
            }
            match self.chars[pos] {
                ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => {
                    self.pos = pos + 1;
                    self.at_word_start = true;
                }
                // parse.y:3631 shell_getc: `#' at a token start discards to
                // EOL outside every quote state; the same rule as the batch
                // walker (expand_comsub_alias_bodies). Without this, an
                // apostrophe in a comment ("modernish's") opens a phantom
                // string that parks the phase across whole spans of input.
                '#' if self.at_word_start => {
                    if !final_pass && !self.chars[pos..].contains(&'\n') {
                        self.parked = true;
                        break;
                    }
                    while self.pos < self.chars.len() && self.chars[self.pos] != '\n' {
                        self.pos += 1;
                    }
                }
                '\\' => {
                    if pos + 1 >= self.chars.len() && !final_pass {
                        self.parked = true;
                        break;
                    }
                    self.pos = (pos + 2).min(self.chars.len());
                    self.at_word_start = false;
                }
                '$' if self.chars.get(pos + 1) == Some(&'$') => {
                    self.pos = pos + 2;
                    self.at_word_start = false;
                }
                '$' if self.chars.get(pos + 1) == Some(&'\'') => {
                    // ANSI-C `$'...'`: `\'` inside is an escaped quote, not
                    // the close — single_quote_end would end it at `')`.
                    self.pos = skip_ansi_quote(&self.chars, pos + 2);
                    self.at_word_start = false;
                }
                '\'' if !self.in_double => match single_quote_end(&self.chars, pos) {
                    Some(end) => {
                        self.pos = end;
                        self.at_word_start = false;
                    }
                    None if !final_pass => {
                        self.parked = true;
                        rescan_park = true;
                        break;
                    }
                    None => {
                        self.pos = self.chars.len();
                        self.at_word_start = false;
                    }
                },
                '"' => {
                    self.in_double = !self.in_double;
                    self.pos = pos + 1;
                    self.at_word_start = false;
                }
                '`' if !self.in_double => match backtick_end(&self.chars, pos) {
                    Some(end) => {
                        self.pos = end;
                        self.at_word_start = false;
                    }
                    None if !final_pass => {
                        self.parked = true;
                        rescan_park = true;
                        break;
                    }
                    None => {
                        self.pos = self.chars.len();
                        self.at_word_start = false;
                    }
                },
                '$' if self.chars.get(pos + 1) == Some(&'(') => {
                    // Park BEFORE any mutation while the unit's extent
                    // is not decidable from the fed text; once the
                    // extent is real, every extent the splice derives
                    // either closes inside the fed text too (identical
                    // to the batch run) or misses — which poisons.
                    if !final_pass
                        && crate::lexer::skip_parenthesized_unit_corrected(&self.chars, pos + 1)
                            .is_none()
                    {
                        self.parked = true;
                        rescan_park = true;
                        comsub_park = true;
                        break;
                    }
                    COMSUB_EXTENT_MISS.with(|flag| flag.set(false));
                    let mut changed = false;
                    let mut dummy_marks = Vec::new();
                    let mut dummy_records = Vec::new();
                    self.pos = splice_substitution_body(
                        &mut self.chars,
                        pos,
                        self.lookup,
                        self.posix,
                        &mut changed,
                        &mut dummy_marks,
                        &mut dummy_records,
                        extent_paren_tracked,
                    );
                    self.at_word_start = false;
                    if !final_pass && COMSUB_EXTENT_MISS.with(|flag| flag.get()) {
                        self.poisoned = true;
                        self.parked = true;
                        break;
                    }
                }
                '$' if self.chars.get(pos + 1) == Some(&'{')
                    && self
                        .chars
                        .get(pos + 2)
                        .copied()
                        .is_some_and(crate::lexer::is_funsub_char) =>
                {
                    if !final_pass && skip_funsub_body(&self.chars, pos + 1).is_none() {
                        self.parked = true;
                        rescan_park = true;
                        comsub_park = true;
                        break;
                    }
                    COMSUB_EXTENT_MISS.with(|flag| flag.set(false));
                    let mut changed = false;
                    let mut dummy_marks = Vec::new();
                    let mut dummy_records = Vec::new();
                    self.pos = splice_substitution_body(
                        &mut self.chars,
                        pos,
                        self.lookup,
                        self.posix,
                        &mut changed,
                        &mut dummy_marks,
                        &mut dummy_records,
                        extent_funsub_tracked,
                    );
                    self.at_word_start = false;
                    if !final_pass && COMSUB_EXTENT_MISS.with(|flag| flag.get()) {
                        self.poisoned = true;
                        self.parked = true;
                        break;
                    }
                }
                _ => {
                    self.pos = pos + 1;
                    self.at_word_start = false;
                }
            }
            self.commit = self.pos;
        }
        if self.parked {
            self.park_pos = Some(self.pos);
            self.park_rescan = rescan_park;
            self.park_comsub = comsub_park;
            if rescan_park {
                self.retry_at = retry_deadline(self.chars.len(), self.pos);
            }
        } else {
            self.park_pos = None;
            self.park_rescan = false;
            self.park_comsub = false;
        }
    }
}
