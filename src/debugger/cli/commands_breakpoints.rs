//! Breakpoint management commands for the CLI stop loop.

use super::{CliStopLoop, DebugSession};
use crate::debugger::{breakpoints, BreakpointResolution};

impl CliStopLoop {
    pub(super) fn set_breakpoint(
        &mut self,
        session: &mut DebugSession,
        rest: &str,
        one_shot: bool,
    ) {
        // Optional trailing `if <condition>` (the session's
        // condition machinery, design 5.3).
        let (target, condition) = match rest.find(" if ") {
            Some(index) => (
                rest[..index].trim(),
                Some(rest[index + 4..].trim().to_string()),
            ),
            None => (rest.trim(), None),
        };
        let (id, label) = if target.is_empty() {
            match Self::stop_location(session) {
                Some((file, line)) => {
                    let id = session.set_line_breakpoint(file.clone(), line);
                    (id, format!("{file}:{line}"))
                }
                None => {
                    let id = session.set_line_breakpoint(self.program.clone(), 1);
                    (id, format!("{}:1", self.program))
                }
            }
        } else if let Some((file, line)) = parse_file_line(target) {
            let id = session.set_line_breakpoint(file.to_string(), line);
            (id, format!("{file}:{line}"))
        } else if let Ok(line) = target.parse::<u32>() {
            let file = Self::stop_location(session)
                .map(|(file, _)| file)
                .unwrap_or_else(|| self.program.clone());
            let id = session.set_line_breakpoint(file.clone(), line);
            (id, format!("{file}:{line}"))
        } else {
            let id = session.set_function_breakpoint(target.to_string());
            (id, target.to_string())
        };
        if one_shot {
            if let Some(entry) = session.breakpoints_mut().get_mut(id) {
                entry.one_shot = true;
            }
        }
        if let Some(condition) = condition {
            session.breakpoints_mut().set_condition(id, Some(condition));
        }
        let state = match session.breakpoints().get(id).map(|e| &e.resolution) {
            Some(BreakpointResolution::Verified) => "verified".to_string(),
            Some(BreakpointResolution::Pending) => "pending".to_string(),
            Some(BreakpointResolution::Unverified { reason }) => {
                format!("unverified ({reason})")
            }
            None => "unknown".to_string(),
        };
        let shot = if one_shot { " (one-shot)" } else { "" };
        self.line(&format!(
            "breakpoint {} at {label}: {state}{shot}",
            id.number()
        ));
    }

    pub(super) fn set_enabled(&mut self, session: &mut DebugSession, rest: &str, enabled: bool) {
        let ids = parse_ids(session, rest);
        for id in ids {
            session.breakpoints_mut().set_enabled(id, enabled);
        }
    }

    pub(super) fn delete(&mut self, session: &mut DebugSession, rest: &str) {
        if rest.is_empty() {
            session.breakpoints_mut().clear();
            self.line("all breakpoints deleted");
            return;
        }
        for id in parse_ids(session, rest) {
            session.breakpoints_mut().remove(id);
        }
    }

    pub(super) fn clear(&mut self, session: &mut DebugSession, rest: &str) {
        let (file, line) = if rest.is_empty() {
            match Self::stop_location(session) {
                Some(pair) => pair,
                None => {
                    self.line("clear: no current location");
                    return;
                }
            }
        } else if let Some((file, line)) = parse_file_line(rest) {
            (file.to_string(), line)
        } else if let Ok(line) = rest.parse::<u32>() {
            let file = Self::stop_location(session)
                .map(|(file, _)| file)
                .unwrap_or_else(|| self.program.clone());
            (file, line)
        } else {
            self.line(&format!("clear: cannot parse '{rest}'"));
            return;
        };
        let removed = session.breakpoints_mut().clear_at(&file, line);
        self.line(&format!("cleared {removed} breakpoint(s) at {file}:{line}"));
    }
}

/// Parse `file:line` (the line is the numeric tail after the
/// last colon, so Windows drive spellings survive).
fn parse_file_line(target: &str) -> Option<(&str, u32)> {
    let (file, tail) = target.rsplit_once(':')?;
    let line: u32 = tail.parse().ok()?;
    if file.is_empty() {
        return None;
    }
    Some((file, line))
}

/// Ids named by a command tail; empty means every entry.
fn parse_ids(session: &DebugSession, rest: &str) -> Vec<breakpoints::BreakpointId> {
    if rest.is_empty() {
        return session.breakpoints().iter().map(|entry| entry.id).collect();
    }
    rest.split_whitespace()
        .filter_map(|word| word.parse::<u32>().ok())
        .filter_map(|number| {
            session
                .breakpoints()
                .iter()
                .find(|entry| entry.id.number() == number)
                .map(|entry| entry.id)
        })
        .collect()
}
