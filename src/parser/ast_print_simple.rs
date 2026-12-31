use super::ast_print_helpers::{decode_ansi_c_word_spans, render_assignment_value};
use super::Printer;
use crate::parser::{CommandNode, WordMetadata};

impl Printer {
    /// A `;`/newline-separated command list (compound_list). A previous
    /// `command &` turns the connector into `&` (list1 AMPERSAND list1).
    pub(super) fn print_command_list(&mut self, commands: &[CommandNode]) {
        for (index, command) in commands.iter().enumerate() {
            if index > 0 {
                let previous = &commands[index - 1];
                if previous.background || previous.background_command.is_some() {
                    // The " &" suffix was already printed by the command
                    // itself; the connector only adds the separating space.
                    self.cprintf(" ");
                    self.skip_this_indent += 1;
                    self.make_command_string(command);
                    continue;
                }
                // Connection with connector ';'/newline: the
                // inside_function_def branch of print_cmd.c.
                if self.deferred_heredocs.is_empty() {
                    if self.was_heredoc {
                        self.was_heredoc = false;
                    } else if self.printing_comsub && previous.separator_newline {
                        // print_cmd.c:292 `s[0] = printing_comsub ? c : ';'`:
                        // in comsub mode the connector char itself is
                        // printed, so a newline separator reprints as the
                        // newline (print_comsub preserves body newlines
                        // without turning them into `;`), while `;`
                        // reprints as `;` (rubash#2500).
                        self.cprintf("\n");
                    } else {
                        self.cprintf(";");
                    }
                } else {
                    let connector = if self.inside_function_def > 0 {
                        ""
                    } else {
                        ";"
                    };
                    self.print_deferred_heredocs(connector);
                }
                if self.inside_function_def > 0 {
                    self.cprintf("\n");
                } else if self.printing_comsub && previous.separator_newline {
                    // The newline connector was already emitted above (the
                    // print_cmd.c:311 `was_newline` guard doubles nothing).
                } else {
                    self.cprintf(" ");
                    self.skip_this_indent += 1;
                }
            }
            self.make_command_string(command);
        }
    }

    pub(super) fn print_pipeline_stages(&mut self, stages: &[CommandNode], operators: &[String]) {
        for (index, stage) in stages.iter().enumerate() {
            if index > 0 {
                let operator = operators.get(index - 1).map(String::as_str).unwrap_or("|");
                // parse.y lowers `a |& b` to `a 2>&1 | b` in the command
                // tree, so print_cmd.c reprints the dup redirect on the LHS.
                let connector = if operator == "|&" { " 2>&1 |" } else { " |" };
                self.print_deferred_heredocs(connector);
                self.cprintf(" ");
                self.skip_this_indent += 1;
            }
            self.make_command_string(stage);
        }
    }

    pub(super) fn print_simple_command(&mut self, cmd: &CommandNode) {
        // GNU print_cmd.c print_simple_command prints each assignment word's
        // TEXT as lexed (quotes ride in word->word until expansion, not at
        // parse): `declare -f` shows `X=""` and `PS1="$(printf 'p %s' "")"`
        // exactly as written. Prefer the parser-recorded raw RHS
        // (assignment_raws, index-aligned with assignments) and fall back to
        // value re-quoting only for synthetic entries (rubash#202 classes
        // 2/4: nested comsub quotes printed as `\"`, `""` printed as `''`).
        let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
        let mut parts: Vec<String> = Vec::new();
        for (index, (name, value)) in cmd.assignments.iter().enumerate() {
            let rendered_rhs = if let Some(source) =
                value.strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
            {
                // `a+=(...)` compounds ride the COMPOUND_ASSIGNMENT_MARKER
                // with the parenthesized source text verbatim (parser
                // token_actions.rs); the name already carries the `+`.
                // print_cmd.c reprints assignments as source-level text
                // only (xtrace_print_assignment, print_cmd.c:514), so the
                // transport marker must never survive into declare -f
                // output (rubash#126). Marker-zone literals inside the
                // compound source carry the script-entry E400 escape —
                // fold it for display (rubash#856).
                crate::executor::markers::fold_literal_char_escapes(source)
            } else if raws_aligned && !cmd.assignment_raws[index].is_empty() {
                // GNU's assignment word text carries comsub bodies
                // normalized at parse time (parse.y:4632 print_comsub) and
                // ANSI-C spans decoded (parse.y:5566-5575). The raw slice
                // keeps the source verbatim, so re-serialize `$(...)`
                // spans from their parsed trees before decoding — without
                // this, comments and original indentation inside the
                // substitution leaked into declare -f / exportstr values
                // and the child's function-import check refused them
                // (rubash#2500).
                let raw = cmd.assignment_raws[index].clone();
                let mut rendered = raw.clone();
                for node in &crate::parser::command_substitutions_in_word_live_public(&raw) {
                    if node.backtick || node.current_shell {
                        continue;
                    }
                    if node.text.is_empty() || !rendered.contains(&node.text) {
                        continue;
                    }
                    let replacement = self.comsub_text(node);
                    rendered = rendered.replacen(&node.text, &replacement, 1);
                }
                crate::executor::markers::fold_literal_char_escapes(&decode_ansi_c_word_spans(
                    &rendered,
                ))
            } else {
                render_assignment_value(value)
            };
            parts.push(format!("{name}={rendered_rhs}"));
        }
        // `{name}` words consumed as fd-variable redirect prefixes
        // (`exec {v}>>file`) belong to the redirection, not the word list.
        let fd_vars: Vec<String> = self
            .collect_redirects(cmd)
            .iter()
            .filter_map(|redirect| redirect.fd_var.clone())
            .collect();
        for _index in 0..cmd.words.len() {
            let raw = cmd
                .word_metadata
                .get(_index)
                .filter(|metadata| !metadata.raw.is_empty())
                .map(|metadata| metadata.raw.as_str())
                .unwrap_or_else(|| cmd.words[_index].as_str());
            if let Some(name) = raw
                .strip_prefix('{')
                .and_then(|rest| rest.strip_suffix('}'))
            {
                if fd_vars.iter().any(|v| v == name) {
                    continue;
                }
            }
            parts.push(self.render_word(cmd, _index));
        }
        self.cprintf(&parts.join(" "));

        if self.redirects_present(cmd) && !parts.is_empty() {
            self.cprintf(" ");
        }
        if self.redirects_present(cmd) {
            self.print_redirection_list(cmd);
        }
    }

    /// One word: prefer the raw source text, with command substitutions
    /// re-serialized from their parsed trees (GNU normalizes them at parse
    /// time; `$( echo x )` must print as `$(echo x)`).
    fn render_word(&mut self, cmd: &CommandNode, index: usize) -> String {
        let metadata = cmd.word_metadata.get(index);
        let word = cmd.words.get(index).cloned().unwrap_or_default();
        self.render_standalone_word(&word, metadata)
    }

    pub(super) fn render_standalone_word(
        &mut self,
        word: &str,
        metadata: Option<&WordMetadata>,
    ) -> String {
        let raw = metadata
            .filter(|metadata| metadata.value == word && !metadata.raw.is_empty())
            .map(|metadata| metadata.raw.clone())
            .unwrap_or_else(|| word.to_string());
        let mut rendered = raw;
        // wt44/parse4: GNU normalizes `$( ... )` spans at parse time
        // (parse.y:4451 parse_comsub + print_comsub); the parse-time word
        // scan that captured the substitution trees is gone, so the
        // renderer re-derives them from the word text on demand — the same
        // scan the intake used to run (identical span boundaries; the LIVE
        // variant replays read_token_word's quote state so single-quoted
        // and backslash-escaped `$(` stay literal, rubash#3543).
        if metadata.is_some() {
            for node in &crate::parser::command_substitutions_in_word_live_public(word) {
                if node.backtick || node.current_shell {
                    continue;
                }
                if node.text.is_empty() || !rendered.contains(&node.text) {
                    continue;
                }
                let replacement = self.comsub_text(node);
                rendered = rendered.replacen(&node.text, &replacement, 1);
            }
        }
        // GNU's word text carries ANSI-C spans decoded (parse.y:5566-5575);
        // decode raw `$'...'` spans the same way before printing. Marker-
        // zone literals arrive E400-escaped from script entry (#856): fold
        // the escape back so the printed word shows the user's source chars.
        crate::executor::markers::fold_literal_char_escapes(&decode_ansi_c_word_spans(&rendered))
    }

    /// Re-serialize a command substitution body (print_comsub): newlines in
    /// the source list are preserved, and the body renders with a fresh
    /// printer so surrounding indentation does not leak in.
    fn comsub_text(&mut self, node: &crate::parser::CommandSubstitutionNode) -> String {
        let mut printer = Printer::new();
        printer.printing_comsub = true;
        printer.skip_this_indent += 1; // no leading indent after `$(`
        printer.print_command_list(&node.commands);
        printer.print_deferred_heredocs("");
        let mut text = printer.out;
        while text.starts_with(' ') {
            text.remove(0);
        }
        super::command_substitution_text(&text)
    }
}
