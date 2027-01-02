use super::*;

mod expression;
mod pattern_rhs;
use pattern_rhs::{merge_pattern_rhs_fragments, strip_conditional_quote_markers};

pub(super) use expression::{
    conditional_expression, is_conditional_binary_operator, is_conditional_unary_operator,
    token_metadata,
};

/// (value, raw, leading_ws, line) — `leading_ws` is the whitespace that
/// preceded the fragment in the source (Token::leading_ws), needed to
/// reconstruct `=~`/`==` RHS words exactly the way parse_matched_pair
/// preserves them; `line` is the source line for GNU error reporting.
pub(super) type CondArg = (String, String, String, usize);

fn collect_conditional_args(tokens: &[Token], mut index: usize, end: usize) -> Vec<CondArg> {
    let mut args: Vec<CondArg> = Vec::new();
    let mut pending_newline = false;
    // parse.y:5166 cond_term: after a `=~' binop the RHS is read as ONE
    // word under PST_REGEXP (parse.y:5443 read_token_word absorbs its
    // `(...)' groups through parse_matched_pair) — a folded `((...))'
    // token there is that single word, NOT a cond group. `=' / `==' /
    // `!=' (PST_EXTPAT) keep the expansion: GNU's word reader only joins
    // a `(' after a PATTERN_CHAR (parse.y:5464-5466), so a leading-`('
    // RHS reaches cond_term as the `(' token and errors.
    let mut regexp_rhs_pending = false;
    while index <= end {
        if tokens[index].line_break {
            // A physical newline is a `\n' token in GNU's cond reader —
            // visible in operand slots (`unexpected argument `newline''),
            // skipped in term positions. Model it as a `\n' marker in the
            // next argument's leading whitespace.
            pending_newline = true;
            index += 1;
            continue;
        }
        if index == end {
            push_cond_arg(&mut args, &tokens[index], &mut pending_newline);
            break;
        }
        if is_folded_arithmetic_token(&tokens[index]) {
            let regexp_rhs = regexp_rhs_pending;
            regexp_rhs_pending = false;
            if regexp_rhs {
                push_cond_arg(&mut args, &tokens[index], &mut pending_newline);
            } else {
                args.extend(folded_arithmetic_cond_args(
                    &tokens[index],
                    &mut pending_newline,
                ));
            }
            index += 1;
            continue;
        }
        if let Some((word, next_i)) = collect_compound_word_value(tokens, index) {
            let raw = if next_i == index + 1 {
                tokens[index].raw.clone()
            } else {
                word.clone()
            };
            let mut ws = tokens[index].leading_ws.clone();
            if pending_newline && !ws.contains('\n') {
                ws.push('\n');
            }
            pending_newline = false;
            let value = strip_conditional_quote_markers(&word);
            // merge_pattern_rhs_fragments' operator predicate: a `=~'
            // whose own predecessor is not a structural token opens a
            // single-word regexp RHS (parse.y:5166 PST_REGEXP).
            regexp_rhs_pending = value == "=~" && !args.last().is_some_and(is_cond_structure);
            args.push((value, raw, ws, tokens[index].position));
            index = next_i;
            continue;
        }
        push_cond_arg(&mut args, &tokens[index], &mut pending_newline);
        index += 1;
    }
    args
}

/// The structural tokens that disqualify a preceding `=~' from opening a
/// regexp RHS (merge_pattern_rhs_fragments' exclusion list).
fn is_cond_structure(arg: &CondArg) -> bool {
    // The raw spelling: `\(` and `"&&"` are words (GNU reads an operator as
    // a token type, parse.y:5080 cond_term).
    matches!(arg.1.as_str(), "(" | ")" | "!" | "&&" | "||")
}

/// A lexer-folded arithmetic command: the unquoted `((...))` Keyword the
/// lexer emits at a command-position `((` (balanced by construction).
fn is_folded_arithmetic_token(token: &Token) -> bool {
    token.kind == TokenKind::Keyword
        && token.raw == token.value
        && token.value.starts_with("((")
        && token.value.ends_with("))")
        && token.value.len() >= 4
}

/// Re-split a folded `((...))' token into the cond-group token population
/// GNU's reader produces inside a conditional.
///
/// GNU anchor: read_token delivers `(' as the grouping token inside `[[ ]]'
/// — the arithmetic-command special case is gated on
/// `(parser_state & (PST_CASEPAT|PST_CONDCMD)) == 0' (parse.y:3780) — so
/// `[[ ((x == 0)) ]]' parses as cond_term group(group(binary))
/// (parse.y:5094-5110). Every completed term ends with
/// `(void)cond_skip_newlines ()' (parse.y:5108 group close, 5140 unary,
/// 5243 binary rhs), which is why a newline before the next operand, `||',
/// or `]]' is invisible after a CLOSED GROUP while a bare word's binop
/// slot (raw read_token, parse.y:5179) errors on it — rubash#505's
/// multi-line `|| ((${#_ARGS_BOUNDS[@]} == 0))' continuation. rubash's
/// lexer folds the balanced `((...))' into one Keyword token regardless of
/// the conditional; modeling it as a single WORD operand surfaced the
/// continuation newline in the binop slot. Expanding restores GNU's token
/// population: the group opens, the inner words bind as operands, and the
/// group close runs the newline-skipping lookahead.
fn folded_arithmetic_cond_args(token: &Token, pending_newline: &mut bool) -> Vec<CondArg> {
    // Strip the outer parens the reader would have delivered as `('
    // tokens; what remains re-lexes to the group body (which still opens
    // with its own `(' for the nested group).
    let raw = token.raw.as_str();
    let inner_text = &raw[1..raw.len().saturating_sub(1)];
    // rubash#131: the fold's re-lex must run under the gate of the pass
    // that produced it — GNU decides extglob word-splits at read time
    // (parse.y:5466).
    let saved_extglob = crate::lexer::parse_extended_glob();
    crate::lexer::set_parse_extended_glob(token.extglob_gate);
    let inner_tokens = crate::lexer::tokenize(inner_text);
    crate::lexer::set_parse_extended_glob(saved_extglob);

    // The whitespace that preceded the whole fold in the source (and any
    // pending `\n' marker) belongs to the `(' the reader delivered first.
    let mut prefix = token.leading_ws.clone();
    if *pending_newline && !prefix.contains('\n') {
        prefix.push('\n');
    }
    *pending_newline = false;

    let mut out: Vec<CondArg> = Vec::new();
    let mut pending_inner = false;
    let mut first_pushed = true;
    for inner in &inner_tokens {
        if inner.line_break {
            // A multi-line `(( ... ))' fold: the inner newline is a `\n'
            // token between the group's tokens, same model as the outer
            // collection.
            pending_inner = true;
            continue;
        }
        if is_folded_arithmetic_token(inner) {
            // `[[ (( ((x)) )) ]]' — nested folds re-enter the same
            // expansion.
            let mut nested = folded_arithmetic_cond_args(inner, &mut pending_inner);
            if first_pushed {
                if let Some(first) = nested.first_mut() {
                    let mut combined = prefix.clone();
                    combined.push_str(&first.2);
                    first.2 = combined;
                }
                first_pushed = false;
            }
            out.extend(nested);
            continue;
        }
        let mut ws = inner.leading_ws.clone();
        if pending_inner && !ws.contains('\n') {
            ws.push('\n');
        }
        pending_inner = false;
        if first_pushed {
            let mut combined = prefix.clone();
            combined.push_str(&ws);
            ws = combined;
            first_pushed = false;
        }
        // Inner token columns are 1-based within `inner_text', which sits
        // one byte into `raw` — map through raw's newlines for the
        // physical line GNU's reader would report.
        let at = (inner.column + 1).min(raw.len());
        let line = token.position + raw[..at].matches('\n').count();
        out.push((
            strip_conditional_quote_markers(&inner.value),
            inner.raw.clone(),
            ws,
            line,
        ));
    }
    out
}

fn push_cond_arg(args: &mut Vec<CondArg>, token: &Token, pending_newline: &mut bool) {
    let mut ws = token.leading_ws.clone();
    if *pending_newline && !ws.contains('\n') {
        ws.push('\n');
    }
    *pending_newline = false;
    args.push((
        strip_conditional_quote_markers(&token.value),
        token.raw.clone(),
        ws,
        token.position,
    ));
}

/// The `]]' candidates for the conditional's end, in stream order: a
/// `]]' token at paren depth 0. GNU parse.y:5443-5460 read_token_word
/// under PST_REGEXP: after `=~' an unquoted `(' consumes its balanced
/// `(...)' group into the regex word (parse_matched_pair), and a cond
/// grouping `(' (parse.y:5166 `cond_term: '(' cond_expr ')') does the
/// same — so a `]]' inside an open group is regex data, not the
/// conditional terminator (`[[ a =~ ( ]]<>;&) ]]' ends at the FINAL
/// `]]', rubash#222). A quoted/escaped paren (raw != value) never opens
/// a group (parse.y:5417 shellquote runs before the `(' special case).
/// The stream index of an OPERATOR fragment carrying a trailing
/// `]]' (`==]]', `!=]]', ...), or None. GNU's cond reader returns
/// such a fragment as ONE token (the classifier rejects it as the
/// binary operator it almost is); a plain WORD ending in `]]' is
/// just a word — `]]' closes only as an exact standalone token
/// (parse.y special_case_tokens) — so word fragments never count
/// here. Mirrors conditional_end_candidates' paren-depth walk.
fn conditional_absorbed_closer(tokens: &[Token], start: usize) -> Option<usize> {
    let mut depth = 0isize;
    for (offset, token) in tokens[start + 1..].iter().enumerate() {
        if token.kind == TokenKind::Keyword && token.raw == "(" && token.value == "(" {
            depth += 1;
        } else if token.kind == TokenKind::Keyword && token.raw == ")" && token.value == ")" {
            depth = (depth - 1).max(0);
        } else if depth == 0 {
            let Some(operator) = token.raw.strip_suffix("]]") else {
                continue;
            };
            if matches!(
                operator,
                "==" | "!="
                    | "="
                    | "=~"
                    | "<"
                    | ">"
                    | "<="
                    | ">="
                    | "-eq"
                    | "-ne"
                    | "-lt"
                    | "-le"
                    | "-gt"
                    | "-ge"
                    | "-ef"
                    | "-nt"
                    | "-ot"
                    | "&&"
                    | "||"
            ) {
                return Some(start + 1 + offset);
            }
        }
    }
    None
}

/// Lazy: the caller stops at the first candidate that holds, and the token
/// stream behind `start` is the rest of the script.
fn conditional_end_candidates(tokens: &[Token], start: usize) -> impl Iterator<Item = usize> + '_ {
    let mut depth = 0isize;
    tokens[start + 1..]
        .iter()
        .enumerate()
        .filter_map(move |(offset, token)| {
            if token.kind == TokenKind::Keyword && token.raw == "(" && token.value == "(" {
                depth += 1;
            } else if token.kind == TokenKind::Keyword && token.raw == ")" && token.value == ")" {
                depth = (depth - 1).max(0);
            } else if token.raw == "]]" && depth == 0 {
                return Some(start + 1 + offset);
            }
            None
        })
}

/// Find the conditional's real end and the merged argument list for it.
///
/// A depth-0 `]]' is only a CANDIDATE: GNU's reader delivers COND_END
/// for a `]]' that starts a token, but a `]]' reached while a word is
/// still being read is word text — read_token_word (parse.y:5443-5461)
/// keeps consuming after parse_matched_pair returns, and `]' is not a
/// shell break character, so `[[ a =~ (b)]]' has NO closer at that
/// `]]': the regex word is `(b)]]' (rubash#1537). rubash's lexer emits
/// the glued `]]' as its own token (its scan restarts after the `)'
/// fragment), so candidacy is verified with the same word model the
/// parse itself uses: collect and merge the arguments up to the
/// candidate — if the merged list's last argument is exactly the
/// candidate's standalone `]]', the candidate is the end; if the merge
/// absorbed it into a right-hand-side word, the reader is still inside
/// that word and the next candidate (if any) gets its chance. No
/// surviving candidate means the conditional is unclosed and the
/// caller falls back to the EOF diagnostic path.
pub(super) fn conditional_end_and_args(
    tokens: &[Token],
    start: usize,
) -> Option<(usize, Vec<CondArg>)> {
    for end in conditional_end_candidates(tokens, start) {
        let merged = merge_pattern_rhs_fragments(collect_conditional_args(tokens, start + 1, end));
        // The collected arguments always end with the candidate token's
        // own text (collection never drops a token), so a standalone
        // closer is recognizable as a final argument that is exactly
        // the `]]' token: same value/raw and the candidate's own line.
        // An absorbed `]]' instead sits inside a longer merged word.
        let survives = merged.last().is_some_and(|(value, raw, _, line)| {
            value == "]]" && raw == "]]" && *line == tokens[end].position
        });
        if survives {
            return Some((end, merged));
        }
    }
    None
}

/// Unclosed `[[` (no `]]` in the token stream): collect the rest of the
/// tokens as conditional arguments and run the same GNU classifier with
/// `closed = false`. GNU's cond parser stops at the first offending token,
/// so commands after the error never matter; a clean prefix reports
/// `unexpected EOF while looking for `]]'' (cond_error, parse.y:5018) plus
/// the `unexpected end of file from `[[' command on line N` tail
/// (report_syntax_error EOF path, parse.y:6884-6901).
pub(in crate::parser) fn conditional_eof_error_command(
    tokens: &[Token],
    start: usize,
    diagnostic_text: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> (CommandNode, usize) {
    // GNU never treats a `]]' SUFFIX as the closer — special_case_
    // tokens (parse.y) returns COND_END only for a word that is
    // exactly `]]' — so a WORD fragment (`x]]') bounds nothing: it is
    // an ordinary argument and the classifier must see the tokens
    // after it (`[[ x]] echo hi' fails at `echo'). An OPERATOR
    // fragment (`==]]') is different: the classifier fails AT that
    // token in stream order, so the collection may stop there, and
    // the token glued after it is the follow-on the report walks
    // over (`[[ a ==]]&' names `&') (rubash#2750).
    let absorbed_closer = conditional_absorbed_closer(tokens, start);
    let merged = merge_pattern_rhs_fragments(collect_conditional_args(
        tokens,
        start + 1,
        absorbed_closer.unwrap_or(tokens.len() - 1),
    ));
    let follower = absorbed_closer.and_then(|end| cond_follower_text(tokens, end));
    let (spec, echo_line) = conditional_syntax_error_spec(
        &merged,
        false,
        &|| stream_eof_line(tokens, diagnostic_text, source_line_offset),
        follower,
        diagnostic_text,
        source_line_offset,
    )
    .unwrap_or_else(|| {
        let sep = crate::executor::markers::PARSE_ERROR_FIELD_SEP;
        let open_line = tokens.get(start).map(|token| token.position).unwrap_or(1);
        let eof_line = tokens
            .last()
            .map(|token| token.position + 1)
            .unwrap_or(open_line + 1);
        (
            format!(
                "eof{sep}{open_line}{sep}{eof_line}{sep}{open_line}\u{1}unexpected EOF while looking for `]]'"
            ),
            None,
        )
    });
    let mut command = CommandNode::new();
    command.line = tokens.get(start).map(|token| token.position);
    command.logical_line = tokens.get(start).map(|token| token.logical_line);
    command.insert_assignment("__RUBASH_PARSE_ERROR_COND__".to_string(), spec);
    if let Some(source) = conditional_offending_line(
        tokens,
        start,
        tokens.len() - 1,
        echo_line,
        diagnostic_text,
        source_line_offset,
    ) {
        command.insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), source);
    }
    (command, tokens.len())
}
