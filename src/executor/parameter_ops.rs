use super::*;
use crate::lexer::dolbrace::{scan_braced_parameter_body, BraceContext, DolbraceState};

/// GNU subst.c:4462 expand_string_for_rhs -> call_expand_word_internal with
/// quoted == 0: in an UNQUOTED ${parameter<op>word} rhs, quote removal
/// consumes the backslash before ANY character. The backslash branch of
/// expand_word_internal (subst.c:11671-11674) adds the escaped character —
/// CTLESC + c for the glob-metacharacter class (quoted status survives for
/// pathname expansion, pathexp.c), the plain character for everything else
/// — so `${x:+a\qb}` is `aqb` and `${x:-e\@f}` is `e@f` in assignment and
/// fragment positions exactly like in the whole-word argument position.
/// mark_escaped_glob_metachars runs first so `\*` keeps its CTLESC port;
/// the remaining `\X` pairs (ordinary X) then lose the backslash.
///
/// `ifs` is the ambient IFS field splitting will use (current_ifs): the
/// escaped char is CTLESC-quoted data in GNU, so a NON-BLANK IFS char
/// keeps its split protection through the \x1c carrier exactly like the
/// whitespace case (rubash#4003: `${w:-a\:b}` under IFS=': ' must stay
/// one field). For the glob-metacharacter class the CTLESC port goes
/// first and the glue second so the splitter protects the char while
/// the CTLESC+char pair still dequotes to the literal.
pub(in crate::executor) fn unescape_unquoted_rhs_escapes(word: &str, ifs: &str) -> String {
    let mut output = String::with_capacity(word.len());
    let mut chars = word.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some(next) => {
                    chars.next();
                    if matches!(next, '*' | '?' | '[' | ']' | '@' | '+' | '!') {
                        output.push(crate::executor::markers::CTLESC);
                        if ifs.contains(next) {
                            output.push(crate::executor::markers::IFS_GLUE);
                        }
                    } else if matches!(next, ' ' | '\t' | '\n') || ifs.contains(next) {
                        // Escaped IFS chars keep their quoted status for
                        // field splitting — the same \x1c sentinel the
                        // alternate-rhs walker emits (posixexp2 37:
                        // ${x:-a\ b} stays one field in argument position).
                        output.push(crate::executor::markers::IFS_GLUE);
                    }
                    output.push(next);
                }
                None => output.push(ch),
            }
            continue;
        }
        output.push(ch);
    }
    output
}

pub(in crate::executor) fn decode_parameter_word_quotes(word: &str) -> String {
    // GNU posixexp2 37 (subst.c:4462 expand_string_for_rhs): whitespace that
    // was quoted inside the rhs keeps its quoted status through field
    // splitting, so the decoder emits the IFS_GLUE sentinel before every
    // whitespace character inside a quoted region. Without it
    // `a=(${v:-"a b"})` split into two elements where GNU stores ONE
    // (rubash#212; arrayfunc.c:610 expand_words_no_vars splits only
    // unquoted expansion whitespace).
    let mut output = String::new();
    let chars = word.chars().collect::<Vec<_>>();
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            crate::executor::markers::DATA_SQUOTE => {
                output.push('\'');
                index += 1;
            }
            crate::executor::markers::DATA_DQUOTE => {
                output.push('"');
                index += 1;
            }
            '"' => {
                index += 1;
                while index < chars.len() {
                    let ch = chars[index];
                    index += 1;
                    if ch == '"' {
                        break;
                    }
                    if matches!(ch, ' ' | '\t' | '\n') {
                        output.push(crate::executor::markers::IFS_GLUE);
                    }
                    output.push(ch);
                }
            }
            '\'' => {
                if let Some(close_offset) = chars[index + 1..].iter().position(|ch| *ch == '\'') {
                    let close = index + 1 + close_offset;
                    for ch in &chars[index + 1..close] {
                        if matches!(ch, ' ' | '\t' | '\n') {
                            output.push(crate::executor::markers::IFS_GLUE);
                        }
                        output.push(*ch);
                    }
                    index = close + 1;
                } else {
                    output.push('\'');
                    index += 1;
                }
            }
            ch => {
                output.push(ch);
                index += 1;
            }
        }
    }
    output
}

pub(in crate::executor) fn restore_protected_replacement_quotes(value: &str) -> String {
    restore_protected_replacement_quotes_cow(value).into_owned()
}

/// Borrowing form: a value without the protected-escape sentinel is the
/// identity (the walker tail's marker-restore chain borrows through — GNU
/// dequote walks in place).
pub(in crate::executor) fn restore_protected_replacement_quotes_cow(
    value: &str,
) -> std::borrow::Cow<'_, str> {
    if !value.contains(crate::executor::markers::PROTECTED_ESCAPED_SQUOTE) {
        return std::borrow::Cow::Borrowed(value);
    }
    std::borrow::Cow::Owned(
        value.replace(crate::executor::markers::PROTECTED_ESCAPED_SQUOTE, "\\'"),
    )
}

pub(in crate::executor) fn parse_parameter_error_operator(
    inner: &str,
    posix: bool,
) -> Option<(&str, &str, bool)> {
    // GNU subst.c:122 VALID_INDIR_PARAM excludes `?`/`#` under
    // posixly_correct, so `${!?}`/`${!:?'}` in posix mode are the `!`
    // parameter under `?`/`:?`, not an indirect expansion through `$?`.
    let error_name = |name: &str| is_parameter_error_name(name) || (posix && name == "!");
    if let Some((name, message)) = inner.split_once(":?") {
        if error_name(name) {
            return Some((name, message, true));
        }
    }

    if let Some((name, message)) = inner.split_once('?') {
        if error_name(name) {
            return Some((name, message, false));
        }
    }

    None
}

pub(in crate::executor) fn parse_parameter_assignment_operator(
    inner: &str,
) -> Option<(&str, bool)> {
    if let Some((name, _)) = inner.split_once(":=") {
        if is_shell_name(name)
            || name.parse::<usize>().is_ok_and(|index| index > 0)
            || parse_array_subscript(name).is_some()
        {
            return Some((name, true));
        }
    }

    if let Some((name, _)) = inner.split_once('=') {
        if is_shell_name(name)
            || name.parse::<usize>().is_ok_and(|index| index > 0)
            || parse_array_subscript(name).is_some()
        {
            return Some((name, false));
        }
    }

    None
}

pub(in crate::executor) fn matching_parameter_brace(input: &str) -> Option<usize> {
    matching_parameter_brace_in_context(input, false, false)
}

/// Bytes that, before the closing `}` of a `${...}` body, can make GNU's
/// `extract_dollar_brace_string` (subst.c:1825) skip or nest PAST a `}`:
/// a `\`/CTLESC escape (`pass_character`), a backtick or `$(`/`<(`/`>(`
/// substitution span, a `"`/`'` quote span, an `[...]` subscript
/// (`skipsubscript`), or a nested `${`. A prefix free of every one of them
/// cannot hide or nest the terminator, so the FIRST `}` is the close in
/// every quote/POSIX context — the state machine's `dolbrace_state` only
/// gates quote handling, never the `RBRACE` nesting decrement. This is a
/// closed whitelist of inert bytes: anything else (including C0 carriers
/// and non-ASCII) falls through to the full scanner.
fn brace_prefix_byte_is_inert(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\r')
        || (b' '..=b'~').contains(&b)
            && !matches!(
                b,
                b'\\'
                    | b'$'
                    | b'{'
                    | b'}'
                    | b'`'
                    | b'('
                    | b')'
                    | b'<'
                    | b'>'
                    | b'"'
                    | b'\''
                    | b'['
                    | b']'
            )
}

/// Locate the `}` closing a `${` body, honoring the outer quote context and
/// POSIX mode. GNU parse.y's dolbrace state machine (Austin Group Interp 221)
/// treats single quotes inside a double-quoted `${...}` as literal in POSIX
/// mode, so the first `}` closes there.
pub(in crate::executor) fn matching_parameter_brace_in_context(
    input: &str,
    outer_double_quote: bool,
    posix: bool,
) -> Option<usize> {
    // Shared brace-scan fast path: when no byte before the first `}` can
    // open a construct that skips or nests it (`brace_prefix_byte_is_inert`),
    // the first `}` is the terminator under every quote/POSIX setting, so
    // skip the allocating lexer scan (`scan_braced_parameter_body` collects
    // the whole input plus a byte-translation table). `${x}`, `${x:-w}`,
    // `${x:1:2}`, `${x//a/b}`, `${x#p}` … all take this arm; anything with
    // a quote, backslash, `$`, `[`, or substitution falls through unchanged.
    if let Some(close) = input.as_bytes().iter().position(|&b| b == b'}') {
        if input.as_bytes()[..close]
            .iter()
            .all(|&b| brace_prefix_byte_is_inert(b))
        {
            return Some(close);
        }
    }
    // expw hotspot H7: one `${...}` word is scanned here by a cascade of
    // independent probes (positional-at, array-at, alternate, pattern,
    // diagnostics, the expansion itself) — 14 slow scans of the same text
    // for `"${arr[3]}"`. The scan below is a pure function of
    // (input, outer_double_quote, posix): no thread-local, option or
    // locale state is read. A small per-thread memo of recent slow-path
    // verdicts therefore returns exactly what a fresh scan would.
    if input.len() <= BRACE_SCAN_MEMO_MAX_INPUT {
        if let Some(hit) = brace_scan_memo_lookup(input, outer_double_quote, posix) {
            return hit;
        }
        let verdict = matching_parameter_brace_slow(input, outer_double_quote, posix);
        brace_scan_memo_store(input, outer_double_quote, posix, verdict);
        return verdict;
    }
    matching_parameter_brace_slow(input, outer_double_quote, posix)
}

/// Inputs longer than this skip the memo (the copy would cost more than
/// the bounded scan it saves, and long bodies are rare).
const BRACE_SCAN_MEMO_MAX_INPUT: usize = 512;
/// Slots in the per-thread memo; a word's probe cascade touches one or
/// two distinct suffixes, nested bodies a few more.
const BRACE_SCAN_MEMO_SLOTS: usize = 8;

struct BraceScanMemoEntry {
    outer_double_quote: bool,
    posix: bool,
    input: String,
    verdict: Option<usize>,
}

#[derive(Default)]
struct BraceScanMemo {
    entries: Vec<BraceScanMemoEntry>,
    next: usize,
}

thread_local! {
    static BRACE_SCAN_MEMO: std::cell::RefCell<BraceScanMemo> =
        std::cell::RefCell::new(BraceScanMemo::default());
}

fn brace_scan_memo_lookup(
    input: &str,
    outer_double_quote: bool,
    posix: bool,
) -> Option<Option<usize>> {
    BRACE_SCAN_MEMO
        .try_with(|memo| {
            let memo = memo.try_borrow().ok()?;
            memo.entries
                .iter()
                .find(|entry| {
                    entry.outer_double_quote == outer_double_quote
                        && entry.posix == posix
                        && entry.input == input
                })
                .map(|entry| entry.verdict)
        })
        .ok()
        .flatten()
}

fn brace_scan_memo_store(
    input: &str,
    outer_double_quote: bool,
    posix: bool,
    verdict: Option<usize>,
) {
    let _ = BRACE_SCAN_MEMO.try_with(|memo| {
        let Ok(mut memo) = memo.try_borrow_mut() else {
            return;
        };
        let entry = BraceScanMemoEntry {
            outer_double_quote,
            posix,
            input: input.to_string(),
            verdict,
        };
        if memo.entries.len() < BRACE_SCAN_MEMO_SLOTS {
            memo.entries.push(entry);
        } else {
            let slot = memo.next;
            memo.entries[slot] = entry;
        }
        memo.next = (memo.next + 1) % BRACE_SCAN_MEMO_SLOTS;
    });
}

/// The uncached scan behind [`matching_parameter_brace_in_context`]'s
/// memo (the pre-H7 body, unchanged).
pub(in crate::executor) fn matching_parameter_brace_slow(
    input: &str,
    outer_double_quote: bool,
    posix: bool,
) -> Option<usize> {
    // rubash#4513: GNU parse.y (`read_token_word` / `parse_matched_pair`,
    // :5419-5437) and subst.c (`extract_dollar_brace_string` :1954 /
    // `skip_to_delim` :2199) treat single/double quotes inside `${var/pat/repl}`
    // as normal quoted segments where `}` is literal data, never as an
    // unquoted closer. Keep `replacement_context: false` unconditionally.
    let context = BraceContext {
        outer_double_quote,
        posix,
        replacement_context: false,
        initial_state: DolbraceState::Param,
    };
    if let Some(scan) = scan_braced_parameter_body(input, context) {
        return scan.end.checked_sub(1);
    }
    let mut chars = input.char_indices().peekable();
    let mut depth = 0usize;
    let mut single = false;
    let mut double = false;
    let mut saw_quote = false;
    while let Some((index, ch)) = chars.next() {
        // GNU Bash treats `\` plus the next character as one unit while
        // scanning `${...}` (extract_dollar_brace_string advances by two).
        // `\\` is a literal backslash, so the following `}` still closes.
        if ch == '\\' {
            // A backslash quotes the following character while Bash scans a
            // braced parameter. This includes quote characters in a
            // replacement word; they must not leave the scanner in a false
            // single/double-quote state and hide the closing brace.
            chars.next();
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            saw_quote = true;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            saw_quote = true;
            continue;
        }
        if ch == '[' && !single && !double {
            continue;
        }
        if ch == ']' && !single && !double {
            continue;
        }
        if ch == '$' && chars.peek().is_some_and(|(_, ch)| *ch == '{') {
            chars.next();
            depth += 1;
            continue;
        }
        if ch == '}' && !single && (!double || depth > 0 || !saw_quote) {
            if depth == 0 {
                return Some(index);
            }
            depth -= 1;
        }
    }
    if depth == 0 && (single || double) {
        return input.rfind('}');
    }
    None
}

pub(in crate::executor) fn braced_parameter_spans_whole_word(word: &str) -> bool {
    braced_parameter_spans_whole_word_in_context(word, false, false)
}

pub(in crate::executor) fn braced_parameter_spans_whole_word_in_context(
    word: &str,
    outer_double_quote: bool,
    posix: bool,
) -> bool {
    let Some(rest) = word.strip_prefix("${") else {
        return false;
    };
    matching_parameter_brace_in_context(rest, outer_double_quote, posix)
        .is_some_and(|index| index + 1 == rest.len())
}

/// When `word` is exactly one `${...}` expansion, return its body — the text
/// between the opening `${` and its matching `}`. GNU subst.c param_expand
/// expands one `${}` per word position; `"${a}x${b}"` is two expansions plus
/// literal text, so the naive `strip_prefix("${") + strip_suffix('}')`
/// extraction — which pairs the first `${` with the LAST `}` — glues the
/// middle into the body and feeds garbage to the operator/substring parsers
/// (iquote.sub: `"${del:0:1}${a#d}"` evaluated `1}${a#d` as arithmetic).
pub(in crate::executor) fn whole_word_braced_parameter_body(word: &str) -> Option<&str> {
    let rest = word.strip_prefix("${")?;
    let close = matching_parameter_brace(rest)?;
    (close + 1 == rest.len()).then_some(&rest[..close])
}

mod whole_word_spans;

pub(in crate::executor) use whole_word_spans::{
    backtick_substitution_spans_whole_word, command_substitution_spans_whole_word,
    parameter_word_has_escaped_whitespace, whole_word_arithmetic_substitution_body,
};

mod substring_and_replace;

pub(in crate::executor) use substring_and_replace::{
    has_indirect_parameter_word_operator, is_parameter_error_name, is_unmarked_text,
    parameter_substring, parameter_substring_has_negative_result, parse_parameter_replacement,
    positional_parameter_substring_with_zero, split_parameter_separator,
};
