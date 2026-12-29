//! Per-append producer capture timing builder for [`TimedInput`].

use super::TimedInput;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Per-append arrival events recorded while one producer runs, split by
/// capture sink. Compound stages and substitution bodies assemble their
/// output as `field capture ++ thread capture` (in that order), so the
/// thread sink's lengths are offset by the field sink's totals when the
/// recording is finished. Each event stores both the raw byte length and
/// the transport-text length of the sink buffer: pipeline consumers read
/// transport text (FUNCTION_STDIN), fd-table consumers read raw bytes.
#[derive(Debug, Default)]
pub(crate) struct CaptureTiming {
    started: Option<Instant>,
    field: Vec<(usize, usize, Duration)>,
    thread: Vec<(usize, usize, Duration)>,
    /// `(raw, text)` totals of the prefix (field) sink, snapshotted at
    /// the assembly merge point; falls back to the field sink's final
    /// totals when no merge point ran.
    prefix: Option<(usize, usize)>,
}

impl CaptureTiming {
    pub(crate) fn new() -> Self {
        Self {
            started: Some(Instant::now()),
            ..Self::default()
        }
    }

    /// Record one append to the field capture: `appended` is the byte
    /// slice just written, `raw_len` the sink buffer's new total. The
    /// text total accrues the append's isolated transport-text width
    /// (exact unless an append splits a multi-byte character across the
    /// boundary, a ±few-bytes approximation confined to that append).
    pub(crate) fn note_field(&mut self, appended: &[u8], raw_len: usize) {
        if let Some(started) = self.started {
            let elapsed = started.elapsed();
            let text_len = self.field.last().map(|&(_, t, _)| t).unwrap_or(0)
                + crate::executor::substitution_metadata::bytes_to_shell_text(appended).len();
            if self.field.last().map(|&(r, t, _)| (r, t)) != Some((raw_len, text_len)) {
                self.field.push((raw_len, text_len, elapsed));
            }
        }
    }

    /// Record one append to the thread-local capture (see note_field).
    pub(crate) fn note_thread(&mut self, appended: &[u8], raw_len: usize) {
        if let Some(started) = self.started {
            let elapsed = started.elapsed();
            let text_len = self.thread.last().map(|&(_, t, _)| t).unwrap_or(0)
                + crate::executor::substitution_metadata::bytes_to_shell_text(appended).len();
            if self.thread.last().map(|&(r, t, _)| (r, t)) != Some((raw_len, text_len)) {
                self.thread.push((raw_len, text_len, elapsed));
            }
        }
    }

    /// Snapshot the prefix sink's totals at the field++thread assembly
    /// merge point from the assembled field bytes.
    pub(crate) fn set_prefix(&mut self, field_bytes: &[u8]) {
        self.prefix = Some((
            field_bytes.len(),
            crate::executor::substitution_metadata::bytes_to_shell_text(field_bytes).len(),
        ));
    }

    /// Build the consumer-side schedule. `total` is the assembled
    /// output's length in the requested unit; a closing event at the
    /// production end covers any bytes that bypassed the hooked sinks
    /// (their true arrival is no later than the production end).
    pub(crate) fn finish(
        self,
        total: usize,
        text_units: bool,
        expected_len: usize,
    ) -> Option<TimedInput> {
        let started = self.started?;
        let duration = started.elapsed();
        let pick = |raw: usize, text: usize| if text_units { text } else { raw };
        let (prefix_raw, prefix_text) = self
            .prefix
            .unwrap_or_else(|| self.field.last().map(|&(r, t, _)| (r, t)).unwrap_or((0, 0)));
        let prefix_total = pick(prefix_raw, prefix_text);
        let mut arrivals: Vec<(usize, Duration)> = Vec::new();
        for &(raw, text, elapsed) in &self.field {
            arrivals.push((pick(raw, text), elapsed));
        }
        for &(raw, text, elapsed) in &self.thread {
            arrivals.push((prefix_total + pick(raw, text), elapsed));
        }
        arrivals.sort_by_key(|&(cum, _)| cum);
        // For a given cumulative length keep the EARLIEST arrival: a
        // prefix exists once every append covering it has landed, and
        // appends to one sink are sequential, so the first event that
        // reaches a length is the honest one after merging.
        arrivals.dedup_by(|next, kept| {
            if next.0 == kept.0 {
                kept.1 = kept.1.min(next.1);
                true
            } else {
                false
            }
        });
        if arrivals.last().map(|&(cum, _)| cum).unwrap_or(0) < total {
            arrivals.push((total, duration));
        }
        Some(TimedInput::new(started, duration, arrivals, expected_len))
    }
}

pub(crate) type SharedCaptureTiming = Rc<RefCell<CaptureTiming>>;
