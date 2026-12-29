use super::*;

/// GNU subst.c parameter_brace_expand: `${#` followed by one of the operator
/// characters `-`, `+`, `=`, `?` and a word makes `#` the special parameter
/// (positional parameter count) with that operator, not a length prefix.
/// `${#-}` / `${#?}` (operator char alone before `}`) remain length of the
/// special parameter. A `:`-led operator (`:-`, `:+`, `:=`, `:?`) makes `#`
/// the parameter even with an empty word — `${#:-}` is `$#` under `:-`
/// (more-exp `recho ${#:-}` -> `0`), while a bare `${#:}` is still a bad
/// substitution. Returns true when the `#` length-prefix route should be
/// skipped so the operator splits downstream handle the form.
pub(super) fn hash_is_special_param_with_operator(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('#') else {
        return false;
    };
    if let Some(colon_op) = rest.strip_prefix(':') {
        return colon_op
            .chars()
            .next()
            .is_some_and(|op| matches!(op, '-' | '+' | '=' | '?'));
    }
    let Some(op) = rest.chars().next() else {
        return false;
    };
    matches!(op, '-' | '+' | '=' | '?') && rest.len() > op.len_utf8()
}

/// Walk the text before a `${...}` body and report (a) whether the body
/// sits inside double quotes and (b) whether it sits inside a command
/// substitution span. `quoted_word` marks words whose whole text is a
/// double-quoted region (the executor's `\x1d` marker). A `$(...)` span
/// starts a fresh quoting context: quoting inside it does not affect the
/// enclosing region, and it does not inherit the enclosing word's quotes
/// (`"x $(printf '%s ' ${v=a\ b})"` expands the body unquoted).
pub(super) fn scan_word_prefix_quote_state(prefix: &str, quoted_word: bool) -> (bool, bool) {
    // Ordered heredoc expansion asks about a single site at a time.
    WordPrefixScanner::new(quoted_word).scan(prefix)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrefixQuote {
    Plain,
    Single,
    Double,
    Backtick,
}

/// Scan successively longer prefixes of one word. The cursor belongs to
/// this walk only. The current quote lives inline, so only nested child
/// substitutions require stack storage.
pub(super) struct WordPrefixScanner {
    next: usize,
    quote: PrefixQuote,
    parents: Vec<PrefixQuote>,
}

impl WordPrefixScanner {
    pub(super) fn new(quoted_word: bool) -> Self {
        Self {
            next: 0,
            quote: if quoted_word {
                PrefixQuote::Double
            } else {
                PrefixQuote::Plain
            },
            parents: Vec::new(),
        }
    }

    pub(super) fn scan(&mut self, prefix: &str) -> (bool, bool) {
        use PrefixQuote::*;
        let bytes = prefix.as_bytes();
        let mut i = self.next;
        debug_assert!(i <= bytes.len());
        // Only ASCII bytes are syntax. After an escaped multibyte scalar
        // all remaining continuation bytes are inert. A trailing escape or
        // possible opener waits for the next prefix to supply its operand.
        while i < bytes.len() {
            match (self.quote, bytes[i]) {
                // #3045: consume the closing quote exactly once so a
                // following ')' can restore the enclosing frame.
                (Double, b'"') | (Single, b'\'') | (Backtick, b'`') => self.quote = Plain,
                // The old-style substitution scan stops at the next raw
                // backtick. Remember the open span across fragment sites.
                (Single | Backtick, _) => {}
                (Plain, b'\'') => self.quote = Single,
                (Plain, b'`') => self.quote = Backtick,
                (Plain, b'"') => self.quote = Double,
                (_, b'\\') => {
                    if i + 1 == bytes.len() {
                        break;
                    }
                    i += 1;
                }
                // GNU subst.c:6362 process_substitute (#3045): <( and >(
                // start child contexts only unquoted. $( also does in "".
                (_, b'$') | (Plain, b'<' | b'>') => match bytes.get(i + 1) {
                    Some(b'(') => {
                        self.parents.push(self.quote);
                        self.quote = Plain;
                        i += 1;
                    }
                    None => break,
                    _ => {}
                },
                (Plain, b')') => {
                    if let Some(parent) = self.parents.pop() {
                        self.quote = parent;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        self.next = i;
        (self.quote == Double, !self.parents.is_empty())
    }
}

/// End index (exclusive) of the substitution unit starting at
/// chars[start] == '$' with '(' or '{' at start + 1, or None when the
/// unit is unterminated — the caller then falls back to per-character
/// handling, preserving the historical behavior for broken input.
fn substitution_unit_end(chars: &[char], start: usize, posix: bool) -> Option<usize> {
    if chars.get(start + 1) == Some(&'(') {
        crate::lexer::skip_parenthesized_unit_corrected(chars, start + 1)
    } else {
        let context = crate::lexer::dolbrace::BraceContext {
            outer_double_quote: true,
            posix,
            replacement_context: false,
            initial_state: crate::lexer::dolbrace::DolbraceState::Param,
        };
        crate::lexer::dolbrace::scan_braced_parameter_body_chars(&chars[start..], context)
            .map(|scan| start + 2 + scan.end)
            .filter(|end| *end <= chars.len())
    }
}

/// End index (exclusive) of the backtick unit starting at chars[start]:
/// a backslash escapes the next character (including the closing
/// backtick); an unterminated unit runs to the end of the word.
fn backtick_unit_end(chars: &[char], start: usize) -> usize {
    let mut index = start + 1;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '`' => return index + 1,
            _ => index += 1,
        }
    }
    chars.len()
}

#[path = "quote_decode.rs"]
mod quote_decode;
pub(in crate::executor) use quote_decode::decode_double_quotes_in_quoted_parameter_word;

pub(super) fn unescape_double_quoted_backslashes(value: &str) -> String {
    let mut output = String::new();
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        // The escaped-backslash marker (\x14) from decode_double_quotes...
        // resolves to a literal backslash here. The mut path already did
        // this via restore_protected_replacement_quotes; the non-mut path
        // reaches this function with \x14 still intact.
        if ch == crate::executor::markers::DATA_BACKSLASH {
            output.push('\\');
            continue;
        }
        if ch == '\\' {
            if let Some(next) = chars.peek().copied() {
                // `}` joins the escapable set because a double-quoted
                // ${...} alternate already lost one escaping level while
                // the body was extracted (subst.c): GNU gives `}z` for
                // `"${IFS+\}z}"` (posixexp2 cases 9/14/15).
                // `\\` is no longer in the set: decode_double_quotes...
                // already converted `\\` to \x14, so a bare `\\` reaching
                // here is two literal backslashes (from \x\x or expansion
                // data) and must NOT be collapsed to `\`.
                if matches!(next, '$' | '`' | '"' | '}' | '\n') {
                    chars.next();
                    if next != '\n' {
                        output.push(next);
                    }
                    continue;
                }
            }
        }
        output.push(ch);
    }
    output
}

// Post-expansion backslash handling for a ${op word} alternate. Quote
// removal already ran on the raw alternate (decode_double_quotes...); the
// expansion result itself is data and only needs its remaining escapes
// resolved (GNU subst.c never quote-removes expansion results).

/// Restore the backslash carriers a deferred-restore operator walk left
/// in its result, after the post-expansion unescape pass has run over it
/// (rubash#3088): expansion-result backslashes (U+E30D) and literal
/// DATA_BACKSLASH carriers both become real `\` — the unescape pass has
/// already skipped the former (they rode as the marker, not as `\`) and
/// converted the latter itself in the double-quote case, so this is a
/// no-op safety net there and the real restore in the heredoc case.
/// Dequote a QUOTED_NULL_MARKER riding inside a STORED parameter value.
/// GNU treats a CTLNUL in bound variable data as field-internal data, not
/// an empty-field anchor: `=`/`:=` results pass through
/// `quote_escapes`/`quote_string` (subst.c:8172) and `W_HASQUOTEDNULL` is
/// forgotten whenever the word is not exactly one CTLNUL
/// (subst.c:8174-8179); `-`/`:-`/plain `$name` reads return the stored
/// text verbatim (subst.c:8090 `w->word = temp`, subst.c:12026+ the
/// ordinary expand_string_internal path), where remove_quoted_nulls
/// strips CTLNUL and the empty field drops. Only a marker freshly emitted
/// by the CURRENT word's own RHS expansion carries anchoring provenance —
/// this helper must never run on RHS expansion results.
#[inline]
pub(super) fn ascii_shell_identifier_prefix_len(name: &str) -> Option<usize> {
    let bytes = name.as_bytes();
    let first = *bytes.first()?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut i = 1usize;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    Some(i)
}

pub(in crate::executor) fn dequote_stored_parameter_value(value: String) -> String {
    if !crate::executor::markers::contains_bare_sentinel(
        &value,
        crate::executor::markers::QUOTED_NULL_MARKER,
    ) {
        return value;
    }
    crate::executor::markers::restore_bare_sentinels(
        &value,
        &[(crate::executor::markers::QUOTED_NULL_MARKER, "")],
    )
}

/// GNU has_dollar_at (subst.c:11745-11753 — set by param_expand's `@`/`*`
/// cases and `[@]`/`[*]` subscripts): does this rhs word contain an
/// expansion contributing a word LIST? Scanned on the raw rhs text; a
/// `'$@'` inside a single-quoted span is literal data, so sq spans are
/// skipped the way read_token_word does. `$@`/`$*`, `${@..}`/`${*..}`,
/// `${!..}` indirections, and `[@]`/`[*]` subscripts inside the parameter
/// name slot all count; `${#..}` counts are scalars and do not.
pub(super) fn rhs_expansion_has_dollar_at(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    let mut i = 0;
    let mut in_squote = false;
    while i < chars.len() {
        match chars[i] {
            '\'' => {
                in_squote = !in_squote;
                i += 1;
            }
            _ if in_squote => i += 1,
            '\\' => i += 2,
            '$' => {
                match chars.get(i + 1).copied() {
                    Some('@') | Some('*') => return true,
                    Some('{') => {
                        let mut j = i + 2;
                        if matches!(chars.get(j), Some('!')) {
                            j += 1;
                        }
                        if matches!(chars.get(j), Some('@') | Some('*')) {
                            return true;
                        }
                        // Scan the name + subscript region only; the first
                        // non-name, non-subscript character starts the
                        // operator word, where `[@]`/`[*]` are data.
                        while let Some(&c) = chars.get(j) {
                            if is_shell_name_char(c) {
                                j += 1;
                            } else if c == '[' {
                                let mut k = j + 1;
                                while let Some(&s) = chars.get(k) {
                                    k += 1;
                                    if s == ']' {
                                        break;
                                    }
                                    if s == '@' || s == '*' {
                                        return true;
                                    }
                                }
                                j = k;
                            } else {
                                break;
                            }
                        }
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    false
}

/// Split a fully expanded `-`/`+` rhs string on the ambient IFS the way
/// GNU's end-of-word `list_string` (subst.c:3181-3192) does: IFS whitespace
/// runs collapse into one boundary and produce no empty fields, every
/// non-whitespace IFS char is one boundary (internal empties kept), and
/// IFS_GLUE-protected bytes stay inside their field — unlike
/// `field_split_values`, the carriers are preserved in the output so the
/// caller's rejoin keeps each element's quoting intact.
pub(super) fn split_operator_rhs_fields(text: &str, ifs: Option<&str>) -> Vec<String> {
    let ifs = ifs.unwrap_or(" \t\n");
    let is_ifs_ws = |ch: char| matches!(ch, ' ' | '\t' | '\n') && ifs.contains(ch);
    let is_ifs_nonws = |ch: char| !matches!(ch, ' ' | '\t' | '\n') && ifs.contains(ch);
    let chars: Vec<char> = text.chars().collect();
    let mut fields: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == crate::executor::markers::IFS_GLUE {
            current.push(ch);
            i += 1;
            if i < chars.len() {
                current.push(chars[i]);
                i += 1;
            }
            continue;
        }
        if is_ifs_ws(ch) {
            while i < chars.len() && is_ifs_ws(chars[i]) {
                i += 1;
            }
            // A whitespace run adjacent to a non-whitespace separator is
            // absorbed into that separator, not a boundary of its own.
            if i < chars.len() && is_ifs_nonws(chars[i]) {
                continue;
            }
            if !current.is_empty() {
                fields.push(std::mem::take(&mut current));
            }
            continue;
        }
        if is_ifs_nonws(ch) {
            fields.push(std::mem::take(&mut current));
            i += 1;
            while i < chars.len() && is_ifs_ws(chars[i]) {
                i += 1;
            }
            continue;
        }
        current.push(ch);
        i += 1;
    }
    if !current.is_empty() {
        fields.push(current);
    }
    fields
}

pub(in crate::executor) fn restore_deferred_operator_backslashes(value: &str) -> String {
    crate::executor::markers::restore_bare_sentinels(
        value,
        &[
            (crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\"),
            (crate::executor::markers::DATA_BACKSLASH, "\\"),
        ],
    )
}

pub(in crate::executor) fn unescape_parameter_operator_result(
    word: &str,
    context: SubstitutionQuoteContext,
    ifs: Option<&str>,
) -> String {
    let unescaped = if matches!(context, SubstitutionQuoteContext::DoubleQuoted) {
        unescape_double_quoted_backslashes(word)
    } else {
        unescape_remaining_shell_escapes(word)
    };
    // GNU parameter_brace_expand carries `quoted` into the operator word's
    // expansion (subst.c): inside "${name op word}" the whole result is
    // quote-protected, so its IFS characters are data for field splitting --
    // `"${x:-$(echo "foo bar")}"` stays one word (exp.tests:222).
    if matches!(context, SubstitutionQuoteContext::DoubleQuoted) {
        crate::executor::command_substitution_values::protect_ifs_field_chars(&unescaped, ifs)
    } else {
        unescaped
    }
}
