use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

mod file_fd;
mod record_scan;

pub(crate) use file_fd::FileFd;
pub(crate) use record_scan::{FdRecordScan, FdScanAction};

#[derive(Debug, Clone)]
pub(crate) struct TextInput {
    pub(super) data: Vec<u8>,
    pub(super) offset: usize,
    /// rubash#1141: production schedule of this materialized stream
    /// (process-substitution bodies), judged against the armed read
    /// deadline in `read_bytes` — see timed_input.rs.
    pub(super) timing: Option<crate::executor::timed_input::SharedTimedInput>,
    /// rubash#2502: the on-disk file this buffered copy was
    /// materialized FROM, when the replaced endpoint was a regular
    /// file that an alias-spelling open re-opens fresh
    /// (`FileFd::reopens_fresh`). The stage-0 materialization
    /// (pipeline_exec::materialize_stage0_alias_source) replaces a
    /// drained handle-backed endpoint with this copy; without the
    /// origin, the descriptor's identity is lost and a later
    /// `< /dev/fd/N` open of the same slot falls to the copy's
    /// remainder instead of GNU's fresh open of the file
    /// (redir.c:725 — the alias spelling is a plain open of the
    /// magic link). Only the stage-0 materialization sets it; every
    /// other TextInput (heredocs, mirrors, channels) leaves it None.
    pub(super) origin_path: Option<PathBuf>,
    /// rubash#4729: the live carrier hand-out of this stream, when a
    /// background / procsub / coproc child was handed the stream
    /// through `FdTable::materialize_ambient_text_fd` and the
    /// hand-out's consumption has not been fully written back yet.
    /// Cursor consultations fold the carrier's real consumption back
    /// first (`FdTable::sync_text_handout`): GNU's shared offset
    /// moves only when a process actually reads, so the hand-out
    /// alone must not move it — the rubash#4720 item-4 hand-out
    /// drain did, emptying streams whose child never read.
    pub(super) handout: Option<TextHandout>,
    /// rubash#4696: when `promote_ambient_numbered_text_inputs` promotes
    /// this stream to a kernel `FileFd`, record it here so any alias
    /// parked on a redirect save stack adopts the same `FileFd` when
    /// restored.
    pub(in crate::executor) promoted: Option<Rc<FileFd>>,
}

/// rubash#4729: one live hand-out of a text stream to a child
/// through the materialized carrier file (see
/// `FdTable::materialize_ambient_text_fd`). The carrier is a real
/// file whose kernel position the child's duplicate shares — GNU's
/// shared open file description — so the child's consumption is
/// observable after the fact as the carrier position's advance.
/// `base` is the parent cursor at hand-out time; carrier position
/// 0 corresponds to `base`.
#[derive(Debug, Clone)]
pub(crate) struct TextHandout {
    pub(super) carrier: Rc<FileFd>,
    pub(super) base: usize,
}

impl TextInput {
    /// rubash#2385: append bytes at the stream's tail — the write
    /// half of a complementary-end open (see
    /// `FdWriteEndpoint::PipeChannel`). The read cursor never moves:
    /// GNU's write() into a pipe lands behind every byte already in
    /// the stream, consumed or not (probe y05: a partially-read
    /// stream serves its remainder first, then the appended bytes).
    pub(crate) fn append_bytes(&mut self, bytes: &[u8]) {
        self.data.extend_from_slice(bytes);
    }

    /// A fresh in-memory stream over already-materialized bytes
    /// (the mapfile record source's shared cursor, rubash#3660).
    pub(crate) fn from_data(data: Vec<u8>) -> Self {
        Self {
            data,
            offset: 0,
            timing: None,
            origin_path: None,
            handout: None,
            promoted: None,
        }
    }

    pub(crate) fn data(&self) -> &[u8] {
        &self.data
    }

    pub(crate) fn offset(&self) -> usize {
        self.offset
    }

    pub(crate) fn set_offset(&mut self, offset: usize) {
        self.offset = offset;
    }
}

/// rubash#2385: one complementary (write) end of an in-memory byte
/// channel — a handle onto the SAME `TextInput` queue a read
/// endpoint serves. Identity is the queue allocation itself
/// (pointer equality): two ends are "the same endpoint" exactly
/// when they append to the same stream, which is what the endpoint
/// equality consumers (dup bookkeeping, target merging) mean.
#[derive(Debug, Clone)]
pub(crate) struct PipeChannelEnd(pub Rc<RefCell<TextInput>>);

impl PipeChannelEnd {
    /// Append at the shared queue's tail (see
    /// `TextInput::append_bytes`).
    pub(crate) fn append(&self, bytes: &[u8]) {
        self.0.borrow_mut().append_bytes(bytes);
    }
}

impl PartialEq for PipeChannelEnd {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PipeChannelEnd {}

#[derive(Debug, Clone)]
pub(crate) enum FdReadEndpoint {
    Text(Rc<RefCell<TextInput>>),
    File(Rc<FileFd>),
    InheritedProcessStdin,
    ProcessSubstitution(Rc<RefCell<TextInput>>),
    CoprocStdout {
        pid: u32,
        fd: Rc<FileFd>,
    },
    /// A descriptor bound to a DIRECTORY (rubash#1937): GNU's open of
    /// a directory succeeds (O_RDONLY) and every read fails EISDIR —
    /// the read builtin reports `read error: Is a directory`
    /// (read.def:911). The variant exists for the Windows synthetic
    /// -link bind of /proc/self/cwd, where no directory handle can be
    /// opened at all: the bind succeeds with this endpoint and reads
    /// fabricate the EISDIR failure, so the in-shell readers report
    /// exactly GNU's shape. Off Windows a real directory FileFd
    /// serves the same descriptor.
    Directory,
}

#[derive(Debug, Clone)]
pub(crate) enum FdWriteEndpoint {
    Stdout,
    Stderr,
    File(Rc<FileFd>),
    CoprocStdin {
        pid: u32,
        fd: Rc<FileFd>,
    },
    ProcessSubstitution {
        path: PathBuf,
        command: String,
        /// rubash#1022: fork-placeholder pid registered as $! for a
        /// persistent `>(...)` output substitution (set at open, completed
        /// at close). `None` for the per-command temp form, whose $! is
        /// registered with its finished status at finish time instead.
        /// Bookkeeping only — excluded from endpoint identity below.
        procsub_pid: Option<u32>,
    },
    /// rubash#1898: an fd bound to /dev/full. The bind succeeds;
    /// every write fails ENOSPC, which the write faces render through
    /// sh_chkwrite (`<name>: write error: No space left on device`,
    /// builtins/common.c:320-334). No Windows handle has that failure
    /// profile, so the endpoint is carried symbolically and the
    /// faces produce the failure — the registry's answer travels
    /// with the descriptor instead of being re-derived per face.
    FullDevice,
    /// rubash#2385: the complementary (write) end of an in-memory
    /// byte channel — the write-mode open of a pipe read end whose
    /// stream the fd model materialized (`FdReadEndpoint::Text` /
    /// `::ProcessSubstitution`). GNU's open() of the fd's magic link
    /// attaches to the pipe's other end in the kernel (redir.c
    /// redir_open's plain open, redir.c:725); a materialized stream
    /// has no kernel pipe, so the write end is a handle onto the SAME
    /// queue: writes append at the tail through the shared Rc, reads
    /// consume from the shared cursor. Minted only by the alias
    /// layer's complementary resolver
    /// (`Executor::fd_alias_complementary_write_endpoint`), never by
    /// a dup — `>&N` of a read end keeps failing EBADF exactly like
    /// GNU's dup2 of a read-only description.
    PipeChannel(PipeChannelEnd),
    /// rubash#2042: an fd bound to a 0644-class synthetic /proc
    /// content entry (`/proc/self/status`, `/proc/<pid>/cmdline`).
    /// The open succeeds (procfs 0644) and every WRITE fails EINVAL —
    /// procfs content files without a write handler answer
    /// `write error: Invalid argument` (measured on real procfs,
    /// bash 5.3.20: `echo hi >&3` after `exec 3<>/proc/self/status`
    /// fails with rc 1 in the writer's name). No Windows handle
    /// reproduces a per-write EINVAL, so — exactly like FullDevice —
    /// the endpoint is carried symbolically and the in-shell write
    /// faces produce the failure. The read side stays the generated
    /// snapshot byte channel; the failed write never alters what a
    /// later read serves (GNU's observable too).
    ProcContentWrite,
}

impl FdReadEndpoint {
    /// rubash#4696: when a `TextInput` was promoted in place to a kernel
    /// `FileFd` (for example inside a command substitution or sibling
    /// `saved_table` copy), follow the promotion pointer so parent/sibling
    /// tables and redirect save records share the same OS open-file
    /// description and read offset.
    pub(crate) fn resolve_promoted(&self) -> Self {
        match self {
            Self::Text(text_rc) => text_rc
                .borrow()
                .promoted
                .clone()
                .map(Self::File)
                .unwrap_or_else(|| self.clone()),
            other => other.clone(),
        }
    }

    /// rubash#2212: the (handle, path label) backing this endpoint for
    /// cross-process fd delivery when the endpoint names one of the
    /// process's own standard descriptors. GNU's forked children
    /// inherit the descriptor itself (execute_cmd.c fork inheritance;
    /// subst.c:6362 for the process_substitute fork), but the symbolic
    /// endpoint carries no FileFd, so the delivery transports resolve
    /// it to the process standard handle at spawn time. `None` for
    /// endpoints that carry their own FileFd and for endpoints with
    /// no descriptor behind them (Text snapshots, carriers — those
    /// ride their own delivery passes).
    pub(crate) fn standard_backing(&self) -> Option<(crate::fd::HANDLE, &'static str)> {
        match self {
            FdReadEndpoint::InheritedProcessStdin => {
                Some((crate::fd::process_std_handle(0), "ambient:stdin"))
            }
            _ => None,
        }
    }
}

impl FdWriteEndpoint {
    /// rubash#2212: the write-side twin of
    /// `FdReadEndpoint::standard_backing` — a `N>&1` / `N>&2` dup binds
    /// the shell's own stdout/stderr description into the table as
    /// the symbolic Stdout/Stderr endpoint (bats' `exec 3<&1` in
    /// bats_tee is the driving shape).
    pub(crate) fn standard_backing(&self) -> Option<(crate::fd::HANDLE, &'static str)> {
        match self {
            FdWriteEndpoint::Stdout => Some((crate::fd::process_std_handle(1), "ambient:stdout")),
            FdWriteEndpoint::Stderr => Some((crate::fd::process_std_handle(2), "ambient:stderr")),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct FdEntry {
    pub(crate) read: Option<FdReadEndpoint>,
    pub(crate) write: Option<FdWriteEndpoint>,
    pub(crate) closed: bool,
    pub(crate) dynamic: bool,
}

impl FdEntry {
    /// rubash#3706: clone this entry with every kernel-backed
    /// endpoint replaced by a fresh duplicate of its descriptor
    /// (same open file description, shared offset) — the undo-save
    /// form. A plain Rc clone shares the descriptor the bind-time
    /// retire (`retire_read_arm` / `retire_write_arm`, rubash#3213)
    /// closes when the scope's redirect binds, so a scope that saved
    /// the clone restores a dead entry; the duplicate keeps the saved
    /// descriptor alive until the scope's restore replays it, exactly
    /// like GNU's `fcntl (fd, F_DUPFD, SHELL_FD_BASE)` save
    /// (redir.c:965/1082/1144). Only the File-backed endpoints carry
    /// a kernel descriptor (File, CoprocStdout/CoprocStdin); text,
    /// directory, marker and channel endpoints are in-memory or
    /// symbolic and clone exactly. A `<>` pair's two arms share one
    /// Rc (open_readwrite_pair); that sharing is preserved — the
    /// write arm reuses the read arm's duplicate — so closing one
    /// direction still retires the shared descriptor.
    pub(crate) fn dup_file_endpoints(
        &self,
        slots: &mut crate::fd::DupSlots,
    ) -> std::io::Result<Self> {
        let resolved_read = self.read.as_ref().map(FdReadEndpoint::resolve_promoted);
        let read = match &resolved_read {
            // A retired kernel endpoint is already dead — its descriptor
            // number may have been recycled onto an unrelated file, so
            // there is no live descriptor to duplicate; share the dead
            // endpoint like a symbolic one (rubash#3865). Duplicating it
            // would fcntl whatever now owns the number and silently bind
            // the snapshot to the wrong open file description.
            Some(FdReadEndpoint::File(file)) if !file.is_retired() => {
                Some(FdReadEndpoint::File(file.duplicate_into(slots)?))
            }
            Some(FdReadEndpoint::CoprocStdout { pid, fd }) if !fd.is_retired() => {
                Some(FdReadEndpoint::CoprocStdout {
                    pid: *pid,
                    fd: fd.duplicate_into(slots)?,
                })
            }
            other => other.clone(),
        };
        let write = match &self.write {
            Some(FdWriteEndpoint::File(file)) if !file.is_retired() => {
                // A `<>` pair shares ONE open file description
                // between its arms (open_readwrite_pair mints a
                // single Rc for both); reuse the read arm's
                // duplicate so the saved entry preserves that
                // sharing — closing one direction must retire the
                // shared descriptor, as GNU's close(2) closes the
                // whole descriptor.
                match (&self.read, &read) {
                    (Some(FdReadEndpoint::File(orig)), Some(FdReadEndpoint::File(dup)))
                        if Rc::ptr_eq(orig, file) =>
                    {
                        Some(FdWriteEndpoint::File(dup.clone()))
                    }
                    _ => Some(FdWriteEndpoint::File(file.duplicate_into(slots)?)),
                }
            }
            Some(FdWriteEndpoint::CoprocStdin { pid, fd }) if !fd.is_retired() => {
                Some(FdWriteEndpoint::CoprocStdin {
                    pid: *pid,
                    fd: fd.duplicate_into(slots)?,
                })
            }
            other => other.clone(),
        };
        Ok(Self {
            read,
            write,
            closed: self.closed,
            dynamic: self.dynamic,
        })
    }
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MaterializedFd {
    pub(crate) read: Option<MaterializedRead>,
    pub(crate) write: Option<MaterializedWrite>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MaterializedRead {
    Bytes(Vec<u8>),
    InheritedProcessStdin,
    File(PathBuf),
    CoprocStdout(u32),
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MaterializedWrite {
    Stdout,
    Stderr,
    File(PathBuf),
    CoprocStdin(u32),
    ProcessSubstitution { path: PathBuf, command: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FdError {
    Closed,
}

/// rubash#3917: one placement undo record (see
/// FdTable::placement_undo): the kernel number a placement dup2
/// landed on, and the displaced occupant's saved duplicate
/// (None when the number was free — rollback then just closes
/// the number).
#[derive(Debug, Clone)]
pub(crate) struct PlacementUndo {
    pub(crate) fd: u32,
    pub(crate) displaced: Option<crate::fd::HANDLE>,
}

impl PartialEq for FdReadEndpoint {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => Rc::ptr_eq(a, b),
            (Self::File(a), Self::File(b)) => Rc::ptr_eq(a, b),
            (Self::InheritedProcessStdin, Self::InheritedProcessStdin) => true,
            (Self::ProcessSubstitution(a), Self::ProcessSubstitution(b)) => Rc::ptr_eq(a, b),
            (Self::CoprocStdout { pid: a, .. }, Self::CoprocStdout { pid: b, .. }) => a == b,
            _ => false,
        }
    }
}

impl PartialEq for FdWriteEndpoint {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Stdout, Self::Stdout) | (Self::Stderr, Self::Stderr) => true,
            // rubash#1898: /dev/full endpoints are interchangeable.
            (Self::FullDevice, Self::FullDevice) => true,
            // rubash#2042: all 0644-class synthetic /proc write binds
            // are interchangeable, like the device class above.
            (Self::ProcContentWrite, Self::ProcContentWrite) => true,
            (Self::File(a), Self::File(b)) => Rc::ptr_eq(a, b),
            // rubash#2385: channel identity is the shared queue
            // (PipeChannelEnd's own pointer equality).
            (Self::PipeChannel(a), Self::PipeChannel(b)) => a == b,
            (Self::CoprocStdin { pid: a, .. }, Self::CoprocStdin { pid: b, .. }) => a == b,
            (
                Self::ProcessSubstitution {
                    path: p1,
                    command: c1,
                    ..
                },
                Self::ProcessSubstitution {
                    path: p2,
                    command: c2,
                    ..
                },
            ) => p1 == p2 && c1 == c2,
            _ => false,
        }
    }
}

impl FdReadEndpoint {
    /// rubash#2602: perform the per-endpoint effect of
    /// [`FdTable::consume_all_text`] on this endpoint directly: a File
    /// endpoint's handle seeks to end, a buffered (Text /
    /// ProcessSubstitution) endpoint's shared cursor advances to its
    /// end. The deferred operand finish (DevOperandMaterialization's
    /// Drop) holds endpoint clones, not table access, so it settles
    /// through this; the endpoints are Rc-shared with the table's
    /// entries, so the effect is the same object the table would have
    /// advanced. Returns the buffered cursor for the Text arms, like
    /// consume_all_text.
    pub(crate) fn consume_deferred(&self) -> Option<usize> {
        match self {
            FdReadEndpoint::File(file) => {
                let _ = crate::fd::seek_end(file.handle);
                None
            }
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => {
                let mut input = input.borrow_mut();
                input.offset = input.data.len();
                Some(input.offset)
            }
            _ => None,
        }
    }

    pub(crate) fn bytes(input: Vec<u8>) -> Self {
        Self::Text(Rc::new(RefCell::new(TextInput {
            data: input,
            offset: 0,
            timing: None,
            origin_path: None,
            handout: None,
            promoted: None,
        })))
    }

    /// rubash#2502: a buffered copy that stands in for a drained
    /// regular-file endpoint (the stage-0 alias materialization) —
    /// the copy remembers the file it was drained from so an
    /// alias-spelling open of the slot can still re-open that file
    /// fresh, exactly as GNU's open of /dev/fd/N does against the
    /// live descriptor (redir.c:725).
    pub(crate) fn bytes_with_origin(input: Vec<u8>, origin_path: Option<PathBuf>) -> Self {
        Self::Text(Rc::new(RefCell::new(TextInput {
            data: input,
            offset: 0,
            timing: None,
            origin_path,
            handout: None,
            promoted: None,
        })))
    }

    /// rubash#2502: the file a buffered copy was materialized from
    /// (see `bytes_with_origin`); None for every other endpoint.
    pub(crate) fn text_origin_path(&self) -> Option<PathBuf> {
        match self {
            Self::Text(text) => text.borrow().origin_path.clone(),
            _ => None,
        }
    }

    /// rubash#3945: zero-timeout readiness of a materialized text stream.
    /// A stream carrying a production schedule stands for GNU's live pipe
    /// (rubash#1141): ready only once a byte past the stream's own offset
    /// has arrived on the schedule's virtual clock. An unscheduled stream
    /// is fully materialized — the temp-file shape GNU reads heredocs and
    /// herestrings from — and always ready. `None` for every non-text
    /// endpoint: the caller polls those kernel objects directly.
    pub(crate) fn timed_text_stream_ready(&self) -> Option<bool> {
        match self {
            Self::Text(input) | Self::ProcessSubstitution(input) => {
                let input = input.borrow();
                let timing = input.timing.clone()?;
                let ready = timing.borrow().available_now(input.offset);
                Some(ready)
            }
            _ => None,
        }
    }

    pub(crate) fn text(input: impl Into<String>) -> Self {
        Self::bytes(input.into().into_bytes())
    }

    pub(crate) fn process_substitution(input: impl Into<String>) -> Self {
        Self::ProcessSubstitution(Rc::new(RefCell::new(TextInput {
            data: input.into().into_bytes(),
            offset: 0,
            timing: None,
            origin_path: None,
            handout: None,
            promoted: None,
        })))
    }

    /// Byte-payload form of `process_substitution` — a substitution body
    /// may produce arbitrary bytes (rubash#355 fd-carried words).
    pub(crate) fn process_substitution_bytes(input: Vec<u8>) -> Self {
        Self::ProcessSubstitution(Rc::new(RefCell::new(TextInput {
            data: input,
            offset: 0,
            timing: None,
            origin_path: None,
            handout: None,
            promoted: None,
        })))
    }
}
