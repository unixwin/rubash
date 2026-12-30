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
        // GNU parse.y:5786 sets W_ASSIGNMENT from general.c:480
        // assignment() applied to the RAW token, so quoting in the name, a
        // bracket or the operator leaves an ordinary command word
        // (`"t[0]=x"`, `t[0]"="x`, `$c`).
        if crate::lexer::classification::is_assignment_word(&token.raw) {
            record_array_element_assignment_for_word(cmd, word_index, &token.value, &token.raw);
        }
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

mod word_scans;
pub(super) use word_scans::{
    build_word_metadata, collect_compound_or_keyword_word_value, collect_compound_word_value,
    WordScans,
};

mod boundaries;
mod brace_and_errors;

pub(super) use boundaries::{
    command_boundary_keyword_allowed, follows_case_in_keyword, is_case_end_keyword, is_keyword,
    is_unquoted_operator, near_blame_text, update_compound_boundary_stack,
};
pub(super) use brace_and_errors::{
    matching_brace_group_end, propagate_subtree_parse_error, token_completes_brace_group_command,
};

mod predicates;
pub(in crate::parser) use predicates::{
    command_accepts_embedded_arithmetic_command, command_is_empty, command_is_open_conditional,
    empty_compound_body_error_node, is_function_keyword_name, is_function_name,
    is_quoted_function_name, lone_word_function_head_candidate,
};
