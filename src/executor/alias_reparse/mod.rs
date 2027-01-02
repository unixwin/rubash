use super::alias_case::*;
use super::*;

impl Executor {
    pub(in crate::executor) fn execute_alias_introduced_compound_source(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        if !self.alias_expansion_enabled() {
            return Ok(None);
        }

        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        let Some(first_word) = command.words.first() else {
            return Ok(None);
        };
        if self
            .shell_state
            .expanding_aliases
            .iter()
            .any(|alias| alias == first_word)
        {
            return Ok(None);
        }

        let Some(mut source) = self.alias_parser_source(first_word, &command.words[1..]) else {
            return Ok(None);
        };
        let compound_alias = alias_source_compound_end_word(&source).is_some();
        append_source_redirects(&mut source, command);
        if alias_source_compound_end_word(&source).is_none() {
            return Ok(None);
        }

        let mut next_index = index + 1;
        if !source_has_matching_compound_end(&source) {
            for command_index in index + 1..commands.len() {
                let Some(next_command) = commands.get(command_index) else {
                    break;
                };
                let command_source = if compound_alias {
                    alias_reparse_command_source(next_command)
                } else {
                    bash_command_source_text(next_command)
                };
                if !command_source.is_empty() {
                    push_command_separator(&mut source);
                    source.push_str(&command_source);
                }
                next_index = command_index + 1;
                if source_has_matching_compound_end(&source) {
                    break;
                }
            }
        }

        if !source_has_matching_compound_end(&source) {
            return Ok(None);
        }

        self.shell_state.expanding_aliases.push(first_word.clone());
        let tokens = crate::lexer::tokenize_with_options(
            &source,
            crate::lexer::TokenizeOptions {
                input_origin: crate::lexer::InputOrigin::AliasReplacementDeferredHeredoc,
                ..Default::default()
            },
        );
        let reparsed = crate::parser::parse(&tokens);
        let result = self.execute_ast(&reparsed);
        self.shell_state.expanding_aliases.pop();
        result?;
        Ok(Some(next_index))
    }

    pub(in crate::executor) fn execute_alias_introduced_inversion(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        // rubash#1355: an assignment prefix makes `!` an ordinary word
        // (GNU parse.y simple_command prefix rule) — only an
        // alias-INTRODUCED `!` on a prefix-free command may invert.
        if !command.assignments.is_empty()
            || !command.compound_assignments.is_empty()
            || !command.array_element_assignments.is_empty()
        {
            return Ok(None);
        }
        let words = self.expand_aliases(&command.words);
        // rubash#3557: a literal `!` head word (the parser froze
        // it as data — GNU `(`/`{` operators and reserved words exist only
        // unquoted, parse.y:3667 read_token) is a plain command name, not
        // syntax; only an alias VALUE re-lexed via push_string
        // (parse.y:3249 alias_expand_token) may open compound syntax here.
        if words.first().map(String::as_str) != Some("!")
            || command.words.first().map(String::as_str) == Some("!")
        {
            return Ok(None);
        }

        let mut source = alias_compound_source_words(&words);
        append_source_redirects(&mut source, command);
        let tokens = crate::lexer::tokenize_with_options(
            &source,
            crate::lexer::TokenizeOptions {
                input_origin: crate::lexer::InputOrigin::AliasReplacementDeferredHeredoc,
                ..Default::default()
            },
        );
        let reparsed = crate::parser::parse(&tokens);
        if !reparsed.commands.first().is_some_and(|command| {
            command.inverted
                || command.inverted_command.is_some()
                || command.words.first().map(String::as_str) == Some("!")
        }) {
            return Ok(None);
        }

        self.execute_ast(&reparsed)?;
        Ok(Some(index + 1))
    }

    pub(in crate::executor) fn execute_alias_introduced_subshell(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        let words = self.expand_aliases(&command.words);
        // rubash#3557: a literal `(` head word (the parser froze
        // it as data — GNU `(`/`{` operators and reserved words exist only
        // unquoted, parse.y:3667 read_token) is a plain command name, not
        // syntax; only an alias VALUE re-lexed via push_string
        // (parse.y:3249 alias_expand_token) may open compound syntax here.
        if words.first().map(String::as_str) != Some("(")
            || command.words.first().map(String::as_str) == Some("(")
        {
            return Ok(None);
        }

        let (source, next_index) = alias_group_source(commands, index, command, &words, ")");
        let tokens = crate::lexer::tokenize_with_options(
            &source,
            crate::lexer::TokenizeOptions {
                input_origin: crate::lexer::InputOrigin::AliasReplacementDeferredHeredoc,
                ..Default::default()
            },
        );
        let reparsed = crate::parser::parse(&tokens);
        if !reparsed
            .commands
            .first()
            .is_some_and(|command| command.subshell_command.is_some())
        {
            return Ok(None);
        }

        self.execute_ast(&reparsed)?;
        Ok(Some(next_index))
    }

    pub(in crate::executor) fn execute_alias_introduced_brace_group(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        let words = self.expand_aliases(&command.words);
        // rubash#3557: a literal `{` head word (the parser froze
        // it as data — GNU `(`/`{` operators and reserved words exist only
        // unquoted, parse.y:3667 read_token) is a plain command name, not
        // syntax; only an alias VALUE re-lexed via push_string
        // (parse.y:3249 alias_expand_token) may open compound syntax here.
        if words.first().map(String::as_str) != Some("{")
            || command.words.first().map(String::as_str) == Some("{")
        {
            return Ok(None);
        }

        let (source, next_index) = alias_group_source(commands, index, command, &words, "}");
        let tokens = crate::lexer::tokenize_with_options(
            &source,
            crate::lexer::TokenizeOptions {
                input_origin: crate::lexer::InputOrigin::AliasReplacementDeferredHeredoc,
                ..Default::default()
            },
        );
        let reparsed = crate::parser::parse(&tokens);
        if !reparsed
            .commands
            .first()
            .is_some_and(|command| command.brace_group.is_some())
        {
            return Ok(None);
        }

        self.execute_ast(&reparsed)?;
        Ok(Some(next_index))
    }

    pub(in crate::executor) fn execute_alias_introduced_function(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        let words = self.expand_aliases(&command.words);
        // rubash#3557: a literal `function` head word (the parser froze
        // it as data — GNU `(`/`{` operators and reserved words exist only
        // unquoted, parse.y:3667 read_token) is a plain command name, not
        // syntax; only an alias VALUE re-lexed via push_string
        // (parse.y:3249 alias_expand_token) may open compound syntax here.
        if words.first().map(String::as_str) != Some("function")
            || command.words.first().map(String::as_str) == Some("function")
        {
            return Ok(None);
        }

        let mut source = alias_compound_source_words(&words);
        let mut next_index = index + 1;
        if words.len() == 2 {
            if let Some(next_command) = commands.get(next_index) {
                if command_is_function_body_candidate(next_command) {
                    source.push(' ');
                    source.push_str(&bash_command_source_text(next_command));
                    next_index += 1;
                }
            }
        } else if alias_function_source_starts_compound_body(&source) {
            while !source_has_matching_function_compound_body_end(&source) {
                let Some(next_command) = commands.get(next_index) else {
                    break;
                };
                let command_source = alias_reparse_command_source(next_command);
                if !command_source.is_empty() {
                    push_command_separator(&mut source);
                    source.push_str(&command_source);
                }
                next_index += 1;
            }
        }
        append_source_redirects(&mut source, command);

        let tokens = crate::lexer::tokenize_with_options(
            &source,
            crate::lexer::TokenizeOptions {
                input_origin: crate::lexer::InputOrigin::AliasReplacementDeferredHeredoc,
                ..Default::default()
            },
        );
        let reparsed = crate::parser::parse(&tokens);
        if !reparsed
            .commands
            .first()
            .is_some_and(|command| command.function_command.is_some())
        {
            return Ok(None);
        }

        self.execute_ast(&reparsed)?;
        Ok(Some(next_index))
    }

    pub(in crate::executor) fn execute_alias_introduced_time(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        // rubash#1355: same prefix rule as the inversion probe above —
        // after `A=1`, `time` is a command name, not the keyword.
        if !command.assignments.is_empty()
            || !command.compound_assignments.is_empty()
            || !command.array_element_assignments.is_empty()
        {
            return Ok(None);
        }
        let words = self.expand_aliases(&command.words);
        // rubash#3557: a literal `time` head word (the parser froze
        // it as data — GNU `(`/`{` operators and reserved words exist only
        // unquoted, parse.y:3667 read_token) is a plain command name, not
        // syntax; only an alias VALUE re-lexed via push_string
        // (parse.y:3249 alias_expand_token) may open compound syntax here.
        if words.first().map(String::as_str) != Some("time")
            || command.words.first().map(String::as_str) == Some("time")
        {
            return Ok(None);
        }
        // rubash#1520: decline when the ORIGINAL node's head was frozen
        // as a plain word at parse time (quoted, or reclassified by the
        // lexer under a POSIX pass — parse.y:3286). The reparse below
        // works from reprinted source text, which drops the quoting and
        // the token kinds the verdict was frozen into; letting it run
        // would resurrect the keyword reading GNU never made. Normal
        // dispatch runs the node as an ordinary command instead.
        if command.time_head_plain_word {
            return Ok(None);
        }

        let (source, next_index) = alias_time_source(commands, index, command, &words);
        // rubash#1520: this reparse's parse moment is the execution
        // moment, so the #1218 verdict recorded on the built nodes is
        // the live one — unlike parser-built nodes, whose verdict was
        // frozen when their reader unit was parsed.
        let alias_time_plain_word = posix_time_dash_word(&words, self.posix_mode_enabled());
        if let Some(time_command) =
            alias_time_arithmetic_command(command, &words, alias_time_plain_word)
        {
            self.execute_time_ast_command(&time_command)?;
            return Ok(Some(index + 1));
        }
        if let Some((case_command, redirect_command, next_index)) =
            alias_time_case_command(commands, index, command, &words)
        {
            let time_command = alias_time_command_from_words(
                &words,
                alias_timed_case_command(case_command, redirect_command),
                alias_time_plain_word,
            );
            self.execute_time_ast_command(&time_command)?;
            return Ok(Some(next_index));
        }

        let tokens = crate::lexer::tokenize_with_options(
            &source,
            crate::lexer::TokenizeOptions {
                // rubash#1520: this reparse reads the text NOW, so its
                // initial parse mode is the live one — a folded `time`
                // verdict must be frozen under the same mode GNU's
                // reader would apply at this moment.
                initial_posix: self.posix_mode_enabled(),
                input_origin: crate::lexer::InputOrigin::AliasReplacementDeferredHeredoc,
                ..Default::default()
            },
        );
        let reparsed = crate::parser::parse(&tokens);
        if !reparsed
            .commands
            .first()
            .is_some_and(|command| command.time_command.is_some())
        {
            return Ok(None);
        }

        self.execute_ast(&reparsed)?;
        Ok(Some(next_index))
    }
}

mod case_coproc_heredoc;
mod helpers;
use helpers::*;
