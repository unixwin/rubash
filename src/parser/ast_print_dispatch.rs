use super::{CommandNode, Printer, INDENTATION_AMOUNT};

impl Printer {
    pub(super) fn new() -> Self {
        Self {
            out: String::new(),
            indentation: 0,
            inside_function_def: 0,
            skip_this_indent: 0,
            was_heredoc: false,
            printing_connection: 0,
            printing_comsub: false,
            deferred_heredocs: Vec::new(),
            indentation_amount: INDENTATION_AMOUNT,
        }
    }

    pub(super) fn cprintf(&mut self, text: &str) {
        self.out.push_str(text);
    }

    pub(super) fn indent(&mut self, amount: i32) {
        for _ in 0..amount.max(0) {
            self.out.push(' ');
        }
    }

    /// print_cmd.c newline(): newline, re-indent, then an optional string.
    pub(super) fn newline(&mut self, tail: &str) {
        self.out.push('\n');
        self.indent(self.indentation);
        if !tail.is_empty() {
            self.cprintf(tail);
        }
    }

    /// print_cmd.c semicolon(): suppress after a newline or after " &".
    pub(super) fn semicolon(&mut self) {
        if self.out.ends_with('\n') || self.out.ends_with(" &") {
            return;
        }
        self.out.push(';');
    }

    /// make_command_string_internal: indent (unless skipped), then dispatch.
    pub(super) fn make_command_string(&mut self, cmd: &CommandNode) {
        if self.skip_this_indent > 0 {
            self.skip_this_indent -= 1;
        } else {
            self.indent(self.indentation);
        }
        self.command_body(cmd);
    }

    /// The switch() in make_command_string_internal plus the trailing
    /// redirect list for compound commands.
    fn command_body(&mut self, cmd: &CommandNode) {
        // time [-p] [!] command — CMD_TIME_PIPELINE / CMD_TIME_POSIX prefixes.
        if let Some(time) = &cmd.time_command {
            self.cprintf("time ");
            if time.posix_format {
                self.cprintf("-p ");
            }
            if time.inverted {
                self.cprintf("! ");
            }
            self.skip_this_indent += 1;
            self.make_command_string(&time.command);
            return;
        }
        // `! command` — CMD_INVERT_RETURN prefix.
        if let Some(inverted) = &cmd.inverted_command {
            self.cprintf("! ");
            self.skip_this_indent += 1;
            self.make_command_string(&inverted.command);
            return;
        }
        // `command &` — connection with connector '&'; the space before a
        // following command belongs to the enclosing list logic.
        if let Some(background) = &cmd.background_command {
            self.skip_this_indent += 1;
            self.printing_connection += 1;
            self.make_command_string(&background.command);
            self.printing_connection -= 1;
            self.print_background_connector();
            return;
        }

        // A backgrounded command is the first half of a `&` connection: its
        // here-document bodies follow the `&`.
        let connection = usize::from(cmd.background);
        self.printing_connection += connection;
        let mut rendered_compound = true;
        if let Some(for_command) = &cmd.for_command {
            self.print_for_command(for_command);
        } else if let Some(case_command) = &cmd.case_command {
            self.print_case_command(case_command);
        } else if let Some(loop_command) = &cmd.loop_command {
            self.print_loop_command(loop_command);
        } else if let Some(if_command) = &cmd.if_command {
            self.print_if_command(if_command);
        } else if let Some(arithmetic) = &cmd.arithmetic_command {
            // GNU print_cmd.c:871-876 print_arith_command: `((` + the
            // expression's word text + `))`, joined with " " only BETWEEN
            // word-list elements. The expression is one word carrying its
            // source spacing, so `((NUM_JOBS++))`, `(( NUM_JOBS++ ))` and
            // `((x = 1 + 2))` all reprint exactly as written — the old
            // trim-and-repad normalized every form to `(( expr ))`
            // (rubash#202 class 4).
            let expression = match arithmetic.raw_expression.as_ref() {
                Some(raw) if !raw.trim().is_empty() => raw.clone(),
                _ => arithmetic.expression.trim().to_string(),
            };
            self.cprintf(&format!("(({expression}))"));
        } else if let Some(conditional) = &cmd.conditional_command {
            self.print_conditional_command(conditional);
        } else if let Some(subshell) = &cmd.subshell_command {
            self.cprintf("( ");
            self.skip_this_indent += 1;
            self.print_command_list(&subshell.body);
            self.print_deferred_heredocs("");
            self.cprintf(" )");
            self.was_heredoc = false;
        } else if let Some(group) = &cmd.brace_group {
            self.print_group_command(&group.body);
        } else if let Some(coproc) = &cmd.coproc_command {
            self.print_coproc_command(coproc);
        } else if cmd.function_command.is_some() {
            // Nested function definitions print through print_function_def,
            // which owns the definition's own redirect list (printed after
            // the closing brace) — the generic trailing print below must
            // not repeat it.
            self.print_function_def_node(cmd);
            self.printing_connection -= connection;
            if cmd.background {
                self.print_background_connector();
            }
            return;
        } else if let Some(select) = &cmd.select_command {
            self.print_select_command(select);
        } else if let Some(pipeline) = &cmd.pipeline_command {
            self.printing_connection += 1;
            self.skip_this_indent += 1; // the pipeline node consumed the indent
            self.print_pipeline_stages(&pipeline.stages, &pipeline.operators);
            if self.printing_connection == 1 {
                self.print_deferred_heredocs("");
            }
            self.printing_connection -= 1;
        } else if let Some(and_or_list) = &cmd.and_or_list {
            self.printing_connection += 1;
            self.skip_this_indent += 1; // the connection node consumed the indent
            for (index, command) in and_or_list.commands.iter().enumerate() {
                if index > 0 {
                    let and = and_or_list
                        .connectors
                        .get(index - 1)
                        .copied()
                        .unwrap_or(true);
                    if and {
                        self.print_deferred_heredocs(" && ");
                    } else {
                        self.print_deferred_heredocs(" || ");
                    }
                    self.skip_this_indent += 1;
                }
                self.make_command_string(command);
            }
            if self.printing_connection == 1 {
                self.print_deferred_heredocs("");
            }
            self.printing_connection -= 1;
        } else {
            rendered_compound = false;
            self.print_simple_command(cmd);
        }

        // Compound commands print their redirects after the body (the switch
        // tail in make_command_string_internal); simple commands printed
        // theirs right after the words.
        if rendered_compound && self.redirects_present(cmd) {
            self.cprintf(" ");
            self.print_redirection_list(cmd);
        }
        self.printing_connection -= connection;
        if cmd.background {
            self.print_background_connector();
        }
    }

    /// print_cmd.c case '&': print_deferred_heredocs (" &").
    fn print_background_connector(&mut self) {
        if self.deferred_heredocs.is_empty() {
            self.cprintf(" &");
        } else {
            self.print_deferred_heredocs(" &");
        }
    }

    pub(super) fn redirects_present(&self, cmd: &CommandNode) -> bool {
        !cmd.redirects.is_empty() || !cmd.heredoc_redirects.is_empty() || cmd.here_string.is_some()
    }
}
