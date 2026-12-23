//! Parse-error scanning, diagnostic line adjustment, and command-substitution helpers.

use super::super::*;
use super::*;

pub(in crate::executor::command_substitution) fn command_has_parse_error(
    command: &CommandNode,
) -> bool {
    command_parse_error_node(command).is_some()
}

pub(in crate::executor::command_substitution) fn command_parse_error_node(
    command: &CommandNode,
) -> Option<&CommandNode> {
    if command.has_assignment("__RUBASH_PARSE_ERROR__") {
        return Some(command);
    }
    command
        .and_or_list
        .as_ref()
        .and_then(|list| list.commands.iter().find_map(command_parse_error_node))
        .or_else(|| {
            command
                .pipeline_command
                .as_ref()
                .and_then(|pipeline| pipeline.stages.iter().find_map(command_parse_error_node))
        })
}

/// Every parse-error marker class, for the comsub body screen
/// (rubash#2751): GNU's read-time body parse fails the whole body
/// however the error is encoded, so the screen must see NEAR, COND
/// and both EOF shapes as well as the plain message marker.
pub(in crate::executor::command_substitution) fn command_parse_error_node_any(
    command: &CommandNode,
) -> Option<&CommandNode> {
    if command.has_assignment("__RUBASH_PARSE_ERROR__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_NEAR__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_COND__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_EOF__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_EOF_COMPOUND__")
    {
        return Some(command);
    }
    command
        .and_or_list
        .as_ref()
        .and_then(|list| list.commands.iter().find_map(command_parse_error_node_any))
        .or_else(|| {
            command.pipeline_command.as_ref().and_then(|pipeline| {
                pipeline
                    .stages
                    .iter()
                    .find_map(command_parse_error_node_any)
            })
        })
}

impl Executor {
    /// The comsub body parse-error screen shared by every body
    /// execution route (rubash#2751): GNU parses the body at read
    /// time, so a body carrying a parse error — in ANY marker
    /// encoding — runs NOTHING and reports the error once, in the
    /// child shape. A route that executes such an AST instead lets
    /// the body's early commands run and leaves the enclosing
    /// command's escalation to print a second, wrong-shaped line.
    /// A lone NEAR `(' node is exempt — it is the rubash#1093
    /// extglob recovery candidate, whose verdict belongs to the
    /// execute arm's live-gate reparse. Returns true when an error
    /// was found (and reported + latched + status 2 set).
    pub(in crate::executor) fn report_comsub_body_error_if_any(
        &self,
        commands: &[CommandNode],
        body_text: Option<&str>,
    ) -> bool {
        let Some(command) = commands
            .iter()
            .find_map(command_parse_error_node_any)
            .filter(|command| !command_is_extglob_recovery_candidate(command))
        else {
            return false;
        };
        if self.comsub_body_parse_is_contained() {
            self.report_command_parse_error(command);
        } else {
            // GNU's read-time shape — suffixed / re-presented at the
            // body boundary, exactly one diagnostic; the escalation in
            // execute_command stands down because the error is already
            // reported. This screen only sees `$(`/backtick bodies —
            // their shell_eof_token is `)' (parse.y:4727).
            self.report_comsub_body_parse_error(command, body_text, false);
            self.last_command_substitution_error_reported.set(true);
            self.comsub_error_reported_out.set(true);
        }
        self.latch_command_substitution_parse_error();
        self.last_command_substitution_status.set(Some(2));
        true
    }

    /// rubash#2789: the READ-TIME counterpart of the execution screen
    /// above. GNU validates a substitution body when the enclosing
    /// command is read (parse.y:4451 parse_comsub hands the body to
    /// the grammar while the word is being lexed), so a body grammar
    /// failure kills the input unit before anything in it executes —
    /// a body the program would skip (`false && echo $(a |)`) fails
    /// exactly like an executed one. The grouped reader calls this on
    /// each freshly parsed non-interactive unit; on a hit the error
    /// is reported ONCE here, in the same read-time shape the
    /// execution screen produces, and the abort status is the
    /// driver's own (comsub_parse_error_abort_status: a `-c` string
    /// takes shell.c:1471-1472's 127 remap, a file takes 2) — the
    /// caller returns it without executing the unit, and the
    /// parse-error latch keeps the driver's own reporting stood down,
    /// so the execution screen never double-reports if the unit is
    /// reached anyway. Returns the abort status on a hit.
    /// rubash#3306: whether the freshly parsed unit already carries a
    /// hard command-substitution body error — the read-time verdict
    /// GNU's parse_comsub reaches at the `)` that closed the
    /// substitution (parse.y:4549-4555). The unclosed-input router and
    /// the interactive pending check consult this so a doomed body
    /// reports through the screen instead of the generic EOF route.
    pub fn comsub_body_error_pending(&self, commands: &[CommandNode]) -> bool {
        read_time_body_error(commands, 0).is_some()
    }

    pub fn screen_comsub_bodies_at_read(&mut self, commands: &[CommandNode]) -> Option<i32> {
        let (command, body_text, funsub) = read_time_body_error(commands, 0)?;
        self.report_comsub_body_parse_error(&command, Some(&body_text), funsub);
        self.last_command_substitution_error_reported.set(true);
        self.comsub_error_reported_out.set(true);
        self.latch_command_substitution_parse_error();
        self.last_command_substitution_status.set(Some(2));
        let status = self.comsub_parse_error_abort_status();
        self.exit_code = status;
        self.mark_parse_error();
        Some(status)
    }
}

/// rubash#2789: first substitution-body parse error in a freshly read
/// command list, as (marker node, failing body text, funsub). The walk
/// is recursive over everything a reader unit can contain: process
/// substitutions carry parsed bodies directly; substitutions inside
/// word-shaped text are re-extracted on demand (the AST stores no
/// substitution nodes); nested command bodies are walked in the
/// descent shape of script_driver's command_tree_walk_nested.
/// Backquote bodies are NOT screened — GNU parses those in the
/// substituted child at execution time, so a bad one kills only the
/// child (see command_substitution_node). Here-document bodies are
/// data and are never walked: they live in dedicated fields, not in
/// any text collected here.
/// The funsub flag is the node's `current_shell` (`${ cmds; }` /
/// `${| cmds; }`): GNU's parse_comsub sets shell_eof_token to `}' for
/// it (parse.y:4727 `closer = shell_eof_token = funsub ? '}' : ')'')
/// instead of the `)' a `$(` body reports.
/// `pub(crate)`: the eval string route screens freshly parsed units
/// with the same read-time verdict (rubash#4440).
pub(crate) fn read_time_body_error(
    commands: &[CommandNode],
    frame_offset: usize,
) -> Option<(CommandNode, String, bool)> {
    commands
        .iter()
        .find_map(|command| read_time_body_error_in_command(command, frame_offset))
}

fn read_time_body_error_in_command(
    command: &CommandNode,
    frame_offset: usize,
) -> Option<(CommandNode, String, bool)> {
    // A command's own line is recorded in the frame it was parsed in:
    // the reader unit's frame at the top level (frame_offset 0), a
    // substitution body's frame below it (body line 1 maps to unit
    // line frame_offset + 1). A substitution hanging off this command
    // opens on the command's absolute line, so its body's frame
    // offset in unit lines is the command's absolute line minus one.
    let command_offset = frame_offset + command.line.unwrap_or(1).saturating_sub(1);
    for procsub in &command.process_substitutions {
        if let Some(marker) = comsub_body_error_marker(&procsub.commands) {
            let mut marker = marker.clone();
            adjust_marker_line_frame(&mut marker, command_offset);
            return Some((marker, procsub.source.clone(), false));
        }
        if let Some(hit) = read_time_body_error(&procsub.commands, command_offset) {
            return Some(hit);
        }
    }
    // rubash#4322: walk each distinct substitution body once per
    // command. command_word_texts collects the raw and value
    // spellings of every word because either can expose a
    // substitution the other hides — but when both spellings expose
    // the SAME substitution (the quoted nesting shape: raw
    // `"$(...)"` next to its dequoted twin `$(...)`), the second
    // walk re-walks an identical parsed body, doubling the walk at
    // every nesting level (2^depth walks for a depth-nested quoted
    // comsub, so depth 20 never returned). The first spelling's
    // walk already decides the body — same source, same parse, same
    // marker verdict — and it runs first, so the first hit and its
    // line frame are unchanged.
    let mut walked_body_sources: Vec<String> = Vec::new();
    for text in command_word_texts(command) {
        for node in crate::parser::command_substitutions_in_word_live_public(text) {
            if node.backtick {
                continue;
            }
            if walked_body_sources
                .iter()
                .any(|source| source == &node.source)
            {
                continue;
            }
            walked_body_sources.push(node.source.clone());
            let node_offset = command_offset + substitution_line_offset(text, &node);
            if let Some(marker) = comsub_body_error_marker(&node.commands) {
                let mut marker = marker.clone();
                adjust_marker_line_frame(&mut marker, node_offset);
                return Some((marker, node.source.clone(), node.current_shell));
            }
            if let Some(hit) = read_time_body_error(&node.commands, node_offset) {
                return Some(hit);
            }
        }
    }
    let mut bodies: Vec<&[CommandNode]> = Vec::new();
    if let Some(pipeline) = &command.pipeline_command {
        bodies.push(&pipeline.stages);
    }
    if let Some(list) = &command.and_or_list {
        bodies.push(&list.commands);
    }
    if let Some(for_command) = &command.for_command {
        bodies.push(&for_command.body);
    }
    if let Some(select) = &command.select_command {
        bodies.push(&select.body);
    }
    if let Some(if_command) = &command.if_command {
        bodies.push(&if_command.condition);
        bodies.push(&if_command.then_body);
        for branch in &if_command.elif_branches {
            bodies.push(&branch.condition);
            bodies.push(&branch.body);
        }
        if let Some(else_body) = &if_command.else_body {
            bodies.push(else_body);
        }
    }
    if let Some(loop_command) = &command.loop_command {
        bodies.push(&loop_command.condition);
        bodies.push(&loop_command.body);
    }
    if let Some(subshell) = &command.subshell_command {
        bodies.push(&subshell.body);
    }
    if let Some(case_command) = &command.case_command {
        for clause in &case_command.clauses {
            bodies.push(&clause.body);
        }
    }
    if let Some(function) = &command.function_command {
        bodies.push(&function.body);
    }
    if let Some(brace_group) = &command.brace_group {
        bodies.push(&brace_group.body);
    }
    if let Some(coproc) = &command.coproc_command {
        if let Some(body) = &coproc.body {
            bodies.push(body);
        }
    }
    for body in bodies {
        if let Some(hit) = read_time_body_error(body, frame_offset) {
            return Some(hit);
        }
    }
    if let Some(time) = &command.time_command {
        if let Some(hit) = read_time_body_error_in_command(&time.command, frame_offset) {
            return Some(hit);
        }
    }
    if let Some(background) = &command.background_command {
        if let Some(hit) = read_time_body_error_in_command(&background.command, frame_offset) {
            return Some(hit);
        }
    }
    if let Some(inverted) = &command.inverted_command {
        if let Some(hit) = read_time_body_error_in_command(&inverted.command, frame_offset) {
            return Some(hit);
        }
    }
    None
}

/// Line offset of a substitution's body within its enclosing word:
/// the body's first line sits on the word line the substitution span
/// starts on, so the offset is the number of newlines in the word
/// text before the span (`node.text` is the full extracted span; the
/// body `source` is the fallback locator).
fn substitution_line_offset(text: &str, node: &crate::parser::CommandSubstitutionNode) -> usize {
    let span = if node.text.is_empty() {
        node.source.as_str()
    } else {
        node.text.as_str()
    };
    match text.find(span) {
        Some(pos) => text[..pos].chars().filter(|ch| *ch == '\n').count(),
        None => 0,
    }
}

/// Translate a cloned substitution-body parse-error marker from the
/// body's own line frame into the reader unit's frame (rubash#2789):
/// a body is parsed standalone at intake, so its markers record
/// body-relative lines — a bad body on unit line 2 parks line 1 — but
/// the report names unit lines, exactly as GNU's read-time report
/// and the execution screen's re-parse do (a skipped bad body on a
/// later unit line must report that line, rubash#2783). `offset` is
/// the unit line of the body's first line minus one. Applied to the
/// marker node's own line (the plain / EOF report arms read it) and
/// to the line fields of the NEAR and COND spec encodings; the
/// stored parse source text is already in the unit frame, so the
/// echoed offending line follows the same translation. The parked
/// original is untouched — the execution screen consumes it in its
/// own frame.
fn adjust_marker_line_frame(marker: &mut CommandNode, offset: usize) {
    if offset == 0 {
        return;
    }
    if let Some(line) = marker.line {
        marker.line = Some(line + offset);
    }
    let sep = crate::executor::markers::PARSE_ERROR_FIELD_SEP;
    for (name, value) in marker.assignments.iter_mut() {
        // NEAR spec: `{token}{SEP}{line}` — the line is field 1.
        // COND spec: `{shape}{SEP}{near}{SEP}{line}` followed by
        // `{line}\u{1}{message}` fields — the line is field 2 and
        // each message field carries its own line prefix.
        let field = match name.as_str() {
            "__RUBASH_PARSE_ERROR_NEAR__" => 1,
            "__RUBASH_PARSE_ERROR_COND__" => 2,
            _ => continue,
        };
        let mut fields: Vec<String> = value.split(sep).map(str::to_string).collect();
        let mut changed = false;
        if let Some(slot) = fields.get_mut(field) {
            if let Ok(n) = slot.parse::<usize>() {
                *slot = (n + offset).to_string();
                changed = true;
            }
        }
        if field == 2 {
            for extra in fields.iter_mut().skip(3) {
                if let Some((line, message)) = extra.split_once('\u{1}') {
                    if let Ok(n) = line.parse::<usize>() {
                        *extra = format!("{}{}{}", n + offset, '\u{1}', message);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            *value = fields.join(&sep.to_string());
        }
    }
}

/// First parse-error marker in a substitution body for the read-time
/// screen. Unlike the execution screen's first-marker filter (which
/// stands down entirely when the first marker found is an extglob
/// recovery candidate), the read-time search SKIPS a candidate at
/// every level and keeps looking: at read time there is no live gate
/// reparse yet, and a real grammar error later in the same body must
/// not be masked by an earlier candidate (rubash#2789).
fn comsub_body_error_marker(commands: &[CommandNode]) -> Option<&CommandNode> {
    commands
        .iter()
        .find_map(command_parse_error_marker_non_candidate)
}

fn command_parse_error_marker_non_candidate(command: &CommandNode) -> Option<&CommandNode> {
    let carries_marker = command.has_assignment("__RUBASH_PARSE_ERROR__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_NEAR__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_COND__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_EOF__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_EOF_COMPOUND__");
    if carries_marker && !command_is_extglob_recovery_candidate(command) {
        return Some(command);
    }
    command
        .and_or_list
        .as_ref()
        .and_then(|list| {
            list.commands
                .iter()
                .find_map(command_parse_error_marker_non_candidate)
        })
        .or_else(|| {
            command.pipeline_command.as_ref().and_then(|pipeline| {
                pipeline
                    .stages
                    .iter()
                    .find_map(command_parse_error_marker_non_candidate)
            })
        })
}

/// Every word-shaped text a command carries, for on-demand
/// substitution extraction. Raw spellings (which keep their quotes)
/// and expanded values are both collected, deduplicated: extraction
/// is text-level, and either form can be the one that exposes a
/// substitution the other hides. Here-documents are deliberately
/// absent: a here-document redirect is skipped as a whole, so
/// neither its body (data, never screened) nor its target word
/// is collected.
fn command_word_texts(command: &CommandNode) -> Vec<&str> {
    fn push<'a>(texts: &mut Vec<&'a str>, text: &'a str) {
        if !text.is_empty() && !texts.contains(&text) {
            texts.push(text);
        }
    }
    let mut texts: Vec<&str> = Vec::new();
    for (index, word) in command.words.iter().enumerate() {
        if let Some(metadata) = command.word_metadata.get(index) {
            push(&mut texts, metadata.raw.as_str());
        }
        push(&mut texts, word.as_str());
    }
    for (index, (_, value)) in command.assignments.iter().enumerate() {
        push(&mut texts, value.as_str());
        if let Some(raw) = command.assignment_raws.get(index) {
            push(&mut texts, raw.as_str());
        }
    }
    for compound in &command.compound_assignments {
        push(&mut texts, compound.value.as_str());
        for element in &compound.elements {
            push(&mut texts, element.value.as_str());
            if let Some(subscript) = &element.subscript {
                push(&mut texts, subscript.as_str());
            }
        }
    }
    for element in &command.array_element_assignments {
        push(&mut texts, element.value.as_str());
        push(&mut texts, element.raw_value.as_str());
        push(&mut texts, element.subscript.as_str());
    }
    for redirect in &command.redirects {
        if redirect.kind != crate::parser::RedirectKind::HereDoc {
            push(&mut texts, redirect.target.as_str());
            push(&mut texts, redirect.target_metadata.raw.as_str());
        }
    }
    for redirect in [
        command.redirect_in.as_deref(),
        command.redirect_out.as_deref(),
        command.append.as_deref(),
        command.redirect_err.as_deref(),
        command.redirect_err_append.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if redirect.kind != crate::parser::RedirectKind::HereDoc {
            push(&mut texts, redirect.target.as_str());
            push(&mut texts, redirect.target_metadata.raw.as_str());
        }
    }
    if let Some(here_string) = &command.here_string {
        push(&mut texts, here_string.as_str());
    }
    if let Some(conditional) = &command.conditional_command {
        for arg in &conditional.args {
            push(&mut texts, arg.as_str());
        }
    }
    if let Some(arithmetic) = &command.arithmetic_command {
        push(&mut texts, arithmetic.expression.as_str());
    }
    if let Some(for_command) = &command.for_command {
        for word in &for_command.words {
            push(&mut texts, word.as_str());
        }
    }
    if let Some(select) = &command.select_command {
        for word in &select.words {
            push(&mut texts, word.as_str());
        }
    }
    if let Some(case_command) = &command.case_command {
        push(&mut texts, case_command.word.as_str());
        for clause in &case_command.clauses {
            for pattern in &clause.patterns {
                push(&mut texts, pattern.as_str());
            }
        }
    }
    if let Some(coproc) = &command.coproc_command {
        for word in &coproc.words {
            push(&mut texts, word.as_str());
        }
    }
    if let Some(time) = &command.time_command {
        for word in &time.prefix_words {
            push(&mut texts, word.as_str());
        }
    }
    texts
}

/// The rubash#1093 candidate: a NEAR node blaming `(' may be a
/// closed-extglob-gate artifact that the execute arm reparses away
/// when an earlier line opened the gate at runtime — the comsub body
/// screen leaves those to execution, exactly as before.
fn command_is_extglob_recovery_candidate(command: &CommandNode) -> bool {
    command
        .get_assignment("__RUBASH_PARSE_ERROR_NEAR__")
        .is_some_and(|spec| {
            spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP)
                .next()
                == Some("(")
        })
}

/// rubash#117 whitelist admission for the word-level command-substitution
/// shortcuts. GNU subst.c:7143 command_substitute sends every body through
/// parse_and_execute; a shortcut is only equivalent when the body is
/// provably a single simple command of literal words — no quoting
/// (`'` `"` `\` `` ` ``), no expansion (`$` `~` glob `[` `*` `?`), no
/// operators or redirections (`;` `|` `&` `<` `>` `(` `)` `{` `}`), no
/// comment/negation introducers (`#` `!`), and no control or non-ASCII
/// bytes (which can carry in-band markers). Anything else must reach the
/// real parser/executor.
pub(in crate::executor::command_substitution) fn command_substitution_body_is_trivial(
    source: &str,
) -> bool {
    let source = source.trim();
    !source.is_empty()
        && source.bytes().all(|byte| {
            matches!(byte,
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9'
                | b' ' | b'\t'
                | b'_' | b'-' | b'+' | b'=' | b'.' | b',' | b'/' | b':' | b'@'
                | b'%' | b'^')
        })
}

/// First word of a command-substitution body for the function-first
/// disqualification above: the leading whitespace-delimited token with one
/// layer of matching quotes stripped (`"host"` and `'host'` still name the
/// function `host`). Only the exact name is looked up, so a token that is
/// not a plain name can never false-positive into the decline.
pub(in crate::executor::command_substitution) fn comsub_first_word(source: &str) -> Option<&str> {
    let first = source.split_whitespace().next()?;
    let first = first
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
        .or_else(|| {
            first
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
        })
        .unwrap_or(first);
    (!first.is_empty()).then_some(first)
}

pub(in crate::executor::command_substitution) fn strip_command_substitution_comments(
    source: &str,
) -> String {
    let mut output = String::with_capacity(source.len());
    let mut single = false;
    let mut double = false;
    let mut comment = false;
    let mut boundary = true;
    let mut escaped = false;

    for ch in source.chars() {
        if comment {
            if ch == '\n' {
                comment = false;
                boundary = true;
                output.push(ch);
            }
            continue;
        }
        if escaped {
            escaped = false;
            boundary = false;
            output.push(ch);
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            output.push(ch);
            continue;
        }
        if !double && ch == '\'' {
            single = !single;
            boundary = false;
            output.push(ch);
            continue;
        }
        if !single && ch == '"' {
            double = !double;
            boundary = false;
            output.push(ch);
            continue;
        }
        if !single && !double && ch == '#' && boundary {
            comment = true;
            continue;
        }
        // GNU read_token: `#` starts a comment only at a token boundary —
        // after whitespace or a separator, not mid-word (`$#`, `a#b`).
        boundary = ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        output.push(ch);
    }

    output
}

pub(in crate::executor::command_substitution) fn restore_old_style_backtick_markers(
    value: &str,
) -> String {
    value
        .replace(DATA_DOLLAR, "$")
        .replace(crate::executor::markers::DATA_BACKTICK, "`")
        .replace(
            [
                crate::executor::markers::PROTECTED_BACKSLASH,
                crate::executor::markers::DATA_BACKSLASH,
            ],
            "\\",
        )
}

/// GNU cat's quotef rendering of an operand in its open/read diagnostics
/// (rubash#2027; coreutils gnulib quotearg shell-escape style, measured
/// against coreutils 9.4: `/tmp`, `./missing`, `a+b`, `a,b`, `a@b`, `a%b`,
/// `a~b`, `a#b`, `a{b` print bare, while `a:b`, `a=b`, `a^b`, `a[b`, `a b`,
/// `a"b`, `x*y`, `<(echo hi)` print single-quoted). An operand is printed
/// verbatim only when every character is in that shell-safe set; anything
/// else wraps the WHOLE operand in `'...'`, with an embedded `'` broken as
/// `'` + `\'` + `'` the way shell single-quote escaping does.
pub(in crate::executor) fn gnu_cat_quoted_operand(path: &str) -> String {
    let safe = |ch: char| {
        ch.is_alphanumeric()
            || matches!(
                ch,
                '_' | '.' | '/' | '-' | '+' | ',' | '@' | '%' | '~' | '#' | '{' | '}'
            )
    };
    if path.chars().all(safe) {
        return path.to_string();
    }
    let mut quoted = String::with_capacity(path.len() + 2);
    quoted.push('\'');
    for ch in path.chars() {
        if ch == '\'' {
            // `'` cannot appear inside a single-quoted shell string; the
            // escape spelling quotearg emits is `'\''`.
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

pub(in crate::executor::command_substitution) fn command_substitution_result_status(
    result: Result<(), ExecuteError>,
    exit_code: i32,
) -> i32 {
    match result {
        Ok(()) => exit_code,
        Err(ExecuteError::Return(status)) => status,
        Err(ExecuteError::ExitCode(status)) | Err(ExecuteError::ExpansionFailure(status)) => status,
        Err(_) => 1,
    }
}

/// Physical-path resolution for the `$(cd X && pwd)` fast path: canonicalize
/// plus a directory test. On Windows the two facts come off ONE handle open
/// (crate::fd::canonical_physical_dir, rubash#375); `fs::canonicalize` +
/// `Path::is_dir` pay two `CreateFileW` round trips per call (~120µs measured
/// on NTFS under a DEBUG-trap loop — 95% of the whole fast path). POSIX
/// canonicalize is a cheap getcwd walk there, so the std pair stays.
#[cfg(windows)]
pub(in crate::executor::command_substitution) fn canonical_physical_dir(
    target: &std::path::Path,
) -> Option<(std::path::PathBuf, bool)> {
    crate::fd::windows_impl::canonical_physical_dir(target)
}

#[cfg(unix)]
pub(in crate::executor::command_substitution) fn canonical_physical_dir(
    target: &std::path::Path,
) -> Option<(std::path::PathBuf, bool)> {
    let path = fs::canonicalize(target).ok()?;
    let is_dir = path.is_dir();
    Some((path, is_dir))
}

/// The `$(cd X && pwd)` / `$(cd X; pwd[-P])` fast-path SHAPE gate (one source
/// of truth shared by the real expansion
/// (`Executor::command_substitution_cd_pwd_output_impl`) and the admission
/// probe (embedded_mutations.rs `command_substitution_uses_specialized_path`).
///
/// rubash#375 second cut: the admission probe used to run the FULL helper
/// (`command_substitution_cd_pwd_output_quiet_probe`) — expand_word on the
/// target, `shell_path_to_windows`, the single-handle
/// `canonical_physical_dir` round trip (CreateFileW +
/// GetFileInformationByHandle + GetFinalPathNameByHandleW) — and threw the
/// result away; the real expansion then paid the whole round trip a second
/// time. Admission never needed any of that: the helper returns `Some` for
/// EVERY body passing this shape gate (the missing-target and not-a-directory
/// arms both return `Some(String::new())` with status 1), so "would the
/// helper claim this body" is decidable from the word shape alone. The probe
/// also used to expand the cd target and mutate
/// `last_command_substitution_status` before the real pass — side effects GNU
/// does not have (subst.c expands the cd target exactly once, at cd
/// execution); shape-only admission removes the duplicate expansion and the
/// premature status write as well.
pub(in crate::executor) fn command_substitution_cd_pwd_shape(source: &str) -> Option<(&str, &str)> {
    let (left, right) =
        split_unquoted_and_and(source).or_else(|| split_unquoted_semicolon(source))?;
    let right_words = split_shell_words(right.trim());
    if !matches!(right_words.as_slice(), [cmd] if cmd == "pwd")
        && !matches!(right_words.as_slice(), [cmd, option] if cmd == "pwd" && option == "-P")
    {
        return None;
    }
    let left_words = split_shell_words(left.trim());
    if left_words.first().map(String::as_str) != Some("cd") || left_words.len() > 2 {
        return None;
    }
    Some((left, right))
}

/// rubash#2211: could GNU's CDPATH search (builtins/cd.def step 5) send
/// this operand somewhere other than the as-spelled session-cwd
/// resolution the `$(cd X && pwd)` shortcut computes? Mirrors the
/// builtin's resolve_cdpath admission gates (builtins/cd.rs): absolute
/// spellings and dot-led operands are never searched, and only a CDPATH
/// carrying at least one nonempty unit can redirect the move — an
/// empty unit is the as-spelled name itself, tried in the session cwd
/// with no announcement (resolve_cdpath's PrintPath::Never arm).
pub(in crate::executor::command_substitution) fn cdpath_search_could_apply(
    operand: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    if operand.starts_with('/') {
        return false;
    }
    let path = std::path::Path::new(operand);
    if path.is_absolute()
        || matches!(
            path.components().next(),
            Some(std::path::Component::CurDir | std::path::Component::ParentDir)
        )
    {
        return false;
    }
    match env_vars.get("CDPATH") {
        Some(cdpath) => cdpath.split(':').any(|unit| !unit.is_empty()),
        None => false,
    }
}
