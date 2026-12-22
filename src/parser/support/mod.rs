use super::*;
use crate::lexer::{Token, TokenKind};

pub(super) fn note_command_line(cmd: &mut CommandNode, token: &Token) {
    if cmd.line.is_none() {
        cmd.line = Some(token.position);
        // rubash#3028: provisional first-element end line (GNU
        // simplecmd_lineno, parse.y:5849-5851). For a word or
        // assignment-word first element this is already exact — the
        // element is that one token, whose end_position the lexer
        // stamped at its last byte. For a redirection first element it
        // is the OPERATOR's end line; the target-consumption sites
        // correct it to the target's end line
        // (correct_first_word_end_for_redirect_target), because GNU
        // captures the value when the redirection element reduces,
        // after its target word was read (parse.y:811).
        if cmd.first_word_end_line.is_none() {
            cmd.first_word_end_line = Some(token.end_position);
        }
    }
    // The logical line (the reader's command-list boundary) travels beside
    // the physical line so DISCARD-family skips keep working across
    // backslash-newline continuations (rubash#411).
    if cmd.logical_line.is_none() {
        cmd.logical_line = Some(token.logical_line);
    }
}

/// rubash#3028: correct the first-element end line at a redirection
/// TARGET consumption site. `note_command_line` provisionally stamped
/// the operator token's end line; GNU captures `simplecmd_lineno` when
/// the redirection element reduces — after its target word was read
/// (parse.y:811) — so when this redirection is still the command's
/// only element, the stamp is the target token's end line. A target
/// split by a continuation (`>x\<newline>y`) therefore stamps the
/// line its last byte sits on.
pub(super) fn correct_first_word_end_for_redirect_target(cmd: &mut CommandNode, target: &Token) {
    if cmd.words.is_empty()
        && cmd.assignments.is_empty()
        && cmd.compound_assignments.is_empty()
        && cmd.array_element_assignments.is_empty()
        && cmd.redirects.len() == 1
    {
        cmd.first_word_end_line = Some(target.end_position);
        // rubash#3209: this redirection is the command's first
        // element — the parse-order fact the function-definition
        // restamp reads (element order is not stored on the node,
        // and prefix tokens like BANG note the command line without
        // recording an element, so target consumption — whose
        // admission is exactly "no other element yet" — is the
        // proof point).
        cmd.first_element_redirect = true;
        return;
    }
    // rubash#3053: when the node's words are exactly a foldable
    // `time` prefix chain, this redirection is the timed command's
    // first element — the correction above is blocked by the head
    // word, so record the target's end line as the post-prefix
    // candidate the fold applies when it strips the head.
    if cmd.time_prefix_first_element_end_line == 0
        && cmd.assignments.is_empty()
        && cmd.compound_assignments.is_empty()
        && cmd.array_element_assignments.is_empty()
        && cmd.redirects.len() == 1
        && !cmd.words.is_empty()
        && time_prefix_chain_len(cmd) == Some(cmd.words.len())
    {
        cmd.time_prefix_first_element_end_line = target.end_position;
        cmd.first_element_redirect = true;
    }
}

/// rubash#3053: the dense per-word metadata view the time-prefix
/// operand scan reads. Entries are keyed by `word_index` and the
/// vector is sparse (a process-substitution word may carry none);
/// a word without an entry reads as its own value — the scan's
/// unquoted legacy reading.
fn dense_word_metadata(cmd: &CommandNode) -> Vec<WordMetadata> {
    (0..cmd.words.len())
        .map(|pos| {
            cmd.word_metadata
                .iter()
                .find(|metadata| metadata.word_index == pos)
                .cloned()
                .unwrap_or_else(|| build_word_metadata(pos, &cmd.words[pos], &cmd.words[pos]))
        })
        .collect()
}

/// rubash#3053: how many leading words a sequence of time-prefix
/// folds would strip from `cmd` — every `time` head plus its
/// operand window — or None when the leading words form no foldable
/// `time` head. Mirrors `time_prefix_from_command`'s admission
/// exactly: the same head checks (value, the parse-time-frozen
/// plain-word verdict, the keyword kind when kinds are aligned),
/// then the shared operand scan per head.
pub(super) fn time_prefix_chain_len(cmd: &CommandNode) -> Option<usize> {
    // The head check comes first: this runs at word intakes, and a
    // node not headed by a foldable `time` must cost O(1), not a
    // metadata snapshot.
    if cmd.words.first().map(String::as_str) != Some("time") || cmd.time_head_plain_word {
        return None;
    }
    time_prefix_chain_len_of(
        &cmd.words,
        &cmd.word_kinds,
        &dense_word_metadata(cmd),
        cmd.time_head_plain_word,
    )
}

fn time_prefix_chain_len_of(
    words: &[String],
    word_kinds: &[TokenKind],
    dense_metadata: &[WordMetadata],
    head_plain_word: bool,
) -> Option<usize> {
    if words.first().map(String::as_str) != Some("time") || head_plain_word {
        return None;
    }
    let aligned_kinds = word_kinds.len() == words.len();
    if aligned_kinds && word_kinds.first() != Some(&TokenKind::Keyword) {
        return None;
    }
    let mut pos = 0;
    loop {
        if pos >= words.len() || words[pos] != "time" {
            break;
        }
        if aligned_kinds && word_kinds[pos] != TokenKind::Keyword {
            break;
        }
        let scan =
            super::parse_loop::scan_time_prefix_words(&words[pos..], Some(&dense_metadata[pos..]));
        pos += scan.next;
    }
    Some(pos)
}

/// rubash#3053: record the post-`time`-prefix first-element
/// candidate at a word intake. While the node's recorded elements
/// are exactly a foldable `time` prefix chain, the incoming word is
/// either another chain word (a nested head, or an operand of the
/// last head's window) or the timed command's first element. Which
/// one is decided by re-running the chain scan with the word
/// appended, so the admission is the fold's own, never a second
/// spelling list. Element kinds that are not words settle the
/// candidate through their own paths (assignments reclassify at
/// the fold; redirection targets correct above), so this hook only
/// ever acts while the node is words-only.
pub(super) fn note_time_prefix_first_element(
    cmd: &mut CommandNode,
    value: &str,
    raw: &str,
    kind: &TokenKind,
    end_line: usize,
) {
    if cmd.time_prefix_first_element_end_line != 0
        || !cmd.assignments.is_empty()
        || !cmd.compound_assignments.is_empty()
        || !cmd.array_element_assignments.is_empty()
        || !cmd.redirects.is_empty()
        || !cmd.heredoc_redirects.is_empty()
    {
        return;
    }
    if time_prefix_chain_len(cmd) != Some(cmd.words.len()) {
        return;
    }
    let mut words = cmd.words.clone();
    words.push(value.to_string());
    let mut word_kinds = cmd.word_kinds.clone();
    word_kinds.push(kind.clone());
    let mut dense_metadata = dense_word_metadata(cmd);
    dense_metadata.push(build_word_metadata(cmd.words.len(), value, raw));
    if time_prefix_chain_len_of(
        &words,
        &word_kinds,
        &dense_metadata,
        cmd.time_head_plain_word,
    ) == Some(words.len())
    {
        return;
    }
    cmd.time_prefix_first_element_end_line = end_line;
}

pub(super) fn push_command_word(cmd: &mut CommandNode, token: &Token) {
    // rubash#3053: while the node is exactly a `time` prefix chain,
    // this word may be the timed command's first element — record
    // its end line as the post-prefix candidate before it lands.
    note_time_prefix_first_element(
        cmd,
        &token.value,
        &token.raw,
        &token.kind,
        token.end_position,
    );
    // rubash#3028: when no element has been recorded yet, this word IS
    // the first element, so (re)stamp the first-element end line from
    // its own end line — this also supersedes a provisional stamp left
    // by a prefix token that recorded no element (the `!` BANG arm
    // notes the command line but pushes no word; GNU's simple command
    // inside the pipeline still captures at its own first word).
    if cmd.words.is_empty()
        && cmd.assignments.is_empty()
        && cmd.compound_assignments.is_empty()
        && cmd.array_element_assignments.is_empty()
        && cmd.redirects.is_empty()
        && cmd.heredoc_redirects.is_empty()
    {
        cmd.first_word_end_line = Some(token.end_position);
    }
    let word_index = cmd.words.len();
    // Word intake runs ONLY the scans whose findings a consumer still reads
    // (process substitutions, extglob, pathname). Command substitutions
    // re-derive at their consumption points (pretty-print rendering, the
    // executor's own comsub execution parse) and word quotes at the
    // conditional `=~` quoting check. GNU
    // parse.y:5305 read_token_word assembles a word in one pass and
    // make_cmd.c make_simple_command stores the WORD_DESC once; GNU runs NO
    // per-word expansion analyses at parse time at all (subst.c analyzes at
    // execution), and rubash's executor likewise re-derives parameter /
    // arithmetic / brace / tilde expansion from the word text at expansion
    // time — the parse-time scans for those four kinds fed store vectors
    // with zero readers and are gone (wt44/parse4; the parameter scan alone
    // was 10.3ms of nvm -n). `WordMetadata::from_scans` applies exactly
    // `new`'s tagging, so both stores stay byte-identical.
    let scans = WordScans::run(&token.value, &token.raw);
    let WordScans {
        extglob_patterns,
        pathname_patterns,
        process_substitutions: _,
    } = &scans;
    cmd.extglob_patterns
        .extend(extglob_patterns.iter().cloned().map(|mut p| {
            p.word_index = Some(word_index);
            // rubash#3224: stamp the read-time gate of the pass that
            // lexed this word (Token::extglob_gate; GNU parse.y:5466
            // decides pattern legality at read time).
            p.read_gate_on = token.extglob_gate;
            p
        }));
    cmd.pathname_patterns
        .extend(pathname_patterns.iter().cloned().map(|mut p| {
            p.word_index = Some(word_index);
            p
        }));
    let prior_words_are_array_assignments = cmd.words.is_empty()
        || (!cmd.array_element_assignments.is_empty()
            && cmd.array_element_assignments.len() == cmd.words.len());
    if prior_words_are_array_assignments {
        // NOTE: an escaped quote inside an array-element subscript
        // (`a[\" \"]=v`) is NOT a parse-time error: the literal `"` survives
        // word expansion as subscript data and fails inside
        // array_expand_index's evalexp with `expr: arithmetic syntax error:
        // operand expected (error token is "expr")` plus the DISCARD abort
        // (verified GNU 5.3). Routing it through the real subscript evaluator
        // also preserves the associative key case (`foo["bar\"bie"]` is
        // valid data — assoc6.sub:44).
        record_array_element_assignment_for_word(cmd, word_index, &token.value, &token.raw);
    }
    cmd.word_metadata.push(WordMetadata::from_scans(
        word_index,
        token.value.clone(),
        token.raw.clone(),
        scans.process_substitutions,
        scans.pathname_patterns,
    ));
    // rubash#1520: freeze the #1218 verdict on the node as its head word
    // is recorded — a plain-word `time` head (quoted in the source, or
    // reclassified by the lexer under a POSIX pass because a dash word
    // followed, parse.y:3286) is an ordinary command name, whatever the
    // live mode does after this reader unit was parsed.
    if cmd.words.is_empty() && token.value == "time" && token.kind == TokenKind::Word {
        cmd.time_head_plain_word = true;
    }

    cmd.words.push(token.value.clone());
    // rubash#4190: stamp the word's physical start line beside the word
    // (Token::position, the start counterpart of the #3028 end-line
    // stamp) — the executor's comsub site frame reads it as the
    // element line for per-occurrence warning attribution.
    cmd.word_start_lines.push(token.position);
    cmd.word_kinds.push(token.kind.clone());
}

/// The per-word expansion analyses `push_command_word` needs, each run
/// exactly once (see there for the GNU anchor). Only the kinds with live
/// consumers are scanned (wt44/parse4): parameter / arithmetic / brace /
/// tilde expansions, command substitutions and word quotes fed store
/// vectors with zero (or re-derivable) readers — the executor re-derives
/// them from the word text at expansion time, exactly as GNU subst.c
/// does.
pub(super) struct WordScans {
    pub extglob_patterns: Vec<ExtglobPattern>,
    pub pathname_patterns: Vec<PathnamePattern>,
    pub process_substitutions: Vec<ProcessSubstitution>,
}

impl WordScans {
    pub fn run(value: &str, raw: &str) -> Self {
        // Provably-empty admission (rubash#117 whitelist discipline): each
        // scan below already gates on its own trigger byte — `*`/`?`/`[`
        // for pathname patterns, `(` for extglob and process substitutions
        // — so a value/raw pair carrying NONE of those bytes answers all
        // three empty. One combined byte pass replaces the seven separate
        // `contains` scans the ordinary word (`echo value_1`) used to pay;
        // a false admission is impossible and a miss only costs the scans.
        // GNU parse.y:5305 read_token_word builds the word once and runs no
        // expansion analysis at parse time; these scans are the executor's
        // metadata source, so skipping a provably-empty one is identity.
        if !word_may_carry_parse_scans(value) && !word_may_carry_parse_scans(raw) {
            return Self {
                extglob_patterns: Vec::new(),
                pathname_patterns: Vec::new(),
                process_substitutions: Vec::new(),
            };
        }
        Self {
            extglob_patterns: extglob_patterns_in_word_with_raw(value, raw),
            pathname_patterns: pathname_patterns_in_word(value, raw),
            process_substitutions: process_substitutions_in_word_with_raw(value, raw),
        }
    }
}

#[inline]
fn word_may_carry_parse_scans(text: &str) -> bool {
    text.as_bytes()
        .iter()
        .any(|byte| matches!(*byte, b'*' | b'?' | b'[' | b'('))
}

pub(super) fn build_word_metadata(word_index: usize, value: &str, raw: &str) -> WordMetadata {
    WordMetadata::new(word_index, value.to_string(), raw.to_string())
}

pub(super) fn collect_compound_word_value(
    tokens: &[Token],
    index: usize,
) -> Option<(String, usize)> {
    if let Some((process_substitution, next_i)) =
        any_process_substitution_word_target(tokens, index)
    {
        // rubash#1933: a word that BEGINS with a process substitution
        // continues across every immediately adjacent fragment — GNU
        // read_token_word (parse.y:5305) assembles ONE word from the
        // span and the unspaced text glued to it (`[[ -n <(echo hi)x ]]`
        // tests the fd path with an `x` suffix). A word-initial span is
        // its own token run here, so keep consuming following fragments
        // while they are ADJACENT to the text consumed so far: another
        // span appends its target, a word-ish fragment appends its
        // value. A fragment after whitespace starts the next word.
        //
        // rubash#2390: adjacency is judged by token COLUMN, not by
        // `leading_ws`. The lexer's whitespace capture is gated
        // (lexer/mod.rs ws_capture_armed: only lines containing `((`,
        // `[[` or `case` populate leading_ws), so on a for/select list
        // line every token's leading_ws is empty and the old test
        // never saw a boundary — the continuation swallowed the rest
        // of the list into the first substitution's word. Columns are
        // the always-maintained ground truth the capture itself
        // derives gaps from (Token::column is a byte offset into the
        // logical line): a fragment continues the word iff it starts
        // exactly where the consumed text ends. A token whose column
        // does not continue the run (synthetic or non-monotonic
        // columns included) ends the word — the pre-#1933 behavior,
        // which is the safe direction.
        let mut value = process_substitution.target;
        let mut cursor = next_i + 1;
        let mut end_column = tokens
            .get(next_i)
            .map(|token| token.column + token.raw.len());
        while let Some(token) = tokens.get(cursor) {
            if end_column != Some(token.column) {
                break;
            }
            if let Some((more, more_next)) = any_process_substitution_word_target(tokens, cursor) {
                value.push_str(&more.target);
                end_column = tokens
                    .get(more_next)
                    .map(|token| token.column + token.raw.len());
                cursor = more_next + 1;
                continue;
            }
            if matches!(
                token.kind,
                TokenKind::Word
                    | TokenKind::Variable
                    | TokenKind::Assignment
                    | TokenKind::CommandSubst
                    | TokenKind::BraceExpand
            ) {
                value.push_str(&token.value);
                end_column = Some(token.column + token.raw.len());
                cursor += 1;
                continue;
            }
            break;
        }
        return Some((value, cursor));
    }

    let token = tokens.get(index)?;
    if matches!(
        token.kind,
        TokenKind::Word
            | TokenKind::Variable
            | TokenKind::Assignment
            | TokenKind::CommandSubst
            | TokenKind::BraceExpand
    ) {
        return Some((token.value.clone(), index + 1));
    }

    None
}

pub(super) fn collect_compound_or_keyword_word_value(
    tokens: &[Token],
    index: usize,
) -> Option<(String, usize)> {
    collect_compound_word_value(tokens, index).or_else(|| {
        tokens
            .get(index)
            .filter(|token| token.kind == TokenKind::Keyword)
            .map(|token| (token.value.clone(), index + 1))
    })
}

mod boundaries;
mod brace_and_errors;

pub(super) use boundaries::{
    command_boundary_keyword_allowed, follows_case_in_keyword, is_case_end_keyword, is_keyword,
    is_unquoted_operator, near_blame_text, update_compound_boundary_stack,
};
pub(super) use brace_and_errors::{
    matching_brace_group_end, propagate_subtree_parse_error, token_completes_brace_group_command,
};

/// GNU parse.y:1054 `function_def: WORD '(' ')' newline_list function_body'.
/// The LALR parser shifts a `(' that arrives after EXACTLY ONE WORD at
/// command position as a function-head candidate: a pending `!' inversion
/// still allows the shift (GNU `! +(a|b)' errors at `a'), while anything
/// that already committed the parse to `simple_command' — a second word, an
/// assignment prefix (`x=1 y=2 +(a|b)' errors at `('), or a redirection
/// prefix (`>f (a)' errors at `(') — does not. Word-DERIVED records
/// (expansions, quotes, extglob patterns) ride on the single word and never
/// disqualify it; `__RUBASH_*' marker pairs share the assignments list with
/// real assignments and are likewise ignored. The structural fields are
/// exactly what `command_is_empty` checks once the word itself is stripped.
pub(super) fn lone_word_function_head_candidate(cmd: &CommandNode) -> bool {
    if cmd.words.len() != 1 {
        return false;
    }
    let mut bare = cmd.clone();
    bare.inverted = false;
    bare.words.clear();
    bare.word_kinds.clear();
    bare.assignments
        .retain(|(name, _)| !name.starts_with("__RUBASH_"));
    bare.process_substitutions.clear();
    bare.extglob_patterns.clear();
    bare.pathname_patterns.clear();
    command_is_empty(&bare)
}

pub(super) fn command_is_empty(cmd: &CommandNode) -> bool {
    cmd.words.is_empty()
        && cmd.assignments.is_empty()
        && cmd.compound_assignments.is_empty()
        && cmd.array_element_assignments.is_empty()
        && cmd.process_substitutions.is_empty()
        && cmd.extglob_patterns.is_empty()
        && cmd.pathname_patterns.is_empty()
        && cmd.heredoc.is_none()
        && cmd.heredoc_delimiter.is_none()
        && cmd.heredoc_redirects.is_empty()
        && cmd.here_string.is_none()
        && cmd.redirect_in.is_none()
        && cmd.redirect_out.is_none()
        && cmd.append.is_none()
        && cmd.redirect_err.is_none()
        && cmd.redirect_err_append.is_none()
        && cmd.redirects.is_empty()
        && cmd.pipe.is_none()
        && !cmd.background
        && cmd.and_or.is_none()
        && !cmd.inverted
        && cmd.pipeline_command.is_none()
        && cmd.and_or_list.is_none()
        && cmd.time_command.is_none()
        && cmd.background_command.is_none()
        && cmd.inverted_command.is_none()
        && cmd.for_command.is_none()
        && cmd.arithmetic_command.is_none()
        && cmd.if_command.is_none()
        && cmd.loop_command.is_none()
        && cmd.conditional_command.is_none()
        && cmd.subshell_command.is_none()
        && cmd.case_command.is_none()
        && cmd.select_command.is_none()
        && cmd.function_command.is_none()
        && cmd.brace_group.is_none()
        && cmd.coproc_command.is_none()
}

pub(super) fn command_is_open_conditional(cmd: &CommandNode) -> bool {
    (cmd.words.first().map(String::as_str) == Some("[[")
        || (matches!(cmd.words.first().map(String::as_str), Some("if" | "elif"))
            && cmd.words.get(1).map(String::as_str) == Some("[[")))
        && !cmd.words.iter().any(|word| word == "]]")
}

pub(super) fn command_accepts_embedded_arithmetic_command(cmd: &CommandNode) -> bool {
    matches!(
        cmd.words.first().map(String::as_str),
        Some("if" | "elif" | "while" | "until" | "do" | "then" | "else")
    ) && cmd.words.len() == 1
}

/// GNU parse.y:1054-1061 function_def: `WORD '(' ')' newline_list
/// function_body` — the grammar accepts ANY word as the candidate name; `{`
/// and `}` are ordinary word characters (syntax.h:29-30), so
/// `ble/x:{s}/d` and `{x}' parse as function definitions (rubash#244).
/// Character rejection happens only at definition time
/// (execute_cmd.c:6289 execute_intern_function -> general.c:445
/// valid_function_word), which the executor models separately
/// (executor/function_calls.rs define_function). What remains here is only
/// what can never be an unquoted word's text: real shell break characters
/// and operator bytes (these only reach a word value inside `$(...)` /
/// `${...}` spans — the `$' family, owned by the executor's W_HASDOLLAR
/// check).
pub(super) fn is_function_name(name: &str) -> bool {
    if name.is_empty() || name.contains('=') {
        return false;
    }

    !mask_expansion_spans(name)
        .chars()
        .any(|ch| ch.is_whitespace() || matches!(ch, '(' | ')' | ';' | '&' | '|'))
}

/// Mask the `$' family (command/parameter/arithmetic substitution) and
/// backquote spans in a word VALUE before structural admission checks.
/// GNU's lexer folds an unquoted `$( ... )' into the current WORD while
/// scanning (parse.y:5513-5532 `$(' branch -> parse_comsub), so the bytes
/// inside the span are the substitution's text, not word structure: the
/// word `f$()g' is one WORD whose dequoted value happens to contain `('
/// and `)' (rubash#462). What the span expands to is the executor's
/// business (valid_function_word / W_HASDOLLAR at definition time); the
/// parser only checks the word's own structure around the spans.
pub(super) fn mask_expansion_spans(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let chars: Vec<char> = name.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '$' if i + 1 < chars.len() && chars[i + 1] == '(' => {
                let mut depth = 0usize;
                i += 1;
                while i < chars.len() {
                    if chars[i] == '(' {
                        depth += 1;
                    } else if chars[i] == ')' {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    i += 1;
                }
            }
            '$' if i + 1 < chars.len() && chars[i + 1] == '{' => {
                let mut depth = 0usize;
                i += 1;
                while i < chars.len() {
                    if chars[i] == '{' {
                        depth += 1;
                    } else if chars[i] == '}' {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    i += 1;
                }
            }
            '$' if i + 1 < chars.len() && chars[i + 1] == '[' => {
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                i += 1;
            }
            '`' => {
                i += 1;
                while i < chars.len() && chars[i] != '`' {
                    i += 1;
                }
                i += 1;
            }
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

/// Same grammar class for the `function name { ... }' keyword form
/// (parse.y:1056-1061): any WORD, with `{`/`}` legal name characters
/// (rubash#244). See is_function_name for the executor-level split.
pub(super) fn is_function_keyword_name(name: &str) -> bool {
    !name.is_empty()
        && !mask_expansion_spans(name)
            .chars()
            .any(|ch| ch.is_whitespace() || matches!(ch, '(' | ')' | ';' | '&' | '|'))
}

/// GNU parse.y:1097 `subshell: '(' compound_list ')'` and the
/// `DO compound_list DONE` loop/select rules (parse.y:867-872, 893-993):
/// compound_list is `newline_list list0` (parse.y:1252-1279) — newlines may
/// precede the command list, but the list itself must contain a command.
/// When the body slice between the delimiters holds nothing that can start
/// a command, the yacc lookahead at the failure point is the reported
/// token: `( )` => near `)', `( ; )` => near `;',
/// `while false; do ; done` => near `;', `while false; do done` => near
/// `done' (rubash#221). A case arm before `;;` is NOT this rule (an arm
/// body may be empty) and stays accepted.
pub(super) fn empty_compound_body_error_node(
    tokens: &[Token],
    body_start: usize,
    close_index: usize,
) -> Option<CommandNode> {
    let close = close_index.min(tokens.len());
    let mut index = body_start.min(close);
    while index < close {
        let token = &tokens[index];
        if token.kind == TokenKind::Semicolon && token.line_break {
            // newline_list: a physical newline before the list is fine.
            index += 1;
            continue;
        }
        // The first non-newline token decides: only tokens that can never
        // begin list0's list1 leave the body empty.
        let cannot_start_command = match token.kind {
            TokenKind::Semicolon
            | TokenKind::Background
            | TokenKind::Pipe
            | TokenKind::PipeErr
            | TokenKind::And
            | TokenKind::Or => true,
            TokenKind::Word => matches!(token.value.as_str(), ";;" | ";&" | ";;&"),
            TokenKind::Keyword => {
                matches!(token.value.as_str(), "done" | "fi" | "esac" | "}" | ")")
            }
            _ => false,
        };
        if cannot_start_command {
            return Some(super::parse_loop::mismatched_closer_node(
                tokens, index, None, 0,
            ));
        }
        return None;
    }
    // Only newlines (or nothing): the closer itself is the lookahead.
    Some(super::parse_loop::mismatched_closer_node(
        tokens, close, None, 0,
    ))
}

/// GNU's function_def grammar accepts any single WORD as a candidate function
/// name; a word whose raw text differs from its dequoted value was quoted or
/// escaped (W_QUOTED), which the executor later rejects via err_invalidid.
/// The parser must still parse `'a b c' () { ...; }' as a function definition
/// so the executor can report the name error (parse.y: function_def).
pub(super) fn is_quoted_function_name(name: &str, name_raw: &str) -> bool {
    !name_raw.is_empty() && name_raw != name
}
