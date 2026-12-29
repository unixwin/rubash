use super::super::super::*;

pub(in crate::executor) fn raw_word_is_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    // Fast reject (rubash#437): the answer can only be true when the word
    // contains a quote byte or a `$`/backtick that could introduce a quoted
    // span. Loop bodies are dominated by plain `$i`/`$((...))`/`[` words
    // that hold none of those bytes, so a byte scan avoids collecting the
    // whole word into a `Vec<char>` on every expansion. Multi-byte UTF-8
    // bytes are all >= 0x80 and never equal an ASCII delimiter, so this is
    // exact for any input.
    // expw hotspot H6: the walk below ignores every char before the first
    // byte it reacts to (`'` `"` `$` backtick `\\`), so when that first
    // byte is a quote the walk's first decision is `true` — answer it
    // without collecting the word. Exact: all five are ASCII.
    match raw
        .bytes()
        .find(|b| matches!(b, b'\'' | b'"' | b'$' | b'`' | b'\\'))
    {
        None => return false,
        Some(b'\'' | b'"') => return true,
        Some(_) => {}
    }
    if !raw.bytes().any(|b| matches!(b, b'\'' | b'"' | b'$' | b'`')) {
        return false;
    }
    let chars = raw.chars().collect::<Vec<_>>();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\'' | '"' => return true,
            // A `$'...'` span is a QUOTED SEGMENT, not outer quoting of the
            // whole word: GNU sets W_QUOTED per quoted segment, and the
            // decoded bytes leave the lexer already data-protected (E010/
            // E011 quote carriers, ANSI_C_IFS_GUARD blanks, CTLESC'd glob
            // metachars — the add_quoted_string model of parse.y:5560-5575),
            // so the REST of the word keeps its unquoted split/glob
            // semantics (`$c$'\n'g` field-splits $c's result at IFS
            // whitespace, rubash#379). Skip the span like ${...}/$(...) —
            // only quotes OUTSIDE any span quote the word.
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index = skip_raw_ansi_c_span(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'"') => {
                return true;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                // Quotes inside a braced parameter expansion (e.g. the
                // double quote in a default/alternate word) are word syntax,
                // not outer quoting: bash only treats the whole word as quoted
                // when the braced expansion itself is quoted. Skip the braced
                // body so an unquoted word still word-splits its result.
                index = skip_raw_braced_parameter(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
                continue;
            }
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    false
}

pub(in super::super::super) fn raw_has_quoted_empty_suffix(raw: &str) -> bool {
    raw.ends_with("''") || raw.ends_with("\"\"")
}

/// GNU expand_word_internal's `quoted_state != UNQUOTED` at the word's top
/// level: any `'...'`/`"..."` span, a `$'...'`/`$"..."` construct, or a
/// backslash escape makes the word PARTIALLY_QUOTED — which keeps one
/// empty field when the whole expansion is null (subst.c:12026-12048).
/// Quoting bytes inside `${...}`/`$(...)`/`` `...` `` belong to the inner
/// construct and do not count (`${v=''}` is an UNQUOTED word).
pub(in super::super::super) fn raw_word_is_partially_quoted(raw: Option<&str>) -> bool {
    let Some(raw) = raw else {
        return false;
    };
    // expw hotspot H6: same first-reactive-byte shortcut as
    // raw_word_is_quoted — a leading quote or backslash is the walk's
    // first verdict (`true`).
    match raw
        .bytes()
        .find(|b| matches!(b, b'\'' | b'"' | b'\\' | b'$' | b'`'))
    {
        None => return false,
        Some(b'\'' | b'"' | b'\\') => return true,
        Some(_) => {}
    }
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\'' | '"' | '\\' => return true,
            '$' if chars.get(index + 1) == Some(&'\'') => return true,
            '$' if chars.get(index + 1) == Some(&'"') => return true,
            '$' if chars.get(index + 1) == Some(&'{') => {
                index = skip_raw_braced_parameter(&chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
                continue;
            }
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// rubash#4755 rule (b): the mid-word backslash fallback for command
/// words. The #2919 lexer rule turns an unquoted `\` before a
/// path-segment byte (ASCII letter, digit, `.`, `_`) into a literal
/// DATA_BACKSLASH carrier, so the materialized command word keeps the
/// backslash (`b\uiltin`, `ec\ho`, `l\s`) and the literal lookup —
/// function, then builtin, then path/PATH — misses even though GNU
/// bash 5.3.20 dequotes the word before lookup and hits.
///
/// The fallback boundary is existence, not spelling (verdict
/// probe-4755-midword-verdict-2026-12-18): the literal form is looked
/// up first, in full, and only when it resolves NOWHERE does the GNU
/// dequoted form get its one lookup (by re-dispatching with the
/// dequoted word, which then takes the normal function -> builtin ->
/// PATH order). Every shape that runs today therefore keeps running:
/// a real `foo\bar` path, a `C:\...` program, a UNC share — and the
/// irreducible collision pair (`ec\ho` the path vs `ec\ho` the escaped
/// `echo`) is settled for the literal form whenever the path exists.
/// That literal-wins rule for the both-forms-resolve case is hereby
/// registered as a #2919 contract clause: it is an intentional,
/// owner-ruled deviation from GNU, not an accident. When NEITHER form
/// resolves, dispatch still runs with the dequoted word, so the 127
/// diagnostic names the dequoted (GNU) spelling. Quoted forms carry no
/// DATA_BACKSLASH carrier — the trigger below re-derives carrier
/// presence from the word's raw text with full quote tracking, so
/// `'b\uiltin'` and `"ec\ho"` never trigger. Argument words are never
/// rewritten: only the command word (and the word behind a
/// `command`/`builtin` prefix) passes through here.
fn is_data_backslash_segment_byte(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '.' || ch == '_'
}

/// Whether `raw` (a command word's raw text) carries at least one
/// unquoted DATA_BACKSLASH carrier: a `\` outside every quote span,
/// followed by a path-segment byte. Backslashes before shell-meaningful
/// bytes are GNU escapes, not carriers, and are skipped as pairs;
/// backslashes inside single or double quotes are literal data.
pub(in crate::executor) fn raw_has_unquoted_data_backslash(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut in_single = false;
    let mut in_double = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'(') {
            index = skip_raw_command_substitution(&chars, index + 2);
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'{') {
            index = skip_raw_braced_parameter(&chars, index + 2);
            continue;
        }
        if ch == '`' {
            index = skip_raw_backtick(&chars, index + 1);
            continue;
        }
        if ch == '\\' {
            let next = chars.get(index + 1).copied();
            if in_double {
                // Inside double quotes only `$`/`` ` ``/`"`/`\` followers
                // make the backslash an escape; any other follower is
                // literal data — never a carrier.
                index += if matches!(next, Some('$' | '`' | '"' | '\\')) {
                    2
                } else {
                    1
                };
                continue;
            }
            match next {
                Some(next) if is_data_backslash_segment_byte(next) => return true,
                Some(_) => {
                    index += 2;
                    continue;
                }
                None => {
                    index += 1;
                    continue;
                }
            }
        }
        match ch {
            '\'' if !in_double => in_single = true,
            '"' if !in_single => in_double = !in_double,
            _ => {}
        }
        index += 1;
    }
    false
}

/// The GNU dequoted form of a materialized command word: every `\`
/// that stood before a path-segment byte (a DATA_BACKSLASH carrier,
/// materialized back to `\` by expand_command_words) is dropped, the
/// byte it quoted stays. Other backslashes are untouched.
pub(in crate::executor) fn dequote_data_backslashes(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && chars
                .peek()
                .is_some_and(|&next| is_data_backslash_segment_byte(next))
        {
            continue;
        }
        out.push(ch);
    }
    out
}

fn midword_backslash_fallback_with(
    word: &str,
    raw: Option<&str>,
    literal_resolves: impl Fn(&str) -> bool,
) -> Option<String> {
    if !word.contains('\\') {
        return None;
    }
    // The trigger is the DATA_BACKSLASH carrier. The expanded word has
    // already materialized carriers back to `\`, so carrier presence
    // is re-derived from the raw word text. A recorded raw is always
    // the word's own source text (verified at every call site,
    // rubash#5175): when it carries no unquoted carrier, any backslash
    // in the expanded word arrived as expansion DATA (a variable's
    // value, a quoted string) and is literal — GNU never re-scans
    // expansion results for escapes, so the fallback must not fire.
    // GNU builtins/builtin.def:69 builtin_builtin looks up the expanded
    // name directly. builtins/command.def:126 command_builtin inhibits
    // re-expansion. Missing metadata (including field splitting) gives us
    // no evidence of a lexical escape. Never parse argv as shell source.
    let source = raw?;
    if !raw_has_unquoted_data_backslash(source) {
        return None;
    }
    let dequoted = if raw.is_some_and(|r| r.contains('\'') || r.contains('"')) {
        dequote_data_backslashes_with_raw(word, source)
    } else {
        dequote_data_backslashes(word)
    };
    if dequoted == word {
        return None;
    }
    // Literal first, in full (#2919 contract, see the header comment):
    // any literal resolution — including a real path — wins outright
    // and the word is dispatched unchanged.
    if literal_resolves(word) {
        return None;
    }
    Some(dequoted)
}

/// Rule (b) for a plain command word: the literal lookup is the full
/// function -> builtin -> path/PATH chain.
pub(in crate::executor) fn midword_backslash_fallback_word(
    executor: &Executor,
    word: &str,
    raw: Option<&str>,
) -> Option<String> {
    midword_backslash_fallback_with(word, raw, |name| {
        executor.function_name_for_command_word(name).is_some()
            || crate::executor::builtin_names::is_shell_builtin_name(name)
            || crate::executor::path::find_user_command(name, &executor.shell_state.env_vars)
                .is_some()
    })
}

/// Rule (b) behind `command`: functions are suppressed there, so the
/// literal lookup is builtin -> path/PATH only.
pub(in crate::executor) fn midword_backslash_fallback_no_function_word(
    executor: &Executor,
    word: &str,
    raw: Option<&str>,
) -> Option<String> {
    midword_backslash_fallback_with(word, raw, |name| {
        crate::executor::builtin_names::is_shell_builtin_name(name)
            || crate::executor::path::find_user_command(name, &executor.shell_state.env_vars)
                .is_some()
    })
}

/// Rule (b) behind `builtin`: only a builtin-table resolution counts
/// as a literal hit there.
pub(in crate::executor) fn midword_backslash_fallback_builtin_word(
    _executor: &Executor,
    word: &str,
    raw: Option<&str>,
) -> Option<String> {
    midword_backslash_fallback_with(word, raw, |name| {
        crate::executor::builtin_names::is_shell_builtin_name(name)
    })
}

/// Like `dequote_data_backslashes`, but uses `raw` quote spans so only
/// unquoted `\` before a path-segment byte is dropped while quoted `\`
/// (e.g. `e\c'\ho'` -> `ec\ho`) is preserved literally (Refs #5211).
fn dequote_data_backslashes_with_raw(word: &str, raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut keep_flags: Vec<bool> = Vec::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else if ch == '\\' {
                keep_flags.push(true);
            }
            index += 1;
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'(') {
            index = skip_raw_command_substitution(&chars, index + 2);
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'{') {
            index = skip_raw_braced_parameter(&chars, index + 2);
            continue;
        }
        if ch == '`' {
            index = skip_raw_backtick(&chars, index + 1);
            continue;
        }
        if ch == '\\' {
            let next = chars.get(index + 1).copied();
            if in_double {
                if matches!(next, Some('$' | '`' | '"' | '\\')) {
                    if next == Some('\\') {
                        keep_flags.push(true);
                    }
                    index += 2;
                } else {
                    keep_flags.push(true);
                    index += 1;
                }
                continue;
            }
            match next {
                Some(next) if is_data_backslash_segment_byte(next) => {
                    keep_flags.push(false);
                    index += 2;
                }
                Some('\\') => {
                    keep_flags.push(true);
                    index += 2;
                }
                Some(_) => {
                    index += 2;
                }
                None => {
                    keep_flags.push(true);
                    index += 1;
                }
            }
            continue;
        }
        match ch {
            '\'' if !in_double => in_single = true,
            '"' if !in_single => in_double = !in_double,
            _ => {}
        }
        index += 1;
    }

    let mut out = String::with_capacity(word.len());
    let mut flag_iter = keep_flags.into_iter();
    let mut wchars = word.chars().peekable();
    while let Some(ch) = wchars.next() {
        if ch == '\\' {
            let keep = flag_iter.next().unwrap_or(true);
            if !keep
                && wchars
                    .peek()
                    .is_some_and(|&next| is_data_backslash_segment_byte(next))
            {
                continue;
            }
        }
        out.push(ch);
    }
    out
}
