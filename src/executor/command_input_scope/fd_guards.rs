use super::*;
use crate::executor::fd_table::FdEntry;

/// Saved descriptor state for a numbered fd opened by a compound command's
/// input redirection (see open_compound_numbered_input_redirects).
pub(in crate::executor) struct SavedNumberedFd {
    pub(super) fd: u32,
    pub(super) entry: Option<FdEntry>,
    pub(super) fd_stdin: Option<String>,
    pub(super) fd_stdin_offset: Option<String>,
    pub(super) fd_dynamic: Option<String>,
    /// rubash#3806: the input bind retires the slot's write arm
    /// (open_input is a wholesale dup2), so the scoped bind clears the
    /// output ledger — but a compound scope RESTORES the pre-command
    /// entry afterwards, write arm and deferred `>(...)` registration
    /// included. Save both output keys with the rest of the slot's
    /// state or the restored endpoint is left pointing at a body that
    /// can never run (same union SavedDynamicClose keeps).
    pub(super) fd_output: Option<String>,
    pub(super) fd_procsub: Option<String>,
    pub(super) fd_closed: Option<String>,
}

impl SavedNumberedFd {
    pub(in crate::executor) fn fd(&self) -> u32 {
        self.fd
    }

    /// The pre-command fd-table entry this snapshot restores.
    pub(in crate::executor) fn saved_entry(&self) -> Option<&FdEntry> {
        self.entry.as_ref()
    }

    /// The pre-command fd-closed marker this snapshot restores.
    pub(in crate::executor) fn saved_fd_closed(&self) -> Option<&String> {
        self.fd_closed.as_ref()
    }
}

/// Saved fd-0 state for a command-scoped input binding: the fd-table slot
/// snapshot plus the FUNCTION_STDIN text-channel pair it may have replaced
/// (see bind_command_fd0_input).
pub(in crate::executor) struct CommandFd0InputGuard {
    pub(super) saved_fd0_entry: Option<FdEntry>,
    pub(super) saved_function_stdin: Option<String>,
    pub(super) saved_function_stdin_offset: Option<String>,
    /// rubash#1141: production schedule of the FUNCTION_STDIN being
    /// shadowed (the rebound text is heredoc/herestring/loop input with
    /// no production timing of its own).
    pub(super) saved_timed_stdin: Option<crate::executor::timed_input::SharedTimedInput>,
    /// rubash#1902: the pipeline-stage fd-0 pipe fact in force when the
    /// bind began; the mirror branch below may clear it (the rebound
    /// mirror supersedes the inter-stage pipe), every other branch
    /// leaves it, and restore puts the entry value back verbatim.
    pub(super) saved_stage_pipe_fact: Option<String>,
    /// rubash#2131: the FD0_MIRROR_FACT in force when the bind began;
    /// the mirror branch below may replace it with the staged source's
    /// own fact, every other branch leaves it, and restore puts the
    /// entry value back verbatim.
    pub(super) saved_mirror_fact: Option<String>,
    /// rubash#1141: when fd 0 was bound to a process-substitution
    /// stream's endpoint, the stream's registered path — restore writes
    /// the endpoint's consumed offset back into the stream.
    pub(super) procsub_stream_path: Option<std::path::PathBuf>,
}

impl SavedOutputFd {
    pub(in crate::executor) fn fd(&self) -> u32 {
        self.fd
    }

    /// The pre-command fd-table entry this snapshot restores.
    pub(in crate::executor) fn saved_entry(&self) -> Option<&FdEntry> {
        self.entry.as_ref()
    }

    /// The pre-command fd-closed marker this snapshot restores.
    pub(in crate::executor) fn saved_fd_closed(&self) -> Option<&String> {
        self.fd_closed.as_ref()
    }
}

/// Whether a fixed move entry's (`N>&M-` / `N<&M-`) source close,
/// performed by the compound binders, earns a snapshot in the
/// scope's saved set — i.e. whether the scope's restore may bring
/// the caller's source descriptor back (rubash#2612).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::executor) enum MoveSourceSave {
    /// An in-shell scope (function call, builtin, compound command):
    /// GNU's undoable rule — do_redirection_internal adds the
    /// source's undo record, add_undo_redirect (redir_fd,
    /// r_close_this, -1) at redir.c:1175, only when the redirector
    /// is open at the entry's walk position (the
    /// `fcntl (redirector, F_GETFD, 0) != -1` test at redir.c:1173).
    /// With an inactive redirector the close has no undo record and
    /// the caller's source stays closed after the scope unwinds.
    GnuUndoable,
    /// A fork-emulation scope (the same-exe script face, whose
    /// segmented binds land on the shared table in place of a
    /// forked child's own): the scope is a process boundary, so
    /// every mutation the binder performs must be restored — the
    /// source is snapshotted unconditionally.
    RestoreAlways,
}

/// Saved descriptor state for an fd rebound by a compound command's
/// output redirection (see open_compound_output_redirects).
pub(in crate::executor) struct SavedOutputFd {
    pub(super) fd: u32,
    pub(super) entry: Option<FdEntry>,
    /// dup2 snapshot record (FdTable::stdout_alias_generation) that went
    /// with the saved entry; restored together so an inner scope's
    /// `2>/dev/null` cannot drop a `2>&1` binding's generation
    /// (rubash#223).
    pub(super) alias_generation: Option<Option<usize>>,
    pub(super) fd_output: Option<String>,
    pub(super) fd_procsub: Option<String>,
    pub(super) fd_closed: Option<String>,
}

/// rubash#2614: pre-command state of a descriptor the compound scope's
/// `{var}` pass is about to close (a move-form dup source, or the fd a
/// `{var}<&-` / `{var}>&-` entry names). GNU registers every descriptor
/// mutation of a command's redirections as a reversible undo record
/// (redir.c do_redirections: add_undo_redirect / add_undo_close_redirect;
/// the r_move_* dup case saves the source it is about to close,
/// add_undo_redirect (redir_fd, r_close_this, -1)) and undo_redirections
/// replays the whole chain when the command finishes — closes are
/// mutations like any other, there is no per-kind restore set to forget
/// one. The compound scope instead restores per-kind saved sets, and
/// its sets covered only the numbered openers' slots, so a close the
/// `{var}` applier performed in the table (defer_closes=false) leaked
/// into the parent shell. This snapshot is the scope's undo record for
/// those closes; its field set is the union of SavedNumberedFd and
/// SavedOutputFd because the applier's close (close_persistent_fd)
/// destroys the table entry, the alias generation, and every per-fd
/// ledger key in both directions.
pub(in crate::executor) struct SavedDynamicClose {
    pub(super) fd: u32,
    pub(super) entry: Option<FdEntry>,
    pub(super) alias_generation: Option<Option<usize>>,
    pub(super) fd_stdin: Option<String>,
    pub(super) fd_stdin_offset: Option<String>,
    pub(super) fd_dynamic: Option<String>,
    pub(super) fd_output: Option<String>,
    pub(super) fd_procsub: Option<String>,
    pub(super) fd_closed: Option<String>,
}
