//! Conditional command and redirection formatting methods for [`Printer`].

use super::*;

impl Printer {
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

    /// print_redirection_list for a function definition's redirections
    /// (print_cmd.c print_function_def / named_function_string): the
    /// headers, then every here-document body.
    pub(super) fn print_def_redirects(&mut self, redirects: &DefRedirects) {
        let count = redirects.list.len();
        let mut heredocs = redirects.heredocs.iter();
        for (index, redirect) in redirects.list.iter().enumerate() {
            match redirect.kind {
                RedirectKind::HereDoc => {
                    if let Some(info) = heredocs.next() {
                        self.cprintf(&heredoc_header(info));
                        let body = heredoc_body_text(None, info);
                        self.deferred_heredocs.push(DeferredHeredoc { body });
                    }
                }
                _ => self.print_redirection(redirect),
            }
            if index + 1 < count {
                self.cprintf(" ");
            }
        }
        if !self.deferred_heredocs.is_empty() && self.printing_connection == 0 {
            self.print_heredoc_bodies();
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
            let def_redirects = self.definition_redirects(cmd);
            if !def_redirects.is_empty() {
                self.cprintf(" ");
                self.print_def_redirects(&def_redirects);
            }
            self.was_heredoc = false;
        } else {
            self.print_command_list(&function.body);
            self.print_deferred_heredocs("");
        }
        self.indentation -= self.indentation_amount;
        self.inside_function_def = self.inside_function_def.saturating_sub(1);
        if function.body_kind != crate::parser::FunctionBodyKind::Subshell {
            let def_redirects = self.definition_redirects(cmd);
            if def_redirects.is_empty() {
                self.newline("}");
            } else {
                self.newline("} ");
                self.print_def_redirects(&def_redirects);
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
                let body = heredoc_body_text(cmd.heredoc.as_deref(), &info);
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

    pub(super) fn definition_redirects(&self, cmd: &CommandNode) -> DefRedirects {
        DefRedirects {
            list: self.collect_redirects(cmd),
            heredocs: cmd
                .heredoc_redirects
                .iter()
                .filter(|info| !info.here_string)
                .cloned()
                .collect(),
        }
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
