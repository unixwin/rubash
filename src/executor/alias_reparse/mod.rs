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

    pub(in crate::executor) fn execute_alias_introduced_case(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        // TODO(parse.y/alias.c/execute_cmd.c): Same parser-stream issue as the
        // alias-introduced `for` path, narrowed to single-line `case` forms in
        // alias7.sub.
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        let words = self.expand_aliases(&command.words);
        // rubash#3557: a literal `case` head word (the parser froze
        // it as data — GNU `(`/`{` operators and reserved words exist only
        // unquoted, parse.y:3667 read_token) is a plain command name, not
        // syntax; only an alias VALUE re-lexed via push_string
        // (parse.y:3249 alias_expand_token) may open compound syntax here.
        if words.first().map(String::as_str) != Some("case")
            || command.words.first().map(String::as_str) == Some("case")
        {
            return Ok(None);
        }

        if let Some((case_command, redirect_command, next_index)) =
            self.alias_case_command_from_ast(commands, index, command, &words)
        {
            self.execute_case_command_with_redirects(redirect_command, &case_command)?;
            return Ok(Some(next_index));
        }

        let (source, redirect_command, next_index) =
            self.alias_case_source(commands, index, command, &words);
        let tokens = crate::lexer::tokenize_with_options(
            &source,
            crate::lexer::TokenizeOptions {
                input_origin: crate::lexer::InputOrigin::AliasReplacementDeferredHeredoc,
                ..Default::default()
            },
        );
        let reparsed = crate::parser::parse(&tokens);
        if let Some(case_command) = reparsed
            .commands
            .first()
            .and_then(|command| command.case_command.as_ref())
        {
            self.execute_case_command_with_redirects(redirect_command, case_command)?;
            return Ok(Some(next_index));
        }

        if let Some(case_command) = case_command_from_words(&words) {
            self.execute_case_command_with_redirects(redirect_command, &case_command)?;
            return Ok(Some(next_index));
        }

        Ok(None)
    }

    pub(in crate::executor) fn execute_alias_introduced_coproc(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        let words = self.expand_aliases(&command.words);
        // rubash#3557: a literal `coproc` head word (the parser froze
        // it as data — GNU `(`/`{` operators and reserved words exist only
        // unquoted, parse.y:3667 read_token) is a plain command name, not
        // syntax; only an alias VALUE re-lexed via push_string
        // (parse.y:3249 alias_expand_token) may open compound syntax here.
        if words.first().map(String::as_str) != Some("coproc")
            || command.words.first().map(String::as_str) == Some("coproc")
        {
            return Ok(None);
        }

        let mut source = alias_compound_source_words(&words);
        if words.get(1).map(String::as_str) == Some("-c") {
            source = format!("coproc {}", alias_compound_source_words(&words[1..]));
        }
        append_source_redirects(&mut source, command);
        let mut next_index = index + 1;
        if alias_coproc_needs_following_body(&words) {
            if let Some(next_command) = commands.get(next_index) {
                if command_is_coproc_body_candidate(next_command) {
                    source.push(' ');
                    source.push_str(&bash_command_source_text(next_command));
                    next_index += 1;
                }
            }
        }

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
            .is_some_and(|command| command.coproc_command.is_some())
        {
            return Ok(None);
        }

        self.execute_ast(&reparsed)?;
        Ok(Some(next_index))
    }

    fn alias_case_command_from_ast<'a>(
        &self,
        commands: &'a [CommandNode],
        index: usize,
        command: &'a CommandNode,
        words: &'a [String],
    ) -> Option<(CaseCommand, &'a CommandNode, usize)> {
        let word = words.get(1)?.clone();
        let mut header_index = 2;
        while header_index < words.len() && words[header_index] != "in" {
            header_index += 1;
        }
        if header_index >= words.len() {
            return None;
        }
        let mut clauses = Vec::new();

        let mut pattern_index = header_index + 1;
        let mut current_command = command;
        let mut current_words = words;
        let mut current_command_index = index;
        let (redirect_command, next_index) = loop {
            let patterns = collect_alias_case_patterns(
                commands,
                current_command,
                current_command_index,
                current_words,
                pattern_index,
            )?;
            let mut body = Vec::new();
            let boundary = collect_alias_case_body(
                commands,
                patterns.command,
                patterns.command_index,
                patterns.words,
                patterns.body_start,
                &mut body,
            )?;
            let clause_index = clauses.len();
            let pattern_nodes = patterns
                .patterns
                .iter()
                .enumerate()
                .map(|(pattern_index, pattern)| {
                    crate::parser::CasePattern::new(pattern.clone(), clause_index, pattern_index)
                })
                .collect();
            clauses.push(CaseClause {
                pattern_open_delimiter: None,
                pattern_open_delimiter_metadata: None,
                pattern_separators: vec![
                    "|".to_string();
                    patterns.patterns.len().saturating_sub(1)
                ],
                pattern_separator_metadata: (0..patterns.patterns.len().saturating_sub(1))
                    .map(|index| synthetic_word_metadata(index, "|"))
                    .collect(),
                pattern_close_delimiter: ")".to_string(),
                pattern_close_delimiter_metadata: synthetic_keyword_metadata(")"),
                patterns: patterns.patterns,
                pattern_nodes,
                body,
                terminator: boundary.terminator,
                terminator_metadata: boundary
                    .terminator_text
                    .as_deref()
                    .map(synthetic_keyword_metadata),
                terminator_text: boundary.terminator_text,
            });
            if boundary.ended_case {
                break (boundary.command, boundary.command_index + 1);
            }
            let same_command = boundary.command_index == current_command_index;
            current_command = boundary.command;
            if !same_command {
                current_words = &boundary.command.words;
            }
            current_command_index = boundary.command_index;
            pattern_index = boundary.next_word_index;
        };

        Some((
            CaseCommand {
                keyword: "case".to_string(),
                keyword_metadata: synthetic_keyword_metadata("case"),
                word_metadata: crate::parser::WordMetadata::new(0, word.clone(), word.clone()),
                word,
                in_keyword: "in".to_string(),
                in_keyword_metadata: synthetic_keyword_metadata("in"),
                clauses,
                end_keyword: "esac".to_string(),
                end_keyword_metadata: synthetic_keyword_metadata("esac"),
            },
            redirect_command,
            next_index,
        ))
    }

    fn alias_case_source<'a>(
        &self,
        commands: &'a [CommandNode],
        index: usize,
        command: &'a CommandNode,
        words: &[String],
    ) -> (String, &'a CommandNode, usize) {
        let mut source = words.join(" ");
        let mut redirect_command = command;
        let mut next_index = index + 1;

        for command_index in index + 1..commands.len() {
            let Some(next_command) = commands.get(command_index) else {
                break;
            };
            let mut command_source = bash_command_text(next_command);
            if command_contains_word(next_command, "esac") {
                command_source = command_words_text(next_command);
                redirect_command = next_command;
                next_index = command_index + 1;
                if !command_source.is_empty() {
                    push_command_separator(&mut source);
                    source.push_str(&command_source);
                }
                break;
            }

            if !command_source.is_empty() {
                push_command_separator(&mut source);
                source.push_str(&command_source);
            }
            next_index = command_index + 1;
        }

        (source, redirect_command, next_index)
    }

    pub(in crate::executor) fn execute_alias_heredoc(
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
        if !self.shell_state.aliases.contains_key(first_word) {
            return Ok(None);
        }

        let Some(mut source) = self.alias_parser_source(first_word, &command.words[1..]) else {
            return Ok(None);
        };
        if !source.contains("<<") {
            return Ok(None);
        }

        let mut next_index = index + 1;
        while let Some(delimiter) = pending_heredoc_delimiter(&source) {
            let Some(next_command) = commands.get(next_index) else {
                break;
            };
            let line = command_node_source_line(next_command);
            source.push('\n');
            source.push_str(&line);
            next_index += 1;
            if heredoc_delimiter_line_matches(&line, &delimiter, false) {
                break;
            }
        }

        self.shell_state.expanding_aliases.push(first_word.clone());
        // parse.y gather_here_documents (parse.y:3120) reads the
        // here-document body from the same input stream the replacement
        // text is parsed from: by the time this reparse runs,
        // execute_alias_heredoc has already assembled the body lines
        // (from the alias value itself or the outer AST, lines 549-560)
        // into "source", so the body is self-contained. Tokenize with the
        // Direct origin: the deferred-heredoc origin would make the lexer
        // emit an empty HereDocBody (lexer/mod.rs:200) and the body lines
        // would execute as commands (heredoc10.sub "hello: command not
        // found").
        let tokens = crate::lexer::tokenize(&source);
        let commands = crate::parser::parse(&tokens);
        let result = self.execute_ast(&commands);
        self.shell_state.expanding_aliases.pop();
        result?;
        Ok(Some(next_index))
    }
}

mod helpers;
use helpers::*;
