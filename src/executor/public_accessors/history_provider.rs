//! Host-supplied history provider adapters and stamp-ledger synchronization.

use super::super::Executor;

impl Executor {
    pub fn set_history_provider(&mut self, provider: crate::history::SharedHistoryProvider) {
        self.history_provider = Some(provider);
    }

    /// Whether a host HistoryProvider owns the interactive history list.
    /// builtins/history.def reads the shell's ONE list; an installed
    /// provider IS that list (job_builtins execute_history's provider
    /// precedence encodes it), so grouped-reader scratch sessions must key
    /// their install on this and never shadow it (unixwin/niubash#508).
    pub(crate) fn has_history_provider(&self) -> bool {
        self.history_provider.is_some()
    }

    /// Snapshot of the host-installed history provider's list (oldest to
    /// newest), for interactive history expansion. `None` when no provider
    /// is installed — the engine's session history is the list then.
    pub(crate) fn history_provider_snapshot(&mut self) -> Option<Vec<String>> {
        let provider = self.history_provider.as_ref()?.clone();
        let entries = provider.borrow_mut().entries().unwrap_or_default();
        Some(entries)
    }

    /// Reconcile the dispatch-time stamp ledger with the provider list's
    /// current length (niubash#646). GNU stamps an entry at its add
    /// (readline/history.c hist_inittime, history.c:322-333); the engine
    /// observed adds fill the ledger tail with the observation-time stamp
    /// and removals truncate it. Position-level corrections for mid-list
    /// surgery are done at the mutating site (`history -d`), which mirrors
    /// the exact index operations onto the ledger before calling this.
    pub(crate) fn sync_provider_stamp_ledger(&mut self) {
        let Some(provider) = self.history_provider.as_ref().cloned() else {
            return;
        };
        let len = match provider.borrow_mut().entries() {
            Ok(entries) => entries.len(),
            Err(_) => return,
        };
        let mut ledger = self.provider_stamp_ledger.borrow_mut();
        ledger.truncate(len);
        while ledger.len() < len {
            ledger.push(crate::history::SessionHistory::now_stamp());
        }
    }

    /// The effective per-entry stamps for the provider list (niubash#646).
    /// `None` when no provider is installed. The host's own stamp channel
    /// (`HistoryProvider::entry_timestamps`, niubash#622) wins when it is
    /// aligned with the list and carries at least one stamp; otherwise the
    /// engine's dispatch-time ledger stands in (synced first), so a host
    /// predating the channel still gets GNU's interactive shape: every
    /// listed entry carries a stamp (the unloaded-file entry takes its
    /// read time, histfile.c add_history → hist_inittime — a listed
    /// entry never renders the stamp-less `??` in a stamping shell).
    pub(crate) fn provider_history_stamps(&mut self) -> Option<Vec<String>> {
        let provider = self.history_provider.as_ref()?.clone();
        {
            let mut provider = provider.borrow_mut();
            let entries = provider.entries().unwrap_or_default();
            let host = provider.entry_timestamps();
            if host.len() == entries.len() && host.iter().any(|stamp| !stamp.is_empty()) {
                return Some(host);
            }
        }
        self.sync_provider_stamp_ledger();
        Some(self.provider_stamp_ledger.borrow().clone())
    }

    /// Rewrite the provider's most recent entry while it is still the raw
    /// line the host's editor recorded before execution — the interactive
    /// pre_process_line counterpart of bashhist.c maybe_add_history:
    /// `Some(text)` records the expansion in the raw line's place (GNU
    /// records the expanded line), `None` removes it (a failed expansion
    /// records nothing). No-op when no provider is installed or the last
    /// entry is no longer `raw`.
    pub(crate) fn history_provider_replace_last(&mut self, raw: &str, replacement: Option<String>) {
        let Some(provider) = self.history_provider.as_ref().cloned() else {
            return;
        };
        let Ok(mut entries) = provider.borrow_mut().entries() else {
            return;
        };
        if entries.last().map(String::as_str) != Some(raw) {
            return;
        }
        match replacement {
            Some(text) => {
                let last = entries.len() - 1;
                entries[last] = text;
            }
            None => {
                entries.pop();
            }
        }
        let _ = provider.borrow_mut().replace(entries);
        // Count-preserving rewrite keeps the stamp; the None arm dropped an
        // entry — the ledger tail goes with it.
        self.sync_provider_stamp_ledger();
    }

    /// Remove the provider's most recent entry unconditionally (the
    /// interactive recording veto — see
    /// script_driver::interactive_history_veto_recording). No-op when the
    /// list is empty or no provider is installed.
    pub(crate) fn history_provider_drop_last(&mut self) {
        let Some(provider) = self.history_provider.as_ref().cloned() else {
            return;
        };
        let Ok(mut entries) = provider.borrow_mut().entries() else {
            return;
        };
        entries.pop();
        let _ = provider.borrow_mut().replace(entries);
        // The vetoed entry's stamp goes with it (GNU: a line recorded only
        // outside remember_on_history never reaches add_history, so it
        // never got a stamp to drop).
        self.sync_provider_stamp_ledger();
    }
}
