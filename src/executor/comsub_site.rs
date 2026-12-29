//! Per-occurrence identity for command-substitution heredoc diagnostics.
use super::{ComsubSiteFrame, ComsubSiteMark, Executor};
use std::{cell::Cell, ops::Deref};

#[derive(Debug, Default)]
pub(super) struct ComsubSiteState {
    pub(super) frame: Cell<Option<ComsubSiteFrame>>,
    pub(super) mark: Cell<Option<ComsubSiteMark>>,
}

// Hold the original borrow (shared for redirect targets, exclusive for
// command words and here-strings). Only the frame is scoped. A mark is
// consumed once by the funnel and must never be resurrected on return.
pub(super) struct FrameScope<E: Deref<Target = Executor>> {
    pub(super) executor: E,
    saved: Option<ComsubSiteFrame>,
}

impl<E: Deref<Target = Executor>> FrameScope<E> {
    pub(super) fn enter(executor: E, frame: ComsubSiteFrame) -> Self {
        let saved = executor.comsub_site.frame.replace(Some(frame));
        Self { executor, saved }
    }
}

impl<E: Deref<Target = Executor>> Drop for FrameScope<E> {
    fn drop(&mut self) {
        self.executor.comsub_site.frame.set(self.saved);
    }
}

#[cfg(test)]
mod tests;
