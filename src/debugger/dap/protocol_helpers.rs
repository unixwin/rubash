//! DAP capability, breakpoint, path, and event translation helpers.

use std::io::Write;

use super::super::breakpoints::{BreakpointKind, BreakpointResolution, BreakpointTarget};
use super::super::event::{DebugEvent, ExceptionKind};
use super::super::json::Json;
use super::super::session::DebugSession;
use super::{output_category, Shared};

/// The capabilities object of the `initialize` response:
/// exactly the features whose machinery has landed, per
/// section 13's claim-only-when-it-exists rule.
pub(super) fn capabilities() -> Json {
    Json::obj(vec![
        // WP-14: the configuration phase itself.
        ("supportsConfigurationDoneRequest", Json::Bool(true)),
        // Session-core function breakpoints (row 7).
        ("supportsFunctionBreakpoints", Json::Bool(true)),
        // Section 5.3 condition evaluation, in the consult
        // since rows 3-5.
        ("supportsConditionalBreakpoints", Json::Bool(true)),
        // Section 7.6 write-back through the real assignment
        // path (row 8); section 13 claims it when the mapping
        // exists — it does, in this adapter.
        ("supportsSetVariable", Json::Bool(true)),
        // The section 7.5 strict evaluator (row 8, WP-7):
        // section 13 flips this claim in the same change that
        // lands it; the hover context routes Implicit.
        ("supportsEvaluateForHovers", Json::Bool(true)),
        ("supportsTerminateRequest", Json::Bool(true)),
        ("supportTerminateDebuggee", Json::Bool(true)),
        // WP-15 (row 11): the exception filters exist at the
        // operation-set layer — the session stores exactly these
        // ids, both frontends read and write the one set — and
        // the `exceptionInfo` request is answered (with the
        // no-exception-at-this-stop error until the row-12 site
        // producers land). Claimed in the same change that lands
        // the machinery, per section 13's rule.
        ("supportsExceptionInfoRequest", Json::Bool(true)),
        (
            "exceptionBreakpointFilters",
            Json::Array(vec![
                Json::obj(vec![
                    ("filter", Json::from("err-trap")),
                    ("label", Json::from("ERR trap")),
                ]),
                Json::obj(vec![
                    ("filter", Json::from("set -e")),
                    ("label", Json::from("set -e (errexit)")),
                ]),
                Json::obj(vec![
                    ("filter", Json::from("parse-error")),
                    ("label", Json::from("Parse error")),
                ]),
            ]),
        ),
        // Never claimed at this milestone: supportsDataBreakpoints
        // (M3 at the earliest), supportsStepBack / restart (no
        // such session operation).
    ])
}

/// A path as the identity string the engine reports: the
/// native spelling, with the Windows extended-length prefix
/// (`\\?\`) the canonicalizer adds stripped back off.
pub(super) fn path_string(path: &std::path::Path) -> String {
    let text = path.to_string_lossy().into_owned();
    text.strip_prefix(r"\\?\")
        .map(str::to_string)
        .unwrap_or(text)
}

/// The breakpoint identity for a client-supplied path: its
/// canonical form when the file exists, the given string when
/// it does not (the entry then stays Pending against a
/// spelling the engine may report later).
pub(super) fn file_identity(given: &str) -> String {
    match std::fs::canonicalize(given) {
        Ok(path) => path_string(&path),
        Err(_) => given.to_string(),
    }
}

/// Single-quote one word for the run input: the shell's own
/// quoting, `'` escaped as `'\''`. Shared with the CLI frontend
/// (row 11): both frontends build the same run input, so the
/// quoting lives in exactly one place.
pub(crate) fn shell_single_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Apply a `setExceptionBreakpoints` request to the session's
/// filter store (WP-15): the request's `filters` array names
/// filter ids, and the session — the operation-set owner —
/// validates them against the canonical set. Unknown ids come
/// back as the error payload; the previous selection is then
/// untouched (the session rejects as a batch).
pub(super) fn apply_exception_filters(
    session: &mut DebugSession,
    arguments: &Json,
) -> Result<(), Vec<String>> {
    let ids: Vec<String> = arguments
        .get("filters")
        .and_then(Json::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    session.set_exception_filters(ids)
}

/// Replace one source's line breakpoints in the session and
/// render the resulting entries as DAP breakpoint objects.
/// Shared by the configuration phase and the stop loop (a
/// mid-session `setBreakpoints` is the same operation).
pub(super) fn apply_source_breakpoints(
    session: &mut DebugSession,
    identity: &str,
    specs: &[Json],
) -> Vec<Json> {
    let stale: Vec<super::super::breakpoints::BreakpointId> = session
        .breakpoints()
        .iter()
        .filter(|entry| {
            matches!(entry.kind, BreakpointKind::Line)
                && matches!(&entry.target, BreakpointTarget::Line { file, .. } if file == identity)
        })
        .map(|entry| entry.id)
        .collect();
    for id in stale {
        session.breakpoints_mut().remove(id);
    }
    let mut rendered = Vec::new();
    for spec in specs {
        let Some(line) = spec.get("line").and_then(Json::as_i64) else {
            continue;
        };
        if line < 1 {
            rendered.push(Json::obj(vec![
                ("verified", Json::Bool(false)),
                ("message", Json::from("line numbers start at 1")),
            ]));
            continue;
        }
        let id = session.set_line_breakpoint(identity.to_string(), line as u32);
        if let Some(condition) = spec.get("condition").and_then(Json::as_str) {
            if !condition.is_empty() {
                session
                    .breakpoints_mut()
                    .set_condition(id, Some(condition.to_string()));
            }
        }
        // Honest limits, reported on the entry rather than
        // silently dropped or falsely claimed.
        let mut notes = Vec::new();
        if spec.get("hitCondition").is_some() {
            notes.push("hitCondition is not supported");
        }
        if spec.get("logMessage").is_some() {
            notes.push("logMessage is not supported");
        }
        let mut object = render_breakpoint(session, id);
        if !notes.is_empty() {
            if let Json::Object(pairs) = &mut object {
                let note = notes.join("; ");
                match pairs.iter_mut().find(|(key, _)| key == "message") {
                    Some((_, value)) => {
                        if let Json::Str(existing) = value {
                            *existing = format!("{existing}; {note}");
                        }
                    }
                    None => pairs.push(("message".to_string(), Json::from(note))),
                }
            }
        }
        rendered.push(object);
    }
    rendered
}

/// Replace all function breakpoints and render the new set.
pub(super) fn apply_function_breakpoints(session: &mut DebugSession, specs: &[Json]) -> Vec<Json> {
    let stale: Vec<super::super::breakpoints::BreakpointId> = session
        .breakpoints()
        .iter()
        .filter(|entry| matches!(entry.kind, BreakpointKind::Function))
        .map(|entry| entry.id)
        .collect();
    for id in stale {
        session.breakpoints_mut().remove(id);
    }
    let mut rendered = Vec::new();
    for spec in specs {
        let Some(name) = spec.get("name").and_then(Json::as_str) else {
            continue;
        };
        let id = session.set_function_breakpoint(name.to_string());
        rendered.push(render_breakpoint(session, id));
    }
    rendered
}

/// One breakpoint entry as a DAP `Breakpoint` object: the
/// session's adjudicated resolution, reported as-is — Verified
/// becomes `verified: true`; Pending stays unverified with a
/// pending note; Unverified carries the design's reason.
pub(super) fn render_breakpoint(
    session: &DebugSession,
    id: super::super::breakpoints::BreakpointId,
) -> Json {
    let Some(entry) = session.breakpoints().get(id) else {
        return Json::obj(vec![("verified", Json::Bool(false))]);
    };
    let mut pairs = vec![
        ("id", Json::Int(i64::from(id.number()))),
        (
            "verified",
            Json::Bool(matches!(entry.resolution, BreakpointResolution::Verified)),
        ),
    ];
    match &entry.resolution {
        BreakpointResolution::Verified => {}
        BreakpointResolution::Pending => {
            pairs.push((
                "message",
                Json::from("pending: the target has not been parsed or defined yet"),
            ));
        }
        BreakpointResolution::Unverified { reason } => {
            pairs.push(("message", Json::from(reason.clone())));
        }
    }
    match &entry.target {
        BreakpointTarget::Line { file, line } => {
            pairs.push((
                "source",
                Json::obj(vec![
                    ("name", Json::from(source_name(file))),
                    ("path", Json::from(file.clone())),
                ]),
            ));
            pairs.push(("line", Json::Int(i64::from(*line))));
        }
        BreakpointTarget::Function { name } => {
            pairs.push(("name", Json::from(name.clone())));
        }
        BreakpointTarget::Expression { text } => {
            pairs.push(("name", Json::from(text.clone())));
        }
    }
    Json::Object(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// The display name of a source path: its final component.
pub(super) fn source_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

// ---------------------------------------------------------------------
// Event translation (DE catalogue -> DAP wire)
// ---------------------------------------------------------------------

/// Translate one session event into its DAP shape. Two
/// catalogue entries are deliberately NOT translated here:
/// `Stopped` (the serve itself is the stop presentation) and
/// the termination pair (the epilogue owns `exited` /
/// `terminated`, so their order against the final output drain
/// is fixed). `WatchChanged` at the epilogue becomes the
/// section 5.4 console banner; inside a serve it is handled by
/// the stop loop, which also owns the stop-reason rule.
pub(super) fn translate_event<W: Write>(
    shared: &mut Shared<W>,
    event: DebugEvent,
    session: Option<&DebugSession>,
) {
    match event {
        DebugEvent::BreakpointResolved { id, .. } => {
            if let Some(session) = session {
                shared.transport.event(
                    "breakpoint",
                    Some(Json::obj(vec![
                        ("reason", Json::from("changed")),
                        ("breakpoint", render_breakpoint(session, id)),
                    ])),
                );
            }
        }
        DebugEvent::WatchChanged(change) => {
            shared.console(watch_banner(&change));
        }
        DebugEvent::OutputProduced { stream, text } => {
            shared.transport.event(
                "output",
                Some(Json::obj(vec![
                    ("category", Json::from(output_category(stream))),
                    ("output", Json::from(text)),
                ])),
            );
        }
        DebugEvent::ExceptionSite(site) => {
            let kind = match site.kind {
                ExceptionKind::ErrTrap => "ERR trap",
                ExceptionKind::Errexit => "errexit",
                ExceptionKind::ParseError => "parse error",
            };
            let location = site
                .location
                .map(|loc| format!(" at {}:{}", loc.file, loc.line))
                .unwrap_or_default();
            shared.console(format!(
                "exception site: {kind} (status {}){location}\n",
                site.status
            ));
        }
        _ => {}
    }
}

/// The section 5.4 stop banner for one watch change: changed
/// since the last stop — never "written by line N".
pub(super) fn watch_banner(change: &super::super::event::WatchChange) -> String {
    let render = |value: &Option<String>| match value {
        Some(text) => format!("'{text}'"),
        None => "unset".to_string(),
    };
    format!(
        "watch: {} {} → {}\n",
        change.expression,
        render(&change.old_value),
        render(&change.new_value)
    )
}
