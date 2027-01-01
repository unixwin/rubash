//! Storage word splitting, indexed token scanning, and element unquoting.

use super::*;

pub(in crate::executor) fn split_storage_words(value: &str) -> impl Iterator<Item = String> + '_ {
    StorageWordIter {
        input: value,
        offset: 0,
    }
}

/// GNU arrayfunc.c:610 expand_words_no_vars field-splits every indexed
/// compound element's UNQUOTED expansion whitespace (the \x1d9 COMPOUND_
/// EXPANSION_WS_TAG bytes, embedded_mutations expansion_ws_marked), so the
/// tag is a split boundary for indexed arrays. Whitespace that was QUOTED
/// inside the expansion result (the \x1c IFS_GLUE pairs the alternate-rhs
/// walker emits, posixexp2 37) stays glued — `${v:-"a b"}` is ONE element
/// (rubash#212) — exactly like assoc words (arrayfunc.c:652/865
/// expand_assignment_string_to_string never field-splits). Empty fields
/// drop like GNU's field splitting.
pub(in crate::executor) fn split_indexed_tagged_token(
    token: &str,
    ifs: Option<&str>,
) -> Vec<String> {
    // A glued word-expansion product (compound_field_split_transport) keeps
    // its ARRAY_FIELD_SPLIT_MARKER prefix through this re-split: every field
    // regains the prefix so downstream passes treat each field as the
    // word-expansion product it is (issue #198 `[sub]=` re-read protection,
    // arrays.rs append_array_value plain-glob routing — identical tokens to
    // the pre-glue transport, which prefixed every field individually).
    // The U+E309 boundary is the IFS character set the producer split on
    // (None = the default " \t\n"), so a custom IFS (`IFS=:`) re-splits at
    // the tagged `:` separators exactly like GNU expand_words_no_vars
    // field splitting would (arrayfunc.c:610).
    let ifs_chars: &str = match ifs {
        Some(ifs) if !ifs.is_empty() => ifs,
        _ => " \t\n",
    };
    let is_boundary = |ch: char| ifs_chars.contains(ch);
    let tagged = token.starts_with(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER);
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut chars = token.chars().peekable();
    // The transport prefix is bookkeeping, not field data: consume it up
    // front. Otherwise it sits in `current` when a leading separator fires
    // and the emptiness guard below pushes a spurious marker-only first
    // part, which decodes to a phantom `""` element (rubash#621: GNU
    // subst.c:3142 strips leading IFS whitespace). The post-loop map
    // re-adds the prefix to every part, so skipping here changes no bytes
    // downstream; untagged tokens never enter this branch.
    if tagged {
        chars.next();
    }
    while let Some(ch) = chars.next() {
        // E400 + c is the literal-char escape — user data riding
        // transport; the escaped member never satisfies the E309/IFS_GLUE
        // arms below (rubash#840).
        if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
            current.push(ch);
            if let Some(next) = chars.next() {
                current.push(next);
            }
            continue;
        }
        if ch == crate::executor::COMPOUND_EXPANSION_WS_TAG
            && chars.peek().is_some_and(|next| is_boundary(*next))
        {
            chars.next();
            if !current.is_empty() {
                parts.push(std::mem::take(&mut current));
            }
            continue;
        }
        // Quoted whitespace rides as an IFS_GLUE pair — keep it in the
        // current field (the storage unquote pass strips the sentinel).
        if ch == crate::executor::markers::IFS_GLUE {
            current.push(ch);
            if let Some(next) = chars.next() {
                current.push(next);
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

/// Transport one word's unquoted field-split products through the compound
/// assignment value as ONE storage word (GNU arrayfunc.c:557
/// expand_compound_array_assignment defers the split decision to the
/// consumer: an associative target expands each kvpair key/value with NO
/// field splitting — arrayfunc.c:630 assign_assoc_from_kvlist ->
/// expand_subscript_string / expand_assignment_string_to_string — while an
/// indexed target field-splits via expand_words_no_vars, arrayfunc.c:610).
/// The walker cannot know the target, so the quote-wrapped fields are
/// re-joined behind the ARRAY_FIELD_SPLIT_MARKER prefix with the ORIGINAL
/// IFS separator runs between them, each separator character preceded by
/// U+E309: assoc storage glues the tagged pairs into the element word
/// (StorageWordIter) and the assoc decode strips the tags, reconstructing
/// the unsplit expansion result byte-for-byte (custom-IFS separators
/// included: `IFS=:; declare -A v=( $v 3 )` with v='a:b' keys `a:b`);
/// indexed storage re-splits at every tag+IFS-character boundary
/// (split_indexed_tagged_token). Fields are located as verbatim substrings
/// of `value`; a field the splitter rewrote (IFS_GLUE protection, or a
/// raw-byte pair the value carries as U+E000+payload) falls back to a
/// synthetic tag+separator boundary (the live IFS first char, rubash#3102)
/// — identical boundaries for the indexed consumer. An empty field list
/// transports no word — an unquoted expansion producing nothing contributes
/// no element (subst.c:13219).
pub(in crate::executor) fn compound_field_split_transport(
    value: &str,
    fields: Vec<String>,
    separator: &str,
) -> Vec<String> {
    if fields.is_empty() {
        return Vec::new();
    }
    let mut out = String::from(crate::executor::markers::ARRAY_FIELD_SPLIT_MARKER);
    let mut pos = 0usize;
    // Tracking stays true while every field so far was located as a
    // verbatim substring of `value`; the first miss (a field the splitter
    // rewrote, e.g. IFS_GLUE protection or a raw-byte pair the value
    // carries as U+E000+payload) degrades the rest to synthetic
    // tag+separator boundaries — identical boundaries for the indexed
    // consumer (the separator is the live IFS first char, rubash#3102).
    let mut tracking = true;
    // A body was already emitted (a separator needs a leader); empty
    // fields since the last located field, held for the next gap.
    let mut started = false;
    let mut pending: usize = 0;
    // Synthetic fallback for one held/degraded body: tag + the live IFS
    // first char (rubash#3102). The re-splitter only honors a tag
    // boundary when the following char is in IFS, so a hardcoded space
    // glued the fields into one token under a non-whitespace IFS
    // (e.g. IFS=$'\n' with a raw \x1f field: the field holds the raw
    // byte, the value its U+E000 carrier pair, tracking fails, and the
    // synthetic tag+space never split). An empty separator falls back to
    // the historical space (IFS unset already yields " " from the caller).
    let separator_char = separator.chars().next().unwrap_or(' ');
    let synthetic_body = |out: &mut String, started: &mut bool, body: &str| {
        if *started {
            out.push(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG);
            out.push(separator_char);
        }
        out.push_str(body);
        *started = true;
    };
    for field in fields.iter() {
        if field.is_empty() {
            if tracking {
                // An empty field contributes no searchable text, so its
                // `""` body waits for the next located field's gap, which
                // carries every separator surrounding it. GNU keeps empty
                // fields under a non-whitespace IFS (subst.c list_string);
                // the old code emitted a synthetic tag+space here, which
                // the re-splitter only honors under whitespace IFS — off
                // it the `""` glued to its neighbor (`A=($1)` with
                // `a.b..b` stored `b" "`).
                pending += 1;
                continue;
            }
            let body = quote_compound_field_value(field);
            synthetic_body(&mut out, &mut started, &body);
            continue;
        }
        let mut separator: Option<&str> = None;
        if tracking {
            if let Some(offset) = value[pos..].find(field.as_str()) {
                let gap = &value[pos..pos + offset];
                if !gap.contains('"') {
                    separator = Some(gap);
                    pos += offset + field.len();
                } else {
                    tracking = false;
                }
            } else {
                tracking = false;
            }
        }
        match separator {
            Some(gap) => {
                if !gap.is_empty() {
                    // Boundaries between the last emitted body and this
                    // field: one per held empty plus this field's own.
                    let need = pending + usize::from(started);
                    let chars: Vec<char> = gap.chars().collect();
                    if need > 0 && chars.len() >= need {
                        // Faithful distribution in gap order: held empties
                        // take the first separators, this field's boundary
                        // takes the rest (a whitespace run stays a single
                        // collapsing boundary, as before).
                        let mut k = 0usize;
                        if started {
                            out.push(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG);
                            out.push(chars[0]);
                            k = 1;
                        }
                        for _ in 0..pending {
                            out.push_str(&quote_compound_field_value(""));
                            out.push(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG);
                            out.push(chars[k]);
                            k += 1;
                        }
                        while k < chars.len() {
                            out.push(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG);
                            out.push(chars[k]);
                            k += 1;
                        }
                    } else if need > 0 {
                        // A gap shorter than its boundaries: the tracking
                        // assumption failed — synthetic fallback.
                        tracking = false;
                        for _ in 0..pending {
                            let body = quote_compound_field_value("");
                            synthetic_body(&mut out, &mut started, &body);
                        }
                        let body = quote_compound_field_value(field);
                        synthetic_body(&mut out, &mut started, &body);
                        pending = 0;
                        continue;
                    }
                }
                pending = 0;
            }
            None => {
                // Degraded location: flush held empties synthetically,
                // then the historical synthetic separator for this field.
                for _ in 0..pending {
                    let body = quote_compound_field_value("");
                    synthetic_body(&mut out, &mut started, &body);
                }
                pending = 0;
                let body = quote_compound_field_value(field);
                synthetic_body(&mut out, &mut started, &body);
                continue;
            }
        }
        out.push_str(&quote_compound_field_value(field));
        started = true;
    }
    // Trailing held empties (defensive: the splitter drops trailing empty
    // fields, so a located field always flushes — historical synthetic).
    while pending > 0 {
        let body = quote_compound_field_value("");
        synthetic_body(&mut out, &mut started, &body);
        pending -= 1;
    }
    vec![out]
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
            // E400 + c is the literal-char escape — user data riding
            // transport; the escaped member never satisfies the E309 /
            // IFS_GLUE arms below (rubash#840).
            if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
                word.push(ch);
                if let Some((_, next)) = chars.next() {
                    word.push(next);
                }
                continue;
            }
            if ch == '\\' && in_double {
                word.push(ch);
                escaped = true;
                continue;
            }
            // GNU parse.y:5368-5397 read_token_word: a backslash outside
            // any quote removes itself and keeps the next char literal. We
            // keep the backslash in the token so pathname_expand_array_token
            // can see it and skip glob expansion (array.tests:245
            // `\*` must stay literal). unquote_storage_value removes it.
            if ch == '\\' && !in_double && !in_single {
                word.push(ch);
                escaped = true;
                continue;
            }
            if ch == '$' && !in_single && !in_double {
                let rest = &self.input[self.offset + relative..];
                if let Some(len) = storage_ansi_c_span_len(&word, rest) {
                    word.push_str(&rest[..len]);
                    // The `$` is already consumed.
                    for _ in 1..rest[..len].chars().count() {
                        chars.next();
                    }
                    continue;
                }
            }
            if ch == '$' && !in_single && matches!(chars.peek(), Some((_, '{'))) {
                // A `${...}` body is one lexical unit: GNU parse_matched_pair
                // scans it with its own nested-pair quote state, so body
                // whitespace never splits a compound-assignment word
                // (array6.sub: ("${a[@]/#/-iname \'}")).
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
            // Expansion-produced whitespace the compound walker tagged
            // (embedded_mutations expansion_ws_marked, GNU arrayfunc.c:652
            // expand_assignment_string_to_string never field-splits): glue
            // the marker and its whitespace into the word so assoc kv-pairs
            // keep them; the indexed callers re-split on the marker. The
            // \x1c IFS-protection sentinel takes the same glued form here.
            // So does CTLESC (\x11, markers.rs): GNU quote_string
            // (subst.c:4773) prefixes EVERY character of a quoted string
            // with CTLESC, so a protected character is data, never syntax
            // — dequote_string (subst.c:4807) strips the pairs only at the
            // end. Without this glue a protected `"` toggled the quote
            // state (same rubash#3350 shape as the declare storage twin:
            // the `\x10"..."` transport word's protected `"` closed the
            // wrapper's span and swallowed the element boundary). Keep
            // this twin in lockstep with the declare twin in
            // builtins/declare/storage/words.rs.
            if ch == crate::executor::markers::IFS_GLUE
                || ch == crate::executor::COMPOUND_EXPANSION_WS_TAG
                || ch == crate::executor::markers::CTLESC
            {
                word.push(ch);
                if let Some((_, next)) = chars.next() {
                    word.push(next);
                }
                continue;
            }
            // GNU parse_string_to_word_list re-parses the compound value, so
            // `$(...)`/backtick substitutions are single lexical words —
            // whitespace inside them never splits (array19.sub:
            // declare -a e=$y with y='($(echo Darwin))').
            if ch == '$' && !in_single && matches!(chars.peek(), Some((_, '('))) {
                word.push(ch);
                word.push('(');
                chars.next();
                let rest_offset = self.offset + relative + 2;
                let rest = &self.input[rest_offset..];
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
            // GNU parse.y:5635-5651 read_token_word under PST_COMPASSIGN: an
            // element-LEADING `[` (token_index == 0, parse.y:5637) consumes
            // the matched `[...]` span into the word via parse_matched_pair
            // (P_ARRAYSUB) — quoted `]`s and the span's spaces are word
            // DATA (strcpy at parse.y:5646), the word continues past the
            // closer, and without a trailing `=` the element is a plain
            // bracket-glob word (expand_words_no_vars does quote removal +
            // pathname expansion with no field splitting, arrayfunc.c:610
            // — `[ empty ]` matches a one-char file, rubash#391).
            if ch == '[' && !in_single && !in_double && word.is_empty() {
                let rest_offset = self.offset + relative;
                let rest = &self.input[rest_offset..];
                // rubash#618: measure the span on the string itself — the old
                // `chars().collect::<Vec<char>>()` of the whole rest made
                // every segment cost O(remaining input), i.e. the parse O(n^2).
                if let Some(end) = crate::lexer::arraysub_span_len_str(rest) {
                    word.push_str(&rest[..end]);
                    // The leading `[` (one byte) was already consumed by the
                    // iterator; advance the walker past the span's remaining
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
            // GNU parse.y:5466 read_token_word (syntax.h:90-92 PATTERN_CHAR
            // `@ * + ? !`): under the extglob gate a pattern operator
            // directly before `(` consumes the balanced group into the
            // word via parse_matched_pair — whitespace inside `@(a | b)`
            // never splits a compound-assignment element (rubash#389).
            // Quotes (including the hoisted sentinels below) and
            // backslashes keep the operator inert.
            if !in_single
                && !in_double
                && matches!(ch, '@' | '*' | '+' | '?' | '!')
                && matches!(chars.peek(), Some((_, '(')))
                && crate::lexer::parse_extended_glob()
            {
                word.push(ch);
                chars.next();
                // `relative` points at the pattern operator, so the group's
                // `(` sits at relative + 1 — the walker's span starts there
                // and covers both parens (the `(` itself was just consumed
                // by chars.next(), hence the end - 1 advance below).
                let rest_offset = self.offset + relative + 1;
                let rest: Vec<char> = self.input[rest_offset..].chars().collect();
                if let Some(end) = crate::lexer::extglob_pattern_group_len(&rest, 0) {
                    let consumed: String = rest[..end].iter().collect();
                    word.push_str(&consumed);
                    for _ in 1..end {
                        chars.next();
                    }
                }
                continue;
            }
            // Mirror the declare storage splitter (declare/storage/words.rs):
            // whitespace inside EITHER quote family does not split a
            // compound-assignment word ('a b' stores one element, assoc12
            // "1 2" stays one kvpair key). The assignment hoist's quote
            // carriers are the same operators while they ride the walker
            // output (expand_assignment_value_hoisting hoists `'`->E307,
            // `"`->E302): GNU read_token_word keeps `x'y z'w` ONE word
            // (parse.y:5419-5436), so a hoisted span must not split here
            // either — splitting it broke adjacency and re-joined the parts
            // with a synthetic space (`('a b'"$x")` became two storage
            // words, rubash#295).
            if (ch == '\'' || ch == crate::executor::markers::ASSIGN_HOISTED_SQUOTE) && !in_double {
                in_single = !in_single;
                word.push(ch);
                continue;
            }
            if (ch == '"' || ch == crate::executor::markers::ASSIGN_DATA_DQUOTE) && !in_single {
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

pub(in crate::executor) fn unquote_storage_value(value: &str) -> String {
    // GNU arrayfunc.c assign_compound_array_list runs each raw compound word
    // through the same quote removal as an ordinary word, so a dollar-single-quote
    // element value is ANSI-C decoded here. unicode1.sub's C_UTF_8 table is 1318
    // octal-escape elements, and without this branch the whole table collapsed
    // into one literal element (intl: Failed 1 of 1).
    // The lexer decoder owns the >=0x80 owner-marker contract, so it is not
    // re-implemented with char::from_u32 here.
    if let Some(inner) = value
        .strip_prefix("$'")
        .and_then(|value| value.strip_suffix('\''))
    {
        // Tag decoded quotes with E010/E011 markers so subsequent quote
        // removal (unquote_storage_value on the stored token) can tell
        // data quotes from syntax quotes. Without this, `$'a"b'` decodes
        // to `a"b` and the bare `"` is stripped as a quote operator
        // (issue #109: x=($'a"b') stored "ab" instead of "a\"b").
        let decoded = crate::lexer::decode_ansi_c_quoted(inner);
        return crate::lexer::escape_decoded_ansi_c_quotes(&decoded);
    }

    fn restore_quote_markers(value: &str) -> String {
        // The registry-zone sentinels restore in ONE E400-aware scan: a
        // typed `$'\uE0xx'`/`$'\uE3xx'` arrives as the escaped member of
        // an E400 literal-char pair and is user data — only BARE carriers
        // decode, and the pair rides through (rubash#840). C0 carriers
        // stay plain replaces — typed C0 bytes never arrive bare (they
        // ride raw-byte marker pairs).
        crate::executor::markers::restore_bare_sentinels(
            &value
                .replace(DATA_DOLLAR, "$")
                .replace(crate::executor::markers::DATA_BACKTICK, "`")
                .replace(crate::executor::markers::DATA_SQUOTE, "'")
                .replace(crate::executor::markers::DATA_BACKSLASH, "\\")
                // The \x1c expansion-whitespace tag (embedded_mutations
                // expansion_ws_marked) marks the whitespace itself as
                // data; strip the tag and keep the character it protected.
                .replace(
                    [
                        crate::executor::markers::IFS_GLUE,
                        crate::executor::markers::PARAM_NAME_END_MARKER,
                    ],
                    "",
                ),
            // Expansion-result protection carriers (GNU subst.c:11862
            // add_quoted_string port of the preserve walker) decode after
            // the quote removal so no earlier pass read their
            // backslash/$/backtick/quote data as syntax (rubash#295).
            &[
                (crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, ""),
                (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
                (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
                (crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\"),
                (crate::executor::markers::ASSIGN_SQ_DOLLAR, "$"),
                (crate::executor::markers::ASSIGN_SQ_BACKTICK, "`"),
                (crate::executor::markers::ASSIGN_SQ_BACKSLASH, "\\"),
                (crate::executor::markers::ASSIGN_EXPANSION_DQUOTE, "\""),
                (crate::executor::markers::ASSIGN_EXPANSION_SQUOTE, "'"),
            ],
        )
    }

    if value == "\\\"\\" {
        return "\"\"".to_string();
    }

    if let Some(inner) = value
        .strip_prefix("$'")
        .and_then(|value| value.strip_suffix('\''))
    {
        // quote_array_value -> ansic_quote (arrays/storage.rs) emits the
        // dollar-single-quoted form for an element value holding a
        // non-printing character, using the same ANSI-C escape grammar as a
        // shell dollar-single-quoted word. decode_ansi_c_quoted is exactly
        // its inverse. No marker restore is needed: ansic_quote
        // octal-escapes every byte below 0x20 instead of substituting one
        // of the marker characters, so a marker byte can never appear
        // inside the quoted span.
        return crate::lexer::ansi::decode_ansi_c_quoted(inner);
    }
    if let Some(inner) = value
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
    {
        // `'\''` is a quote the compound walk wrote as data.
        return restore_quote_markers(&inner.replace(r"'\''", "'"));
    }

    let Some(inner) = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    else {
        // A bare storage value still carries the ANSI-C quote markers: a
        // value that the lexer decoded from $'...' reaches this fallthrough
        // without quote delimiters of its own, so the PUA markers must come
        // back as ' and ". The C0 markers (U+0014/17/1A/1F) are
        // deliberately NOT restored here -- on this path they are
        // indistinguishable from genuine data bytes that ANSI-C decoding
        // produced ($'\027' is a real U+0017), and restoring them corrupted
        // those values. The quoted paths above keep the full
        // restore_quote_markers because there the C0 bytes are
        // unambiguously walker markers.
        //
        // GNU parse.y:5368-5397 read_token_word: a backslash outside any
        // quote removes itself and keeps the next char literal. Raw-byte
        // marker pairs (U+E000 + U+E0xx) must be preserved through storage
        // and retrieval so that carrier bytes survive the expansion path
        // (unicode1.sub nameref + assoc: EChar len=0, %q=''). The markers
        // are decoded at the final output stage (echo/printf) by
        // shift_echo_builtins.rs.
        let sentinel = crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE;
        let marker_first = crate::executor::substitution_metadata::RAW_BYTE_MARKER_FIRST;
        let marker_last = crate::executor::substitution_metadata::RAW_BYTE_MARKER_LAST;
        let mut decoded = String::new();
        let mut chars = value.chars().peekable();
        let mut escaped = false;
        while let Some(ch) = chars.next() {
            if escaped {
                decoded.push(ch);
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch as u32 == sentinel {
                if let Some(&next) = chars.peek() {
                    if (marker_first..=marker_last).contains(&(next as u32)) {
                        // Preserve raw-byte marker pair for the expansion
                        // path to decode at output time.
                        decoded.push(ch);
                        decoded.push(next);
                        chars.next();
                        continue;
                    }
                }
            }
            decoded.push(ch);
        }
        // Do NOT restore E010/E011 markers here: they tag data quotes
        // from ANSI-C decoding that must survive remove_shell_quotes.
        // The markers are restored to actual quotes at output time.
        // \x1c is the expansion-whitespace tag (expansion_ws_marked): the
        // whitespace it precedes is data, the tag itself is not. The
        // registry-zone sentinels restore in one E400-aware scan so a
        // typed `$'\uE3xx'` riding an E400 pair survives as user data —
        // only BARE carriers decode (rubash#840).
        return crate::executor::markers::restore_bare_sentinels(
            &decoded.replace(
                [
                    crate::executor::markers::IFS_GLUE,
                    crate::executor::markers::PARAM_NAME_END_MARKER,
                ],
                "",
            ),
            &[
                (crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, ""),
                (crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\"),
                (crate::executor::markers::ASSIGN_SQ_DOLLAR, "$"),
                (crate::executor::markers::ASSIGN_SQ_BACKTICK, "`"),
                (crate::executor::markers::ASSIGN_SQ_BACKSLASH, "\\"),
                (crate::executor::markers::ASSIGN_EXPANSION_DQUOTE, "\""),
                (crate::executor::markers::ASSIGN_EXPANSION_SQUOTE, "'"),
            ],
        );
    };

    let mut unquoted = String::new();
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            if !matches!(ch, '$' | '`' | '"' | '\\' | '\n') {
                unquoted.push('\\');
            }
            unquoted.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else {
            unquoted.push(ch);
        }
    }
    if escaped {
        unquoted.push('\\');
    }
    if unquoted == "\\\"\\" {
        return "\"\"".to_string();
    }
    restore_quote_markers(&unquoted)
}

/// Storage-mirror parse of one rendered element (key or value). The mirror
/// string is rendered from FINAL cell values (quote_array_element_value /
/// quote_assoc_storage_value), so a whole-token `$'...'` element is an
/// ansic_quote rendering and decodes PLAIN — the inverse the second `$'`
/// arm of `unquote_storage_value` documents for exactly this roundtrip.
/// Routing a stored element through that function's first `$'` arm instead
/// returns the ANSI-C *transport* form (E010/E011 quote markers, CTLESC
/// pairs, and a U+E401 ANSI_C_IFS_GUARD before every decoded blank), which
/// is only correct for a SOURCE token that still faces a second
/// quote-removal pass (issue #109). Read back as a stored value, the
/// carriers leaked into `"${a[@]}"` expansions and disagreed with the
/// typed cell (rubash#1505: cell `a b\nc` vs mirror parse
/// `a\u{e401} b\u{e401}\nc`). Every other element form keeps the shared
/// `unquote_storage_value` decode.
pub(in crate::executor) fn unquote_stored_element_value(value: &str) -> String {
    if let Some(inner) = value
        .strip_prefix("$'")
        .and_then(|value| value.strip_suffix('\''))
    {
        return crate::lexer::decode_ansi_c_quoted(inner);
    }
    unquote_storage_value(value)
}

pub(in crate::executor) fn quote_compound_field_value(value: &str) -> String {
    quote_array_value(value)
}
