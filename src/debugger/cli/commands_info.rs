use super::super::{
    render_dynamic_state, render_info_args, render_variables, split_head, BreakpointKind,
    BreakpointResolution, BreakpointTarget, CliStopLoop, DebugSession, VariablePartition,
    EXCEPTION_FILTER_IDS,
};

impl CliStopLoop {
    /// The WP-15 CLI face of the exception filters: list the
    /// canonical ids with their selection state, or toggle one.
    /// The store is the session's — the same one the DAP
    /// adapter's `setExceptionBreakpoints` writes.
    pub(super) fn exceptions(&mut self, session: &mut DebugSession, rest: &str) {
        let rest = rest.trim();
        // The toggle form is `<filter> on|off`, and a filter id
        // may itself contain a space (`set -e`): the state is
        // the LAST word and the id is everything before it.
        // (Row 12: the first-word grammar could never spell the
        // `set -e` id, so the CLI face could not arm that filter
        // at all.) A rest that names a known id whole is the
        // query form; anything else with a second word is the
        // malformed-toggle error the original grammar printed.
        let toggle = match rest.rsplit_once(char::is_whitespace) {
            Some((head, tail)) if tail == "on" || tail == "off" => Some((head.trim(), tail)),
            _ => None,
        };
        let (filter, state) = match toggle {
            Some((filter, state)) => (filter, state),
            None => {
                let mut parts = rest.split_whitespace();
                let Some(filter) = parts.next() else {
                    let selected = session.exception_filters();
                    for id in EXCEPTION_FILTER_IDS {
                        let state = if selected.contains(&id) { "on" } else { "off" };
                        self.line(&format!("exception {id}: {state}"));
                    }
                    return;
                };
                match parts.next() {
                    None => {
                        let on = session.exception_filters().contains(&filter);
                        self.line(&format!(
                            "exception {filter}: {}",
                            if on { "on" } else { "off" }
                        ));
                        return;
                    }
                    Some(state) if !EXCEPTION_FILTER_IDS.contains(&rest) => {
                        self.line(&format!("exceptions: expected on|off, got '{state}'"));
                        return;
                    }
                    Some(_) => {
                        let on = session.exception_filters().contains(&rest);
                        self.line(&format!(
                            "exception {rest}: {}",
                            if on { "on" } else { "off" }
                        ));
                        return;
                    }
                }
            }
        };
        let mut selected: Vec<String> = session
            .exception_filters()
            .iter()
            .map(|id| id.to_string())
            .collect();
        match state {
            "on" => {
                if !selected.iter().any(|id| id == filter) {
                    selected.push(filter.to_string());
                }
            }
            "off" => selected.retain(|id| id != filter),
            other => {
                self.line(&format!("exceptions: expected on|off, got '{other}'"));
                return;
            }
        }
        match session.set_exception_filters(selected) {
            Ok(()) => self.line(&format!("exception {filter}: {state}")),
            Err(unknown) => self.line(&format!(
                "exceptions: unknown filter(s): {}",
                unknown.join(", ")
            )),
        }
    }

    pub(super) fn info(&mut self, session: &DebugSession, rest: &str) {
        let (head, _) = split_head(rest);
        match head {
            "breakpoints" | "b" => {
                if session.breakpoints().is_empty() {
                    self.line("no breakpoints");
                    return;
                }
                for entry in session.breakpoints().iter() {
                    let target = match &entry.target {
                        BreakpointTarget::Line { file, line } => {
                            format!("{file}:{line}")
                        }
                        BreakpointTarget::Function { name } => format!("function {name}"),
                        BreakpointTarget::Expression { text } => format!("watch {text}"),
                    };
                    let kind = match entry.kind {
                        BreakpointKind::Watch => "watch",
                        _ => "breakpoint",
                    };
                    let resolution = match &entry.resolution {
                        BreakpointResolution::Verified => "verified".to_string(),
                        BreakpointResolution::Pending => "pending".to_string(),
                        BreakpointResolution::Unverified { reason } => {
                            format!("unverified ({reason})")
                        }
                    };
                    let condition = entry
                        .condition
                        .as_deref()
                        .map(|text| format!(" if {text}"))
                        .unwrap_or_default();
                    self.line(&format!(
                        "{} {kind} {target} {} hits={} {resolution}{condition}",
                        entry.id.number(),
                        if entry.enabled { "enabled" } else { "disabled" },
                        entry.hit_count,
                    ));
                }
            }
            "locals" | "variables" => {
                let partition = if head == "locals" {
                    VariablePartition::Locals
                } else {
                    VariablePartition::All
                };
                match session.inspection() {
                    Some(snapshot) => {
                        let rendered = render_variables(snapshot, partition);
                        if rendered.is_empty() {
                            self.line("(none)");
                        } else {
                            self.line(&rendered);
                        }
                    }
                    None => self.line("info: no inspection snapshot at this stop"),
                }
            }
            "args" => match session.inspection() {
                Some(snapshot) => match snapshot.frames.get(self.frame) {
                    Some(frame) => {
                        let rendered = render_info_args(frame);
                        if rendered.is_empty() {
                            self.line("(no arguments)");
                        } else {
                            self.line(&rendered);
                        }
                    }
                    None => self.line("info args: no such frame"),
                },
                None => self.line("info: no inspection snapshot at this stop"),
            },
            "functions" => {
                let mut names: Vec<String> = Vec::new();
                for view in session.syntax_views.values() {
                    for site in &view.functions {
                        names.push(format!(
                            "{} at {}:{}",
                            site.name, view.file, site.definition_line
                        ));
                    }
                }
                for name in &session.defined_functions {
                    names.push(format!("{name} (defined at runtime)"));
                }
                names.sort();
                names.dedup();
                if names.is_empty() {
                    self.line("(no functions known yet)");
                } else {
                    for name in names {
                        self.line(&name);
                    }
                }
            }
            "files" | "source" => {
                let mut files: Vec<&String> = session.syntax_views.keys().collect();
                files.sort();
                if files.is_empty() {
                    self.line("(no files parsed yet)");
                } else {
                    for file in files {
                        self.line(file);
                    }
                }
            }
            "exceptions" => {
                let selected = session.exception_filters();
                for id in EXCEPTION_FILTER_IDS {
                    let state = if selected.contains(&id) { "on" } else { "off" };
                    self.line(&format!("exception {id}: {state}"));
                }
            }
            "state" => match session.inspection() {
                Some(snapshot) => {
                    let rendered = render_dynamic_state(&snapshot.dynamic);
                    self.line(&rendered);
                }
                None => self.line("info: no inspection snapshot at this stop"),
            },
            _ => {
                self.line(&format!(
                    "info: unknown topic '{head}' \
                     (breakpoints|locals|variables|args|functions|files|exceptions|state)"
                ));
            }
        }
    }
}
