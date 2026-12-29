use super::*;

/// The per-word expansion analyses `push_command_word` needs, each run
/// exactly once (see there for the GNU anchor). Only the kinds with live
/// consumers are scanned (wt44/parse4): parameter / arithmetic / brace /
/// tilde expansions, command substitutions and word quotes fed store
/// vectors with zero (or re-derivable) readers — the executor re-derives
/// them from the word text at expansion time, exactly as GNU subst.c
/// does.
pub(in crate::parser) struct WordScans {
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

pub(in crate::parser) fn build_word_metadata(
    word_index: usize,
    value: &str,
    raw: &str,
) -> WordMetadata {
    WordMetadata::new(word_index, value.to_string(), raw.to_string())
}

pub(in crate::parser) fn collect_compound_word_value(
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

pub(in crate::parser) fn collect_compound_or_keyword_word_value(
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
