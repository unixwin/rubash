//! Compound command and redirection formatting methods for [`Printer`].

use super::*;

impl Printer {
    pub(super) fn print_for_command(&mut self, for_command: &ForCommand) {
        if let Some(arithmetic) = &for_command.arithmetic {
            // print_cmd.c print_arith_for_command: cprintf ("for (("), each
            // section's raw text with its leading blanks skipped (expr.c
            // echoes the section text as written between the (( )) markers),
            // "; " separators, cprintf ("))") and no semicolon before the
            // do-line (newline ("do\n") follows directly).
            // GNU make_arith_for_command substitutes empty sections with "1"
            // (make_cmd.c:300-302), so the printer must emit "1" for empty.
            let init = arithmetic.init_metadata.expression.trim_start();
            let init = if init.trim().is_empty() { "1" } else { init };
            let test = arithmetic.test_metadata.expression.trim_start();
            let test = if test.trim().is_empty() { "1" } else { test };
            let update = arithmetic.update_metadata.expression.trim_start();
            let update = if update.trim().is_empty() {
                "1"
            } else {
                update
            };
            self.cprintf("for ((");
            self.cprintf(init);
            self.cprintf("; ");
            self.cprintf(test);
            self.cprintf("; ");
            self.cprintf(update);
            self.cprintf("))");
            self.print_do_done_body(&for_command.body);
            return;
        }
        self.cprintf(&format!("for {} in ", for_command.variable));
        if for_command.default_positional {
            // GNU parse.y:895 (for_command with no `in` clause) materializes
            // the word list at parse time as the literal quoted word
            // `"$@"` (add_string_to_list ("\"$@\"", NULL)), so
            // print_for_command_head (print_cmd.c:602) prints
            // `for VAR in "$@"`. Printing nothing here instead turned the
            // exported-function roundtrip (BASH_FUNC_name%% env entries,
            // variables.c:4875) into an explicit empty list `for VAR in ;`
            // — zero iterations — so a respawned process-substitution
            // child re-importing its function table lost the loop body
            // (rubash#2520). Explicit `for VAR in ;` keeps
            // default_positional=false and still prints empty.
            self.cprintf("\"$@\"");
        } else {
            for (index, word) in for_command.words.iter().enumerate() {
                if index > 0 {
                    self.cprintf(" ");
                }
                let rendered =
                    self.render_standalone_word(word, for_command.word_metadata.get(index));
                self.cprintf(&rendered);
            }
        }
        self.print_loop_body(&for_command.body);
    }

    /// Shared for/select tail: `;`, `do` on its own line, body, `done`.
    /// Shared for/select tail: header semicolon, then the do/done body.
    pub(super) fn print_loop_body(&mut self, body: &[CommandNode]) {
        self.cprintf(";");
        self.print_do_done_body(body);
    }

    /// print_for_command tail after the header: do-line, body, semicolon,
    /// done (print_cmd.c prints do, the body, a semicolon, then done).
    pub(super) fn print_do_done_body(&mut self, body: &[CommandNode]) {
        self.newline("do\n");
        self.indentation += self.indentation_amount;
        self.print_command_list(body);
        self.print_deferred_heredocs("");
        self.semicolon();
        self.indentation -= self.indentation_amount;
        self.newline("done");
    }

    pub(super) fn print_select_command(&mut self, select: &SelectCommand) {
        self.cprintf(&format!("select {} in ", select.variable));
        if select.default_positional {
            // GNU parse.y:981 (select_command with no `in` clause)
            // materializes the literal quoted word `"$@"` the same way
            // the for grammar does; print_select_command_head
            // (print_cmd.c:656) prints it, so the exported-function
            // roundtrip keeps iterating the positional params
            // (rubash#2520, for/select share the grammar shape).
            self.cprintf("\"$@\"");
        } else {
            for (index, word) in select.words.iter().enumerate() {
                if index > 0 {
                    self.cprintf(" ");
                }
                let rendered = self.render_standalone_word(word, select.word_metadata.get(index));
                self.cprintf(&rendered);
            }
        }
        self.print_loop_body(&select.body);
    }

    pub(super) fn print_loop_command(&mut self, loop_command: &LoopCommand) {
        let keyword = if loop_command.until || loop_command.kind == crate::parser::LoopKind::Until {
            "until"
        } else {
            "while"
        };
        self.cprintf(&format!("{keyword} "));
        self.skip_this_indent += 1;
        self.print_condition_list(&loop_command.condition);
        self.print_deferred_heredocs("");
        self.semicolon();
        if self.was_heredoc {
            self.indent(self.indentation);
            self.cprintf("do\n");
            self.was_heredoc = false;
        } else {
            self.cprintf(" do\n");
        }
        self.indentation += self.indentation_amount;
        self.print_command_list(&loop_command.body);
        self.print_deferred_heredocs("");
        self.indentation -= self.indentation_amount;
        self.semicolon();
        self.newline("done");
    }

    pub(super) fn print_if_command(&mut self, if_command: &IfCommand) {
        self.cprintf("if ");
        self.skip_this_indent += 1;
        self.print_condition_list(&if_command.condition);
        self.print_deferred_heredocs("");
        self.semicolon();
        if self.was_heredoc {
            self.indent(self.indentation_amount);
            self.cprintf("then\n");
            self.was_heredoc = false;
        } else {
            self.cprintf(" then\n");
        }
        self.indentation += self.indentation_amount;
        self.print_command_list(&if_command.then_body);
        self.print_deferred_heredocs("");
        self.indentation -= self.indentation_amount;

        self.print_if_tail(if_command);

        self.semicolon();
        self.newline("fi");
    }

    /// `elif` chains reprint the way bash parses them: a complete nested
    /// `if` inside the `else` branch, one indentation level deeper.
    pub(super) fn print_if_tail(&mut self, if_command: &IfCommand) {
        if let Some((first, rest)) = if_command.elif_branches.split_first() {
            self.semicolon();
            self.newline("else\n");
            self.indentation += self.indentation_amount;
            let nested = IfCommand {
                keyword: first.keyword.clone(),
                keyword_metadata: first.keyword_metadata.clone(),
                condition: first.condition.clone(),
                condition_terminator: first.condition_terminator.clone(),
                condition_terminator_metadata: first.condition_terminator_metadata.clone(),
                then_keyword: first.then_keyword.clone(),
                then_keyword_metadata: first.then_keyword_metadata.clone(),
                then_body: first.body.clone(),
                elif_branches: rest.to_vec(),
                else_keyword: if_command.else_keyword.clone(),
                else_keyword_metadata: if_command.else_keyword_metadata.clone(),
                else_body: if_command.else_body.clone(),
                end_keyword: if_command.end_keyword.clone(),
                end_keyword_metadata: if_command.end_keyword_metadata.clone(),
            };
            let nested_node = CommandNode {
                if_command: Some(Box::new(nested)),
                ..CommandNode::new()
            };
            self.make_command_string(&nested_node);
            self.indentation -= self.indentation_amount;
        } else if let Some(else_body) = &if_command.else_body {
            self.semicolon();
            self.newline("else\n");
            self.indentation += self.indentation_amount;
            self.print_command_list(else_body);
            self.print_deferred_heredocs("");
            self.indentation -= self.indentation_amount;
        }
    }

    pub(super) fn print_case_command(&mut self, case_command: &crate::parser::CaseCommand) {
        let word = if case_command.word_metadata.raw.is_empty() {
            case_command.word.clone()
        } else {
            case_command.word_metadata.raw.clone()
        };
        self.cprintf(&format!("case {word} in "));
        self.print_case_clauses(&case_command.clauses);
        self.newline("esac");
    }

    pub(super) fn print_case_clauses(&mut self, clauses: &[crate::parser::CaseClause]) {
        self.indentation += self.indentation_amount;
        let mut first = true;
        for clause in clauses {
            if !self.printing_comsub || !first {
                self.newline("");
            }
            first = false;
            for (index, pattern) in clause.patterns.iter().enumerate() {
                if index > 0 {
                    self.cprintf(" | ");
                }
                let raw = clause
                    .pattern_nodes
                    .get(index)
                    .filter(|node| !node.raw_text.is_empty())
                    .map(|node| node.raw_text.clone())
                    .unwrap_or_else(|| pattern.clone());
                self.cprintf(&raw);
            }
            self.cprintf(")\n");
            self.indentation += self.indentation_amount;
            self.print_command_list(&clause.body);
            self.indentation -= self.indentation_amount;
            self.print_deferred_heredocs("");
            self.newline(match clause.terminator {
                crate::parser::CaseTerminator::FallThrough => ";&",
                crate::parser::CaseTerminator::TestNext => ";;&",
                crate::parser::CaseTerminator::Break => ";;",
            });
        }
        self.indentation -= self.indentation_amount;
    }

    /// print_group_command: `{ ` ... ` }`. Inside a function definition the
    /// group prints multiline; the body's last command gets no `;`.
    pub(super) fn print_group_command(&mut self, body: &[CommandNode]) {
        self.cprintf("{ ");
        if self.inside_function_def > 0 {
            self.cprintf("\n");
            self.indentation += self.indentation_amount;
        } else {
            self.skip_this_indent += 1;
        }
        self.print_command_list(body);
        self.print_deferred_heredocs("");
        if self.inside_function_def > 0 {
            self.cprintf("\n");
            self.indentation -= self.indentation_amount;
            self.indent(self.indentation);
        } else {
            self.semicolon();
            self.cprintf(" ");
        }
        self.cprintf("}");
        self.was_heredoc = false;
    }

    pub(super) fn print_coproc_command(&mut self, coproc: &CoprocCommand) {
        self.cprintf("coproc ");
        if coproc.body.is_some() {
            // GNU print_cmd.c:357-361 prints the coproc name for every
            // non-simple body; unnamed coprocs are stored with the implicit
            // name "COPROC" (parse.y:1127 make_coproc_command("COPROC", ...)).
            let name = coproc.name.as_deref().unwrap_or("COPROC");
            self.cprintf(&format!("{name} "));
        }
        // GNU does `skip_this_indent++` before make_command_string_internal
        // on the coproc's inner command node (print_cmd.c:360). This port
        // calls the group/subshell printers directly rather than through
        // make_command_string, so no skip is taken here — a stray skip would
        // leak into the body's first command and eat its indent.
        if let Some(body) = &coproc.body {
            match coproc.body_kind {
                crate::parser::CoprocBodyKind::Subshell => {
                    // Same shape as the cm_subshell case in
                    // make_command_string_internal (print_cmd.c:346-355),
                    // including was_heredoc = 0 after the close paren.
                    self.cprintf("( ");
                    self.skip_this_indent += 1;
                    self.print_command_list(body);
                    self.print_deferred_heredocs("");
                    self.cprintf(" )");
                    self.was_heredoc = false;
                }
                _ => self.print_group_command(body),
            }
        } else {
            for (index, word) in coproc.words.iter().enumerate() {
                if index > 0 {
                    self.cprintf(" ");
                }
                let rendered = self.render_standalone_word(word, coproc.word_metadata.get(index));
                self.cprintf(&rendered);
            }
        }
    }
}
