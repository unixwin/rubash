use super::*;

/// Reserved words that introduce a command list (or a single command):
/// the word AFTER one of them is at command position, where an
/// assignment word is acceptable again (parse.y:3157-3164
/// command_token_position / assignment_acceptable; the grammar reads a
/// compound_list after `{`/`then`/`do`/`else`, a condition list after
/// `if`/`elif`/`while`/`until`, and a pipeline after `!`/`time`).
/// rubash#2274: without this arm the classifier marked every such word
/// as a plain command word, so a same-line `name=(` after the opener
/// (`f() { A=(`, `then A=(`, `do A=(`) never re-entered the
/// assignment-prefix region and the compound scan read the still-open
/// array list as closed.
const COMMAND_LIST_OPENER_WORDS: [&str; 10] = [
    "{", "then", "do", "else", "if", "elif", "while", "until", "!", "time",
];

/// The non-whitespace character before a word that ends at
/// `end_index` (the word's own bytes are the `word.len()` chars right
/// before it; only called for pure words, whose bytes are contiguous).
/// Mirrors the staged case machine's backward previous-token evidence
/// (parse.y:3177-3186: in a pattern list, `esac` is word data only when
/// the previous token is `|` or the pattern-list `(`).
pub(super) fn case_prev_non_ws_char(chars: &[char], end_index: usize, word: &str) -> Option<char> {
    let start = end_index.saturating_sub(word.chars().count());
    let mut back = start;
    while back > 0 && chars[back - 1].is_whitespace() {
        back -= 1;
    }
    if back > 0 {
        Some(chars[back - 1])
    } else {
        None
    }
}

/// rubash#2309: feed one completed top-level word (flushed at
/// `end_index` by the delimiter `end_ch`) to the case-region tracker.
/// The region model is GNU's (parse.y case_command, pattern_list and
/// case_clause_sequence, :1037/:1227/:1237): `case` opens a region
/// preamble, the subject word completes it, `in` arms the pattern
/// region (PST_CASEPAT, parse.y:3379/3396), the pattern list's `)`
/// leaves it (the `)` arm owns that transition), an arm terminator
/// (`;;`/`;&`/`;;&`, fed by the `;` arm) re-arms it, and `esac` closes
/// the innermost case (parse.y:3438). Inside the region a word is
/// pattern data: no keyword but `esac` is live there
/// (parse.y:3177 CHECK_FOR_RESERVED_WORD), and `esac` itself stays
/// data when the previous token is `|` or the pattern-list `(` —
/// while directly after `in` it is the ESAC token unconditionally
/// (the empty case, parse.y:3433-3441). Words inside a pattern's
/// extglob depth are group text throughout.
///
/// Returns true when the word was `esac` closing a case (the `)` arm
/// must not then treat its `)` as a pattern-list close).
pub(super) fn case_region_after_word(
    state: &mut CompoundResidualState,
    end_ch: char,
    chars: &[char],
    end_index: usize,
) -> bool {
    let word = state.word.as_str();
    let boundary = state.case_word_boundary;
    let mut esac_closed = false;
    let mut allows_next = false;
    if state.case_pattern_region && !word.is_empty() {
        // A word segment inside the pattern list is pattern content:
        // a `(` after it nests an extglob group, never the list's own
        // leading paren.
        state.case_pattern_has_content = true;
    }
    if state.word_pure && state.case_pattern_depth == 0 {
        if word == "esac" && state.case_stage == 3 {
            // parse.y:3433-3441: `esac` directly after IN is ESAC —
            // the empty case `case WORD in esac` — unconditionally.
            state.case_depth = state.case_depth.saturating_sub(1);
            state.case_stage = 0;
            state.case_pattern_region = false;
            state.case_pattern_has_content = false;
            esac_closed = true;
            allows_next = true;
        } else if word == "esac"
            && state.case_depth > 0
            && boundary
            && !matches!(
                case_prev_non_ws_char(chars, end_index, word),
                Some('|' | '(')
            )
        {
            // parse.y:3177-3186: every other boundary `esac` is the
            // keyword (after a terminator, at an arm-body start, ...).
            state.case_depth = state.case_depth.saturating_sub(1);
            state.case_stage = 0;
            state.case_pattern_region = false;
            state.case_pattern_has_content = false;
            esac_closed = true;
            allows_next = true;
        } else if word == "case" && state.case_stage == 0 && !state.case_pattern_region && boundary
        {
            state.case_depth += 1;
            state.case_stage = 1;
            // GNU returns `false` for the CASE token here: the subject
            // word that follows is not at a reserved-word boundary.
        } else if word == "in" && state.case_stage == 2 {
            // parse.y:3379/3396: the IN of a case arms PST_CASEPAT.
            // Rule 6 of special_case_tokens: `in` after the subject is
            // the IN token even off a reserved-word boundary.
            state.case_stage = 3;
            state.case_pattern_region = true;
            state.case_pattern_depth = 0;
            state.case_pattern_has_content = false;
            allows_next = true;
        } else {
            // An ordinary word: it completes the subject slot when the
            // preamble is waiting for one, and it ends the
            // directly-after-`in` window once a pattern word has begun.
            if state.case_stage == 1 {
                state.case_stage = 2;
            } else if state.case_stage == 3 {
                state.case_stage = 0;
            }
            // A list-opener keyword read at a boundary admits a
            // following keyword (the staged machine's
            // reserved_word_allows_next); as an argument it does not.
            allows_next = boundary && COMMAND_LIST_OPENER_WORDS.contains(&word);
        }
    } else {
        // A word with expansions/quoting, or a pattern segment inside
        // an extglob group: never a bare keyword, but it still fills
        // the subject slot / ends the after-`in` window.
        if state.case_stage == 1 {
            state.case_stage = 2;
        } else if state.case_stage == 3 {
            state.case_stage = 0;
        }
    }
    state.case_word_boundary = allows_next || matches!(end_ch, ';' | '|' | '&' | '(' | ')' | '\n');
    esac_closed
}

pub(super) fn classify_top_level_word(
    word: &str,
    seen_command_word: &mut bool,
    declaration_context: &mut bool,
) {
    if COMMAND_LIST_OPENER_WORDS.contains(&word) {
        *seen_command_word = false;
        *declaration_context = false;
        return;
    }
    if !*seen_command_word && DECLARATION_COMMAND_WORDS.contains(&word) {
        *declaration_context = true;
        return;
    }
    if assignment_prefix_word(word) {
        // Assignment words keep the command inside its prefix region.
        return;
    }
    if *declaration_context && (word.starts_with('-') || word.starts_with('+')) {
        // Declaration builtin flags (`declare -a`).
        return;
    }
    *seen_command_word = true;
}

/// rubash#292 plan B balanced `(` ... `)` skipper: the `Some`
/// payload additionally reports whether the closure decision is *decided*
/// by the current buffer. The unit's internal `esac)` case-pattern
/// lookahead (`case_pattern_starts_with_esac_chars_ex`) scans PAST the
/// unit's closing `)` looking for `;;` / `esac` / `)` evidence; when that
/// scan runs off the end of the buffer undecided, future text can flip the
/// internal case depth and move (or undo) this closure point, so the
/// caller must park at the `$(` instead of trusting the jump. Every other
/// internal decision is prefix-monotone (a forward scan that already
/// closed keeps its closure point on longer buffers).
pub(in crate::lexer::continuation::residuals) fn skip_parenthesized_unit_ex(
    chars: &[char],
    open: usize,
) -> Option<(usize, bool)> {
    let mut depth = 0usize;
    let mut index = open;
    let mut single = false;
    let mut double = false;
    // A case pattern list owns its closing `)` (parse.y `case_item`), so the
    // pattern `)` must not balance the command-substitution parenthesis. Track
    // case depth the same way `has_unclosed_command_substitution` does; without
    // it `$(case a in a) echo x\nesac)` looks balanced at the pattern `)` and
    // the logical line is finalized before `esac)`.
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    let mut parameter_depth = 0usize;
    // rubash#380: pattern-list region bit (parse.y:29 PST_CASEPAT).
    let mut case_pattern_region = false;
    // GNU read_token (parse.y:3630-3643): `#` introduces a comment only at
    // a token boundary — after whitespace, a separator (`;&|()<>`), or at
    // the start. `word.is_empty()` alone is wrong: `$`, quotes and other
    // non-alphanumeric word characters never reach `word`, so `$(echo $#)`
    // and `$(echo 'a'#b)` would misread `#` as a comment.
    let mut token_boundary = true;
    let mut undecided = false;
    while index < chars.len() {
        let ch = chars[index];
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            // GNU skip_double_quoted (parse.y): inside double quotes a
            // backslash escapes the following character, so `\"` does not
            // close the quote and neither member of the pair can balance a
            // parenthesis. Consume both characters; a backslash before a
            // non-special char is harmless to skip since neither byte is
            // significant to this balancer.
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        // A `<<<` here-string is ONE redirection operator (GNU read_token
        // builds the operator word from consecutive `<`s before dispatching
        // it, parse.y redirection handling), so the second `<` must not pair
        // with the third into a `<<` heredoc header — without this arm,
        // `$(grep -- x <<< "$v")` misreads `<<` mid-operator, the delimiter
        // scan swallows to end-of-input, and the atomic unit skip fails
        // every time (the outer machine's own `<<<` arms below consume the
        // three characters plainly). token_boundary mirrors the `<<` arm:
        // the operand after the operator begins a fresh token.
        if !single
            && !double
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) == Some(&'<')
        {
            token_boundary = true;
            index += 3;
            continue;
        }
        // Skip a here-document body so its ) and quote bytes stay opaque to
        // parenthesis balancing, mirroring how GNU make_here_document reads
        // the body from the input stream (parse.y gather_here_documents)
        // instead of feeding it back to the token scanner. Matches the heredoc
        // skip already present in has_unclosed_command_substitution below.
        if !single
            && !double
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) != Some(&'<')
        {
            let (next, closes) = skip_heredoc_in_chars_with_closure(chars, index);
            if closes.is_some() {
                return Some((next, !undecided));
            }
            index = next;
            // A heredoc terminator ends on its own line, so the next
            // character begins a fresh token.
            token_boundary = true;
            continue;
        }
        // `parameter_depth` keeps `${#x}` out of the comment rule.
        if ch == '#' && token_boundary && parameter_depth == 0 {
            while index + 1 < chars.len() && chars[index + 1] != '\n' {
                index += 1;
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            index += 1;
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'{') {
            parameter_depth += 1;
            token_boundary = false;
            index += 2;
            continue;
        }
        if ch == '}' && parameter_depth > 0 {
            parameter_depth -= 1;
            token_boundary = false;
            index += 1;
            continue;
        }
        // Quoted text is a literal word and cannot begin a reserved word.
        if !single && !double {
            update_command_substitution_case_depth_ex(
                chars,
                index,
                ch,
                &mut word,
                &mut case_depth,
                &mut word_boundary,
                &mut current_word_boundary,
                &mut undecided,
                &mut case_pattern_region,
            );
            // GNU read_token_word (parse.y:5377-5397): outside quotes a
            // backslash quotes the next character — it can never act as
            // a paren delimiter, so `$(echo \)` does not close the
            // substitution (comsub-posix.tests:42). The quoted character is
            // word text (a placeholder, since `c\ase` is not `case`), so a
            // following `#` stays mid-word (`\;#` in comsub1.sub); a quoted
            // newline is a line continuation, not word content.
            if ch == '\\' {
                if chars.get(index + 1).is_some_and(|next| *next != '\n') {
                    word.push('\u{1}');
                }
                token_boundary = false;
                index += 2;
                continue;
            }
        }
        match ch {
            // ANSI-C `$'...'` (parse.y:5476-5480 → parse_matched_pair
            // P_ALLOWESC): `\'` inside is an escaped quote, not the close —
            // a plain `'` toggle truncates `$(...$'a\')b'...)` at `')`.
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index += 2;
                while index < chars.len() {
                    if chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == '\'' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
                token_boundary = false;
                continue;
            }
            '\'' => single = true,
            '"' => double = true,
            '(' if case_depth == 0 => depth += 1,
            ')' if case_depth == 0 => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((index + 1, !undecided));
                }
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        index += 1;
    }
    None
}

/// Skip a backtick command substitution starting at `open` (the index of the
/// opening backtick), returning the index just past the closing backtick.
/// Returns `None` if unbalanced.
pub(in crate::lexer::continuation::residuals) fn skip_backtick_unit(
    chars: &[char],
    open: usize,
) -> Option<usize> {
    let mut index = open + 1;
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == '`' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}
