use super::*;

/// First UNESCAPED occurrence of the read delimiter: the needle form
/// wins over the literal char (the priority the split_once chain gave
/// it), the single-byte marker form of a U+0080..=U+00FF delimiter
/// ranks between them (rubash#2662), and a position is unescaped when
/// it is not quoted by an odd run of backslashes — a `\` quotes the
/// next character, `\\` is itself quoted. Returns the record text
/// before the delimiter (rubash#1328).
fn find_unescaped_read_delimiter<'a>(
    input: &'a str,
    needle: &str,
    delimiter: char,
    word_first_byte: Option<u8>,
) -> Option<&'a str> {
    let single = read_delimiter_single_form(delimiter, word_first_byte);
    let literal = delimiter.to_string();
    let scan = |form: &str| -> Option<usize> {
        let mut escaped = false;
        for (index, _) in input.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if input[index..].starts_with('\\') {
                escaped = true;
                continue;
            }
            if input[index..].starts_with(form) {
                return Some(index);
            }
        }
        None
    };
    scan(needle)
        .or_else(|| single.as_deref().and_then(scan))
        .or_else(|| scan(&literal))
        .map(|index| &input[..index])
}

pub(in crate::executor) fn trim_read_input(
    input: String,
    delimiter: char,
    word_first_byte: Option<u8>,
    char_limit: Option<usize>,
    exact_char_limit: bool,
    escape_aware: bool,
    raw: bool,
) -> String {
    // Trimming and limit math below run on the literal-char form (the
    // delimiter needle handles both transports); the storage-domain tagging
    // is the last step so every served record leaves this fn normalized.
    let trimmed = trim_read_input_literal(
        input,
        delimiter,
        word_first_byte,
        char_limit,
        exact_char_limit,
        escape_aware,
        raw,
    );
    // Perf (read dossier H6): the trimmed record is owned here, so the
    // common no-carrier case hands it through without the copy
    // `tag_read_carrier_text` makes for its borrowed input.
    tag_read_carrier_string(trimmed)
}

fn trim_read_input_literal(
    mut input: String,
    delimiter: char,
    word_first_byte: Option<u8>,
    char_limit: Option<usize>,
    exact_char_limit: bool,
    _escape_aware: bool,
    raw: bool,
) -> String {
    if !exact_char_limit {
        // GNU builtins/read.def read_builtin: only the delimiter itself is
        // removed from the line — WSL 5.3.0 baseline: `printf 'a\r\n' | read x`
        // yields "a\r" and `printf 'a\r' | read x` yields "a\r" too. The '\r'
        // stripping is the Windows CRT-text-mode compensation (native tools
        // emit CRLF); on unix it would eat legal filename bytes.
        // The needle covers the raw-byte transport form; a byte-locale
        // high-byte delimiter travels as the single-byte marker form
        // (rubash#2662), and a multibyte delimiter character
        // (rubash#1062) travels as the literal char, so fall back
        // through both when the earlier form is absent. In a
        // non-raw read the split point is the first UNESCAPED delimiter:
        // an escaped one is record data — for a custom delimiter
        // (rubash#1300) and for the newline continuation alike
        // (rubash#1328: the naive split cut `a\\<LF>zz<LF>` to `a\\`).
        let needle = read_delimiter_needle(delimiter);
        let single = read_delimiter_single_form(delimiter, word_first_byte);
        let split_at = if raw {
            input
                .split_once(&needle)
                .or_else(|| single.as_deref().and_then(|form| input.split_once(form)))
                .or_else(|| input.split_once(delimiter))
                .map(|(before, _)| before.len())
        } else {
            find_unescaped_read_delimiter(&input, &needle, delimiter, word_first_byte)
                .map(|before| before.len())
        };
        if let Some(at) = split_at {
            input = if cfg!(windows) {
                input[..at].trim_end_matches('\r').to_string()
            } else {
                input[..at].to_string()
            };
        } else if delimiter == '\n' {
            // NOTE (Windows): this also drops a lone trailing '\r' that is
            // real data. The permissive pop is load-bearing there: the
            // pty/pipe readers stop at the delimiter and hand the line over
            // without its '\n', so a CRLF terminator arrives here as a bare
            // trailing '\r' and can only be recognised by this pop.
            // Tightening it needs those readers to report whether the
            // delimiter they consumed was preceded by a '\r'; until then the
            // CRLF case wins over the lone-CR case (wave-2). Unix strips the
            // '\n' delimiters only, per the GNU baseline above.
            while input.ends_with('\n') || (cfg!(windows) && input.ends_with('\r')) {
                input.pop();
            }
        }
    }

    if let Some(limit) = char_limit {
        if !raw {
            // GNU builtins/read.def counts the -n/-N budget in
            // POST-ESCAPE characters: the read loop processes `\x` inline
            // and increments nr per character it APPENDS, so an escape
            // pair costs one unit and a backslash-newline continuation
            // costs zero (rubash#1328). Truncating the raw record by raw
            // units both stops early and cuts pairs in half.
            return truncate_read_post_escape(&input, limit);
        }
        if crate::locale::is_multi_byte() {
            return truncate_read_units(&input, limit);
        }
        return truncate_read_input_bytes(input, limit);
    }

    input
}

/// Truncate a record to `limit` POST-ESCAPE units (see the call site):
/// a `\x` pair is one unit and stays whole, a `\<newline>` continuation
/// is zero units, a dangling trailing `\` counts as one unit, and a
/// raw-byte marker pair is one unit as in truncate_read_units
/// (rubash#1328, rubash#714).
fn truncate_read_post_escape(input: &str, limit: usize) -> String {
    // rubash#3785: in a single-byte locale the -n/-N budget counts BYTES
    // (GNU builtins/read.def:851,874 — read_mbchar runs only when
    // mb_cur_max > 1; with MB_CUR_MAX == 1 every byte is one unit,
    // read.def:880-886), so the record is cut in the decoded byte domain
    // whatever the transport spelling: a literal multibyte character costs
    // as many units as its bytes, and a cut can land mid-character (the
    // dangling lead byte rides as a raw-byte marker, exactly like the
    // marker-spelled input below). The character walk underneath is the
    // multibyte-locale shape only.
    if !crate::locale::is_multi_byte()
        || input.chars().any(|ch| ch as u32 == RAW_BYTE_MARKER_ESCAPE)
    {
        // The record carries raw bytes: count in the decoded byte
        // domain, where an escaped or plain unit is one read_mbchar
        // consumption (rubash#3294) — the text walk below counts each
        // raw-byte marker pair of an invalid sequence separately and
        // can also split an escape pair at the sentinel. Inputs
        // without raw bytes keep the text walk exactly.
        let bytes = substitution_metadata::decode_raw_byte_markers(input.as_bytes());
        let multi_byte = crate::locale::is_multi_byte();
        let mut pos = 0usize;
        let mut units = 0usize;
        let mut escaped = false;
        while pos < bytes.len() {
            if units >= limit {
                return substitution_metadata::bytes_to_shell_text(&bytes[..pos]);
            }
            let byte = bytes[pos];
            if escaped {
                let len = decoded_unit_len(&bytes, pos, multi_byte);
                if !(len == 1 && byte == b'\n') {
                    units += 1;
                }
                escaped = false;
                pos += len;
            } else if byte == b'\\' {
                escaped = true;
                pos += 1;
            } else {
                pos += decoded_unit_len(&bytes, pos, multi_byte);
                units += 1;
            }
        }
        return input.to_string();
    }
    let mut units = 0usize;
    let mut chars = input.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if units == limit {
            return input[..index].to_string();
        }
        if ch == '\\' {
            match chars.next() {
                // Line continuation: appends nothing, costs nothing.
                Some((_, '\n')) => {}
                // Escaped character (or marker payload byte): the pair
                // is one stored character.
                Some(_) => units += 1,
                // Dangling backslash at end of record: stored as-is.
                None => units += 1,
            }
            continue;
        }
        if ch as u32 == RAW_BYTE_MARKER_ESCAPE {
            if let Some(&(_, payload)) = chars.peek() {
                let code = payload as u32;
                if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&code) {
                    chars.next();
                }
            }
        }
        units += 1;
    }
    input.to_string()
}

/// Truncate transport text to `limit` decoded units. One raw-byte marker
/// pair (E000 + E001..=E100) is a single input byte and must consume one
/// unit and stay whole, so a `-n`/`-N` cut can never land inside the pair
/// (rubash#714). GNU builtins/read.def counts one per decoded character —
/// read.def:874 `read_mbchar` consumes a multibyte character whole,
/// read.def:884 `nr++`, read.def:886 `if (nchars > 0 && nr >= nchars)
/// break;` — so in a multibyte locale the tagged pair is one character.
/// This matches `read_split::logical_units`, the buffered splitter's walk.
fn truncate_read_units(input: &str, limit: usize) -> String {
    if input.chars().any(|ch| ch as u32 == RAW_BYTE_MARKER_ESCAPE) {
        // The record carries raw bytes: the unit is one read_mbchar
        // consumption over the decoded byte stream (rubash#3294), so
        // an invalid sequence's marker pairs count once, not once per
        // byte. Inputs without raw bytes keep the text walk exactly.
        let bytes = substitution_metadata::decode_raw_byte_markers(input.as_bytes());
        let mut pos = 0usize;
        let mut units = 0usize;
        while pos < bytes.len() && units < limit {
            pos += decoded_unit_len(&bytes, pos, true);
            units += 1;
        }
        if pos >= bytes.len() {
            return input.to_string();
        }
        return substitution_metadata::bytes_to_shell_text(&bytes[..pos]);
    }
    let mut units = 0usize;
    let mut chars = input.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        if units == limit {
            return input[..index].to_string();
        }
        if ch as u32 == RAW_BYTE_MARKER_ESCAPE {
            if let Some(&(_, payload)) = chars.peek() {
                let code = payload as u32;
                if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&code) {
                    chars.next();
                }
            }
        }
        units += 1;
    }
    input.to_string()
}

/// `read -n N` caps the read at N *bytes* in a single-byte locale (GNU
/// builtins/read.def + lib/sh/input.c: maxchars is a byte count while
/// MB_CUR_MAX is 1), and unlike the character walk it does not back off to a
/// character boundary, so the cut can leave a dangling multibyte lead byte
/// behind. Keep that byte as a raw byte instead of dropping it, which is what
/// makes intl1.sub print `-абв-(5)` rather than `-абвгд-(5)`.
fn truncate_read_input_bytes(input: String, limit: usize) -> String {
    let raw = if char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
        .is_some_and(|sentinel| input.contains(sentinel))
    {
        crate::executor::substitution_metadata::decode_raw_byte_markers(input.as_bytes())
    } else {
        input.as_bytes().to_vec()
    };
    if raw.len() <= limit {
        return input;
    }
    crate::executor::substitution_metadata::bytes_to_shell_text(&raw[..limit])
}

pub(in crate::executor) fn unescape_read_backslashes(input: &str) -> String {
    let mut output = String::new();
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            output.push(ch);
            continue;
        }

        match chars.next() {
            Some('\n') => {}
            Some('\r') if chars.peek() == Some(&'\n') => {
                chars.next();
            }
            Some(next) => output.push(next),
            None => {}
        }
    }
    output
}

pub(in crate::executor) fn split_read_array_words(line: &str, ifs: Option<&str>) -> Vec<String> {
    match ifs {
        Some("/") => line.split('/').map(str::to_string).collect(),
        // GNU read.def assigns -a words through the same field-splitting
        // rules as scalar names: interior empty fields bounded by
        // non-whitespace IFS delimiters are kept (`IFS=: read -a A` on
        // `:::` yields three empty elements). A set-but-empty IFS is not
        // the default: read.def:969 hands the line to list_string
        // (subst.c:3119) with the ambient IFS, and an empty IFS disables
        // splitting entirely — the whole line is one field, which
        // split_read_field_ranges already encodes for "" (rubash#1713).
        // Only an UNSET IFS takes the default whitespace split.
        // Value-level production (read_split::read_array_raw_values):
        // in a single-byte locale the split belongs to the byte
        // domain, where the ranges can fall inside a multibyte
        // character and slicing this line would drop the empty
        // fields (rubash#3191).
        Some(ifs) => crate::executor::read_split::read_array_raw_values(line, ifs),
        None => line.split_whitespace().map(str::to_string).collect(),
    }
}

pub(in crate::executor) fn split_read_array_words_with_backslashes(
    line: &str,
    ifs: Option<&str>,
) -> Vec<String> {
    match ifs {
        Some("/") => split_escaped_words(line, '/'),
        // GNU read.def:972-979: the -a path runs list_string over the
        // CTLESC-protected line and dequote_list afterwards — escaped IFS
        // characters stay inside the element and the backslash is dropped.
        // The raw slice here kept the backslash (rubash#397); the scalar
        // field_value helper performs the same escape-aware split + unescape.
        // A set-but-empty IFS disables splitting (one field, escapes still
        // processed) exactly as in the raw path above (rubash#1713); only
        // an unset IFS falls back to whitespace splitting.
        Some(ifs) => crate::executor::read_split::read_array_field_values(line, ifs),
        None => split_escaped_words_on_whitespace(line),
    }
}

pub(in crate::executor) fn split_escaped_words_on_whitespace(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\n') => {}
                Some('\r') if chars.peek() == Some(&'\n') => {
                    chars.next();
                }
                Some(next) => current.push(next),
                None => {}
            }
            continue;
        }

        if ch.is_whitespace() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            continue;
        }

        current.push(ch);
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

pub(in crate::executor) fn split_escaped_words(line: &str, separator: char) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\n') => {}
                Some('\r') if chars.peek() == Some(&'\n') => {
                    chars.next();
                }
                Some(next) => current.push(next),
                None => {}
            }
            continue;
        }

        if ch == separator {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            continue;
        }

        current.push(ch);
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

impl Executor {
    pub(in crate::executor) fn assign_read_scalar_names(
        &mut self,
        names: &[String],
        line: &str,
        raw: bool,
        diag: &mut Diag,
    ) -> i32 {
        self.assign_read_scalar_names_with_field_count(names, line, raw, names.len(), diag)
    }

    /// rubash#776: GNU read.def under `-N` binds the record to the FIRST
    /// name verbatim — no IFS splitting and no leading/trailing whitespace
    /// strip — and leaves the remaining names empty. Probes against GNU
    /// 5.3.0 with `printf 'AB\nC'`:
    ///
    ///   read -N3 a   -> a=`AB\n`     (the delimiter is data here)
    ///   read -N3 a b -> a=`AB\n`, b=""
    ///   read -N5 a b on `AB CD` -> a=`AB CD`, b=""   (no splitting)
    ///   read -N6 a on `  AB  `  -> a=`  AB  `        (no strip)
    ///   read -n3 a   -> a=`AB`                       (-n splits/strips)
    ///
    /// Backslash handling still applies without -r (`A\\B` -> `A\B`).
    pub(in crate::executor) fn assign_read_exact_names(
        &mut self,
        names: &[String],
        line: &str,
        raw: bool,
        diag: &mut Diag,
    ) -> i32 {
        let value = if raw {
            line.to_string()
        } else {
            unescape_read_backslashes(line)
        };
        // rubash#4391: the exact bind skips IFS splitting, so it also
        // skipped the split path's byte-domain normalization
        // (read_split::byte_domain_value, rubash#2819): in a single-byte
        // locale the byte transports serve one raw-byte marker per high
        // byte, and the un-normalized record reached the variable as
        // per-byte markers -- each then encoded as its own Latin-1 code
        // point at the argv boundary, where GNU binds the record bytes
        // (a valid UTF-8 sequence re-forms its character). Normalize
        // through the same route, under the same gate as
        // read_byte_domain (single-byte locale, non-ASCII involved);
        // multibyte locales and pure-ASCII records are untouched.
        // Perf (read dossier H5): test the cheap ASCII property first so
        // the locale lookup runs only for records that can need it.
        let value = if !value.is_ascii() && !crate::locale::is_multi_byte_active() {
            crate::executor::read_split::byte_domain_value(&value)
        } else {
            value
        };
        let mut status = 0i32;
        for (index, name) in names.iter().enumerate() {
            let value = if index == 0 {
                value.clone()
            } else {
                String::new()
            };
            // GNU read.def:1156 bind_read_variable: an att_noassign
            // target (ASSIGN_DISALLOWED) fails the bind like a readonly
            // one but silently (rubash#2369).
            if self.assignment_target_is_noassign(name) || !self.bind_read_name(name, value, diag) {
                status = if index + 1 < names.len() { 2 } else { 1 };
                break;
            }
        }
        status
    }

    pub(in crate::executor) fn assign_read_scalar_names_with_field_count(
        &mut self,
        names: &[String],
        line: &str,
        raw: bool,
        field_count: usize,
        diag: &mut Diag,
    ) -> i32 {
        if names.len() == 1 && field_count == 0 {
            let value = if raw {
                line.to_string()
            } else {
                unescape_read_backslashes(line)
            };
            // GNU read.def bind_read_variable: success -> EXECUTION_SUCCESS;
            // failure of the last (only) name -> EXECUTION_FAILURE.
            // An att_noassign target fails silently (rubash#2369).
            return if !self.assignment_target_is_noassign(&names[0])
                && self.bind_read_name(&names[0], value, diag)
            {
                0
            } else {
                1
            };
        }

        let ifs = self
            .shell_state
            .env_vars
            .get("IFS")
            .map(String::as_str)
            .unwrap_or(" \t\n");
        let fields = if raw {
            read_scalar_fields(line, field_count, ifs)
        } else {
            read_scalar_fields_with_backslashes(line, field_count, ifs)
        };
        // GNU read.def:1075-1081 + 1139-1140: bind_read_variable returns NULL
        // for readonly/disallowed vars.  A middle variable failure returns
        // EX_MISCERROR (2); the last variable failure returns
        // EXECUTION_FAILURE (1).  Stop the loop on first failure (GNU does
        // not bind subsequent names after a readonly failure).
        let mut status = 0i32;
        let mut fields = fields.into_iter();
        for (index, name) in names.iter().enumerate() {
            let value = fields.next().unwrap_or_default();
            // GNU read.def:1156 bind_read_variable: an att_noassign
            // target fails the bind like a readonly one but silently
            // (rubash#2369).
            if self.assignment_target_is_noassign(name) || !self.bind_read_name(name, value, diag) {
                status = if index + 1 < names.len() { 2 } else { 1 };
                break;
            }
        }
        status
    }

    fn bind_read_name(&mut self, name: &str, value: String, diag: &mut Diag) -> bool {
        (name.ends_with(']') && self.try_read_element(name, &value))
            || self.apply_shell_assignment_command("read", name, value, Some(diag))
    }
}
