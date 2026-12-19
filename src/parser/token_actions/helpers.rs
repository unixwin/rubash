use super::*;

pub(super) fn collect_adjacent_process_substitution_word(
    tokens: &[Token],
    start: usize,
) -> Option<(String, String, usize)> {
    // Provably-empty admission (rubash#117 whitelist discipline): the
    // builder below only returns a value when one of the walked tokens IS a
    // `<(...)`/`>(...)` fragment, and every production
    // `any_process_substitution_word_target` can find requires such a
    // token. Walk the same adjacency run WITHOUT building the two output
    // strings first: the previous code appended every adjacent word's
    // value/raw into two fresh Strings on every ordinary word
    // (`echo value_1` did it twice) only to throw them away when no
    // process substitution was found. GNU parse.y:5305 read_token_word
    // assembles a word in one pass and only a `<(`/`>(` span takes the
    // process-substitution route, so the early answer is the same.
    if !adjacent_run_has_process_substitution(tokens, start) {
        return None;
    }
    let mut index = start;
    let mut end = tokens.get(start)?.column;
    let mut value = String::new();
    let mut raw = String::new();
    let mut saw_process_substitution = false;

    while let Some(token) = tokens.get(index) {
        if !value.is_empty() && token.column != end {
            break;
        }

        if let Some((process_substitution, next_i)) =
            any_process_substitution_word_target(tokens, index)
        {
            value.push_str(&process_substitution.target);
            raw.push_str(&process_substitution.target);
            saw_process_substitution = true;
            let close = tokens.get(next_i)?;
            end = close.column + close.raw.len();
            index = next_i + 1;
            continue;
        }

        if adjacent_word_token(token) {
            value.push_str(&token.value);
            raw.push_str(&token.raw);
            end = token.column + token.raw.len();
            index += 1;
            continue;
        }

        break;
    }

    (saw_process_substitution && index > start).then_some((value, raw, index - 1))
}

/// The allocation-free pre-pass of
/// [`collect_adjacent_process_substitution_word`]: report whether the
/// adjacency run starting at `start` contains a process-substitution
/// target. The walk mirrors the builder's loop exactly (same adjacency
/// test, same `adjacent_word_token` continuation, same `end` tracking),
/// only without the `value`/`raw` accumulation.
fn adjacent_run_has_process_substitution(tokens: &[Token], start: usize) -> bool {
    let mut index = start;
    let mut end = match tokens.get(start) {
        Some(token) => token.column,
        None => return false,
    };
    let mut started = false;
    while let Some(token) = tokens.get(index) {
        if started && token.column != end {
            return false;
        }
        if let Some((substitution, next_i)) = any_process_substitution_word_target(tokens, index) {
            if !substitution.target.is_empty() {
                started = true;
            }
            let Some(close) = tokens.get(next_i) else {
                return true;
            };
            end = close.column + close.raw.len();
            index = next_i + 1;
            continue;
        }
        if adjacent_word_token(token) {
            if !token.value.is_empty() {
                started = true;
            }
            end = token.column + token.raw.len();
            index += 1;
            continue;
        }
        break;
    }
    false
}

pub(super) fn collect_adjacent_assignment_process_substitution(
    tokens: &[Token],
    current: usize,
    assignment: &Token,
) -> Option<(String, String, usize)> {
    let next = tokens.get(current + 1)?;
    if next.column != assignment.column + assignment.raw.len() {
        return None;
    }
    collect_adjacent_process_substitution_word(tokens, current + 1)
}

pub(super) fn collect_split_array_element_assignment_word(
    tokens: &[Token],
    start: usize,
) -> Option<(String, String, usize)> {
    let first = tokens.get(start)?;
    if !adjacent_word_token(first) || !first.value.contains('[') || first.value.contains(']') {
        return None;
    }

    let mut value = first.value.clone();
    let mut raw = first.raw.clone();
    let mut end = first.column + first.raw.len();
    let mut index = start + 1;
    while let Some(token) = tokens.get(index) {
        if token.line_break || !adjacent_word_token(token) {
            break;
        }
        let gap = token.column.saturating_sub(end);
        if gap == 0 {
            value.push(' ');
            raw.push(' ');
        } else {
            value.push_str(&" ".repeat(gap));
            raw.push_str(&" ".repeat(gap));
        }
        value.push_str(&token.value);
        raw.push_str(&token.raw);
        end = token.column + token.raw.len();
        if array_element_assignment_from_word(&value, &raw).is_some() {
            return Some((value, raw, index));
        }
        index += 1;
    }

    None
}

/// The physical input line of `tokens[index]` for a `syntax error near
/// unexpected token' node. GNU parse.y:6813-6826 print_offending_line echoes
/// the current `shell_input_line` verbatim (only trailing newlines stripped,
/// leading whitespace kept), so when the original text is available slice
/// that line by the token's script line; the token join below is the
/// no-source fallback and cannot recover the original spacing (rubash#285:
/// `{ :; } }' used to echo a reconstructed `:; }').
pub(super) fn parse_error_source_line(
    tokens: &[Token],
    index: usize,
    diagnostic_text: Option<&str>,
    source_line_offset: usize,
) -> Option<String> {
    tokens.get(index)?;
    if let Some(text) = diagnostic_text {
        if let Some(line) = tokens[index]
            .position
            .checked_sub(source_line_offset)
            .and_then(|line_in_text| super::parse_loop::source_line_by_number(text, line_in_text))
        {
            return Some(line);
        }
    }
    let mut start = index;
    while start > 0 {
        let previous = &tokens[start - 1];
        if previous.line_break || previous.kind == TokenKind::HereDocBody {
            break;
        }
        start -= 1;
    }

    let mut source = String::new();
    let mut previous_kind = None;
    for token in tokens.iter().skip(start) {
        if token.kind == TokenKind::HereDocBody || (!source.is_empty() && token.line_break) {
            break;
        }
        append_parse_source_token(&mut source, previous_kind.as_ref(), token);
        previous_kind = Some(token.kind.clone());
        if token.line_break {
            break;
        }
    }

    let source = source.trim().to_string();
    (!source.is_empty()).then_some(source)
}

pub(super) fn append_parse_source_token(
    source: &mut String,
    previous: Option<&TokenKind>,
    token: &Token,
) {
    if token.raw.is_empty() {
        return;
    }
    if !source.is_empty() && parse_source_needs_space(previous, &token.kind) {
        source.push(' ');
    }
    source.push_str(&token.raw);
}

fn parse_source_needs_space(previous: Option<&TokenKind>, current: &TokenKind) -> bool {
    if previous.is_none() {
        return false;
    }
    if matches!(
        current,
        TokenKind::Semicolon | TokenKind::Background | TokenKind::Pipe | TokenKind::PipeErr
    ) {
        return false;
    }
    if matches!(
        previous,
        Some(
            TokenKind::HereDoc
                | TokenKind::HereString
                | TokenKind::RedirectIn
                | TokenKind::RedirectOut
                | TokenKind::Append
                | TokenKind::RedirectErr
                | TokenKind::RedirectErrAppend
        )
    ) {
        return false;
    }
    true
}

fn adjacent_word_token(token: &Token) -> bool {
    matches!(
        token.kind,
        TokenKind::Word | TokenKind::Variable | TokenKind::CommandSubst | TokenKind::BraceExpand
    )
}

pub(super) fn push_synthetic_process_substitution_word(
    cmd: &mut CommandNode,
    value: &str,
    raw: &str,
    end_line: usize,
) {
    let mut token = Token::new_with_raw(TokenKind::Word, value, raw, 0);
    // rubash#3053: the assembled word's end line is its last
    // fragment's — push_command_word's first-element accounting
    // (including the post-`time`-prefix candidate) reads it from
    // the token, and the synthetic token has no source position of
    // its own.
    token.end_position = end_line;
    push_command_word(cmd, &token);
    if let Some(metadata) = cmd.word_metadata.last() {
        cmd.process_substitutions
            .extend(metadata.process_substitutions.iter().cloned());
    }
}

pub(super) fn replace_last_process_substitution_word(
    cmd: &mut CommandNode,
    value: &str,
    raw: &str,
) {
    let Some(word_index) = cmd.words.len().checked_sub(1) else {
        return;
    };
    cmd.words[word_index] = value.to_string();
    if let Some(kind) = cmd.word_kinds.get_mut(word_index) {
        *kind = TokenKind::Word;
    }
    let metadata = build_word_metadata(word_index, value, raw);
    cmd.process_substitutions
        .extend(metadata.process_substitutions.iter().cloned());
    if let Some(slot) = cmd.word_metadata.get_mut(word_index) {
        *slot = metadata;
    } else {
        cmd.word_metadata.push(metadata);
    }
}

pub(super) fn process_substitution_is_adjacent_to_previous_word(
    tokens: &[Token],
    index: usize,
) -> bool {
    let Some(previous) = index
        .checked_sub(1)
        .and_then(|previous| tokens.get(previous))
    else {
        return false;
    };
    adjacent_word_token(previous) && tokens[index].column == previous.column + previous.raw.len()
}

pub(in crate::parser) fn collect_process_substitution_suffix(
    tokens: &[Token],
    close_index: usize,
) -> (String, String, usize) {
    let Some(close) = tokens.get(close_index) else {
        return (String::new(), String::new(), close_index);
    };
    let mut value = String::new();
    let mut raw = String::new();
    let mut end = close.column + close.raw.len();
    let mut index = close_index + 1;

    while let Some(token) = tokens.get(index) {
        if token.column != end || !adjacent_word_token(token) {
            break;
        }
        value.push_str(&token.value);
        raw.push_str(&token.raw);
        end = token.column + token.raw.len();
        index += 1;
    }

    (value, raw, index.saturating_sub(1))
}

/// GNU parse.y:5791-5810 + builtins/mkbuiltins.c:157 assignment_builtins:
/// a `=(` inside a command word only lexes as a compound assignment where
/// an assignment statement is acceptable (PST_ASSIGNOK) — command position
/// (every preceding word is an assignment), after an assignment builtin
/// (alias/declare/export/local/readonly/typeset), or after eval/let.
/// Elsewhere the `(` is an unexpected token, e.g.
/// `printf "%s\n" -a a=(a 'b  c')` (array1.sub:1).
///
/// rubash#1786: the words judged are the TIMED command's own. GNU's
/// grammar derives the timed command from pipeline_command
/// (parse.y:1416 `timespec pipeline_command`), so the simple command
/// inside starts in pristine command position; a recorded `time` head
/// (with its operand window, and any nested `time` heads behind it) is
/// the timespec's, not the simple command's, and is skipped before the
/// per-word rule runs — making the timed and untimed verdicts identical
/// by construction. Only a head recorded as the reserved word strips:
/// a plain-word `time` head (quoted, or reclassified by the lexer) is
/// a command name and fails the rule like any other command word.
pub(super) fn compound_assignment_position_ok(command: &CommandNode) -> bool {
    let prefix = time_prefix_word_count(command);
    let aligned_metadata = (command.word_metadata.len() == command.words.len())
        .then_some(command.word_metadata.as_slice());
    for (offset, word) in command.words[prefix..].iter().enumerate() {
        // GNU parse.y:5791-5810 (PST_ASSIGNOK): only a literal, unquoted
        // assignment builtin (`alias`/`declare`/`export`/`local`/`readonly`/
        // `typeset`/`eval`/`let`) or unquoted preceding assignment LHS enables
        // compound-assignment syntax; quoting any part of the head (`"declare"`,
        // `'declare'`, `dec"l"are`, `declare""`, `$'declare'`) disables
        // PST_ASSIGNOK so `(` is a syntax error (rubash#4870).
        let raw_or_word = aligned_metadata
            .and_then(|meta| meta.get(prefix + offset))
            .map(|entry| entry.raw.as_str())
            .unwrap_or(word.as_str());
        let is_assignment_word = raw_or_word
            .split_once('=')
            .is_some_and(|(lhs, _)| valid_compound_assignment_lhs(lhs));
        if !is_assignment_word {
            return matches!(
                raw_or_word,
                "alias" | "declare" | "export" | "local" | "readonly" | "typeset" | "eval" | "let"
            );
        }
    }
    true
}

/// The number of leading words of `command` consumed by recorded
/// `time` timespec heads (each head's operand window included, nested
/// heads iterated). Zero when the head is a plain word, when no `time`
/// head is present, or when a recorded non-keyword kind vetoes the
/// head — the same recorded-classification gates
/// `time_prefix_from_command` applies before folding.
fn time_prefix_word_count(command: &CommandNode) -> usize {
    // rubash#1355: an assignment word recorded BEFORE the head makes
    // the head a command name, not the keyword — nothing strips.
    // Behind a genuine head, the timed command's own leading words
    // are not yet classified at this point (they still sit in the
    // word list), so the recorded assignment channels are empty
    // exactly when every recorded assignment precedes the head.
    // This is the same refusal set time_prefix_from_command applies
    // before folding.
    if !command.assignments.is_empty()
        || !command.compound_assignments.is_empty()
        || !command.array_element_assignments.is_empty()
    {
        return 0;
    }
    if command.time_head_plain_word {
        return 0;
    }
    let aligned_kinds = command.word_kinds.len() == command.words.len();
    let aligned_metadata = if command.word_metadata.len() == command.words.len() {
        Some(command.word_metadata.as_slice())
    } else {
        None
    };
    let mut start = 0;
    while command.words.get(start).map(String::as_str) == Some("time")
        && (!aligned_kinds || command.word_kinds.get(start) == Some(&TokenKind::Keyword))
    {
        let scan = super::parse_loop::scan_time_prefix_words(
            &command.words[start..],
            aligned_metadata.map(|entries| &entries[start..]),
        );
        start += scan.next;
    }
    start
}

/// Whether `state.current_cmd` has not yet started a command — it is
/// either empty or holds only `pipeline_command` prefixes (`!` negation
/// and/or `time` `timespec` heads with their `-p`/`--`/`!` operands,
/// provided `time` did not follow a pipe).
///
/// In GNU `parse.y`, `pipeline_command` derives `BANG pipeline_command`,
/// `timespec pipeline_command`, or `pipeline`, so a reserved word
/// (`then`, `do`, `else`, `elif`, `fi`, `done`, `esac`, `}`) immediately
/// following `!` or `time` is still in reserved-word position and is a
/// syntax error rather than a command name (rubash#3648, rubash#3833).
pub(super) fn command_is_pending_pipeline_prefix(state: &ParseState) -> bool {
    let cmd = &state.current_cmd;
    if command_is_empty(cmd) || command_is_pending_inversion(cmd) {
        return true;
    }
    let prefix_count = time_prefix_word_count(cmd);
    if prefix_count == 0 || prefix_count != cmd.words.len() {
        return false;
    }
    // GNU parse.y:3286 `time_command_acceptable`: `time` after `|` is an
    // ordinary command word, not a `timespec` prefix.
    if state
        .ast
        .commands
        .last()
        .is_some_and(|last| last.pipe.is_some())
    {
        return false;
    }
    let mut bare = cmd.clone();
    bare.inverted = false;
    bare.words.clear();
    command_is_empty(&bare)
}

/// Emit the GNU `syntax error near unexpected token `('` parse error for a
/// `=(` word in a position where assignments are not acceptable. GNU parses
/// the whole line before executing any of it (same as the `}` case above),
/// so commands already parsed on this line are suppressed.
pub(super) fn reject_compound_assignment_position(
    tokens: &[Token],
    i: &mut usize,
    state: &mut ParseState,
    token: &Token,
) -> TokenAction {
    let error_line = token.position;
    while state
        .ast
        .commands
        .last()
        .is_some_and(|command| command.line == Some(error_line))
    {
        state.ast.commands.pop();
    }
    state.current_cmd.insert_assignment(
        "__RUBASH_PARSE_ERROR__".to_string(),
        "unexpected token `('".to_string(),
    );
    if let Some(source) = parse_error_source_line(
        tokens,
        *i,
        state.diagnostic_text.as_deref(),
        state.source_line_offset,
    ) {
        state
            .current_cmd
            .insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), source);
    }
    state
        .ast
        .commands
        .push(std::mem::take(&mut state.current_cmd));
    *i += 1;
    TokenAction::Continue
}

/// Name-side validator for atomic compound assignments: optional
/// `name[subscript]` head, then identifier rules (GNU arrayfunc.c).
/// GNU general.c:288 valid_identifier: the FIRST character must be a
/// legal starter (ASCII letter or `_`) — a digit-leading head such as
/// `9bad` is not a compound-assignment LHS (rubash#3186), so the word
/// stays plain and the builtin reports InvalidId on the flat word
/// instead of the compound arm leaking markers into the diagnostic.
pub(super) fn valid_compound_assignment_lhs(lhs: &str) -> bool {
    // GNU general.c:519 assignment(): `name+=` is an assignment word (`+` is
    // valid only immediately before `=`), so `name+=(list)` opens a compound
    // assignment exactly like `name=(list)` — compound_assignment_start
    // (lexer/word.rs) applies the same single-trailing-`+` strip.
    let lhs = lhs.strip_suffix('+').unwrap_or(lhs);
    let head = if lhs.ends_with(']') {
        let Some(open) = lhs.rfind('[') else {
            return false;
        };
        let subscript = &lhs[open + 1..lhs.len() - 1];
        if subscript.contains('[') || subscript.contains(']') {
            return false;
        }
        &lhs[..open]
    } else {
        lhs
    };
    let bytes = head.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        && bytes.iter().any(|b| b.is_ascii_alphabetic() || *b == b'_')
}

/// Scan the raw text of a compound assignment value `( ... )` for an
/// unquoted control operator (&, |, ;, <, >) that GNU's
/// parse_compound_assignment rejects as a syntax error.
///
/// GNU parse_compound_assignment (parse.y:7140) uses read_token(READ)
/// to tokenize; `$(...)`, `${...}` and backtick command substitutions
/// are consumed as part of a WORD token, so control operators inside
/// them are NOT syntax errors at the compound-assignment level. This
/// scanner must skip those constructs the same way.
/// The token text GNU's yyerror names when read_token (parse.y
/// read_token's operator table) produces an operator at byte `i` of a
/// compound-assignment element: the FULL operator (`<>' / `>>' / `;&' /
/// `<<<' ...), never its first byte alone. A `<`/`>` immediately after
/// a word consisting solely of digits is read as the IO_NUMBER token
/// first (parse.y read_token's io_number production), so the digits are
/// the named token (`a=( 2> )` names `2'). `word_begin` is the byte
/// index where the current element word started.
fn ctrl_op_token_text(bytes: &[u8], i: usize, word_begin: usize) -> String {
    let c = bytes[i];
    if (c == b'<' || c == b'>')
        && i > word_begin
        && bytes[word_begin..i]
            .iter()
            .all(|byte| byte.is_ascii_digit())
    {
        return String::from_utf8_lossy(&bytes[word_begin..i]).into_owned();
    }
    let rest = &bytes[i..];
    let candidates: &[&[u8]] = match c {
        b'<' => &[b"<<-", b"<<<", b"<<", b"<&", b"<>"],
        b'>' => &[b">>", b">&", b">|"],
        b'&' => &[b"&>>", b"&>", b"&&"],
        b'|' => &[b"||", b"|&"],
        b';' => &[b";;&", b";;", b";&"],
        _ => &[],
    };
    for candidate in candidates {
        if rest.starts_with(candidate) {
            return String::from_utf8_lossy(candidate).into_owned();
        }
    }
    // `c` is one of the ASCII operator bytes matched above (or the
    // caller's `(`), so the one-byte slice is always valid UTF-8.
    std::str::from_utf8(&bytes[i..i + 1])
        .unwrap_or_default()
        .to_string()
}

pub(super) fn reject_compound_assignment_ctrl_op(
    tokens: &[Token],
    i: &mut usize,
    state: &mut ParseState,
    token: &Token,
    op: &str,
    line_delta: usize,
) -> TokenAction {
    let error_line = token.position + line_delta;
    while state
        .ast
        .commands
        .last()
        .is_some_and(|command| command.line.is_some_and(|l| l >= token.position))
    {
        state.ast.commands.pop();
    }
    let source = state
        .diagnostic_text
        .as_deref()
        .and_then(|text| {
            error_line
                .checked_sub(state.source_line_offset)
                .and_then(|line_in_text| {
                    super::parse_loop::source_line_by_number(text, line_in_text)
                })
        })
        .or_else(|| {
            if line_delta > 0 {
                token.raw.lines().nth(line_delta).map(str::to_string)
            } else {
                parse_error_source_line(
                    tokens,
                    *i,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                )
            }
        })
        .unwrap_or_else(|| token.raw.clone());
    state.current_cmd = CommandNode::default();
    state.current_cmd.line = Some(error_line);
    state.current_cmd.insert_assignment(
        "__RUBASH_COMPOUND_SYNTAX_ERROR__".to_string(),
        format!("unexpected token `{op}'"),
    );
    state
        .current_cmd
        .insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), source);
    state
        .ast
        .commands
        .push(std::mem::take(&mut state.current_cmd));
    *i += 1;
    while *i < tokens.len() && tokens[*i].position <= error_line {
        *i += 1;
    }
    TokenAction::Continue
}

pub(super) fn find_unquoted_ctrl_op_with_line(
    value: &str,
    extglob: bool,
) -> Option<(String, usize)> {
    let bytes = value.as_bytes();
    let mut i = 0;
    if i < bytes.len() && bytes[i] == b'(' {
        i += 1;
    }
    // Byte index where the current element word began (after the last
    // blank or the opening paren) — the io_number look-back in
    // ctrl_op_token_text reads the digit run from here.
    let mut word_begin = i;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut backtick_depth = 0i32;
    // GNU parse.y:3629-3642 read_token: a `#' at a token start comments out
    // the rest of the line, and parse.y:7131-7135 allows newlines inside a
    // compound assignment — so a comment line in `name=( ... )' never
    // reaches the parser and its `&'/`<'/... text cannot be a syntax error.
    let mut word_start = true;
    // The previous byte of the CURRENT element word (0 at word start) and
    // whether it was backslash-carried — the extglob group admission below
    // must see an UNESCAPED pattern operator immediately before the `('
    // (parse.y:5466 checks the live character, not the escaped-pair text).
    let mut prev_word_byte: u8 = 0;
    let mut prev_escaped = false;
    while i < bytes.len() {
        let c = bytes[i];
        if escaped {
            escaped = false;
            prev_escaped = true;
            prev_word_byte = c;
            word_start = false;
            i += 1;
            continue;
        }
        // Inside backticks, everything is literal until the closing `
        if backtick_depth > 0 {
            match c {
                b'\\' if !in_single => escaped = true,
                b'`' if !in_single && !in_double => backtick_depth -= 1,
                _ => {}
            }
            prev_word_byte = c;
            word_start = false;
            i += 1;
            continue;
        }
        match c {
            b'\\' if !in_single => {
                escaped = true;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double && word_start => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            // Skip $'...' ANSI-C single-quoted string (parse.y:5552-5576
            // read_token_word -> parse_matched_pair with P_ALLOWESC).
            b'$' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'\'' => {
                i = skip_ansi_single_quoted(bytes, i + 2);
                prev_word_byte = b'\'';
                word_start = false;
                continue;
            }
            // Skip $(...) command substitution — GNU read_token_word
            // consumes it as one unit; control operators inside are
            // part of the subshell, not the compound assignment.
            b'$' if !in_single && i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                i = skip_dollar_paren(bytes, i + 2);
                prev_word_byte = b')';
                word_start = false;
                continue;
            }
            // Skip ${...} parameter expansion — same reasoning.
            b'$' if !in_single && i + 1 < bytes.len() && bytes[i + 1] == b'{' => {
                i = skip_dollar_brace(bytes, i + 2);
                prev_word_byte = b'}';
                word_start = false;
                continue;
            }
            // Skip backtick command substitution.
            b'`' if !in_single && !in_double => {
                backtick_depth += 1;
            }
            // GNU parse.y:7140 parse_compound_assignment reads each element
            // through read_token; a `<('/`>(' process substitution is read
            // as part of the element WORD (read_token's redirection branch
            // at parse.y:3794-3796 hands `<`+`(` to the word scanner, and
            // read_token_word's shellexp arm at parse.y:5490-5524 consumes
            // the `(list)` body into the token), so `a=(<(echo e))` and
            // `a=(x<(echo e)y)` are legal elements (rubash#339). A `<`/`>`
            // NOT followed by `(` is still the redirection operator and the
            // compound loop's yyerror names it (`a=(<x)` -> `unexpected
            // token \`<'`, GNU-verified).
            b'<' | b'>' if !in_single && !in_double => {
                if bytes.get(i + 1) == Some(&b'(') {
                    if let Some(end) = skip_procsub_paren(bytes, i + 2) {
                        i = end;
                        prev_word_byte = b')';
                        word_start = false;
                        continue;
                    }
                }
                let line_delta = bytes[..i].iter().filter(|&&b| b == b'\n').count();
                return Some((ctrl_op_token_text(bytes, i, word_begin), line_delta));
            }
            // An element-LEADING `[` opens the subscript span GNU
            // read_token_word consumes with parse_matched_pair
            // (parse.y:5635-5651, P_ARRAYSUB): brackets nest, quotes and
            // backticks are units, and every other byte — parens
            // included — is span data, so `[(x)]=v` is a valid
            // associative element whose key is the literal `(x)`
            // (rubash#1346). Only the leading bracket gets the span;
            // a mid-word `[` is ordinary text and a following `(` still
            // hits the rejection below (rubash#360).
            b'[' if !in_single && !in_double && word_start => {
                i = skip_compound_subscript_span(bytes, i + 1);
                prev_word_byte = b']';
                prev_escaped = false;
                word_start = false;
                continue;
            }
            b'&' | b'|' | b';' if !in_single && !in_double => {
                let line_delta = bytes[..i].iter().filter(|&&b| b == b'\n').count();
                return Some((ctrl_op_token_text(bytes, i, word_begin), line_delta));
            }
            // GNU parse.y:7104-7160 parse_compound_assignment's element
            // loop accepts only WORD and ASSIGNMENT_WORD tokens: a `('
            // read at element position (or mid-word — read_token returns
            // it as its own token, ending the word) is the subshell
            // token and hits the loop's yyerror: `var=( (1 2) )`,
            // `var=(x(y z))` and `var=([2]=(3 4))` all report
            // `syntax error near unexpected token `('` (rubash#360).
            // Quoted `'('`/`"("` and escaped `\(` stay word content, and
            // `$(`/backtick/procsub bodies were consumed above.
            //
            // extglob admission (rubash#389): with the parse-time extglob
            // gate open, read_token_word (parse.y:5466, `extended_glob &&
            // PATTERN_CHAR (character)`) consumes the balanced group after
            // an unescaped `@ * + ? !` (syntax.h:90-92 PATTERN_CHAR) as
            // part of the element word via parse_matched_pair, so
            // `arr=(@(foo|bar) [name]=+(test|bench))` parses (GNU-verified:
            // the element stays one word, spaces inside `@(a | b)` included,
            // while `\@(`, `'@'(` and a bare `r(` still hit this rejection).
            b'(' if !in_single && !in_double => {
                let group_end = if extglob
                    && !prev_escaped
                    && matches!(prev_word_byte, b'@' | b'*' | b'+' | b'?' | b'!')
                {
                    skip_procsub_paren(bytes, i + 1)
                } else {
                    None
                };
                if let Some(end) = group_end {
                    i = end;
                    prev_word_byte = b')';
                    prev_escaped = false;
                    word_start = false;
                    continue;
                }
                let line_delta = bytes[..i].iter().filter(|&&b| b == b'\n').count();
                return Some(("(".to_string(), line_delta));
            }
            _ => {}
        }
        word_start = matches!(c, b' ' | b'\t' | b'\n' | b'\r');
        if word_start {
            word_begin = i + 1;
        }
        if !word_start {
            prev_word_byte = c;
        } else {
            prev_word_byte = 0;
        }
        prev_escaped = false;
        i += 1;
    }
    None
}

/// Skip from just after an element-leading `[` in a compound assignment
/// to the index just past the matching `]`. Mirrors the lexer's
/// Skip from just after `$'` to the matching `'`, honoring backslash escapes
/// inside ANSI-C single-quoted strings (GNU parse.y:5552-5576).
fn skip_ansi_single_quoted(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == b'\'' {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

/// skip_compound_element_subscript (parse.y:3906 parse_matched_pair
/// P_ARRAYSUB): `[`/`]` pairs nest, single/double quotes and backticks
/// are consumed as units, backslash escapes the next byte, and every
/// other byte (parens included) is span data. An unterminated span runs
/// to end of input; that family is diagnosed elsewhere.
fn skip_compound_subscript_span(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut escaped = false;
    while i < bytes.len() && depth > 0 {
        let c = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match c {
            b'\\' if !in_single => escaped = true,
            b'$' if !in_single
                && !in_double
                && !in_backtick
                && i + 1 < bytes.len()
                && bytes[i + 1] == b'\'' =>
            {
                i = skip_ansi_single_quoted(bytes, i + 2);
                continue;
            }
            b'\'' if !in_double && !in_backtick => in_single = !in_single,
            b'"' if !in_single && !in_backtick => in_double = !in_double,
            b'`' if !in_single => in_backtick = !in_backtick,
            b'[' if !in_single && !in_double && !in_backtick => depth += 1,
            b']' if !in_single && !in_double && !in_backtick => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    i
}

/// Skip from just after `$(` to the matching `)`, respecting nested
/// `$(...)`, `${...}`, quotes, and backticks.
fn skip_dollar_paren(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    while i < bytes.len() && depth > 0 {
        let c = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match c {
            b'\\' if !in_single => escaped = true,
            b'$' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'\'' => {
                i = skip_ansi_single_quoted(bytes, i + 2);
                continue;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'$' if !in_single && i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                depth += 1;
                i += 1;
            }
            b')' if !in_single && !in_double => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    i
}

/// Index just past the closing backquote of the backquote command
/// substitution whose opening backquote sits at `tick` in `bytes` —
/// or None when the span never closes. Byte twin of the lexer's
/// `skip_backtick_corrected` (lexer/skip.rs), same rules: a
/// backslash carries the next byte, the first other backquote
/// closes. Used by skip_procsub_paren so a backquote group is
/// skipped whole (rubash#3354).
fn skip_backtick_bytes(bytes: &[u8], mut i: usize) -> Option<usize> {
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'`' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

/// Skip from just after the `(` of a `<(`/`>(` process substitution to the
/// index just past the matching `)`. Quote/escape/nesting rules mirror
/// GNU parse_matched_pair (parse.y:3877) as invoked by the read_token_word
/// shellexp arm (parse.y:5490-5524). Returns `None` when the group never
/// closes (the caller then treats the `<`/`>` as an operator, matching the
/// yyerror a truncated word produces).
///
/// A backquote group is skipped whole (skip_backtick_bytes, the byte
/// twin of the lexer's skip_backtick_corrected): its interior — an
/// unmatched `(` or a quote that would corrupt this walker's quote
/// state — belongs to the inner command text, never to this span's
/// paren depth (rubash#3354; the char twin is embedded_procsub_close
/// in parser/process_substitution.rs).
fn skip_procsub_paren(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut depth = 1i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    while i < bytes.len() && depth > 0 {
        let c = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match c {
            b'\\' if !in_single => escaped = true,
            b'$' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'\'' => {
                i = skip_ansi_single_quoted(bytes, i + 2);
                continue;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            // A backquote group is a unit at this span's level (see the
            // fn doc): skip it whole so its interior parens/quotes
            // never touch this walker's depth or quote state. The
            // gate is `!in_single` only — a backquote group stays
            // active inside double quotes. An unclosed group falls
            // through to the plain walk below.
            b'`' if !in_single => {
                if let Some(end) = skip_backtick_bytes(bytes, i) {
                    i = end;
                    continue;
                }
            }
            b'$' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                if let Some(end) = skip_procsub_paren(bytes, i + 2) {
                    i = end;
                    continue;
                }
            }
            b'(' if !in_single && !in_double => depth += 1,
            b')' if !in_single && !in_double => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    if depth == 0 {
        Some(i)
    } else {
        None
    }
}

/// Skip from just after `${` to the matching `}`, respecting nested
/// `${...}` and quotes.
fn skip_dollar_brace(bytes: &[u8], mut i: usize) -> usize {
    let mut depth = 1i32;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    while i < bytes.len() && depth > 0 {
        let c = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match c {
            b'\\' if !in_single => escaped = true,
            b'$' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'\'' => {
                i = skip_ansi_single_quoted(bytes, i + 2);
                continue;
            }
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'{' if !in_single && !in_double => depth += 1,
            b'}' if !in_single && !in_double => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    i
}

#[cfg(test)]
mod ansi_quote_span_tests {
    #[test]
    fn compound_assignment_scans_ansi_single_quoted_metacharacters() {
        let mut session = crate::api::Session::builder().build().unwrap();
        let out = session
            .run_line(
                "f=($'\\'(' $'\\')' $'\\';' $'\\'|' $'\\'&' $'\\'<' $'\\'>') && \
                 [[ ${#f[@]} -eq 7 && ${f[0]} == \"'(\" && ${f[2]} == \"';\" && ${f[6]} == \"'>\" ]]",
            )
            .unwrap();
        assert_eq!(out.status, 0);
    }
}
