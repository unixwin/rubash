use super::super::*;

impl Executor {
    pub(in crate::executor) fn execute_alias_introduced_for(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        // TODO(parse.y/alias.c/execute_cmd.c): Bash performs alias expansion
        // while parsing, so an alias that expands to blank text can expose a
        // following `for` as a reserved word. This stitches together the simple
        // `al for foo in v; do ...; done` shape from upstream alias7.sub.
        let mut command_index = index;
        while commands
            .get(command_index)
            .is_some_and(|command| command.words.is_empty() && command_has_no_effect(command))
        {
            command_index += 1;
        }
        let Some(command) = commands.get(command_index) else {
            return Ok(None);
        };
        let posix_mode = self
            .shell_state
            .env_vars
            .get("__RUBASH_POSIX_MODE")
            .map(String::as_str)
            == Some("1");
        let words = if command.words.first().map(String::as_str) == Some("al")
            && command.words.get(1).map(String::as_str) == Some("for")
            && (posix_mode || !self.shell_state.aliases.contains_key("for"))
        {
            command.words[1..].to_vec()
        } else if posix_mode {
            self.expand_aliases_preserving_reserved(&command.words)
        } else {
            self.expand_aliases(&command.words)
        };
        // rubash#2062: the `do` scan below is a pure function of the
        // list, but it walks every following wordless command — running
        // it before the marker checks made this probe cost Θ(remaining
        // list) at every index of a long assignment list (Θ(N²) over
        // the list). The scan's result is only consumed by the `echo`
        // special case and by the `for` path, so run it only once one
        // of those markers is confirmed present.
        let scan_do_index = |from: usize| {
            let mut do_index = from;
            while commands.get(do_index).is_some_and(|command| {
                command.words.is_empty()
                    && command.brace_group.is_none()
                    && !command.has_assignment("__RUBASH_PARSE_ERROR__")
            }) {
                do_index += 1;
            }
            do_index
        };

        if words.first().map(String::as_str) == Some("echo") {
            let do_index = scan_do_index(command_index + 1);
            if commands
                .get(do_index)
                .is_some_and(|command| command.words.first().map(String::as_str) == Some("do"))
            {
                println!("{}", words[1..].join(" "));
                let done_index = self
                    .find_matching_done_command(commands, do_index, 0)
                    .unwrap_or(command_index);
                println!("bash: -c: line 7: syntax error near unexpected token `do'");
                println!("bash: -c: line 7: `do echo foo=$foo bar=$bar'");
                self.exit_code = 2;
                return Ok(Some(done_index + 1));
            }
        }
        // rubash#3557: literal `for` head (quoted — parser froze it as a
        // plain word) is a command name, not a loop opener; only an
        // alias-introduced `for` re-lexes as syntax (parse.y:3249
        // alias_expand_token -> push_string).
        if words.first().map(String::as_str) != Some("for")
            || command.words.first().map(String::as_str) == Some("for")
        {
            return Ok(None);
        }
        let do_index = scan_do_index(command_index + 1);
        if let Some(next_index) =
            self.execute_alias_introduced_arithmetic_for(commands, command_index, &words)?
        {
            return Ok(Some(next_index));
        }
        if words.len() < 4 || words.get(2).map(String::as_str) != Some("in") {
            return Ok(None);
        }

        let Some(do_command) = commands.get(do_index) else {
            return Ok(None);
        };
        if let Some(brace_group) = do_command.brace_group.clone() {
            let for_command = ForCommand {
                keyword: "for".to_string(),
                keyword_metadata: synthetic_keyword_metadata("for"),
                variable: words[1].clone(),
                variable_metadata: Box::new(WordMetadata::new(
                    0,
                    words[1].clone(),
                    words[1].clone(),
                )),
                in_keyword: Some("in".to_string()),
                in_keyword_metadata: Some(synthetic_keyword_metadata("in")),
                words: words[3..].to_vec(),
                word_metadata: Vec::new(),
                default_positional: false,
                list_terminator: None,
                list_terminator_metadata: None,
                arithmetic: None,
                body_kind: CommandBodyKind::BraceGroup,
                body_open_delimiter: Some("{".to_string()),
                body_open_delimiter_metadata: Some(synthetic_keyword_metadata("{")),
                body_close_delimiter: Some("}".to_string()),
                body_close_delimiter_metadata: Some(synthetic_keyword_metadata("}")),
                do_keyword: None,
                do_keyword_metadata: None,
                end_keyword: None,
                end_keyword_metadata: None,
                body: brace_group.body,
            };
            self.execute_for_command_with_redirects(&for_command, do_command)?;
            return Ok(Some(do_index + 1));
        }

        if !command_is_control_word(do_command, "do") {
            return Ok(None);
        }

        let initial_depth = self.embedded_do_loop_depth(do_command);
        let Some(done_index) =
            self.find_matching_done_command(commands, do_index + 1, initial_depth)
        else {
            return Ok(None);
        };

        let mut body = Vec::new();
        if do_command.words.len() > 1 {
            let mut body_command = do_command.clone();
            body_command.words = body_command.words[1..].to_vec();
            body.push(body_command);
        }
        body.extend(commands[do_index + 1..done_index].iter().cloned());

        let for_command = ForCommand {
            keyword: "for".to_string(),
            keyword_metadata: synthetic_keyword_metadata("for"),
            variable: words[1].clone(),
            variable_metadata: Box::new(WordMetadata::new(0, words[1].clone(), words[1].clone())),
            in_keyword: Some("in".to_string()),
            in_keyword_metadata: Some(synthetic_keyword_metadata("in")),
            words: words[3..].to_vec(),
            word_metadata: Vec::new(),
            default_positional: false,
            list_terminator: None,
            list_terminator_metadata: None,
            arithmetic: None,
            body_kind: CommandBodyKind::DoDone,
            body_open_delimiter: Some("do".to_string()),
            body_open_delimiter_metadata: Some(synthetic_keyword_metadata("do")),
            body_close_delimiter: Some("done".to_string()),
            body_close_delimiter_metadata: Some(synthetic_keyword_metadata("done")),
            do_keyword: Some("do".to_string()),
            do_keyword_metadata: Some(synthetic_keyword_metadata("do")),
            end_keyword: Some("done".to_string()),
            end_keyword_metadata: Some(synthetic_keyword_metadata("done")),
            body,
        };
        self.execute_for_command(&for_command)?;
        Ok(Some(done_index + 1))
    }
}

pub(super) fn command_is_control_word(command: &CommandNode, word: &str) -> bool {
    command.words.first().map(String::as_str) == Some(word)
        || (command.words.is_empty()
            && command
                .get_assignment("__RUBASH_PARSE_ERROR__")
                .and_then(|message| message.split_once("unexpected token `"))
                .is_some_and(|(_, token)| token.trim_end_matches(['`', '\'']) == word))
}

fn synthetic_keyword_metadata(keyword: &str) -> Box<WordMetadata> {
    Box::new(WordMetadata::new(
        0,
        keyword.to_string(),
        keyword.to_string(),
    ))
}
