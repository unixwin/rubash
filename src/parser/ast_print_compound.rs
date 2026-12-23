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

    pub(super) fn print_conditional_command(&mut self, conditional: &ConditionalCommand) {
        self.cprintf("[[ ");
        let rendered: Vec<String> = conditional
            .args
            .iter()
            .enumerate()
            .map(|(index, arg)| {
                self.render_standalone_word(arg, conditional.arg_metadata.get(index))
            })
            .collect();
        // parse.y:5187-5194: a bare cond TERM whose next token is the end,
        // `&&`, `||` or `)` is parsed as an explicit COND_UNARY `-n` operand
        // ("Special case. [[ x ]] is equivalent to [[ -n x ]]"), and
        // print_cond_node (print_cmd.c:881) prints the stored op — so GNU
        // re-serializes `[[ x && y ]]` as `[[ -n x && -n y ]]`. Rubash keeps
        // the [[ ]] body as a flat arg list; reproduce the wrap at print
        // time. Terms that are OPERANDS of a unary/binary operator (prev is
        // Unary/Binary) are not wrapped, and operator matching runs on the
        // rendered word (a quoted `"&&"` keeps its quotes and classifies as
        // a term, exactly like GNU's token stream).
        let mut parts: Vec<String> = Vec::with_capacity(rendered.len());
        let mut prev: Option<CondToken> = None;
        for (index, word) in rendered.iter().enumerate() {
            let kind = classify_cond_token(Some(word.as_str()));
            if matches!(kind, CondToken::Term)
                && matches!(
                    prev,
                    None | Some(CondToken::Lpar | CondToken::And | CondToken::Or | CondToken::Not)
                )
                && matches!(
                    classify_cond_token(rendered.get(index + 1).map(String::as_str)),
                    CondToken::End
                        | CondToken::Rpar
                        | CondToken::And
                        | CondToken::Or
                        | CondToken::Term
                )
            {
                parts.push("-n".to_string());
            }
            parts.push(word.clone());
            prev = Some(kind);
        }
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                self.cprintf(" ");
            }
            self.cprintf(part);
        }
        // The parser keeps the closing `]]` in args (command_text.rs renders
        // `[[ {args}` verbatim); only add the delimiter when it is absent.
        if conditional.args.last().map(String::as_str) != Some("]]") {
            self.cprintf(" ]]");
        }
    }

    /// Multi-command conditions (`if a; b; then`): GNU stores one
    /// connection chain; join the way `;` connectors render mid-line.
    pub(super) fn print_condition_list(&mut self, conditions: &[CommandNode]) {
        for (index, condition) in conditions.iter().enumerate() {
            if index > 0 {
                self.cprintf("; ");
            }
            self.make_command_string(condition);
        }
    }

    // ---- redirections ----

    /// Render a redirect slice in order (def-redirect lists and exportstr
    /// roundtrips). Heredoc headers print inline; their bodies cannot be
    /// deferred across a `}` boundary the way GNU's global printer does, so
    /// only the header is emitted.
    pub(super) fn print_redirect_slice(&mut self, redirects: &[Redirect]) {
        let count = redirects.len();
        for (index, redirect) in redirects.iter().enumerate() {
            if redirect.kind == RedirectKind::HereDoc {
                let info = HereDocRedirect {
                    fd: redirect.fd,
                    fd_var: redirect.fd_var.clone(),
                    operator: redirect.operator.clone(),
                    operator_metadata: redirect.operator_metadata.clone(),
                    delimiter: redirect.target.clone(),
                    delimiter_metadata: redirect.target_metadata.clone(),
                    strip_tabs: redirect.operator.ends_with("<<-"),
                    quoted_delimiter: false,
                    here_string: false,
                    body: None,
                    body_carrier: None,
                    target_start_position: None,
                    gather_line: None,
                };
                self.cprintf(&heredoc_header(&info));
            } else {
                self.print_redirection(redirect);
            }
            if index + 1 < count {
                self.cprintf(" ");
            }
        }
    }

    /// print_function_def (print_cmd.c:1323): nested `function NAME () ...`
    /// printing. Non-posix mode always prefixes the `function` keyword; the
    /// body indents relative to the enclosing printer state, and the
    /// definition's redirections print after the closing brace.
    pub(super) fn print_function_def_node(&mut self, cmd: &CommandNode) {
        let Some(function) = cmd.function_command.as_ref() else {
            return;
        };
        self.cprintf(&format!("function {} () \n", function.name));
        self.indent(self.indentation);
        self.cprintf("{ \n");
        self.inside_function_def += 1;
        self.indentation += self.indentation_amount;
        if function.body_kind == crate::parser::FunctionBodyKind::Subshell {
            self.indent(self.indentation);
            self.cprintf("( ");
            self.skip_this_indent += 1;
            self.print_command_list(&function.body);
            self.print_deferred_heredocs("");
            self.cprintf(" )");
            let def_redirects = self.collect_redirects(cmd);
            if !def_redirects.is_empty() {
                self.cprintf(" ");
                self.print_redirect_slice(&def_redirects);
            }
            self.was_heredoc = false;
        } else {
            self.print_command_list(&function.body);
            self.print_deferred_heredocs("");
        }
        self.indentation -= self.indentation_amount;
        self.inside_function_def = self.inside_function_def.saturating_sub(1);
        if function.body_kind != crate::parser::FunctionBodyKind::Subshell {
            let def_redirects = self.collect_redirects(cmd);
            if def_redirects.is_empty() {
                self.newline("}");
            } else {
                self.newline("} ");
                self.print_redirect_slice(&def_redirects);
            }
        } else {
            self.newline("}");
        }
    }

    pub(super) fn print_redirection_list(&mut self, cmd: &CommandNode) {
        self.was_heredoc = false;
        let redirects = self.collect_redirects(cmd);
        let count = redirects.len();
        let mut heredoc_index = 0usize;
        for (index, redirect) in redirects.iter().enumerate() {
            if redirect.kind == RedirectKind::HereDoc {
                let info = self.heredoc_info(cmd, redirect, heredoc_index);
                heredoc_index += 1;
                self.cprintf(&heredoc_header(&info));
                let body = heredoc_body_text(cmd, &info);
                self.deferred_heredocs.push(DeferredHeredoc { body });
            } else {
                self.print_redirection(redirect);
            }
            if index + 1 < count {
                self.cprintf(" ");
            }
        }

        if self.deferred_heredocs.is_empty() {
            return;
        }
        if self.printing_connection > 0 {
            return; // bodies flush at the connector
        }
        self.print_heredoc_bodies();
    }

    pub(super) fn heredoc_info(
        &self,
        cmd: &CommandNode,
        redirect: &Redirect,
        heredoc_index: usize,
    ) -> HereDocRedirect {
        heredoc_redirect_info(cmd, redirect, heredoc_index)
    }

    pub(super) fn collect_redirects(&self, cmd: &CommandNode) -> Vec<Redirect> {
        if !cmd.redirects.is_empty() {
            return cmd.redirects.clone();
        }
        let mut redirects = Vec::new();
        if let Some(redirect) = &cmd.redirect_in {
            redirects.push(redirect.as_ref().clone());
        }
        if let Some(redirect) = &cmd.redirect_out {
            redirects.push(redirect.as_ref().clone());
        }
        if let Some(redirect) = &cmd.append {
            redirects.push(redirect.as_ref().clone());
        }
        if let Some(redirect) = &cmd.redirect_err {
            redirects.push(redirect.as_ref().clone());
        }
        if let Some(redirect) = &cmd.redirect_err_append {
            redirects.push(redirect.as_ref().clone());
        }
        if let Some(here_string) = &cmd.here_string {
            if !redirects
                .iter()
                .any(|redirect| redirect.kind == RedirectKind::HereString)
            {
                redirects.push(Redirect {
                    fd: None,
                    fd_var: None,
                    operator: "<<<".to_string(),
                    operator_metadata: Box::new(crate::parser::WordMetadata::literal(
                        0,
                        "<<<".to_string(),
                        "<<<".to_string(),
                    )),
                    kind: RedirectKind::HereString,
                    target: here_string.clone(),
                    target_metadata: Box::new(crate::parser::WordMetadata::literal(
                        0,
                        here_string.clone(),
                        here_string.clone(),
                    )),
                    target_start_position: None,
                    append: false,
                    clobber: false,
                    memo_source: None,
                });
            }
        }
        redirects
    }

    /// print_redirection: byte-exact operator rendering per instruction
    /// (the shared [`print_redirection_text`] owner).
    pub(super) fn print_redirection(&mut self, redirect: &Redirect) {
        self.cprintf(&print_redirection_text(redirect));
    }

    pub(super) fn print_heredoc_bodies(&mut self) {
        self.cprintf("\n");
        let deferred = std::mem::take(&mut self.deferred_heredocs);
        for heredoc in &deferred {
            self.cprintf(&heredoc.body);
            self.cprintf("\n");
        }
        self.was_heredoc = true;
    }

    /// print_deferred_heredocs(connector): print the connector string, then
    /// any deferred heredoc bodies. `;`-only connectors are swallowed.
    pub(super) fn print_deferred_heredocs(&mut self, connector: &str) {
        let print_connector =
            !connector.is_empty() && (connector.as_bytes()[0] != b';' || connector.len() > 1);
        if print_connector {
            self.cprintf(connector);
        }
        if !self.deferred_heredocs.is_empty() {
            self.print_heredoc_bodies();
            if print_connector {
                self.cprintf(" ");
            }
        }
        self.deferred_heredocs.clear();
    }
}
