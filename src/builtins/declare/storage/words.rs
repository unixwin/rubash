pub(in crate::builtins::declare) fn split_storage_words(
    value: &str,
) -> impl Iterator<Item = String> + '_ {
    StorageWordIter {
        input: value,
        offset: 0,
    }
}

struct StorageWordIter<'a> {
    input: &'a str,
    offset: usize,
}

impl Iterator for StorageWordIter<'_> {
    type Item = String;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(ch) = self.input.get(self.offset..)?.chars().next() {
            if !ch.is_ascii_whitespace() {
                break;
            }
            self.offset += ch.len_utf8();
        }

        let mut word = String::new();
        let mut in_double = false;
        let mut in_single = false;
        let mut escaped = false;
        let mut chars = self.input[self.offset..].char_indices().peekable();
        while let Some((relative, ch)) = chars.next() {
            if escaped {
                word.push(ch);
                escaped = false;
                continue;
            }
            if ch == '\\' && in_double {
                word.push(ch);
                escaped = true;
                continue;
            }
            // GNU parse.y:5368-5397 read_token_word: a backslash outside
            // any quote removes itself and keeps the next char literal. We
            // keep the backslash in the token so pathname expansion can see
            // it and skip globbing; unquote_storage_value removes it later.
            if ch == '\\' && !in_double && !in_single {
                word.push(ch);
                escaped = true;
                continue;
            }
            // Expansion-produced whitespace tagged by the compound walker
            // (embedded_mutations expansion_ws_marked): glue the marker and
            // its whitespace into the word so assoc kv-pairs keep them;
            // indexed callers re-split on the marker. The \x1c
            // IFS-protection sentinel takes the same glued form here.
            // So does CTLESC (\x11, markers.rs): GNU quote_string
            // (subst.c:4773) prefixes EVERY character of a quoted string
            // with CTLESC, so a protected character is data, never syntax
            // — dequote_string (subst.c:4807) strips the pairs only at the
            // end. Without this glue a protected `"` toggled the quote
            // state: the declare operand path wraps each literal element
            // as a `\x10"..."` transport word whose interior quotes ride
            // CTLESC-protected (compound_element_glob_pattern), so the
            // `"` inside `'a"b'` closed the wrapper's span and the space
            // between elements read as inside-quotes — `declare -a
            // a=('a"b' 'c')` stored ONE element with the \x10 boundary
            // marker leaking into its value (rubash#3350). A protected
            // space split an element mid-word the same way (`'a"b c'`).
            if ch == crate::executor::markers::IFS_GLUE
                || ch == crate::executor::COMPOUND_EXPANSION_WS_TAG
                || ch == crate::executor::markers::CTLESC
            {
                word.push(ch);
                escaped = true;
                continue;
            }
            // GNU parse.y:5635-5651 read_token_word under PST_COMPASSIGN: an
            // element-LEADING `[` (token_index == 0, parse.y:5637) consumes
            // the matched `[...]` span into the word via parse_matched_pair
            // (P_ARRAYSUB) — the span's interior, quoted `]`s and spaces
            // included, is word DATA (strcpy at parse.y:5646) and the word
            // continues past the closer. Without a following `=` the
            // element is a plain bracket-glob word (expand_words_no_vars,
            // arrayfunc.c:610 — pathname expansion with no field splitting,
            // rubash#391).
            if ch == '[' && !in_single && !in_double && word.is_empty() {
                let rest = &self.input[self.offset + relative..];
                // rubash#618: measure the span on the string itself — the old
                // `chars().collect::<Vec<char>>()` of the whole rest made
                // every segment cost O(remaining input), i.e. the parse O(n^2).
                if let Some(end) = crate::lexer::arraysub_span_len_str(rest) {
                    word.push_str(&rest[..end]);
                    // The leading `[` (one byte) was already consumed by the
                    // loop's iterator; advance past the span's remaining
                    // end - 1 bytes.
                    let mut consumed = 1usize;
                    while consumed < end {
                        match chars.next() {
                            Some((_, c)) => consumed += c.len_utf8(),
                            None => break,
                        }
                    }
                    continue;
                }
            }
            if ch == '$' && !in_single && !in_double {
                let rest = &self.input[self.offset + relative..];
                if let Some(len) =
                    crate::executor::assignment_helpers::storage_ansi_c_span_len(&word, rest)
                {
                    word.push_str(&rest[..len]);
                    // The `$` is already consumed.
                    for _ in 1..rest[..len].chars().count() {
                        chars.next();
                    }
                    continue;
                }
            }
            if ch == '$' && !in_single && matches!(chars.peek(), Some((_, '{'))) {
                // GNU parse_matched_pair scans a `${...}` body with its own
                // nested-pair quote state: body whitespace never splits the
                // compound-assignment word.
                word.push(ch);
                word.push('{');
                chars.next();
                let rest = &self.input[self.offset + relative + 2..];
                if let Some(scan) = crate::lexer::dolbrace::scan_braced_parameter_body(
                    rest,
                    crate::lexer::dolbrace::BraceContext {
                        outer_double_quote: in_double,
                        posix: false,
                        replacement_context: false,
                        initial_state: crate::lexer::dolbrace::DolbraceState::Param,
                    },
                ) {
                    word.push_str(&rest[..scan.end]);
                    for _ in 0..rest[..scan.end].chars().count() {
                        chars.next();
                    }
                }
                continue;
            }
            // GNU expand_compound_array_assignment (arrayfunc.c:580)
            // re-parses the compound body with parse_string_to_word_list, so
            // `$(...)` and backtick substitutions are single lexical words —
            // whitespace inside them never splits (array.tests:
            // declare -a e=$y with y='($(echo Darwin))').
            if ch == '$' && !in_single && matches!(chars.peek(), Some((_, '('))) {
                word.push(ch);
                word.push('(');
                chars.next();
                let rest = &self.input[self.offset + relative + 2..];
                let mut depth = 1usize;
                let mut inner_single = false;
                let mut inner_double = false;
                let mut inner_escaped = false;
                let mut consumed = 0usize;
                for (off, c) in rest.char_indices() {
                    if inner_escaped {
                        inner_escaped = false;
                        continue;
                    }
                    match c {
                        '\\' if !inner_single => inner_escaped = true,
                        '\'' if !inner_double => inner_single = !inner_single,
                        '"' if !inner_single => inner_double = !inner_double,
                        '(' if !inner_single && !inner_double => depth += 1,
                        ')' if !inner_single && !inner_double => {
                            depth -= 1;
                            if depth == 0 {
                                consumed = off + 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                if consumed == 0 {
                    consumed = rest.len();
                }
                word.push_str(&rest[..consumed]);
                for _ in 0..rest[..consumed].chars().count() {
                    chars.next();
                }
                continue;
            }
            if ch == '`' && !in_single {
                word.push(ch);
                loop {
                    match chars.next() {
                        Some((_, '`')) => {
                            word.push('`');
                            break;
                        }
                        Some((_, '\\')) => {
                            word.push('\\');
                            if let Some((_, nc)) = chars.next() {
                                word.push(nc);
                            }
                        }
                        Some((_, c)) => word.push(c),
                        None => break,
                    }
                }
                continue;
            }
            if ch == '\'' && !in_double {
                in_single = !in_single;
                word.push(ch);
                continue;
            }
            if ch == '"' && !in_single {
                in_double = !in_double;
                word.push(ch);
                continue;
            }
            if ch.is_ascii_whitespace() && !in_double && !in_single {
                self.offset += relative + ch.len_utf8();
                return Some(word);
            }
            word.push(ch);
        }
        self.offset = self.input.len();
        (!word.is_empty()).then_some(word)
    }
}

pub(in crate::builtins::declare) fn unquote_storage_value(value: &str) -> String {
    if value
        .bytes()
        .all(|b| (0x20..=0x7e).contains(&b) && !matches!(b, b'\\' | b'\'' | b'"' | b'$'))
    {
        return value.to_string();
    }
    if let Some(inner) = value
        .strip_prefix("$'")
        .and_then(|value| value.strip_suffix('\''))
    {
        return unquote_ansi_c_storage(inner);
    }

    // A whole-token single quote returns its interior verbatim: backslash
    // is literal inside single quotes (parse.y:5305 read_token_word keeps
    // `\[` and `\e` as written), so no escape decoding may run. Without
    // this arm a `'\[\e[33m\]'` element fell through to the bare-word
    // decoder and lost every backslash (`[e[33m]`), corrupting prompt
    // strings that oh-my-bash themes store in arrays (agnoster
    // prompt_status symbols).
    if let Some(inner) = value
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
    {
        // `'\''` is a quote the declare-operand walk wrote as data.
        return inner.replace(r"'\''", "'");
    }

    let Some(inner) = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    else {
        // Bare value (not wrapped whole-token in quotes): GNU dequote_string
        // (subst.c:4807) removes quoting positionally — `'...'`, `"..."`,
        // `$'...'` spans and `\x` escapes all decode mid-word, so a
        // `[0]=$'\001'` element keeps its octal escapes inside the
        // dollar-single-quote span instead of losing the backslash to a
        // flat strip (array29.sub stored "001" for byte 0x01).
        let mut decoded = String::new();
        let chars: Vec<char> = value.chars().collect();
        let mut i = 0usize;
        while i < chars.len() {
            let ch = chars[i];
            if ch == '\\' {
                if let Some(next) = chars.get(i + 1) {
                    decoded.push(*next);
                    i += 2;
                } else {
                    decoded.push('\\');
                    i += 1;
                }
                continue;
            }
            let (quote, ansi) = if ch == '$' && chars.get(i + 1) == Some(&'\'') {
                i += 1;
                ('\'', true)
            } else if ch == '\'' || ch == '"' {
                (ch, false)
            } else {
                decoded.push(ch);
                i += 1;
                continue;
            };
            i += 1;
            let mut span = String::new();
            while i < chars.len() {
                let c = chars[i];
                if ansi && c == '\\' {
                    span.push(c);
                    if let Some(next) = chars.get(i + 1) {
                        span.push(*next);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    continue;
                }
                if !ansi
                    && quote == '"'
                    && c == '\\'
                    && matches!(chars.get(i + 1), Some('"' | '\\' | '$' | '`'))
                {
                    span.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                if c == quote {
                    i += 1;
                    break;
                }
                span.push(c);
                i += 1;
            }
            if ansi {
                decoded.push_str(&crate::lexer::decode_ansi_c_quoted(&span));
            } else {
                decoded.push_str(&span);
            }
        }
        // \x1c is the expansion-whitespace tag (expansion_ws_marked): the
        // whitespace it precedes is data, the tag itself is not. E309 is
        // registry-zone — a typed `$'\uE309'` arrives E400-escaped and is
        // user data; strip only the BARE tag (rubash#840).
        return crate::executor::markers::restore_bare_sentinels(
            &decoded.replace(crate::executor::markers::IFS_GLUE, ""),
            &[(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, "")],
        );
    };

    if super::is_plain_printable(inner) {
        return inner.to_string();
    }
    let mut unquoted = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            unquoted.push(ch);
            continue;
        }
        // A whole-token `"..."` here is the sh_double_quote serialization
        // of an already-expanded value (arrays/storage.rs quote_array_value
        // emits exactly this form), and shquote.c:134 sh_double_quote
        // escapes only slashify_in_quotes (syntax.h:26): `\`, `$`, `"` and
        // `` ` ``. Decoding any other `\x` pair ate the backslash of data
        // that sh_double_quote never touched — `local -a d=("a\b")` stored
        // `ab`, and the same happened to every quoted compound element of a
        // declaration builtin while the plain `d=("a\b")` assignment stayed
        // correct (issue #995). A backslash before anything else is data.
        match chars.peek() {
            Some(next) if matches!(next, '\\' | '$' | '"' | '\u{60}') => {
                unquoted.push(*next);
                chars.next();
            }
            _ => unquoted.push('\\'),
        }
    }
    // E309 is registry-zone — a typed `$'\uE309'` arrives E400-escaped
    // and is user data; strip only the BARE tag (rubash#840).
    crate::executor::markers::restore_bare_sentinels(
        &unquoted.replace(crate::executor::markers::IFS_GLUE, ""),
        &[(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, "")],
    )
}

fn unquote_ansi_c_storage(value: &str) -> String {
    // GNU assign_compound_array_list runs each raw compound word through
    // the same quote removal as an ordinary word, so a stored $'...' form
    // (ansic_quote at arrays/storage.rs emits \ooo octal, \E, \a, \xHH,
    // \uXXXX escapes for non-printing bytes) decodes through the real
    // ANSI-C decoder, not a partial escape table — the hand-rolled map
    // here dropped the backslash and left "ab001cd" for $'ab\001cd'
    // (assoc15.sub). Plain decode is right for this consumer: the key and
    // value text goes straight to comparisons and declare -p output, so a
    // decoded `'` must arrive as the real character, not a data marker.
    crate::lexer::decode_ansi_c_quoted(value)
}

/// GNU arrayfunc.c:610 expand_words_no_vars field-splits every indexed
/// compound element's expansion, so the \x1c-tagged expansion whitespace
/// (embedded_mutations expansion_ws_marked) is a split boundary for
/// indexed arrays even though the same bytes stay glued for associative
/// words. Empty fields drop like GNU's field splitting.
#[inline]
pub(in crate::builtins::declare) fn token_needs_indexed_split(token: &str) -> bool {
    if token.is_empty() {
        return true;
    }
    if token.starts_with(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER)
        && token.len() == crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER.len_utf8()
    {
        return true;
    }
    token.contains(crate::executor::markers::IFS_GLUE)
        || token.contains(crate::executor::COMPOUND_EXPANSION_WS_TAG)
}

pub(in crate::builtins::declare) fn split_indexed_tagged_token(
    token: &str,
    ifs: Option<&str>,
) -> Vec<String> {
    // A glued word-expansion product (executor compound_field_split_transport)
    // keeps its ARRAY_FIELD_SPLIT_MARKER prefix through this re-split: every
    // field regains the prefix so downstream passes treat each field as the
    // word-expansion product it is (issue #198 `[sub]=` re-read protection,
    // per-field glob routing — identical tokens to the pre-glue transport).
    // The U+E309 boundary is the IFS character set the producer split on
    // (None = the default " \t\n"); the IFS_GLUE sentinel pairs (quoted
    // expansion whitespace) stay glued like the executor-side twin.
    let ifs_chars: &str = match ifs {
        Some(ifs) if !ifs.is_empty() => ifs,
        _ => " \t\n",
    };
    let is_boundary = |ch: char| ifs_chars.contains(ch);
    let tagged = token.starts_with(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER);
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = token.chars().peekable();
    // Same transport-prefix skip as the executor twin (rubash#621): the
    // leading marker is bookkeeping, and leaving it in `current` turns a
    // leading separator into a phantom `""` first element.
    if tagged {
        chars.next();
    }
    while let Some(ch) = chars.next() {
        if (ch == crate::executor::markers::IFS_GLUE
            && matches!(chars.peek(), Some(' ' | '\t' | '\n')))
            || (ch == crate::executor::COMPOUND_EXPANSION_WS_TAG
                && chars.peek().is_some_and(|next| is_boundary(*next)))
        {
            chars.next();
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            continue;
        }
        current.push(ch);
    }
    if !current.is_empty() {
        parts.push(current);
    }
    if tagged {
        parts = parts
            .into_iter()
            .map(|part| {
                // The first part keeps the input's own prefix; later parts
                // (and parts that already carry one) must not double up —
                // the storage loop strips exactly one marker per token.
                if part.starts_with(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER) {
                    part
                } else {
                    format!(
                        "{}{part}",
                        crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER
                    )
                }
            })
            .collect();
    }
    parts
}

pub(in crate::builtins::declare) fn parse_array_tokens(value: &str) -> Vec<String> {
    let Some(inner) = value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
    else {
        return if value.is_empty() {
            Vec::new()
        } else {
            vec![value.to_string()]
        };
    };
    split_storage_words(inner).collect()
}
