//! Breakpoint resolution (debugger design sections 5.1/5.2; WP-8).
//!
//! Resolution answers one question per entry — *can this
//! breakpoint fire?* — from the syntax views of the files the
//! engine has parsed so far ([`crate::api::syntax`]) plus the set
//! of function names the runtime has been seen to define. The
//! verdicts are the design's three states:
//!
//! - **Verified**: the target exists — a line the seam can stop on,
//!   or a function whose definition has appeared.
//! - **Unverified, with reason**: the target provably cannot fire.
//!   The two reason strings are the design's own (section 5.1):
//!   "no command on this line" and "DEBUG trap never fires on this
//!   line". A dead line is reported, never silently accepted.
//! - **Pending**: the question cannot be answered yet — the file
//!   has not been parsed, or the function has not been defined.
//!   Pending is the state of a function breakpoint set before its
//!   definition appears (section 5.2); it resolves the moment the
//!   definition shows up, in a parsed unit's syntax view or at the
//!   function's entry seam.
//!
//! Files parse incrementally, so a line verdict is only as strong
//! as the view behind it: "no command on this line" is pronounced
//! only for a line inside a parsed unit's span, or once the
//! file's reader has reached its end
//! ([`DebugSession::note_syntax_file_complete`]). A line beyond
//! every parsed unit is pending, not dead — its unit may not have
//! been read yet.
//!
//! Timing rules, chosen so a frontend always learns the truth
//! exactly once:
//!
//! - An entry inserted through [`DebugSession::set_line_breakpoint`]
//!   / [`DebugSession::set_function_breakpoint`] is adjudicated
//!   synchronously at insertion, against the views already
//!   registered. No event is emitted for the insertion verdict —
//!   the caller is holding the new entry and reads its state
//!   directly.
//! - Every *later* change — a view registration that proves or
//!   kills a pending entry, a runtime definition note — goes
//!   through [`DebugSession::apply_resolution`], which emits
//!   [`DebugEvent::BreakpointResolved`] (DE-11) exactly when the
//!   state actually changes.
//!
//! Resolution is reporting, not gating: an unverified or pending
//! entry still occupies its table slot, and the consult's hit
//! accounting does not consult resolution state. Views only grow
//! (a file's parsed units accumulate), so verdicts move
//! monotonically toward verified — except that a line first judged
//! "no command" can be re-judged if a later unit of the same file
//! attributes a command to it, which re-adjudication handles by
//! simply recomputing from the grown view.

use super::breakpoints::{BreakpointId, BreakpointResolution, BreakpointTarget};
use super::event::DebugEvent;
use super::session::DebugSession;
use crate::api::syntax::{LineClass, SyntaxView};

/// The one canonical file identity a spelling resolves to
/// (PLAN row 11; the row-10 DAP residual).
///
/// Breakpoint keys and syntax-view keys are identities, not
/// spellings: the same file reached through a symlink, a relative
/// path, or a Windows 8.3 short name must meet the registration
/// made under any other spelling of it. Every registration and
/// every query in the session core converges here — frontends
/// never normalize (and never guess by basename); the DAP
/// adapter's own bridge helper produces this same value for the
/// paths it canonicalizes, so the two sides meet by construction.
///
/// - A spelling that names an existing file canonicalizes
///   through the filesystem (symlinks and short names resolve;
///   the Windows extended-length prefix is stripped).
/// - A spelling whose file does not exist (yet) falls back to a
///   lexical absolutization against the process cwd with `.` /
///   `..` components collapsed, so a pending entry still has one
///   stable key. Caveat, shared with bashdb: a relative spelling
///   is anchored at the cwd in force when it is keyed; the
///   session's own cwd starts at the launch cwd and the process
///   cwd does not follow the debuggee's `cd` (G-02 model).
/// - Pseudo-sources (spellings starting with `<`, e.g.
///   `<debugger>`) are not files and pass through unchanged.
///
/// Idempotent: the identity of an identity is itself.
pub(crate) fn file_identity(spelling: &str) -> String {
    if spelling.starts_with('<') {
        return spelling.to_string();
    }
    if let Ok(path) = std::fs::canonicalize(spelling) {
        return identity_path_string(&path);
    }
    let path = std::path::Path::new(spelling);
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path.to_path_buf(),
        }
    };
    let mut out = std::path::PathBuf::new();
    for component in absolute.components() {
        use std::path::Component;
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir => out.push(std::path::MAIN_SEPARATOR.to_string()),
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::Normal(part) => out.push(part),
        }
    }
    identity_path_string(&out)
}

/// An identity string from a path: the native spelling, with the
/// Windows extended-length prefixes the canonicalizer adds
/// mapped back to their ordinary forms (`\\?\C:\…` → `C:\…`,
/// `\\?\UNC\…` → `\\…`).
fn identity_path_string(path: &std::path::Path) -> String {
    let text = path.to_string_lossy().into_owned();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return rest.to_string();
    }
    text
}

/// The design's verdict for a line that carries no command
/// (section 5.1).
pub(crate) const REASON_NO_COMMAND: &str = "no command on this line";
/// The design's verdict for a line whose command the seam never
/// fires at (section 5.1).
pub(crate) const REASON_NEVER_FIRES: &str = "DEBUG trap never fires on this line";

impl DebugSession {
    /// Set a line breakpoint (design 5.1), adjudicated immediately
    /// against the syntax views registered so far: verified for a
    /// stoppable line, unverified with the design's reason for a
    /// dead one, pending when the file has not been parsed yet.
    pub fn set_line_breakpoint(&mut self, file: impl Into<String>, line: u32) -> BreakpointId {
        let file = file_identity(&file.into());
        let id = self.breakpoints_mut().insert_line(&file, line);
        let verdict = self.line_verdict(&file, line);
        self.breakpoints_mut().set_resolution(id, verdict);
        id
    }

    /// Set a function breakpoint (design 5.2). A name already
    /// proven defined — by a registered syntax view or by a runtime
    /// definition note — verifies immediately; any other name is
    /// pending, never an error, and resolves when the definition
    /// appears.
    pub fn set_function_breakpoint(&mut self, name: impl Into<String>) -> BreakpointId {
        let name = name.into();
        let id = self.breakpoints_mut().insert_function(&name);
        if self.function_is_defined(&name) {
            self.breakpoints_mut()
                .set_resolution(id, BreakpointResolution::Verified);
        }
        id
    }

    /// Register the syntax view of one parsed reader unit (built
    /// by the executor at the two file-backed group sites) and
    /// re-adjudicate every entry the grown knowledge touches: all
    /// line entries for the view's file, and all function entries
    /// (any file's view may prove a name). Changes emit DE-11.
    pub fn register_syntax_view(&mut self, mut view: SyntaxView) {
        // Registration keys by canonical identity (row 11): a
        // unit parsed under one spelling serves the entries set
        // under every spelling of the same file.
        view.file = file_identity(&view.file);
        let file = view.file.clone();
        match self.syntax_views.get_mut(&file) {
            Some(existing) => existing.merge(view),
            None => {
                self.syntax_views.insert(file.clone(), view);
            }
        }
        self.readjudicate_lines_for_file(&file);
        let function_ids: Vec<BreakpointId> = self
            .breakpoints()
            .iter()
            .filter(|entry| matches!(entry.target, BreakpointTarget::Function { .. }))
            .map(|entry| entry.id)
            .collect();
        for id in function_ids {
            self.readjudicate_function(id);
        }
    }

    /// Note that a file's reader reached its end (called by the
    /// group drivers when their read loop finishes normally): from
    /// here on, a line no parsed unit covered is soundly "no
    /// command on this line" rather than pending. Line entries for
    /// the file re-adjudicate, with DE-11 on any change.
    pub fn note_syntax_file_complete(&mut self, file: &str) {
        let file = file_identity(file);
        let view = self
            .syntax_views
            .entry(file.clone())
            .or_insert_with(|| SyntaxView {
                file: file.clone(),
                ..SyntaxView::default()
            });
        if view.complete {
            return;
        }
        view.mark_complete();
        self.readjudicate_lines_for_file(&file);
    }

    /// Recompute the verdict of every line entry bound to `file`
    /// and apply the results (DE-11 on change).
    fn readjudicate_lines_for_file(&mut self, file: &str) {
        let line_ids: Vec<BreakpointId> = self
            .breakpoints()
            .iter()
            .filter(|entry| {
                matches!(
                    &entry.target,
                    BreakpointTarget::Line { file: f, .. } if f == file
                )
            })
            .map(|entry| entry.id)
            .collect();
        for id in line_ids {
            if let Some(entry) = self.breakpoints().get(id) {
                if let BreakpointTarget::Line { file, line } = &entry.target {
                    let verdict = self.line_verdict(file, *line);
                    self.apply_resolution(id, verdict);
                }
            }
        }
    }

    /// Note that a function definition has been observed at
    /// runtime (the entry seam consult calls this for the function
    /// being entered: a name with no syntax view — defined by
    /// `eval`, say — is proven defined by its first entry).
    /// Pending entries for the name verify, with DE-11.
    pub fn note_function_defined(&mut self, name: &str) {
        if !self.defined_functions.insert(name.to_string()) {
            return;
        }
        let ids: Vec<BreakpointId> = self
            .breakpoints()
            .iter()
            .filter(|entry| {
                matches!(
                    &entry.target,
                    BreakpointTarget::Function { name: n } if n == name
                )
            })
            .map(|entry| entry.id)
            .collect();
        for id in ids {
            self.readjudicate_function(id);
        }
    }

    /// Whether any registered view or runtime note proves `name`
    /// is defined.
    fn function_is_defined(&self, name: &str) -> bool {
        self.defined_functions.contains(name)
            || self
                .syntax_views
                .values()
                .any(|view| view.function_site(name).is_some())
    }

    /// The verdict for one line of one file, from the views alone.
    fn line_verdict(&self, file: &str, line: u32) -> BreakpointResolution {
        let Some(view) = self.syntax_views.get(file) else {
            return BreakpointResolution::Pending;
        };
        match view.classify_line(line) {
            LineClass::Stoppable => BreakpointResolution::Verified,
            LineClass::CommandOnly => BreakpointResolution::Unverified {
                reason: REASON_NEVER_FIRES.to_string(),
            },
            LineClass::NoCommand => {
                // Sound only where the view's knowledge reaches:
                // inside a parsed unit's span, or anywhere once
                // the file has been read to its end. Beyond that
                // the line's unit may simply not be parsed yet.
                if view.complete || view.covers_line(line) {
                    BreakpointResolution::Unverified {
                        reason: REASON_NO_COMMAND.to_string(),
                    }
                } else {
                    BreakpointResolution::Pending
                }
            }
        }
    }

    /// Recompute one function entry's verdict and apply it.
    fn readjudicate_function(&mut self, id: BreakpointId) {
        let verdict = match self.breakpoints().get(id).map(|entry| &entry.target) {
            Some(BreakpointTarget::Function { name }) => {
                if self.function_is_defined(name) {
                    BreakpointResolution::Verified
                } else {
                    BreakpointResolution::Pending
                }
            }
            _ => return,
        };
        self.apply_resolution(id, verdict);
    }

    /// Install a verdict, emitting DE-11 when — and only when —
    /// the state actually changes.
    fn apply_resolution(&mut self, id: BreakpointId, verdict: BreakpointResolution) {
        let changed = self
            .breakpoints()
            .get(id)
            .is_some_and(|entry| entry.resolution != verdict);
        if changed {
            self.breakpoints_mut().set_resolution(id, verdict.clone());
            self.emit(DebugEvent::BreakpointResolved {
                id,
                resolution: verdict,
            });
        }
    }
}

#[cfg(test)]
mod tests;
