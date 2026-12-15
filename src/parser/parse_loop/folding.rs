use crate::lexer::{Token, TokenKind};
use super::super::*;

pub(super) fn fold_inverted_commands(commands: Vec<CommandNode>) -> Vec<CommandNode> {
    commands
        .into_iter()
        .map(|mut command| {
            if !command.inverted {
                return command;
            }

            command.inverted = false;
            let line = command.line;
            let and_or = command.and_or.take();
            let background_flag = command.background;
            command.background = false;
            let mut inverted = CommandNode::new();
            inverted.line = line;
            inverted.logical_line = command.logical_line;
            inverted.and_or = and_or;
            inverted.background = background_flag;
            inverted.inverted_command = Some(InvertedCommand {
                operator: "!".to_string(),
                operator_metadata: operator_metadata("!"),
                command: Box::new(command),
            });
            inverted
        })
        .collect()
}

/// rubash#3949: a trailing `&` on a coproc is a redundant terminator,
/// not a backgrounding operator. GNU's `coproc` is already
/// asynchronous: execute_connection '&' (execute_cmd.c:2822-2845)
/// runs the first command with asynchronous=1, and
/// execute_command_internal dispatches cm_coproc BEFORE any
/// async/subshell fork (execute_cmd.c:666-668), so execute_coproc
/// runs in the parent, binds COPROC/COPROC_PID there (coproc_setvars,
/// execute_cmd.c:2566) and $! equals $COPROC_PID. The `&` therefore
/// must not fold the coproc into a background_command wrapper: the
/// wrapper respawns the whole setup in a child `rubash -c`, and the
/// parent never sees COPROC. A `time` frame (or chain of them) between
/// the `&` and the coproc changes nothing — GNU reaches the same
/// cm_coproc dispatch through the time frame — so the walk follows
/// time_command links to the head. Every other shape still wraps:
/// a coproc inside a pipeline (`coproc cat | cat &`, rubash#2895),
/// a group/subshell (`{ coproc cat; } &`), or an and-or list is
/// backgrounded as a whole in GNU too, and the parent rightly never
/// sees COPROC there.
fn background_command_head_is_coproc(command: &CommandNode) -> bool {
    let mut head = command;
    while let Some(time_command) = &head.time_command {
        head = &time_command.command;
    }
    head.coproc_command.is_some()
}

pub(super) fn fold_background_commands(commands: Vec<CommandNode>) -> Vec<CommandNode> {
    commands
        .into_iter()
        .map(|mut command| {
            if !command.background {
                return command;
            }

            command.background = false;
            if background_command_head_is_coproc(&command) {
                return command;
            }
            let line = command.line;
            let mut background = CommandNode::new();
            background.line = line;
            background.logical_line = command.logical_line;
            background.background_command = Some(BackgroundCommand {
                operator: "&".to_string(),
                operator_metadata: operator_metadata("&"),
                command: Box::new(command),
            });
            background
        })
        .collect()
}

fn operator_metadata(operator: &str) -> Box<WordMetadata> {
    Box::new(build_word_metadata(0, operator, operator))
}

pub(super) fn fold_and_or_list_commands(commands: Vec<CommandNode>) -> Vec<CommandNode> {
    let mut commands = commands;
    let mut folded = Vec::new();
    let mut index = 0;
    while index < commands.len() {
        // GNU parse.y's list reduction (parse.y:1264 `list: list ';' list1`)
        // links the ALREADY-BUILT command into the list — make_cmd.c never
        // copies a COMMAND. The index below only ever advances, so moving
        // the element out (the empty replacement is never re-read: every
        // later access is `commands.get(j)` with j > the taken slot)
        // reproduces the old deep-clone result without copying it.
        let command = std::mem::replace(&mut commands[index], CommandNode::new());
        if command.and_or.is_none() {
            folded.push(command);
            index += 1;
            continue;
        }

        let mut list_commands = vec![command];
        let mut connectors = Vec::new();
        let mut operators = Vec::new();
        index += 1;
        while let Some(connector) = list_commands.last().and_then(|command| command.and_or) {
            connectors.push(connector);
            operators.push(if connector { "&&" } else { "||" }.to_string());
            while commands.get(index).is_some_and(command_is_empty) {
                index += 1;
            }
            if index >= commands.len() {
                break;
            }
            let next = std::mem::replace(&mut commands[index], CommandNode::new());
            list_commands.push(next);
            index += 1;
        }

        if connectors.is_empty() || list_commands.len() != connectors.len() + 1 {
            if !connectors.is_empty() && list_commands.len() == connectors.len() {
                // GNU parse.y yyerror: a `&&`/`||` with no right-hand
                // command because input ended reports "syntax error:
                // unexpected end of file" (the EOF form, at the
                // end-of-input line) and the whole list is discarded —
                // for a list of ANY length, not just a single command.
                // Route through the same __RUBASH_PARSE_ERROR_EOF__
                // marker the dangling-pipeline fold below uses, so the
                // report sites render the EOF form (deep-audit B6-F1).
                let Some(mut command) = list_commands.into_iter().last() else {
                    continue;
                };
                // rubash#3028: same end-line anchor as the dangling
                // pipeline fold — the carrier's line must be the last
                // command's parse-end line (its connector token's
                // line), not its start line.
                if let Some(end_line) = command.end_line {
                    command.line = Some(end_line);
                }
                command
                    .insert_assignment("__RUBASH_PARSE_ERROR_EOF__".to_string(), "1".to_string());
                folded.push(command);
                continue;
            }
            folded.extend(list_commands);
            continue;
        }

        let (Some(first), Some(last)) = (list_commands.first(), list_commands.last()) else {
            continue;
        };
        let mut list = CommandNode::new();
        list.line = first.line;
        list.logical_line = first.logical_line;
        list.background = last.background;
        list.and_or_list = Some(AndOrListCommand {
            commands: list_commands,
            connectors,
            operator_metadata: operators_metadata(&operators),
            operators,
        });
        folded.push(list);
    }
    folded
}

pub(super) fn fold_pipeline_commands(commands: Vec<CommandNode>) -> Vec<CommandNode> {
    let mut commands = commands;
    let mut folded = Vec::new();
    let mut index = 0;
    while index < commands.len() {
        // Same move-not-clone discipline as fold_and_or_list_commands: GNU's
        // pipeline production (parse.y:1378 pipeline: pipeline '|' command)
        // links the parsed stages; the taken slot is never re-read (the
        // index only advances, and skip_empty_pipeline_separators starts
        // from the current, untaken index).
        let command = std::mem::replace(&mut commands[index], CommandNode::new());
        if command.pipe.is_none() {
            folded.push(command);
            index += 1;
            continue;
        }

        let mut stages = vec![command];
        let mut operators = Vec::new();
        index += 1;
        skip_empty_pipeline_separators(&commands, &mut index);
        while index < commands.len() {
            if let Some(pipe) = stages.last().and_then(|stage| stage.pipe) {
                operators.push(if pipe == 2 { "|&" } else { "|" }.to_string());
            }
            let command = std::mem::replace(&mut commands[index], CommandNode::new());
            let pipe_done = command.pipe.is_none();
            stages.push(command);
            index += 1;
            if pipe_done {
                break;
            }
            skip_empty_pipeline_separators(&commands, &mut index);
        }

        if stages.len() == 1
            || stages.last().is_some_and(|command| command.pipe.is_some())
            || looks_like_case_pattern_alternate(&stages)
        {
            if stages.len() == 1 || stages.last().is_some_and(|command| command.pipe.is_some()) {
                // GNU parse.y yyerror: a `|`/`|&` with no right-hand stage
                // because input ended reports "syntax error: unexpected
                // end of file" — not `near unexpected token `|'' (that
                // wording belongs to `|` mid-list). The EOF renderer
                // reports the carrier's line + 1 as the end-of-input
                // line, so the carrier must carry the LAST stage's line:
                // anchoring on the first stage under-reported every
                // multi-line pipeline by its span (rubash#2754:
                // `echo a |'/`echo b |' reported line 2, GNU line 3).
                // rubash#3028: anchor on the last stage's parse-END
                // line when the connector stamp recorded one — a stage
                // whose `|`/`|&` token was reached through a
                // continuation (`foo \` + `|&`) ends on the later
                // physical line, and the EOF renderer reports carrier
                // line + 1 (t0065: stage starts line 1, its `|&` sits
                // on line 2, GNU reports line 3).
                let last_line = stages
                    .last()
                    .and_then(|stage| stage.end_line.or(stage.line));
                let Some(mut command) = stages.into_iter().next() else {
                    continue;
                };
                if let Some(line) = last_line {
                    command.line = Some(line);
                }
                command
                    .insert_assignment("__RUBASH_PARSE_ERROR_EOF__".to_string(), "1".to_string());
                folded.push(command);
                continue;
            }
            folded.extend(stages);
            continue;
        }

        demote_pipeline_middle_time_heads(&mut stages);

        let (Some(first), Some(last)) = (stages.first(), stages.last()) else {
            continue;
        };
        let mut pipeline = CommandNode::new();
        pipeline.line = first.line;
        pipeline.logical_line = first.logical_line;
        pipeline.inverted = first.inverted;
        pipeline.background = last.background;
        pipeline.and_or = last.and_or;
        // GNU's reader advances `line_number` while parsing the WHOLE
        // pipeline before any element runs — when execute_cmd.c:854's
        // do_redirections expands a compound stage's `<(` body, the
        // ambient line the procsub fork inherits (subst.c:6362
        // make_child) is the pipeline's parse-end line (rubash#3299:
        // `{ } < <(x) | cat` reports the line of `cat`, not the
        // group's). The stage lines stay on the stages; the folded
        // node's end_line is the last stage's parse-end so the
        // executor's ambient-line stamp sees the same value.
        pipeline.end_line = last.end_line.or(last.line);
        if let Some(first_stage) = stages.first_mut() {
            first_stage.inverted = false;
        }
        pipeline.pipeline_command = Some(PipelineCommand {
            stages,
            operator_metadata: operators_metadata(&operators),
            operators,
        });
        folded.push(pipeline);
    }
    folded
}

fn skip_empty_pipeline_separators(commands: &[CommandNode], index: &mut usize) {
    while commands.get(*index).is_some_and(command_is_empty) {
        *index += 1;
    }
}

fn operators_metadata(operators: &[String]) -> Vec<WordMetadata> {
    operators
        .iter()
        .enumerate()
        .map(|(index, operator)| build_word_metadata(index, operator, operator))
        .collect()
}

fn looks_like_case_pattern_alternate(stages: &[CommandNode]) -> bool {
    let Some(first) = stages.first() else {
        return false;
    };
    if first.words.get(2).map(String::as_str) != Some("in") {
        return false;
    }
    first.words.len() >= 4 && stages.len() >= 2
}

/// rubash#1785: GNU admits the timespec production only at the head
/// of a pipeline_command (parse.y:1416 `timespec pipeline_command`);
/// a pipeline's later elements derive from `command` alone (the
/// `pipeline: pipeline '|' pipeline` recursion bottoms out in
/// `command`), and `time_command_acceptable` (parse.y:3286) has no
/// `|' case — after a pipe connector `time` is an ordinary WORD: a
/// command name resolved through PATH (127 when no external `time`
/// exists, the external program when one does). Freeze that verdict
/// onto every stage after the first, in the same recorded form the
/// rubash#1520 POSIX freeze uses: `time_head_plain_word` is set and
/// the head word's recorded kind becomes Word, so the time folds'
/// admission and the executor's `time` name dispatch both honour the
/// head as an ordinary command name with no further special cases.
fn demote_pipeline_middle_time_heads(stages: &mut [CommandNode]) {
    for stage in stages.iter_mut().skip(1) {
        if stage.words.first().map(String::as_str) != Some("time") || stage.time_head_plain_word {
            continue;
        }
        stage.time_head_plain_word = true;
        if stage.word_kinds.len() == stage.words.len()
            && stage.word_kinds.first() == Some(&TokenKind::Keyword)
        {
            stage.word_kinds[0] = TokenKind::Word;
        }
    }
}

pub(super) fn fold_time_pipeline_commands(commands: Vec<CommandNode>) -> Vec<CommandNode> {
    commands
        .into_iter()
        .map(|mut command| {
            // parse.y: the timespec production is recursive
            // (pipeline_command: timespec pipeline_command), so strip
            // EVERY recorded timespec head off the pipeline's first
            // stage — innermost head first — and wrap one TimeCommand
            // frame per head (rubash#1805: `time time cmd | …`).
            let mut prefixes = Vec::new();
            loop {
                let Some(pipeline) = command.pipeline_command.as_mut() else {
                    break;
                };
                let Some(prefix) = time_prefix_from_pipeline(pipeline) else {
                    break;
                };
                prefixes.push(prefix);
            }
            if prefixes.is_empty() {
                return command;
            }

            let line = command.line;
            let inverted = command.inverted;
            let and_or = command.and_or.take();
            let background = command.background;
            let logical_line = command.logical_line;
            command.inverted = false;
            command.background = false;
            command.and_or = None;
            // The pipeline node's own modifiers belong to the whole
            // unit, so they land on the OUTERMOST frame (built last);
            // each frame's TimeCommand.inverted is its own head's
            // window verdict.
            let mut timed = command;
            for prefix in prefixes.into_iter().rev() {
                let mut frame = CommandNode::new();
                frame.line = line;
                frame.logical_line = logical_line;
                frame.time_command = Some(TimeCommand {
                    keyword: prefix.keyword,
                    keyword_metadata: prefix.keyword_metadata,
                    prefix_words: prefix.prefix_words,
                    prefix_word_metadata: prefix.prefix_word_metadata,
                    command: Box::new(timed),
                    posix_format: prefix.posix_format,
                    inverted: prefix.inverted,
                    keyword_was_plain_word: false,
                });
                timed = frame;
            }
            timed.inverted = inverted;
            timed.and_or = and_or;
            timed.background = background;
            timed
        })
        .collect()
}

/// rubash#1548: the outcome of scanning the operand tokens/words that
/// follow a `time` head. `next` is the index of the first word of the
/// timed command (relative to the same slice the caller scanned).
pub(crate) struct TimePrefixScan {
    pub next: usize,
    pub posix_format: bool,
    pub inverted: bool,
}

/// GNU decides which words after `time` are its OWN operands in the
/// lexer, not at execution time (parse.y `special_case_tokens`):
/// `-p` is returned as TIMEOPT only when the immediately preceding
/// token was TIME, and `--` as TIMEIGN only when the preceding token
/// was TIME or TIMEOPT; the grammar (timespec) admits at most one of
/// each, in that order, and TIMEIGN also selects the POSIX report
/// format (TIME TIMEIGN -> CMD_TIME_POSIX). The comparison is against
/// the token's RAW spelling, so a quoted or escaped spelling ('-p',
/// "-p", \-p, -'p') never matches: it is an ordinary word — the timed
/// command's name. `!` is not part of the timespec at all (it is the
/// pipeline's BANG); the crate folds it into the prefix, but once a
/// `!` — or any non-option word — intervenes, the option window is
/// closed for good: in `time ! -p x` and `time -p ! -p x` the second
/// `-p` is the command name (oracle-verified, GNU 5.3.20).
struct TimePrefixWindow {
    seen_opt: bool,
    seen_ign: bool,
    options_open: bool,
    posix_format: bool,
    inverted: bool,
}

impl TimePrefixWindow {
    fn new() -> Self {
        Self {
            seen_opt: false,
            seen_ign: false,
            options_open: true,
            posix_format: false,
            inverted: false,
        }
    }

    /// Consume one PLAIN-spelled word (see the raw-spelling gate at the
    /// call sites). Returns true when the word belongs to the prefix.
    fn step(&mut self, text: &str) -> bool {
        match text {
            "-p" if self.options_open && !self.seen_opt && !self.seen_ign => {
                self.seen_opt = true;
                self.posix_format = true;
                true
            }
            "--" if self.options_open && !self.seen_ign => {
                self.seen_ign = true;
                self.posix_format = true;
                true
            }
            "!" => {
                self.inverted = !self.inverted;
                self.options_open = false;
                true
            }
            _ => false,
        }
    }
}

/// The plain spelling of a token: its value when the raw source text
/// is exactly the value (an unquoted token), or when no raw text was
/// recorded (synthetic tokens keep the legacy value-based reading). A
/// quoted/escaped token's raw text carries the quote characters, so it
/// never reports a plain spelling for the option words.
fn token_plain_text(token: &Token) -> Option<&str> {
    if token.raw.is_empty() || token.raw == token.value {
        Some(token.value.as_str())
    } else {
        None
    }
}

/// Scan the tokens following the `time` token at `start`.
pub(crate) fn scan_time_prefix_tokens(tokens: &[Token], start: usize) -> TimePrefixScan {
    let mut window = TimePrefixWindow::new();
    let mut next = start + 1;
    while let Some(token) = tokens.get(next) {
        match token_plain_text(token) {
            Some(text) if window.step(text) => next += 1,
            _ => break,
        }
    }
    TimePrefixScan {
        next,
        posix_format: window.posix_format,
        inverted: window.inverted,
    }
}

/// Scan the words following the `time` head word of a parsed command.
/// `metadata`, when aligned with `words`, supplies each word's raw
/// source spelling for the same raw gate the token scanner applies;
/// without it (synthesized words) the reading is value-based.
pub(crate) fn scan_time_prefix_words(
    words: &[String],
    metadata: Option<&[WordMetadata]>,
) -> TimePrefixScan {
    let aligned = metadata.filter(|entries| entries.len() == words.len());
    let mut window = TimePrefixWindow::new();
    let mut next = 1;
    while let Some(word) = words.get(next) {
        let plain = match aligned {
            Some(entries) => {
                let raw = &entries[next].raw;
                if raw.is_empty() || raw == word {
                    Some(word.as_str())
                } else {
                    None
                }
            }
            None => Some(word.as_str()),
        };
        match plain {
            Some(text) if window.step(text) => next += 1,
            _ => break,
        }
    }
    TimePrefixScan {
        next,
        posix_format: window.posix_format,
        inverted: window.inverted,
    }
}

struct TimePipelinePrefix {
    keyword: String,
    keyword_metadata: Box<WordMetadata>,
    prefix_words: Vec<String>,
    prefix_word_metadata: Vec<WordMetadata>,
    posix_format: bool,
    inverted: bool,
}

fn time_prefix_from_pipeline(pipeline: &mut PipelineCommand) -> Option<TimePipelinePrefix> {
    let first = pipeline.stages.first_mut()?;
    time_prefix_from_command(first)
}

pub(super) fn fold_time_simple_commands(commands: Vec<CommandNode>) -> Vec<CommandNode> {
    commands
        .into_iter()
        .map(|mut command| {
            if !command_is_time_simple_candidate(&command) {
                return command;
            }
            // parse.y: the timespec production is recursive
            // (pipeline_command: timespec pipeline_command), so strip
            // EVERY recorded timespec head — innermost head first —
            // and wrap one TimeCommand frame per head (rubash#1805:
            // `time time x=1` applies the assignment, as GNU does).
            let mut prefixes = Vec::new();
            while let Some(prefix) = time_prefix_from_command(&mut command) {
                prefixes.push(prefix);
            }
            if prefixes.is_empty() {
                return command;
            }

            let line = command.line;
            let inverted = command.inverted;
            let and_or = command.and_or.take();
            let background = command.background;
            let logical_line = command.logical_line;
            command.inverted = false;
            command.background = false;
            // The command's own modifiers belong to the whole unit,
            // so they land on the OUTERMOST frame (built last); each
            // frame's TimeCommand.inverted is its own head's window
            // verdict.
            let mut timed = command;
            for prefix in prefixes.into_iter().rev() {
                let mut frame = CommandNode::new();
                frame.line = line;
                frame.logical_line = logical_line;
                frame.time_command = Some(TimeCommand {
                    keyword: prefix.keyword,
                    keyword_metadata: prefix.keyword_metadata,
                    prefix_words: prefix.prefix_words,
                    prefix_word_metadata: prefix.prefix_word_metadata,
                    command: Box::new(timed),
                    posix_format: prefix.posix_format,
                    inverted: prefix.inverted,
                    keyword_was_plain_word: false,
                });
                timed = frame;
            }
            timed.inverted = inverted;
            timed.and_or = and_or;
            timed.background = background;
            timed
        })
        .collect()
}

fn command_is_time_simple_candidate(command: &CommandNode) -> bool {
    command.pipeline_command.is_none()
        && command.and_or_list.is_none()
        && command.time_command.is_none()
        && command.background_command.is_none()
        && command.inverted_command.is_none()
        && command.for_command.is_none()
        && command.arithmetic_command.is_none()
        && command.if_command.is_none()
        && command.loop_command.is_none()
        && command.conditional_command.is_none()
        && command.subshell_command.is_none()
        && command.case_command.is_none()
        && command.select_command.is_none()
        && command.function_command.is_none()
        && command.brace_group.is_none()
        && command.coproc_command.is_none()
}

fn time_prefix_from_command(command: &mut CommandNode) -> Option<TimePipelinePrefix> {
    if command.words.first().map(String::as_str) != Some("time") {
        return None;
    }
    // rubash#1355: GNU parse.y — an assignment word is a prefix of a
    // SIMPLE command only; after `A=1` the word `time` is the command
    // NAME (an ordinary word, PATH-resolved, 127 when absent), never
    // the TIME reserved word. A node carrying assignment prefixes
    // therefore never folds into a TimeCommand.
    if !command.assignments.is_empty()
        || !command.compound_assignments.is_empty()
        || !command.array_element_assignments.is_empty()
    {
        return None;
    }
    // rubash#1520: only a head the parser recorded as the reserved word
    // folds into a TimeCommand. A plain-word head — quoted in the
    // source, or reclassified by the lexer under a POSIX pass because a
    // dash word followed (parse.y:3286 time_command_acceptable) — is an
    // ordinary command name and stays a simple command. Nodes whose
    // word_kinds were not recorded keep the legacy fold.
    if command.time_head_plain_word
        || (command.word_kinds.len() == command.words.len()
            && command.word_kinds.first() != Some(&TokenKind::Keyword))
    {
        return None;
    }

    // rubash#1548: the operand window follows parse.y
    // special_case_tokens (see scan_time_prefix_words): `-p`/`--` are
    // time's own operands only in the opening window and only when
    // spelled plainly — a quoted '-p' is the timed command's name.
    let aligned_metadata = if command.word_metadata.len() == command.words.len() {
        Some(command.word_metadata.as_slice())
    } else {
        None
    };
    let scan = scan_time_prefix_words(&command.words, aligned_metadata);
    let index = scan.next;
    let posix_format = scan.posix_format;
    let inverted = scan.inverted;
    let mut prefix_words = Vec::new();
    let mut prefix_word_metadata = Vec::new();
    for word_index in 1..index {
        let word = &command.words[word_index];
        let raw =
            aligned_metadata.map_or(word.as_str(), |entries| entries[word_index].raw.as_str());
        prefix_word_metadata.push(build_word_metadata(prefix_words.len(), word, raw));
        prefix_words.push(word.clone());
    }
    let keyword = command.words[0].clone();
    let keyword_metadata = Box::new(build_word_metadata(0, &keyword, &keyword));
    let old_word_len = command.words.len();
    command.words = command.words[index..].to_vec();
    if command.word_kinds.len() == old_word_len {
        command.word_kinds = command.word_kinds[index..].to_vec();
    }
    // rubash#2237: word_metadata entries address words by
    // WordMetadata::word_index and the vector is sparse (a
    // process-substitution word carries no entry), so drop the folded
    // prefix's entries and shift the survivors' keys — slicing by
    // count covers only the dense case and left stale keys on the
    // inner command, so `time [ -r <( ) ]` materialized nothing.
    command.word_metadata = command
        .word_metadata
        .iter()
        .filter_map(|metadata| {
            metadata.word_index.checked_sub(index).map(|shifted| {
                let mut metadata = metadata.clone();
                metadata.word_index = shifted;
                metadata
            })
        })
        .collect();
    // rubash#3053: the strip above is the moment the timed command's
    // first element becomes the node's first element — apply the
    // candidate its intake recorded (the end line of the first word,
    // assignment word, or redirection target after the prefix
    // chain). A candidate exists only when every recorded element
    // was the chain plus that one element, so applying it here —
    // inside the fold, under the fold's own admission — leaves
    // every non-folded node byte-identical.
    if command.time_prefix_first_element_end_line != 0 {
        command.first_word_end_line = Some(command.time_prefix_first_element_end_line);
        command.time_prefix_first_element_end_line = 0;
    }
    reclassify_leading_assignment_words(command);
    Some(TimePipelinePrefix {
        keyword,
        keyword_metadata,
        prefix_words,
        prefix_word_metadata,
        posix_format,
        inverted,
    })
}

/// rubash#1661: restore the parse-time assignment classification of a
/// timed command's inner words.
///
/// GNU's grammar gives the timed pipeline its own simple command
/// (parse.y: the `time` production's pipeline is built from command ->
/// simple_command, whose leading assignment words the grammar itself
/// separates; execute_cmd.c execute_simple_command then applies them
/// as prefix assignments, or as the command's whole effect when no
/// command name follows). rubash instead lexes `time` as the simple
/// command's name word and folds the keyword away afterwards (here,
/// and again in the executor's `time` name-dispatch). While `time`
/// occupied the name slot, handle_token saw a non-empty word list, so
/// every following assignment token stayed a plain command word; the
/// stripped inner command then dispatched its first assignment word
/// (`x=1`) as a command name — 127 "command not found" — and never
/// applied the assignment at all.
///
/// Re-run exactly the classification handle_token applies to a
/// standalone simple command: leading assignment words become prefix
/// assignments, in source order, with the same name/value/raw-RHS
/// split token_actions performs (extglob LHS patterns recorded the
/// same way).
///
/// The classification gate has TWO recorded forms, because the first
/// restore attempt (kind-only) never fired: the lexer DOES flag the
/// token TokenKind::Assignment (word.rs finish_word_token, via
/// general.c:480 assignment() on the raw token), but handle_token's
/// Assignment arm — seeing a non-empty word list, with `time` in the
/// name slot — records the word with word_kinds = TokenKind::Word
/// (token_actions.rs, the pushed-word arm): in command-word position
/// the word IS a command word, so the kind record is rewritten and
/// the Assignment flag is lost before any fold runs (on every entry
/// path, file and -c alike). What survives is the word's recorded
/// RAW spelling in word_metadata, so the gate re-applies the lexer's
/// own predicate — crate::lexer::is_assignment, the same function
/// finish_word_token classified with — to that raw text. This is
/// parse-time classification on the source spelling, quotes intact:
/// a quoted 'x=1' and a quote-carrying a''=b fail the predicate exactly as
/// the lexer judged them and stay command names. It is NOT the
/// execution-time re-derivation from de-quoted, expanded values the
/// executor's assignment_dispatch forbids — by the time a value is
/// expanded the quote evidence is gone; here it is not.
///
/// One word family deliberately stays in the word list:
/// - Array-element words (`name[sub]=v`): push_command_word records
///   them through a separate channel and the executor consumes the
///   leading run itself (strip_invalid_env_assignment_prefixes /
///   execute_assignment_or_comment_command) — `time arr[0]=x` already
///   behaves per GNU untouched.
///
/// Compound values (values carrying COMPOUND_ASSIGNMENT_MARKER) DO
/// restore: the marker word embeds the whole verbatim compound text,
/// which is everything the Assignment-token path records for the
/// atomic form (an assignment whose value carries the marker — the
/// executor's assignment application interprets it as a compound
/// assignment). The split form additionally recorded a
/// compound_assignments entry through token spans; such nodes are
/// refused by the gate above before this loop runs, as before.
