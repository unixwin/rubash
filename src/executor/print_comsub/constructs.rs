use super::ComsubPrinter;
use crate::parser::{
    ArithmeticForCommand, CaseCommand, CaseTerminator, CommandNode, ElifBranch, FunctionCommand,
    IfCommand, Redirect, WordMetadata,
};

impl ComsubPrinter {
    /// print_cmd.c:618 print_for_command / print_select_command /
    /// print_cmd.c:635 print_arith_for_command.
    pub(super) fn print_for_or_select(
        &mut self,
        variable: &str,
        words: &[String],
        metadata: &[WordMetadata],
        default_positional: bool,
        arithmetic: Option<&ArithmeticForCommand>,
        body: &[CommandNode],
    ) {
        let keyword = if arithmetic.is_some() { "for" } else { "for " };
        let _ = keyword; // both spellings are `for`
        match arithmetic {
            Some(arithmetic) => {
                self.cprintf(&format!(
                    "for (({}; {}; {}))",
                    arithmetic.init, arithmetic.test, arithmetic.update
                ));
            }
            None => {
                let list = if default_positional {
                    "\"$@\"".to_string()
                } else {
                    Self::words_source_text(words, metadata)
                };
                self.cprintf(&format!("for {variable} in {list}"));
                self.cprintf(";");
            }
        }
        self.newline("do\n");
        self.indentation += 4;
        self.print_command_list(body);
        self.semicolon();
        self.indentation -= 4;
        self.newline("done");
    }

    /// print_cmd.c:836 print_if_command. `elif` chains print as nested
    /// `else` + `if` nodes — the parser's false_case holds the nested if,
    /// with the trailing `else` body at the innermost level.
    pub(super) fn print_if_command(&mut self, if_command: &IfCommand) {
        self.cprintf("if ");
        self.skip_this_indent += 1;
        self.print_command_list(&if_command.condition);
        self.semicolon();
        self.cprintf(" then\n");
        self.indentation += 4;
        self.print_command_list(&if_command.then_body);
        self.indentation -= 4;
        // print_cmd.c:869-878: the before-else `semicolon()` lives INSIDE
        // the false_case branch, and the trailing `semicolon(); newline
        // ("fi")` always runs — a no-else `if` therefore has exactly one
        // `;` (before `fi`), and a nested elif chain gets one before the
        // `else` and one after the inner `fi` (it is the else body's list
        // member).
        if !if_command.elif_branches.is_empty() {
            self.print_elif_chain(if_command);
        } else if let Some(else_body) = &if_command.else_body {
            self.semicolon();
            self.newline("else\n");
            self.indentation += 4;
            self.print_command_list(else_body);
            self.indentation -= 4;
        }
        self.semicolon();
        self.newline("fi");
    }

    fn print_elif_chain(&mut self, if_command: &IfCommand) {
        let Some(first) = if_command.elif_branches.first() else {
            return;
        };
        self.semicolon();
        self.newline("else\n");
        self.indentation += 4;
        // The nested `if` is the else body's command: it starts with the
        // current indentation (make_command_string_internal's indent()).
        self.indent();
        self.cprintf("if ");
        self.skip_this_indent += 1;
        self.print_command_list(&first.condition);
        self.semicolon();
        self.cprintf(" then\n");
        self.indentation += 4;
        self.print_command_list(&first.body);
        self.indentation -= 4;
        let rest = ElifChainRest {
            elifs: &if_command.elif_branches[1..],
            else_body: if_command.else_body.as_deref(),
        };
        self.print_elif_rest(&rest);
        self.semicolon();
        self.newline("fi");
        self.indentation -= 4;
    }

    fn print_elif_rest(&mut self, rest: &ElifChainRest<'_>) {
        if let Some(next) = rest.elifs.first() {
            self.semicolon();
            self.newline("else\n");
            self.indentation += 4;
            self.indent();
            self.cprintf("if ");
            self.skip_this_indent += 1;
            self.print_command_list(&next.condition);
            self.semicolon();
            self.cprintf(" then\n");
            self.indentation += 4;
            self.print_command_list(&next.body);
            self.indentation -= 4;
            let inner = ElifChainRest {
                elifs: &rest.elifs[1..],
                else_body: rest.else_body,
            };
            self.print_elif_rest(&inner);
            self.semicolon();
            self.newline("fi");
            self.indentation -= 4;
        } else if let Some(else_body) = rest.else_body {
            self.semicolon();
            self.newline("else\n");
            self.indentation += 4;
            self.print_command_list(else_body);
            self.indentation -= 4;
        }
    }

    /// print_cmd.c:750 print_case_command + print_case_clauses.
    pub(super) fn print_case_command(&mut self, case_command: &CaseCommand) {
        let word = Self::word_source_text(&case_command.word, Some(&case_command.word_metadata));
        self.cprintf(&format!("case {word} in "));
        let mut first = true;
        self.indentation += 4;
        for clause in &case_command.clauses {
            // print_cmd.c:771: in comsub printing the first clause's
            // patterns stay on the `case w in ` line — a newline there
            // would let the re-parse misread a reserved word after `in`.
            if !first {
                self.newline("");
            }
            first = false;
            let patterns = clause
                .patterns
                .iter()
                .enumerate()
                .map(|(index, pattern)| {
                    // Patterns keep their raw token text (quotes intact),
                    // the same word contract as every other printer.
                    clause
                        .pattern_nodes
                        .get(index)
                        .map(|node| node.raw_text.trim().to_string())
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| pattern.clone())
                })
                .collect::<Vec<_>>()
                .join(" | ");
            // An `esac` pattern only parses behind an opening paren
            // (print_cmd.c:782-787).
            let paren = if clause.patterns.first().is_some_and(|p| p == "esac") {
                "("
            } else {
                ""
            };
            self.cprintf(&format!("{paren}{patterns})\n"));
            self.indentation += 4;
            self.print_command_list(&clause.body);
            self.indentation -= 4;
            match clause.terminator {
                CaseTerminator::FallThrough => self.newline(";&"),
                CaseTerminator::TestNext => self.newline(";;&"),
                CaseTerminator::Break => self.newline(";;"),
            }
        }
        self.indentation -= 4;
        self.newline("esac");
    }

    /// print_cmd.c:1323 print_function_def.
    pub(super) fn print_function_def(&mut self, function_command: &FunctionCommand) {
        // print_cmd.c:1346-1351: without posixly_correct GNU ALWAYS prints
        // the `function` prefix, even for `name() { ... }` sources.
        self.cprintf(&format!("function {} () \n", function_command.name));
        self.indent();
        self.cprintf("{ \n");
        self.inside_function_def += 1;
        self.indentation += 4;
        self.print_command_list(&function_command.body);
        self.indentation -= 4;
        self.inside_function_def -= 1;
        self.newline("}");
    }

    pub(super) fn print_redirects_of(&mut self, command: &CommandNode) {
        if command.redirects.is_empty() && command.heredoc_redirects.is_empty() {
            return;
        }
        self.cprintf(" ");
        self.print_redirect_list(command);
    }

    /// print_cmd.c:1070 print_redirection_list — redirections joined by
    /// single spaces; here-documents print their header in place
    /// (print_cmd.c:1118 print_heredoc_header, `<<'DELIM'` with no space)
    /// and their body block right after (print_cmd.c:1035
    /// print_heredoc_bodies: `\n` + body lines + terminator + `\n`).
    fn print_redirect_list(&mut self, command: &CommandNode) {
        let mut parts = Vec::new();
        for redirect in &command.redirects {
            // The parser mirrors each here-document in the ordered
            // redirects list; heredoc_redirects is the richer record (it
            // carries the gathered body), so print here-documents from
            // there only.
            if matches!(redirect.kind, crate::parser::RedirectKind::HereDoc)
                && !command.heredoc_redirects.is_empty()
            {
                continue;
            }
            parts.push(self.redirect_text(redirect));
        }
        for heredoc in &command.heredoc_redirects {
            let mut text = String::new();
            if let Some(fd) = heredoc.fd.filter(|fd| *fd != 0) {
                text.push_str(&fd.to_string());
            }
            text.push_str(heredoc.operator.trim_end());
            if heredoc.quoted_delimiter {
                text.push('\'');
                text.push_str(&heredoc.delimiter);
                text.push('\'');
            } else {
                text.push_str(&heredoc.delimiter);
            }
            parts.push(text);
        }
        self.cprintf(&parts.join(" "));
        // Here-document bodies print after the redirection line
        // (print_cmd.c:1035-1043): body lines then the terminator on its
        // own line.
        for heredoc in &command.heredoc_redirects {
            let Some(body) = &heredoc.body else {
                continue;
            };
            let decoded = crate::executor::execution_misc::decode_stdin_body_enq(body);
            let mut body_text = decoded.as_str();
            // Strip the transport markers the gathered body carries: the
            // quoted-delimiter tag and the unterminated-EOF flag.
            loop {
                let stripped = body_text
                    .strip_prefix(crate::lexer::QUOTED_HEREDOC_MARKER)
                    .or_else(|| body_text.strip_prefix(crate::executor::markers::DATA_DOLLAR_STR));
                match stripped {
                    Some(rest) => body_text = rest,
                    None => break,
                }
            }
            // The gathered body carries the terminator line; GNU prints
            // body + here_doc_eof separately (print_cmd.c:1143-1147).
            let body_text = body_text
                .strip_suffix(&format!("\n{}", heredoc.delimiter))
                .unwrap_or(body_text);
            self.cprintf("\n");
            self.cprintf(body_text);
            self.cprintf(&heredoc.delimiter);
            self.cprintf("\n");
        }
    }

    /// print_cmd.c:1150 print_redirection through the one shared owner
    /// (`ast_print::print_redirection_text`, the same renderer
    /// `declare -f` uses): parse_comsub stores exactly this text in the
    /// word (parse.y:4632), so `>&2` reads back as `1>&2`, `<&-` as
    /// `0>&-`, `&>f` as `&> f` (rubash#3404).
    fn redirect_text(&mut self, redirect: &Redirect) -> String {
        crate::parser::ast_print::print_redirection_text(redirect)
    }
}

/// The not-first slice of an elif chain plus the trailing else body, for the
/// recursive nested-else printing.
struct ElifChainRest<'a> {
    elifs: &'a [ElifBranch],
    else_body: Option<&'a [CommandNode]>,
}
