use super::super::builtin_table::BuiltinRow;
use super::{valid_identifier, valid_number, DiagSink, Prolog, EX_BADUSAGE, EX_USAGE};
use std::fmt;
use std::io;

/// One of the standard diagnostic skeletons (`builtins/common.c`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiagKind {
    /// `sh_invalidopt`: `"{errstr}: invalid option"` — the errstr
    /// is the sign + the one character (`"-z"`, `"+z"`).
    InvalidOpt(String),
    /// `sh_needarg`: `"{errstr}: option requires an argument"`.
    NeedArg(String),
    /// `sh_neednumarg`: `"{errstr}: numeric argument required"`.
    NeedNumArg(String),
    /// `sh_invalidnum`: `"{s}: invalid number"` (with the octal /
    /// hex variants for `0…` / `0x…` prefixes).
    InvalidNum(String),
    /// `sh_invalidid`: `` "`{s}': not a valid identifier" ``.
    InvalidId(String),
    /// `sh_readonly`: `"{s}: readonly variable"`.
    Readonly(String),
    /// `sh_erange`: `"{s}: {desc} out of range"`, or `"{desc} out
    /// of range"` when the name is absent.
    Erange(Option<String>, String),
    /// `sh_badpid`: `` "`{s}': not a pid or valid job spec" ``.
    BadPid(String),
    /// `sh_nojobs`: `"{s}: no job control"`, or `"no job control"`.
    NoJobs(Option<String>),
    /// `sh_restricted`: `"{s}: restricted"`, or `"restricted"`.
    Restricted(Option<String>),
    /// `no_args`: `"too many arguments"`.
    TooManyArgs,
    /// The no-arguments error for builtins that take none beyond
    /// what was given (`builtin_error("too many arguments")` is
    /// `TooManyArgs`; this is the bare `"no arguments"` shape used
    /// where a builtin requires at least one operand).
    NoArgs,
}

/// How far `numeric_arg`'s failure unwinds (`get_numeric_arg`'s
/// `fatal` parameter, `common.c:488-520`): `0` returns to the
/// caller, `1` exits the shell, `2` discards the current command.
/// The unwind itself is the caller's job (there is no `setjmp`
/// here); the level is carried so the caller can act on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumericFatal {
    /// `fatal == 0`: return `None`, no status set.
    Soft,
    /// `fatal == 1`: abort the shell (`EXITPROG`).
    ExitShell,
    /// `fatal == 2`: discard the current command (`DISCARD`).
    AbortCommand,
}

/// The single diagnostic voice for one builtin call.
///
/// A `Diag` records diagnostics in order and renders them when
/// the dispatcher flushes it (`flush_with`, after the call):
/// the prolog is supplied there, by the dispatcher, so a call
/// that emits no diagnostic never pays for one — building a
/// prolog costs ~7µs per call in a debug build (~11 HashMap
/// lookups + string clones), which the E4 gate cannot absorb on
/// the fast builtins (Stage-2 ④ Phase 2). The sink is bound
/// once, at the dispatch point, to the command's own stderr.
pub struct Diag<'a> {
    row: &'a BuiltinRow,
    sink: &'a mut dyn DiagSink,
    status: i32,
    /// Diagnostics recorded but not yet rendered, in order: the
    /// line body without the prolog (`{name}: {body}\n`), plus
    /// whether the prolog prefixes it — `usage()` lines never
    /// carry one (`builtin_usage` has no prolog, common.c:128).
    pending: Vec<(bool, String)>,
}

impl<'a> Diag<'a> {
    pub fn new(row: &'a BuiltinRow, sink: &'a mut dyn DiagSink) -> Self {
        Diag {
            row,
            sink,
            status: 0,
            pending: Vec::new(),
        }
    }

    /// The exit status implied by the diagnostics emitted so far
    /// (`EX_USAGE` once a getopt-family error has fired, else 0).
    pub fn status(&self) -> i32 {
        self.status
    }

    /// Whether any diagnostic is recorded and unflushed.
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Render every recorded diagnostic into the sink, in order,
    /// each prefixed with the prolog — except `usage()` lines,
    /// which never carry one. The prolog is built by the caller
    /// and supplied here, exactly once per flush; when nothing is
    /// pending the closure is never called, so a diagnostic-free
    /// call costs one `is_empty` check and nothing more. The
    /// dispatcher must call this after the call and before the
    /// sink is read; a `Diag` dropped with pending diagnostics
    /// loses them (the discard-sink predicates rely on that).
    pub fn flush_with(&mut self, prolog: impl FnOnce() -> Prolog) {
        if self.pending.is_empty() {
            return;
        }
        let head = prolog().render();
        self.flush_with_head(&head);
    }

    /// Render pending diagnostics with an already-rendered prolog
    /// head. The immediate writers (`err_readonly`, the declare
    /// layer's `bare_diag_line`) flush through here first so a
    /// diagnostic recorded earlier in the same call still precedes
    /// a later immediate line in the byte stream — without it the
    /// pending line would land after the immediate one at flush
    /// time (Stage-2 ④ Phase 4).
    pub fn flush_with_head(&mut self, head: &str) {
        for (with_prolog, body) in self.pending.drain(..) {
            if with_prolog {
                self.sink.write_str(&format!("{head}{body}"));
            } else {
                self.sink.write_str(&body);
            }
        }
    }

    /// The row this handle speaks for.
    pub fn row(&self) -> &'a BuiltinRow {
        self.row
    }

    /// The raw diagnostic sink, for diagnostics that carry their own
    /// prefix and cannot speak through the standard `{prolog}{name}:`
    /// skeleton — the readonly-variable bind errors (`err_readonly`,
    /// error.c:453), which are `{prefix}VAR: readonly variable` with
    /// no builtin name and a gnu_errfmt-aware prefix of their own.
    /// The caller must not write a standard builtin diagnostic
    /// through this handle (that is what `free` is for).
    ///
    /// Direct sink writes bypass the pending queue: they land in
    /// the buffer immediately, while recorded diagnostics land at
    /// flush time. A caller that mixes the two in one call must
    /// ensure no diagnostic is pending when it writes — in
    /// practice the only user (`pushd`'s readonly bind errors)
    /// runs only on paths where none can be: a failed scan
    /// returns before any bind, and a failed `chdir` returns
    /// before any bind, so the bind errors only ever fire on a
    /// clean-scan success path with an empty queue.
    pub fn sink(&mut self) -> &mut dyn DiagSink {
        self.sink
    }

    /// Render one standard skeleton: `{prolog}{name}: {body}\n`.
    /// The getopt family (`InvalidOpt` / `NeedArg` / `NeedNumArg`)
    /// also sets `EX_USAGE`, matching the `.def` loops' `default:`
    /// arm (`builtin_usage(); return (EX_USAGE);`). The line is
    /// recorded, not written: `flush_with` renders it (with the
    /// prolog) after the call, in order.
    pub fn error(&mut self, kind: DiagKind) {
        match kind {
            DiagKind::InvalidOpt(_) | DiagKind::NeedArg(_) | DiagKind::NeedNumArg(_) => {
                self.status = EX_USAGE;
            }
            _ => {}
        }
        self.report(kind);
    }

    /// The same skeleton written without touching the status: for
    /// diagnostics whose outcome the caller decides (`numeric_arg`'s
    /// fatality — GNU's `get_numeric_arg` prints `sh_neednumarg`
    /// and returns 0, and only the caller sets the status).
    pub fn report(&mut self, kind: DiagKind) {
        let body = match &kind {
            DiagKind::InvalidOpt(s) => format!("{s}: invalid option"),
            DiagKind::NeedArg(s) => format!("{s}: option requires an argument"),
            DiagKind::NeedNumArg(s) => format!("{s}: numeric argument required"),
            DiagKind::InvalidNum(s) => {
                let msg = if s.len() >= 2 && s.starts_with('0') && s.as_bytes()[1].is_ascii_digit()
                {
                    "invalid octal number"
                } else if s.starts_with("0x") {
                    "invalid hex number"
                } else {
                    "invalid number"
                };
                format!("{s}: {msg}")
            }
            DiagKind::InvalidId(s) => format!("`{s}': not a valid identifier"),
            DiagKind::Readonly(s) => format!("{s}: readonly variable"),
            DiagKind::Erange(name, desc) => match name {
                Some(n) => format!("{n}: {desc} out of range"),
                None => format!("{desc} out of range"),
            },
            DiagKind::BadPid(s) => format!("`{s}': not a pid or valid job spec"),
            DiagKind::NoJobs(name) => match name {
                Some(n) => format!("{n}: no job control"),
                None => "no job control".to_string(),
            },
            DiagKind::Restricted(name) => match name {
                Some(n) => format!("{n}: restricted"),
                None => "restricted".to_string(),
            },
            DiagKind::TooManyArgs => "too many arguments".to_string(),
            DiagKind::NoArgs => "no arguments".to_string(),
        };
        let line = format!("{}: {body}\n", self.row.name);
        self.pending.push((true, line));
    }

    /// `builtin_usage` (`common.c:128-137`): `{name}: usage:
    /// {short_doc}` — with NO prolog. A row with no help topic
    /// (`env`) prints nothing: there is no short doc to print.
    /// Recorded like any other line (in order); `flush_with`
    /// renders it without the prolog.
    pub fn usage(&mut self) {
        if let Some(short) = self.row.doc.short_doc() {
            let line = format!("{}: usage: {short}\n", self.row.name);
            self.pending.push((false, line));
        }
    }

    /// `get_numeric_arg` (`common.c:488-520`): read a numeric
    /// argument from the operand words. A leading `--` word is
    /// skipped (`ISOPTION(word, '-')`, `common.h:26` — exactly the
    /// two-character word, not any `-X` word); with no word the
    /// count defaults to 1. On an invalid number `sh_neednumarg`
    /// fires for the word and `None` is returned (the status is set
    /// to `EX_BADUSAGE` unless `fatal` is `Soft`). Extra words
    /// after the numeric one fire `TooManyArgs` and return `None` —
    /// GNU's `no_args` jumps, so the caller must not proceed.
    pub fn numeric_arg(&mut self, words: &[String], fatal: NumericFatal) -> Option<i64> {
        let mut words = words;
        if let Some(first) = words.first() {
            if first == "--" {
                words = &words[1..];
            }
        }
        let Some(arg) = words.first() else {
            return Some(1);
        };
        let Some(value) = valid_number(arg) else {
            self.report(DiagKind::NeedNumArg(arg.clone()));
            if fatal != NumericFatal::Soft {
                self.status = EX_BADUSAGE;
            }
            return None;
        };
        if words.len() > 1 {
            self.report(DiagKind::TooManyArgs);
            if fatal != NumericFatal::Soft {
                self.status = EX_BADUSAGE;
            }
            return None;
        }
        Some(value)
    }

    /// `sh_invalidid` (`general.c`'s `valid_identifier`): true
    /// when `name` is a valid identifier, else the diagnostic and
    /// false.
    pub fn check_identifier(&mut self, name: &str) -> bool {
        if valid_identifier(name) {
            true
        } else {
            self.error(DiagKind::InvalidId(name.to_string()));
            false
        }
    }

    /// An OS error on `ctx` (a path or operand): `{prolog}{name}:
    /// {ctx}: {strerror}\n`, with the canonical GNU strerror text
    /// (`posix_errors::message` — never `(os error N)`, never a
    /// localized message). The status is the caller's business.
    /// Recorded, not written (see `error`).
    pub fn os_error(&mut self, ctx: &str, err: &io::Error) {
        let text = crate::posix_errors::message(err);
        let line = format!("{}: {ctx}: {text}\n", self.row.name);
        self.pending.push((true, line));
    }

    /// `err_readonly` (`error.c:453`): the bind-layer diagnostic
    /// `{prefix}VAR: readonly variable` with no builtin name and a
    /// gnu_errfmt-aware prefix of its own. Written immediately to
    /// the sink like `sink()` lines — the caller supplies the
    /// already-rendered prefix (the assignment machinery's
    /// `error_prefix`, the declare layer's flush prolog) and must
    /// flush pending diagnostics first when order matters (see
    /// `bare_diag_line` in `builtins::declare`).
    pub fn err_readonly(&mut self, error_prefix: &str, name: &str) {
        // Flush first: this line writes immediately, so a diagnostic
        // recorded earlier in the same call must precede it.
        self.flush_with_head(error_prefix);
        let line = format!("{error_prefix}{name}: readonly variable\n");
        self.sink.write_str(&line);
    }

    /// A non-standard diagnostic body through the same prolog and
    /// sink: `{prolog}{name}: {message}\n`. Recorded, not written
    /// (see `error`).
    pub fn free(&mut self, args: fmt::Arguments<'_>) {
        let line = format!("{}: {}\n", self.row.name, args);
        self.pending.push((true, line));
    }
}
