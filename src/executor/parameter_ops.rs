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

/// When `word` is exactly one `$((...))` arithmetic expansion, return its
/// body — the text between the opening `$((` and ITS closing `))`. GNU
/// parse.y:5516 read_token_word hands every `$((` to parse.y:4451
/// parse_comsub, which (parse.y:4462-4470) delegates to parse.y:3877
/// parse_matched_pair(P_ARITH): the span closes at the FIRST `))` that
/// returns the paren depth — seeded by the `$(` plus the second `(` — to
/// zero, with quotes and backslash escapes opaque to the count
/// (parse.y:3999-4000 LEX_PASSNEXT, parse.y:4041-4046 push_delimiter).
/// After the span the word walk continues (parse.y:5521 `goto
/// next_character`), so a later `$((`/`$param` in the same word is an
/// independent expansion event. The naive `strip_prefix("$((") +
/// strip_suffix("))")` admission — which pairs the FIRST `$((` with the
/// LAST `))` of the word — glues the in-between material into one merged
/// expression (rubash#376: `"$((1+1)):$((2+2))"` evaluated `1+1)):4`
/// instead of printing `2:4`). This is the whole-word admission for the
/// `$((...))` fast paths: `Some(body)` only when the first balanced
/// closer is the word's final characters, `None` when it closes early
/// (the caller falls through to the embedded walker, which already
/// anchors each `$((` independently).
pub(in crate::executor) fn whole_word_arithmetic_substitution_body(word: &str) -> Option<&str> {
    // GNU parse.y:4976: the `$((` verdict precedes the span capture — a
    // construct whose group closes before anything but `)` (e.g.
    // `$((echo hi) 2>&1)`) is a command substitution, not arithmetic, and
    // must decline here so the `$(`/embedded-walker fallbacks run it
    // (issue #512).
    // expw hotspot H2: the `$((` prefix is a precondition of the strip
    // below; testing it first keeps every non-arithmetic quoted word off
    // the verdict scanner entirely.
    let rest = word.strip_prefix("$((")?;
    if !crate::lexer::dollar_double_paren_is_arithmetic(word.get(1..)?) {
        return None;
    }
    let bytes = rest.as_bytes();
    // Same scan contract as the embedded walker's collector
    // (embedded_mutations.rs collect_dollar_paren_arithmetic_expansion):
    // depth starts at 2 — the `$(` plus the second `(`.
    let mut depth: usize = 2;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut index = 0usize;
    while index < bytes.len() {
        let ch = bytes[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if single {
            single = ch != b'\'';
            index += 1;
            continue;
        }
        if double {
            if ch == b'\\' {
                escaped = true;
            } else if ch == b'"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            b'\\' => escaped = true,
            b'\'' => single = true,
            b'"' => double = true,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    // `bytes[index - 1]` is the first `)` of the `))` pair;
                    // the closer must be the word's final two characters.
                    return (index + 1 == bytes.len()).then_some(&rest[..index - 1]);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Whether a parameter default/alternate word contains a backslash-escaped
/// IFS whitespace character. In an unquoted word such an escape keeps the
/// whitespace literal and suppresses field splitting (parse.y parameter
/// scanner), which the String-based operator path cannot express because it
/// unescapes the whitespace to a real separator before field splitting runs.
pub(in crate::executor) fn parameter_word_has_escaped_whitespace(word: &str) -> bool {
    word.as_bytes()
        .windows(2)
        .any(|pair| pair[0] == b'\\' && matches!(pair[1], b' ' | b'\t' | b'\n'))
}

pub(in crate::executor) fn command_substitution_spans_whole_word(word: &str) -> bool {
    let Some(rest) = word.strip_prefix("$(") else {
        return false;
    };

    let chars: Vec<(usize, char)> = rest.char_indices().collect();
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut index = 0usize;
    while index < chars.len() {
        let (offset, ch) = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
            continue;
        }
        // Inside double quotes, `$(...)` is a nested command substitution
        // (GNU parse.y `xparse_dolparen` / subst.c
        // `extract_command_substitution`): a `"` inside the nested `$(...)`
        // does NOT close the outer double quote.  Skip the nested `$(...)`
        // as a unit *before* the `"` toggle below so the outer `double`
        // state is preserved.
        if double
            && ch == '$'
            && chars.get(index + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(index + 2).is_none_or(|(_, next)| *next != '(')
        {
            if let Some(next_index) = skip_nested_dollar_paren_whole_word(&chars, index) {
                index = next_index;
                continue;
            }
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double => depth += 1,
            ')' if !single && !double => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return offset + ch.len_utf8() == rest.len();
                }
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// Skip a nested `$(...)` command substitution that appears inside double
/// quotes, returning the character index just past the matching `)`.
/// The nested `$(...)` has its own independent quote state so a `"` inside
/// it does not affect the caller's `double` flag.  Mirrors GNU
/// `xparse_dolparen` (parse.y) and `extract_command_substitution` (subst.c).
fn skip_nested_dollar_paren_whole_word(chars: &[(usize, char)], start: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut cursor = start + 2; // skip `$(``
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while cursor < chars.len() {
        let (_, ch) = chars[cursor];
        if escaped {
            escaped = false;
            cursor += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            cursor += 1;
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            cursor += 1;
            continue;
        }
        // Recursively skip nested `$(...)` inside double quotes.
        if double
            && ch == '$'
            && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(cursor + 2).is_none_or(|(_, next)| *next != '(')
        {
            if let Some(next_cursor) = skip_nested_dollar_paren_whole_word(chars, cursor) {
                cursor = next_cursor;
                continue;
            }
        }
        if ch == '"' && !single {
            double = !double;
            cursor += 1;
            continue;
        }
        if !single
            && !double
            && ch == '$'
            && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(cursor + 2).is_none_or(|(_, next)| *next != '(')
        {
            depth += 1;
            cursor += 2;
            continue;
        }
        if !single && !double && ch == '(' {
            depth += 1;
        }
        if !single && !double && ch == ')' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(cursor + 1);
            }
        }
        cursor += 1;
    }
    None
}

pub(in crate::executor) fn backtick_substitution_spans_whole_word(word: &str) -> bool {
    let Some(rest) = word.strip_prefix('`') else {
        return false;
    };

    let mut escaped = false;
    for (index, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '`' {
            return index + ch.len_utf8() == rest.len();
        }
    }
    false
}

pub(in crate::executor) fn is_parameter_error_name(name: &str) -> bool {
    is_shell_name(name)
        || name
            .strip_prefix('!')
            .is_some_and(|name| {
                // `!` + a legal indirect SOURCE: an identifier, a
                // positional index (`${!9:-d}` -> `${$9:-d}`), or a
                // VALID_INDIR_PARAM special (`${!#:-d}`, `${!?-d}`,
                // `${!@:-d}` — subst.c:122, :9920 want_indir). `$`/`-`
                // stay excluded: `${!$-d}` is a bad substitution in
                // GNU, not an indirection through `$$`.
                !name.is_empty()
                    && (is_shell_name(name)
                        || name.parse::<usize>().is_ok()
                        || matches!(name, "#" | "?" | "@" | "*"))
            })
        || matches!(name, "#" | "@" | "*" | "?" | "$" | "-" | "0")
        || name.parse::<usize>().is_ok()
        // Array references, including `arr[@]`/`arr[*]` (subst.c:9954-9957).
        // GNU arrayfunc.c:1297-1313 `tokenize_array_reference` requires
        // the base before `[` to pass `valid_identifier` — a base like
        // `foo/` is not an array name. `parse_array_subscript` alone does
        // not check the base, so it accepted `foo/[/]` (pattern-
        // substitution text: `${foo/[/]-}`) as an array reference and the
        // operator arms re-read it as an array element, evaluating the `/`
        // subscript arithmetically (rubash#3022). Require a legal
        // identifier base, allowing the `!`-indirect form GNU accepts
        // (`${!arr[0]-def}`), while `${#arr[0]-def}`, `${1[0]-def}` and
        // `${@[0]-def}` are all bad substitution in GNU.
        || parse_array_subscript(name).is_some_and(|(base, _)| {
            is_shell_name(base) || base.strip_prefix('!').is_some_and(is_shell_name)
        })
}

pub(in crate::executor) fn has_indirect_parameter_word_operator(name: &str) -> bool {
    let Some(indirect) = name.strip_prefix('!') else {
        return false;
    };
    // The operator must apply to the indirect NAME itself, at the top
    // level: an operator character nested inside a `${...}` (or a quote)
    // belongs to the nested word, not to this expansion — `${!x#*a=${-y}}`
    // is an indirect REMOVAL whose pattern merely contains `=` inside
    // the nested `${-y}` (rubash#3501). Likewise, once a pattern operator
    // (`#`/`%`/`/`/`^`/`,`/`~`) opens the pattern half, everything after
    // it is pattern text, never an operator word. Same top-level walk as
    // split_top_level_pattern_operator / split_once_outside_subscript_impl
    // (nested `${...}` + quotes); brackets are NOT tracked, matching the
    // previous scan's treatment of `${!a[i-1]}`.
    let bytes = indirect.as_bytes();
    // A leading `#`/`?`/`@`/`*` is the indirect SOURCE itself
    // (VALID_INDIR_PARAM, subst.c:122: `#` and `?` reach this caller
    // only outside posix mode — indirect_parameter_body), never a
    // pattern-open or operator character: `${!#:-d}` is indirection
    // through `$#` under `:-`, not `$!` minus a `:-d` prefix.
    let mut index = usize::from(matches!(bytes.first(), Some(b'#' | b'?' | b'@' | b'*')));
    let mut nested = 0usize;
    let mut quote: Option<u8> = None;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(active) = quote {
            if byte == active {
                quote = None;
            }
            index += 1;
            continue;
        }
        if byte == b'\\' {
            index += 2;
            continue;
        }
        if matches!(byte, b'\'' | b'"') {
            quote = Some(byte);
            index += 1;
            continue;
        }
        if byte == b'$' && bytes.get(index + 1) == Some(&b'{') {
            nested += 1;
            index += 2;
            continue;
        }
        if byte == b'}' && nested > 0 {
            nested -= 1;
            index += 1;
            continue;
        }
        if nested == 0 {
            // A `:`-led pair (`:-`, `:=`, `:?`, `:+`) or a bare
            // `-`/`=`/`?`/`+` at the top level, after a non-empty name.
            if index > 0
                && (matches!(
                    (byte, bytes.get(index + 1).copied()),
                    (b':', Some(b'-' | b'=' | b'?' | b'+'))
                ) || matches!(byte, b'-' | b'=' | b'?' | b'+'))
            {
                return true;
            }
            // A pattern operator opens the pattern half: nothing after
            // it can be an operator word on the indirect name.
            if matches!(byte, b'#' | b'%' | b'/' | b'^' | b',' | b'~') {
                return false;
            }
        }
        index += 1;
    }
    false
}

/// True when `value` is stored as its own characters: no control byte that
/// can be a data carrier and no byte that can lead a private-use marker
/// (U+E000..U+F8FF all start 0xEE or 0xEF). Such a value needs no marker
/// decoding, so its bytes are the shell's bytes. The fold has no early exit so
/// that it vectorizes: it must stay far cheaper than a character walk.
pub(in crate::executor) fn is_unmarked_text(value: &str) -> bool {
    value.as_bytes().chunks(128).all(|chunk| {
        chunk.iter().fold(true, |plain, &byte| {
            plain
                & (((byte >= 0x20) & (byte != 0x7f) & (byte != 0xee) & (byte != 0xef))
                    | (byte == b'\n')
                    | (byte == b'\t'))
        })
    })
}

/// The character range GNU's substring expansion selects from unmarked valid
/// UTF-8, walking only as far as the range reaches: from the front for a
/// non-negative offset or length, from the back for a negative one.
fn unmarked_substring(value: &str, offset: isize, length: Option<isize>) -> &str {
    // The byte position `count` characters after the front, if it has that many.
    fn forward(text: &str, count: usize, ascii: bool) -> Option<usize> {
        if ascii {
            return (count <= text.len()).then_some(count);
        }
        text.char_indices()
            .map(|(position, _)| position)
            .chain([text.len()])
            .nth(count)
    }
    // The byte position `count` characters before the end, likewise.
    fn backward(text: &str, count: usize, ascii: bool) -> Option<usize> {
        if count == 0 {
            Some(text.len())
        } else if ascii {
            text.len().checked_sub(count)
        } else {
            text.char_indices().rev().nth(count - 1).map(|(at, _)| at)
        }
    }
    // `is_ascii` reads the whole value, but a word at a time.
    let ascii = value.is_ascii();
    let start = if offset < 0 {
        backward(value, offset.unsigned_abs(), ascii)
    } else {
        forward(value, offset.unsigned_abs(), ascii)
    };
    let Some(start) = start else {
        return "";
    };
    let tail = &value[start..];
    match length {
        None => tail,
        Some(length) if length < 0 => {
            backward(tail, length.unsigned_abs(), ascii).map_or("", |end| &tail[..end])
        }
        Some(length) => &tail[..forward(tail, length.unsigned_abs(), ascii).unwrap_or(tail.len())],
    }
}

pub(in crate::executor) fn parameter_substring(
    value: &str,
    offset: isize,
    length: Option<isize>,
) -> String {
    // expw hotspot H5: printable ASCII (0x20..=0x7E) is one character
    // per byte in both branches below, carries no marker pair, and
    // bytes_to_shell_text maps it to itself (only the C0 carrier block
    // and non-ASCII are re-tagged). Slice directly: no locale
    // resolution, no byte-view copies.
    if value.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        let count = value.len();
        let Some(start) = parameter_substring_start(count, offset) else {
            return String::new();
        };
        let take = match length {
            Some(length) if length < 0 => count
                .saturating_sub(start)
                .saturating_sub(length.unsigned_abs()),
            Some(length) => usize::try_from(length).unwrap_or(usize::MAX),
            None => usize::MAX,
        };
        let end = start.saturating_add(take).min(count);
        return value[start..end.max(start)].to_string();
    }
    let multibyte = crate::locale::is_multi_byte();
    // Byte mode can cut a multibyte character, which needs the re-tagging
    // path below, so only ASCII is its own byte view there.
    if (multibyte || value.is_ascii()) && is_unmarked_text(value) {
        return unmarked_substring(value, offset, length).to_string();
    }
    if !multibyte {
        return parameter_substring_bytes(value, offset, length);
    }
    // GNU subst.c:9087-9092 parameter_brace_substring calls mb_substring()
    // in a multibyte locale (subst.c:9022): the offset/length are character
    // counts, and each step is one ADVANCE_CHAR (include/shmbutil.h:114),
    // which advances one byte for an invalid sequence. Raw bytes >= 0x80
    // travel as U+E000 marker pairs (substitution_metadata), so the walk must
    // run over the decoded byte view. Taking `value.chars()` would instead
    // cut a marker pair in half, leaking a carrier char: `${x:0:1}` on
    // x=$'\xff' printed ee 80 80 (U+E000) instead of ff (rubash#772).
    let raw = locale_byte_span(value);
    let boundaries = crate::locale::multibyte_char_offsets(&raw);
    let char_count = boundaries.len().saturating_sub(1);
    let Some(start) = parameter_substring_start(char_count, offset) else {
        return String::new();
    };
    let take = match length {
        Some(length) if length < 0 => {
            let remaining = char_count.saturating_sub(start);
            remaining.saturating_sub(length.unsigned_abs())
        }
        Some(length) => usize::try_from(length).unwrap_or(usize::MAX),
        None => usize::MAX,
    };
    let end = start.saturating_add(take).min(char_count);
    crate::executor::substitution_metadata::bytes_to_shell_text(
        &raw[boundaries[start]..boundaries[end]],
    )
}

/// Byte-indexed form of GNU subst.c substring expansion: with MB_CUR_MAX of 1
/// the offset and length are raw byte counts, so `${V:0:2}` takes two bytes
/// and can cut a multibyte sequence in half (intl4.sub under LC_CTYPE=C).
fn parameter_substring_bytes(value: &str, offset: isize, length: Option<isize>) -> String {
    let byte_count = locale_byte_span(value).len();
    let Some(start) = parameter_substring_start(byte_count, offset) else {
        return String::new();
    };
    let take = match length {
        Some(length) if length < 0 => {
            let remaining = byte_count.saturating_sub(start);
            remaining.saturating_sub(length.unsigned_abs())
        }
        Some(length) => usize::try_from(length).unwrap_or(usize::MAX),
        None => usize::MAX,
    };
    let raw = locale_byte_span(value);
    let end = byte_count.min(start.saturating_add(take));
    crate::executor::substitution_metadata::bytes_to_shell_text(&raw[start..end])
}

/// The byte view of a word: raw-byte marker pairs (substitution_metadata)
/// decode back to the bytes they carry, everything else keeps its UTF-8 bytes.
fn locale_byte_span(value: &str) -> Vec<u8> {
    let has_raw_marker =
        char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
            .is_some_and(|sentinel| value.contains(sentinel));
    // rubash#1635: decode under the same two-trigger condition as
    // parameter_char_length — a U+E400 literal-escape pair is one data
    // character, so substring offsets/lengths must walk the decoded
    // view for it too, not only for raw-byte pairs.
    let literal_escape = crate::executor::markers::LITERAL_CHAR_ESCAPE;
    if has_raw_marker || value.contains(literal_escape) {
        crate::executor::substitution_metadata::decode_raw_byte_markers(value.as_bytes())
    } else {
        value.as_bytes().to_vec()
    }
}

pub(in crate::executor) fn parameter_substring_start(
    char_count: usize,
    offset: isize,
) -> Option<usize> {
    if offset < 0 {
        char_count.checked_sub(offset.unsigned_abs())
    } else {
        usize::try_from(offset)
            .ok()
            .filter(|start| *start <= char_count)
    }
}

pub(in crate::executor) fn parameter_substring_has_negative_result(
    char_count: usize,
    offset: isize,
    length: isize,
) -> bool {
    if length >= 0 {
        return false;
    }
    let Some(start) = parameter_substring_start(char_count, offset) else {
        return false;
    };
    (char_count as i128) - (start as i128) + (length as i128) < 0
}

pub(in crate::executor) fn positional_parameter_substring(
    params: &[String],
    offset: isize,
    length: Option<isize>,
) -> Vec<String> {
    let start = if offset < 0 {
        params
            .len()
            .checked_sub(offset.unsigned_abs())
            .unwrap_or(params.len())
    } else {
        (offset as usize).saturating_sub(1)
    };
    let take = match length {
        Some(length) if length < 0 => params
            .len()
            .saturating_sub(start)
            .saturating_sub(length.unsigned_abs()),
        Some(length) => usize::try_from(length).unwrap_or(usize::MAX),
        None => usize::MAX,
    };

    params.iter().skip(start).take(take).cloned().collect()
}

/// GNU subst.c:3745 pos_params builds the virtual list [$0, $1..$n]
/// for EVERY `${@:...}`/`${*:...}` slice, not just offset 0:
/// parameter_brace_substring (subst.c:9050) slices that list with
/// 0-based positions, and verify_substring_values (subst.c:8395)
/// resolves a negative offset against nargs+1 — so `${@: -3:2}` with
/// two parameters yields $0 and $1, and a start resolved outside the
/// list is a silent empty result (rubash#1601). The plain helper's
/// convention (offset 1 = first element, negative counts from the
/// end) matches the virtual list exactly once $0 is prepended and a
/// non-negative offset is shifted by one.
pub(in crate::executor) fn positional_parameter_substring_with_zero(
    params: &[String],
    zero: &str,
    offset: isize,
    length: Option<isize>,
) -> Vec<String> {
    let mut with_zero = Vec::with_capacity(params.len() + 1);
    with_zero.push(zero.to_string());
    with_zero.extend(params.iter().cloned());
    let adjusted = if offset >= 0 {
        offset.saturating_add(1)
    } else {
        offset
    };
    positional_parameter_substring(&with_zero, adjusted, length)
}

/// GNU subst.c:9805-9880 (extract_variable_name -> op dispatch):
/// string_extract(SX_VARNAME) stops the parameter name at the first
/// operator character, and `/` is the substitution separator ONLY when it
/// is that terminating char. A `/` after another operator or inside a
/// quoted span is word text — `${v#"$x/"}` is prefix removal, not
/// `${v/pat/repl}`. The old split_once("/") claimed the quoted `/`, the
/// pattern `x` then carried a lone `"`, and the whole expansion died with
/// a phantom unclosed-quote diagnostic (rubash#282 residual).
pub(in crate::executor) fn parse_parameter_replacement(
    name: &str,
) -> Option<(&str, &str, &str, bool)> {
    let bytes = name.as_bytes();
    let mut head = super::expand_word::brace_name_head(bytes).len();
    if head == 0 {
        // The name begins with an operator char, so the extract stopped at
        // once. GNU then accepts the single-char special parameters:
        // `@` on its own (subst.c:9815-9821, it is also a transform op)
        // and `-`, `?`, `#` with any further name text up to the next
        // terminator (subst.c:9837-9862 VALID_SPECIAL_LENGTH_PARAM).
        head = match bytes.first() {
            Some(b'@') => 1,
            Some(b'-' | b'?' | b'#') => 1 + parameter_name_tail_len(&bytes[1..]),
            _ => 0,
        };
    }
    if bytes.get(head) != Some(&b'/') {
        return None;
    }
    let var_name = &name[..head];
    // subst.c:9387-9390 MATCH_GLOBREP: a second `/` selects global
    // replacement and is consumed before the pattern.
    let global = bytes.get(head + 1) == Some(&b'/');
    let rest = &name[head + if global { 2 } else { 1 }..];
    // subst.c:9408-9409: when the pattern itself starts with `/`, that
    // char is skipped before the separator scan (`${v///r/-}`,
    // `${v////-}`).
    if let Some(pattern_rest) = rest.strip_prefix('/') {
        return match split_parameter_separator(pattern_rest) {
            Some((inner, replacement)) => {
                Some((var_name, &rest[..inner.len() + 1], replacement, global))
            }
            None => Some((var_name, rest, "", global)),
        };
    }
    let (pattern, replacement) = split_parameter_separator(rest).unwrap_or((rest, ""));
    Some((var_name, pattern, replacement, global))
}

/// subst.c:9844-9860 string_extract(string, &t_index, "#%:-=?+/@}", 0):
/// after a single-char special parameter, the name continues up to the
/// next operator terminator with no escape or subscript handling.
fn parameter_name_tail_len(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take_while(|b| {
            !matches!(
                b,
                b'#' | b'%' | b':' | b'-' | b'=' | b'?' | b'+' | b'/' | b'@' | b'}'
            )
        })
        .count()
}

/// Port of GNU subst.c:2199 skip_to_delim (flags=0, as called from
/// parameter_brace_patsub at subst.c:9408): the pattern/replacement `/`
/// is only a delimiter at top level — backslash pairs, backquotes,
/// single/double quotes, `$(...)`, `${...}` and process substitutions are
/// skipped as units, so a `/` inside any of them stays word text.
pub(in crate::executor) fn split_parameter_separator(value: &str) -> Option<(&str, &str)> {
    let chars: Vec<(usize, char)> = value.char_indices().collect();
    let mut index = 0;
    while index < chars.len() {
        let (byte, ch) = chars[index];
        match ch {
            '/' => return Some((&value[..byte], &value[byte + '/'.len_utf8()..])),
            '\\' | crate::executor::markers::DATA_BACKSLASH => index += 2,
            '`' => index = skip_backquote_span(&chars, index),
            '\'' | crate::executor::markers::DATA_SQUOTE => {
                index = skip_literal_span(&chars, index, ch)
            }
            '"' | crate::executor::markers::DATA_DQUOTE => {
                index = skip_double_quoted_span(&chars, index, ch)
            }
            '$' if matches!(chars.get(index + 1).map(|c| c.1), Some('(' | '{')) => {
                let close = if chars[index + 1].1 == '(' { ')' } else { '}' };
                index = skip_matched_span(&chars, index + 1, close);
            }
            // `$'...'` / `$"..."`: GNU's reader (parse.y:5305+
            // read_token_word) has already turned the ANSI-C/locale-quoted
            // span into CTLESC-carried word text before subst.c:2199
            // skip_to_delim / subst.c:9408 ever scan for the `/`
            // separator, so a `/` inside the span is never a separator and
            // the span's quotes never open skip_single_quoted. Rubash
            // hands the RAW span through, so skip it as a unit here —
            // ANSI-C quoting processes backslash escapes (`$'\''` is one
            // quoted `'`), which is the escape-aware double-quote-style
            // scan, not the plain literal one (nquote2.sub
            // `t "${v/$'\''/x}"`: without this the span's second `'`
            // opened a phantom literal span that swallowed the separator
            // and the replacement never ran).
            '$' if matches!(chars.get(index + 1).map(|c| c.1), Some('\'')) => {
                index = skip_double_quoted_span(&chars, index + 1, '\'');
            }
            '$' if matches!(chars.get(index + 1).map(|c| c.1), Some('"')) => {
                index = skip_double_quoted_span(&chars, index + 1, '"');
            }
            '<' | '>' if chars.get(index + 1).map(|c| c.1) == Some('(') => {
                index = skip_matched_span(&chars, index + 1, ')')
            }
            _ => index += 1,
        }
    }
    None
}

/// Index just past a `` `...` `` span opened at `index` (chars index),
/// or chars.len() when unclosed.
fn skip_backquote_span(chars: &[(usize, char)], index: usize) -> usize {
    let mut i = index + 1;
    while i < chars.len() {
        match chars[i].1 {
            '`' => return i + 1,
            '\\' | crate::executor::markers::DATA_BACKSLASH => i += 2,
            _ => i += 1,
        }
    }
    i
}

/// Index just past a `q...q` span (single quote or its data marker)
/// opened at `index`.
fn skip_literal_span(chars: &[(usize, char)], index: usize, quote: char) -> usize {
    let mut i = index + 1;
    while i < chars.len() {
        if chars[i].1 == quote {
            return i + 1;
        }
        i += 1;
    }
    i
}

/// Index just past a double-quoted span opened at `index`; `\\X` pairs
/// inside are skipped (subst.c skip_double_quoted).
fn skip_double_quoted_span(chars: &[(usize, char)], index: usize, quote: char) -> usize {
    let mut i = index + 1;
    while i < chars.len() {
        match chars[i].1 {
            c if c == quote => return i + 1,
            '\\' | crate::executor::markers::DATA_BACKSLASH => i += 2,
            _ => i += 1,
        }
    }
    i
}

/// Index just past the `close` matching `chars[index]` (an open char),
/// nesting counted and quotes/escapes/backquotes/`$(`${}` skipped as
/// units — subst.c:2086 skip_matched_pair flags=0.
fn skip_matched_span(chars: &[(usize, char)], index: usize, close: char) -> usize {
    let open = chars[index].1;
    let mut i = index + 1;
    let mut depth = 1usize;
    while i < chars.len() {
        let ch = chars[i].1;
        if ch == close {
            depth -= 1;
            i += 1;
            if depth == 0 {
                return i;
            }
        } else if ch == open {
            depth += 1;
            i += 1;
        } else {
            match ch {
                '\\' | crate::executor::markers::DATA_BACKSLASH => i += 2,
                '`' => i = skip_backquote_span(chars, i),
                '\'' | crate::executor::markers::DATA_SQUOTE => i = skip_literal_span(chars, i, ch),
                '"' | crate::executor::markers::DATA_DQUOTE => {
                    i = skip_double_quoted_span(chars, i, ch)
                }
                '$' if matches!(chars.get(i + 1).map(|c| c.1), Some('(' | '{')) => {
                    let inner = if chars[i + 1].1 == '(' { ')' } else { '}' };
                    i = skip_matched_span(chars, i + 1, inner);
                }
                // `$'...'` / `$"..."` — same parse.y:5305+ pre-decoding
                // argument as split_parameter_separator: the span's quotes
                // must not open skip_literal_span here (the closing `}`
                // of the enclosing `${...}` inside such a span would be
                // mis-located otherwise).
                '$' if matches!(chars.get(i + 1).map(|c| c.1), Some('\'')) => {
                    i = skip_double_quoted_span(chars, i + 1, '\'');
                }
                '$' if matches!(chars.get(i + 1).map(|c| c.1), Some('"')) => {
                    i = skip_double_quoted_span(chars, i + 1, '"');
                }
                _ => i += 1,
            }
        }
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_word_arithmetic_body_admits_single_substitution() {
        // parse.y:3877 parse_matched_pair: closer is the first `))` that
        // zeroes the depth seeded by `$(` + the second `(`.
        assert_eq!(
            whole_word_arithmetic_substitution_body("$((1+1))"),
            Some("1+1")
        );
        assert_eq!(
            whole_word_arithmetic_substitution_body("$(( (1+2) ))"),
            Some(" (1+2) ")
        );
        assert_eq!(whole_word_arithmetic_substitution_body("1+1))"), None);
        assert_eq!(whole_word_arithmetic_substitution_body("$((1+1"), None);
    }

    #[test]
    fn whole_word_arithmetic_body_rejects_early_closing_rubash376() {
        // rubash#376: the first `$((` closes at its own `))`; the trailing
        // material (separator + later `$((`/literal) is ordinary word text,
        // never part of the expression.
        assert_eq!(
            whole_word_arithmetic_substitution_body("$((1+1)):$((2+2))"),
            None
        );
        assert_eq!(
            whole_word_arithmetic_substitution_body("$((1+1)) $((2+2))"),
            None
        );
        assert_eq!(whole_word_arithmetic_substitution_body("$((1+1))x"), None);
        assert_eq!(
            whole_word_arithmetic_substitution_body("$((v)):$PATH"),
            None
        );
        // Balanced `))` INSIDE the body keeps the span open (depth counting).
        assert_eq!(
            whole_word_arithmetic_substitution_body("$(( (1+2) )):$((3+4))"),
            None
        );
    }

    #[test]
    fn whole_word_arithmetic_body_quotes_and_escapes_are_opaque() {
        // parse.y:3999-4000 LEX_PASSNEXT, parse.y:4041-4046 push_delimiter:
        // quotes and backslash escapes keep their `)`s out of the count.
        assert_eq!(
            whole_word_arithmetic_substitution_body(r#"$((1")"+1))"#),
            Some(r#"1")"+1"#)
        );
        assert_eq!(
            whole_word_arithmetic_substitution_body(r"$((1\)+1))"),
            Some(r"1\)+1")
        );
        // A quoted `))` does not close; the real closer at the end does.
        assert_eq!(
            whole_word_arithmetic_substitution_body(r#"$(( '))' + 1 ))"#),
            Some(r#" '))' + 1 "#)
        );
    }

    #[test]
    fn matching_parameter_brace_skips_escaped_closing_brace() {
        let input = "foo:-string \\\\\\}}";

        assert_eq!(matching_parameter_brace(input), Some(input.len() - 1));
        assert!(braced_parameter_spans_whole_word("${foo:-string \\\\\\}}"));
    }

    #[test]
    fn matching_parameter_brace_closes_after_even_backslashes() {
        let input = "foo:-string \\\\}}";

        assert_eq!(matching_parameter_brace(input), Some(input.len() - 2));
    }

    #[test]
    fn matching_parameter_brace_closes_at_first_brace_in_bracket_pattern() {
        // GNU parse.y P_FIRSTCLOSE: the first unquoted '}' closes, even
        // inside a bracket pattern.  The remaining `]}` is literal text.
        assert_eq!(matching_parameter_brace("o%[}]}"), Some(3));
    }

    #[test]
    fn matching_parameter_brace_accepts_nested_array_subscript() {
        assert_eq!(matching_parameter_brace("A[${i}]}"), Some(7));
    }

    #[test]
    fn matching_parameter_brace_skips_quoted_brace_in_patsub_replacement() {
        let single_quoted = "y//a/'${B}'}";
        assert_eq!(
            matching_parameter_brace_in_context(single_quoted, true, false),
            Some(single_quoted.len() - 1)
        );
        assert_eq!(
            matching_parameter_brace_in_context(single_quoted, false, false),
            Some(single_quoted.len() - 1)
        );
        let sq_brace = "y//a/'}'}";
        assert_eq!(
            matching_parameter_brace_in_context(sq_brace, true, false),
            Some(sq_brace.len() - 1)
        );
        let dq_brace = r#"y//a/"}"}"#;
        assert_eq!(
            matching_parameter_brace_in_context(dq_brace, true, false),
            Some(dq_brace.len() - 1)
        );
    }

    #[test]
    fn matching_parameter_brace_plain_body_fast_arm_matches_scanner() {
        // The inert-prefix fast arm returns the first `}`; every one of
        // these has no byte that GNU's extract_dollar_brace_string
        // (subst.c:1825) reacts to before the closer, so the first `}` is
        // the terminator under all quote/POSIX settings.
        assert_eq!(matching_parameter_brace("s}"), Some(1));
        assert_eq!(matching_parameter_brace("s:5:10}"), Some(6));
        assert_eq!(matching_parameter_brace("s//a/X}"), Some(6));
        assert_eq!(matching_parameter_brace("s#abc}"), Some(5));
        assert_eq!(matching_parameter_brace("s%%x*z}"), Some(6));
        assert_eq!(matching_parameter_brace("#s}"), Some(2));
        assert_eq!(matching_parameter_brace("s^^}"), Some(3));
        assert_eq!(matching_parameter_brace("u:-dflt}"), Some(7));
        assert_eq!(matching_parameter_brace("s: -5}"), Some(5));
        // A `}` that a special byte could hide/nest stays on the slow arm.
        assert_eq!(matching_parameter_brace("s:-'a'}"), Some(6));
        assert_eq!(matching_parameter_brace("s:-${x}}"), Some(7));
        // An escaped `}` is not a terminator (slow arm keeps the escape).
        assert_eq!(matching_parameter_brace(r"s:-a\}"), None);
    }

    #[test]
    fn encoded_backslash_does_not_split_escaped_slash_pattern() {
        assert_eq!(
            parse_parameter_replacement(&format!(
                "{}{}{}",
                "v/b",
                crate::executor::markers::DATA_BACKSLASH_STR,
                "//x"
            )),
            Some((
                "v",
                format!("{}{}/", "b", crate::executor::markers::DATA_BACKSLASH_STR).as_str(),
                "x",
                false
            ))
        );
    }

    #[test]
    fn global_replacement_accepts_slash_at_pattern_start() {
        assert_eq!(
            parse_parameter_replacement("v////-"),
            Some(("v", "/", "-", true))
        );
        assert_eq!(
            parse_parameter_replacement("v///r/-"),
            Some(("v", "/r", "-", true))
        );
    }

    #[test]
    fn slash_after_another_operator_is_not_substitution() {
        // subst.c:9805-9880: `/` is the substitution separator only when it
        // terminates the name extract; `${v#"$x/"}` is prefix removal.
        assert_eq!(parse_parameter_replacement("y#\"$Z/\""), None);
        assert_eq!(parse_parameter_replacement("v%a/b"), None);
        assert_eq!(parse_parameter_replacement("v:1:2"), None);
        assert_eq!(parse_parameter_replacement("v=x/y"), None);
    }

    #[test]
    fn separator_skips_quoted_and_nested_slashes() {
        // subst.c:2199 skip_to_delim + subst.c:9408: quotes, backquotes,
        // $(...)/${...} and process substitutions are skipped as units.
        assert_eq!(
            parse_parameter_replacement("v/a'/'c/X"),
            Some(("v", "a'/'c", "X", false))
        );
        assert_eq!(
            parse_parameter_replacement("v/a\"/\"b/Z"),
            Some(("v", "a\"/\"b", "Z", false))
        );
        assert_eq!(
            parse_parameter_replacement("w/$(x/y)/r"),
            Some(("w", "$(x/y)", "r", false))
        );
        assert_eq!(
            parse_parameter_replacement("w/`x/y`/r"),
            Some(("w", "`x/y`", "r", false))
        );
        assert_eq!(
            parse_parameter_replacement("w/${n/y}/r"),
            Some(("w", "${n/y}", "r", false))
        );
    }

    #[test]
    fn single_char_special_parameter_names() {
        // subst.c:9815-9821 / 9837-9862: `@` alone, and `-`/`?`/`#` plus
        // name text up to the next terminator, are valid patsub names.
        assert_eq!(
            parse_parameter_replacement("@/a/b"),
            Some(("@", "a", "b", false))
        );
        assert_eq!(
            parse_parameter_replacement("#/x/y"),
            Some(("#", "x", "y", false))
        );
        assert_eq!(
            parse_parameter_replacement("?/x/y"),
            Some(("?", "x", "y", false))
        );
        assert_eq!(
            parse_parameter_replacement("-/x/y"),
            Some(("-", "x", "y", false))
        );
        assert_eq!(
            parse_parameter_replacement("1/a/b"),
            Some(("1", "a", "b", false))
        );
    }

    #[test]
    fn substring_byte_mode_indexes_in_bytes() {
        assert_eq!(parameter_substring_bytes("abcdef", 1, Some(3)), "bcd");
        assert_eq!(parameter_substring_bytes("abcdef", -2, None), "ef");
        assert_eq!(parameter_substring_bytes("abcdef", 0, Some(-2)), "abcd");
        assert_eq!(parameter_substring_bytes("abcdef", 6, None), "");
        assert_eq!(parameter_substring_bytes("abcdef", 9, None), "");
    }

    #[test]
    fn substring_byte_mode_cuts_mid_sequence() {
        // A 3-byte character sequence: cutting two bytes must land mid-way
        // through the first character rather than back off to a boundary.
        let value = "ಇಳಿಕೆ";
        let byte_total = value.len();
        let cut = parameter_substring_bytes(value, 0, Some(2));
        assert_eq!(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&cut),
            value.as_bytes()[..2].to_vec(),
        );
        let whole = parameter_substring_bytes(value, 0, Some(byte_total as isize));
        assert_eq!(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&whole),
            value.as_bytes().to_vec(),
        );
        let past_end = parameter_substring_bytes(value, 1, Some(byte_total as isize));
        assert_eq!(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&past_end),
            value.as_bytes()[1..].to_vec(),
        );
    }
}
