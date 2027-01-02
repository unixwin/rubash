use super::*;

/// GNU parse.y cond_term (parse.y:5150-5220): after `=~` (PST_REGEXP,
/// parse.y:5166) and `=`/`==`/`!=` (PST_EXTPAT, parse.y:5161-5163) the
/// right-hand side is read as ONE word — `read_token_word` absorbs
/// `(...)` groups verbatim through parse_matched_pair (parse.y:5443,
/// whitespace included) and treats `|` as a word character under
/// PST_REGEXP. A whitespace-separated fragment at paren depth 0 ends
/// the word; a bare `)` ends it too (it is the cond group's `)` or an
/// error token). For `==`/`!=` a `(` opens a group only when it
/// directly follows an extglob pattern char (`@ * + ? !` —
/// syntax.h PATTERN_CHAR); for `=~` every unquoted `(` opens a regex
/// group (ERE).
pub(super) fn merge_pattern_rhs_fragments(arg_parts: Vec<CondArg>) -> Vec<CondArg> {
    let mut args: Vec<CondArg> = Vec::with_capacity(arg_parts.len());
    let mut index = 0usize;
    while index < arg_parts.len() {
        let current = arg_parts[index].clone();
        index += 1;
        let is_op = matches!(current.1.as_str(), "=~" | "==" | "=" | "!=")
            && args.last().is_some_and(|prev| !is_cond_structure(prev));
        args.push(current.clone());
        if !is_op || index >= arg_parts.len() {
            continue;
        }
        let regexp = current.1 == "=~";

        // GNU parse.y:5464-5466: an extended-pattern `(` group only joins a
        // word after a PATTERN_CHAR (`@ * + ? !`); at word START the `(`
        // never joins — read_token returns it as the `(' token and
        // parse_cond_pair reports `unexpected argument `(' to conditional
        // binary operator` (parse.y:5223), with or without the extglob
        // shopt (the RHS read forces extended_glob, but that only arms the
        // PATTERN_CHAR-prefixed groups). A regexp RHS (`=~`) opens its ERE
        // group at any position (rubash#221: `[[ a == (b|c)* ]]`).
        if !regexp && arg_parts[index].1.starts_with('(') {
            continue;
        }

        // A leading bare `)' never starts the right-hand word either:
        // `)' is a shell break character, so read_token delivers it as
        // its own token (parse.y:5305 read_token_word) and cond_term's
        // argument slot reports it — letting it start the merge glued
        // the following fragments into a fake word and the
        // conditional silently evaluated (`[[ a == )abc ]]',
        // rubash#1538). Under `=~' the reader jumps straight to word
        // reading (parse.y:3663), where a leading break character ends
        // the read at once (parse.y:5688): the regex word is EMPTY and
        // the `)' stays in the stream, so cond_error's generic form —
        // not the binary-argument form — reports it. Model that empty
        // word and leave the `)' fragment for the next pass. A quoted
        // `")"' (raw != value) is word text and still joins below.
        let first = &arg_parts[index].1;
        let leading_operator = ends_rhs_word(first, regexp);
        if (arg_parts[index].0 == ")" && first == ")") || leading_operator {
            if regexp {
                let (_, _, ws, line) = arg_parts[index].clone();
                args.push((String::new(), String::new(), ws, line));
            }
            continue;
        }

        // The first fragment always begins the RHS word. The merged
        // word keeps the first fragment's leading whitespace: it is the
        // spacing the word actually has in the source, and consumers
        // (the near-token walk-back, the cursor's newline model) read
        // it as such — zeroing it fabricated a glue to the operator, so
        // `[[ a == x) echo ]]` reported near `==x)' instead of GNU's
        // `x)' (rubash#1524).
        let (mut value, mut raw_text, first_ws, line) = arg_parts[index].clone();
        let mut depth = unquoted_paren_delta(&arg_parts[index]);
        index += 1;
        while index < arg_parts.len() {
            let (v, r, ws, _) = &arg_parts[index];
            if depth <= 0 {
                if !ws.is_empty() || r == ")" {
                    break;
                }
                if r == "(" && !regexp && !last_rhs_char_is_pattern_char(&value) {
                    break;
                }
                if ends_rhs_word(r, regexp) {
                    break;
                }
            }
            value.push_str(ws);
            value.push_str(v);
            raw_text.push_str(ws);
            raw_text.push_str(r);
            depth += unquoted_paren_delta(&arg_parts[index]);
            index += 1;
        }
        args.push((value, raw_text, first_ws, line));
    }
    args
}

/// Whether an operator fragment ends (or cannot start) the right-hand word
/// at paren depth 0: GNU read_token_word (parse.y:5305) stops at a
/// shellbreak character, spaced or not, so `a&&b` is three tokens. Under
/// PST_REGEXP `|` is word text (parse.y:5443 got_character), which keeps
/// `a||b` one regex. `<(`/`>(` are process substitutions, part of a word.
fn ends_rhs_word(raw: &str, regexp: bool) -> bool {
    if raw.starts_with("<(") || raw.starts_with(">(") {
        return false;
    }
    raw.starts_with(['&', ';', '<', '>']) || (!regexp && raw.starts_with('|'))
}

fn last_rhs_char_is_pattern_char(value: &str) -> bool {
    value
        .chars()
        .last()
        .is_some_and(|ch| matches!(ch, '@' | '*' | '+' | '?' | '!'))
}

/// Net unquoted-paren balance of a fragment. A fragment whose raw
/// differs from its value carries quoting, so its parens are data —
/// e.g. `'('` under `=~` does not open a group (PST_REGEXP quoting is
/// consumed by shellquote before the `(` special-case, parse.y:5417).
fn unquoted_paren_delta(part: &CondArg) -> isize {
    let (value, raw, _, _) = part;
    if raw != value {
        return 0;
    }
    let mut delta = 0isize;
    // An escaped paren, or one inside `${...}`, is word text to GNU's reader
    // (parse.y:5305 read_token_word): `${u:-\(}` opens nothing.
    let mut braces = 0usize;
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                chars.next();
            }
            '$' if chars.next_if_eq(&'{').is_some() => braces += 1,
            '}' => braces = braces.saturating_sub(1),
            '(' if braces == 0 => delta += 1,
            ')' if braces == 0 => delta -= 1,
            _ => {}
        }
    }
    delta
}

pub(super) fn strip_conditional_quote_markers(value: &str) -> String {
    value.replace(crate::executor::markers::CTLESC, "")
}
