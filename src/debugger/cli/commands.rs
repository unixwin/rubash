use std::io::Write;

use super::{
    render_where, split_head, BreakpointResolution, CliStopLoop, DebugSession, PendingEval,
    PowerMode, StepArming, StopInfo, StopLoopOutcome, StopReason, HELP,
};
use crate::debugger::{breakpoints, dap, file_identity, inspect};

impl CliStopLoop {
    pub(super) fn command_loop(&mut self, session: &mut DebugSession) -> StopLoopOutcome {
        loop {
            let _ = write!(self.out, "({}-dbg) ", self.shell_name);
            let _ = self.out.flush();
            // `source`d lines are served before the terminal
            // stream (design 9.5/10 batch driving).
            let raw = match self.sourced.pop_front() {
                Some(line) => line,
                None => {
                    let mut raw = String::new();
                    match self.input.read_line(&mut raw) {
                        Ok(0) | Err(_) => {
                            // EOF on the command stream is `quit`
                            // (design 9.3).
                            let _ = writeln!(self.out);
                            return self.quit(session);
                        }
                        _ => {}
                    }
                    raw
                }
            };
            let text = raw.trim();
            if text.is_empty() {
                continue;
            }
            if let Some(outcome) = self.command(session, text) {
                return outcome;
            }
        }
    }

    /// Run one command line. `None` keeps the loop reading;
    /// `Some` is the outcome that ends this serve.
    fn command(&mut self, session: &mut DebugSession, text: &str) -> Option<StopLoopOutcome> {
        let (head, rest) = split_head(text);
        match head {
            "help" | "h" => {
                self.line(HELP);
            }
            "break" | "b" => self.set_breakpoint(session, rest, false),
            "tbreak" => self.set_breakpoint(session, rest, true),
            "enable" => self.set_enabled(session, rest, true),
            "disable" => self.set_enabled(session, rest, false),
            "delete" => self.delete(session, rest),
            "clear" => self.clear(session, rest),
            "step" | "s" => return Some(StopLoopOutcome::Resume(StepArming::StepInto)),
            "step+" => {
                // Scope the arming to this stop's file identity.
                let scope = Self::stop_location(session)
                    .map(|(file, _)| file_identity(&file))
                    .unwrap_or_else(|| self.program.clone());
                session.set_step_file_scope(Some(scope));
                return Some(StopLoopOutcome::Resume(StepArming::StepInFile));
            }
            "step-" => {
                let depth = session
                    .last_stop()
                    .map(|stop| stop.frame_depth)
                    .unwrap_or(0);
                return Some(StopLoopOutcome::Resume(StepArming::StepOutOfFrame {
                    frame_depth: depth,
                }));
            }
            "next" | "n" => {
                let depth = session
                    .last_stop()
                    .map(|stop| stop.frame_depth)
                    .unwrap_or(0);
                return Some(StopLoopOutcome::Resume(StepArming::StepOver {
                    max_depth: depth,
                }));
            }
            "finish" => {
                let depth = session
                    .last_stop()
                    .map(|stop| stop.frame_depth)
                    .unwrap_or(0);
                return Some(StopLoopOutcome::Resume(StepArming::Finish {
                    frame_depth: depth,
                }));
            }
            "return" => {
                let stop = session.last_stop().cloned().unwrap_or_else(StopInfo::entry);
                if stop.frame_depth == 0 && stop.reason == StopReason::Entry {
                    self.line("return: not inside a function or sourced file");
                    return None;
                }
                let status = if rest.is_empty() {
                    None
                } else {
                    match rest.parse::<i32>() {
                        Ok(value) => Some(value),
                        Err(_) => {
                            self.line(&format!("return: '{rest}' is not a status"));
                            return None;
                        }
                    }
                };
                return Some(StopLoopOutcome::ForceReturn(status));
            }
            "continue" | "c" => return Some(StopLoopOutcome::Resume(StepArming::Continue)),
            "quit" | "q" | "exit" => return Some(self.quit(session)),
            "kill" => return Some(self.kill(session)),
            "where" | "bt" | "backtrace" => match session.inspection() {
                Some(snapshot) => {
                    let rendered = render_where(snapshot);
                    self.line(&rendered);
                }
                None => self.line("where: no inspection snapshot at this stop"),
            },
            "frame" => self.select_frame(session, rest),
            "up" => self.move_frame(session, 1),
            "down" => self.move_frame(session, -1),
            "list" | "l" => self.list(session, rest),
            "print" | "p" => return self.print(session, rest),
            "eval" => {
                if rest.is_empty() {
                    self.line("eval: a command text is required");
                    return None;
                }
                return Some(self.evaluate(
                    PowerMode::Explicit,
                    rest.to_string(),
                    PendingEval::Quiet,
                ));
            }
            "set" => return self.set(session, rest),
            "info" => self.info(session, rest),
            "exceptions" => self.exceptions(session, rest),
            "show" => {
                if rest == "listsize" {
                    self.line(&format!("listsize: {}", self.listsize));
                } else {
                    self.line(&format!("show: unknown setting '{rest}'"));
                }
            }
            "tty" => {
                self.line("tty: the debugger command stream (never the debuggee's stdin)");
            }
            "source" => self.source_commands(rest),
            other => {
                self.line(&format!("unknown command '{other}' — try 'help'"));
            }
        }
        None
    }

    /// `source <file>`: queue a file's lines as debugger
    /// commands (design 9.5/10 — the batch driver for golden
    /// sessions; command files come from files, not the
    /// terminal). The file's lines run before anything already
    /// queued, so a nested `source` completes before its
    /// sourcer's remaining lines; when the queue drains, the
    /// terminal stream resumes.
    fn source_commands(&mut self, rest: &str) {
        let path = rest.trim();
        if path.is_empty() {
            self.line("source: a command file path is required");
            return;
        }
        match std::fs::read_to_string(path) {
            Ok(text) => {
                for line in text.lines().rev() {
                    self.sourced.push_front(line.to_string());
                }
            }
            Err(error) => {
                self.line(&format!("source: cannot read '{path}': {error}"));
            }
        }
    }

    fn set_breakpoint(&mut self, session: &mut DebugSession, rest: &str, one_shot: bool) {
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

    fn set_enabled(&mut self, session: &mut DebugSession, rest: &str, enabled: bool) {
        let ids = parse_ids(session, rest);
        for id in ids {
            session.breakpoints_mut().set_enabled(id, enabled);
        }
    }

    fn delete(&mut self, session: &mut DebugSession, rest: &str) {
        if rest.is_empty() {
            session.breakpoints_mut().clear();
            self.line("all breakpoints deleted");
            return;
        }
        for id in parse_ids(session, rest) {
            session.breakpoints_mut().remove(id);
        }
    }

    fn clear(&mut self, session: &mut DebugSession, rest: &str) {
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

    fn select_frame(&mut self, session: &DebugSession, rest: &str) {
        let Some(snapshot) = session.inspection() else {
            self.line("frame: no inspection snapshot at this stop");
            return;
        };
        let Ok(index) = rest.parse::<usize>() else {
            self.line(&format!("frame: '{rest}' is not a frame number"));
            return;
        };
        let Some(frame) = snapshot.frames.get(index) else {
            self.line(&format!(
                "frame: only {} frame(s) at this stop",
                snapshot.frames.len()
            ));
            return;
        };
        self.frame = index;
        self.line(&format!(
            "#{index} {} at {}:{}",
            frame.function, frame.source, frame.line
        ));
    }

    fn move_frame(&mut self, session: &DebugSession, delta: i32) {
        let Some(snapshot) = session.inspection() else {
            self.line("frame: no inspection snapshot at this stop");
            return;
        };
        let target = self.frame as i32 + delta;
        if target < 0 || target as usize >= snapshot.frames.len() {
            self.line("frame: no such frame");
            return;
        }
        self.frame = target as usize;
        let frame = &snapshot.frames[self.frame];
        self.line(&format!(
            "#{} {} at {}:{}",
            self.frame, frame.function, frame.source, frame.line
        ));
    }

    fn list(&mut self, session: &DebugSession, rest: &str) {
        let (file, center) = if let Ok(line) = rest.parse::<u32>() {
            let file = Self::stop_location(session)
                .map(|(file, _)| file)
                .unwrap_or_else(|| self.program.clone());
            (file, line)
        } else {
            match Self::stop_location(session) {
                Some(pair) => pair,
                None => (self.program.clone(), 1),
            }
        };
        let Some(lines) = self.source_lines(&file).cloned() else {
            self.line(&format!("list: cannot read {file}"));
            return;
        };
        let half = (self.listsize / 2).max(1);
        let start = center.saturating_sub(half as u32).max(1);
        let end = (center + half as u32).min(lines.len() as u32);
        for number in start..=end {
            let marker = if number == center { "=>" } else { "  " };
            let text = &lines[(number - 1) as usize];
            self.line(&format!("{number:>5} {marker} {text}"));
        }
    }

    fn print(&mut self, session: &DebugSession, rest: &str) -> Option<StopLoopOutcome> {
        let text = rest.trim();
        if text.is_empty() {
            self.line("print: an expression is required");
            return None;
        }
        // A bare variable name renders from the stop's snapshot
        // through the views (arrays whole, unset named) — the
        // same rendering the watch machinery uses.
        if is_bare_name(text) {
            if let Some(snapshot) = session.inspection() {
                if let Some(variable) = snapshot.variable(text) {
                    let rendered = inspect::render_watch_value(variable)
                        .unwrap_or_else(|| "unset".to_string());
                    self.line(&format!("{text} = {rendered}"));
                    return None;
                }
            }
        }
        Some(self.evaluate(PowerMode::Implicit, text.to_string(), PendingEval::Print))
    }

    fn set(&mut self, session: &mut DebugSession, rest: &str) -> Option<StopLoopOutcome> {
        let (head, tail) = split_head(rest);
        match head {
            "args" => {
                let words: Vec<&str> = tail.split_whitespace().collect();
                let mut text = String::from("set --");
                for word in words {
                    text.push(' ');
                    text.push_str(&dap::shell_single_quote(word));
                }
                Some(self.evaluate(PowerMode::Explicit, text, PendingEval::Quiet))
            }
            "var" => {
                // `set var <name> = <expr>` desugars to the one
                // write-back path: a real assignment evaluated
                // explicitly (design 7.6).
                let tail = tail.trim();
                let Some(eq) = tail.find('=') else {
                    self.line("set var: expected 'set var <name> = <expression>'");
                    return None;
                };
                let name = tail[..eq].trim();
                let expr = tail[eq + 1..].trim();
                if !is_bare_name(name) || expr.is_empty() {
                    self.line("set var: expected 'set var <name> = <expression>'");
                    return None;
                }
                Some(self.evaluate(
                    PowerMode::Explicit,
                    format!("{name}={expr}"),
                    PendingEval::Quiet,
                ))
            }
            "listsize" => {
                match tail.parse::<usize>() {
                    Ok(value) if value > 0 => self.listsize = value,
                    _ => self.line(&format!("set listsize: '{tail}' is not a positive count")),
                }
                None
            }
            "exceptions" => {
                self.exceptions(session, tail);
                None
            }
            _ => {
                self.line(&format!(
                    "set: unknown setting '{head}' (args | var | listsize | exceptions)"
                ));
                None
            }
        }
    }
}

#[path = "commands_info.rs"]
mod commands_info;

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

fn is_bare_name(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}
