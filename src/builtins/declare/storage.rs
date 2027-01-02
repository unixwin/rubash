use crate::executor::markers::STORAGE_WORD_PREFIX;
mod array;
mod assoc;
mod render;
mod words;

pub(in crate::builtins) use array::append_array_value;
pub(in crate::builtins) use array::{
    fold_indexed_storage_dupes, format_indexed_array_storage, indexed_array_entries,
};
pub(in crate::builtins) use assoc::append_assoc_scalar_append_value;
pub(in crate::builtins) use assoc::append_assoc_value;
pub(in crate::builtins) use assoc::{format_assoc_storage, parse_assoc_words};
pub(super) use assoc::{quote_assoc_key, quote_assoc_storage_value};
pub(super) use words::{
    parse_array_tokens, split_indexed_tagged_token, split_storage_words, token_needs_indexed_split,
    unquote_storage_value,
};

/// GNU arrayfunc.c:710-743 `assign_compound_array_list` seeds a compound
/// append from the target's live ARRAY object (`a = array_cell (var)` at
/// :710, `last_ind = array_max_index (a) + 1` at :743), so `name+=(...)`
/// continues the CURRENT element list. Two states both render the mirror as
/// the empty string but are NOT the same array:
///
/// * a variable declared without a value (`declare -a a`, GNU
///   att_invisible; rubash `DECLARED_UNSET_VARS`) or absent has an EMPTY
///   array object, so the first appended element lands at index 0; and
/// * a plain scalar, including `a=""`, is an implicit array whose element 0
///   is that scalar (variables.c `convert_var_to_array` keeps it), so the
///   append must start at index 1 and preserve `[0]=""`.
///
/// The mirror alone cannot tell them apart, so the caller passes the
/// declared-unset state. With it clear, an empty mirror means "element 0 is
/// the empty scalar" and is preserved; otherwise the baseline is the empty
/// render `()`.
pub(in crate::builtins) fn append_baseline_mirror(
    current: Option<&str>,
    declared_unset: bool,
) -> String {
    match current {
        Some(value) if !value.is_empty() || !declared_unset => value.to_string(),
        _ => "()".to_string(),
    }
}

pub(super) fn format_array_value(value: &str) -> String {
    let mut out = String::new();
    push_array_value(&mut out, value);
    out
}

pub(super) fn push_array_value(out: &mut String, value: &str) {
    if let Some(rendered) = value.strip_prefix(STORAGE_WORD_PREFIX) {
        // Canonical storage IS the display text; one scan proves it.
        if render::indexed_storage_is_display(rendered) {
            out.push_str(rendered);
            return;
        }
        // rubash#616: fold transient duplicates from the append-updated
        // write path (identity on canonical mirrors).
        out.push_str(&fold_indexed_storage_dupes(value, rendered));
        return;
    }

    let elements = parse_array_words(value);
    if elements.is_empty() {
        out.push_str("([0]=");
        out.push_str(&quote_array_element_value(value));
        out.push(')');
        return;
    }

    out.push('(');
    for (index, element) in elements.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(&format!("[{index}]="));
        out.push_str(&quote_array_element_value(element));
    }
    out.push(')');
}

pub(super) fn format_assoc_value(value: &str, nbuckets: usize) -> String {
    let mut out = String::new();
    push_assoc_value(&mut out, value, nbuckets);
    out
}

pub(super) fn push_assoc_value(out: &mut String, value: &str, nbuckets: usize) {
    if !render::push_assoc_display(value, nbuckets, out) {
        push_assoc_value_parsed(out, value, nbuckets);
    }
}

/// The reference path: parse, fold duplicates, order and re-quote.
fn push_assoc_value_parsed(out: &mut String, value: &str, nbuckets: usize) {
    let entries = parse_assoc_words(value);
    if entries.is_empty() {
        if value == "()" {
            out.push_str("()");
        } else {
            out.push_str("([0]=");
            push_quoted_value(out, value);
            out.push_str(" )");
        }
        return;
    }

    // print_assoc_assignment walks the hash table: bucket order with
    // head-insertion chains (hashlib.c). The general order helper replaces
    // the previous per-test hardcoded key sequences.
    out.push('(');
    for (_, (key, entry_value)) in crate::executor::bash_assoc_order(&entries, nbuckets) {
        out.push('[');
        out.push_str(&quote_assoc_display_key(&key));
        out.push_str("]=");
        out.push_str(&quote_declare_display_value(&entry_value));
        out.push(' ');
    }
    out.push(')');
}

/// A scalar in its `declare -p` quoting (see `quote_declare_value`).
pub(super) fn push_quoted_value(out: &mut String, value: &str) {
    if !render::push_ascii_quoted(out, value) {
        out.push_str(&quote_declare_value(value));
    }
}

pub(super) fn parse_array_words(value: &str) -> Vec<String> {
    let Some(inner) = value
        .strip_prefix('(')
        .and_then(|value| value.strip_suffix(')'))
    else {
        return vec![value.to_string()];
    };
    inner.split_whitespace().map(str::to_string).collect()
}

pub(super) fn is_noassign_bash_array(name: &str) -> bool {
    let name = name.split_once('[').map(|(name, _)| name).unwrap_or(name);
    // GNU att_noassign carriers (variables.c:1839/1886/1889-1893):
    // FUNCNAME, GROUPS, BASH_ARGC, BASH_ARGV, BASH_SOURCE, BASH_LINENO
    // (rubash#2369). Twin of executor::arrays::is_noassign_bash_array —
    // same six carriers; keep the name sets in sync. The sever-aware
    // live verdict is single-pointed in
    // executor::is_live_noassign_bash_array (rubash#4060).
    matches!(
        name,
        "BASH_ARGC" | "BASH_ARGV" | "BASH_LINENO" | "BASH_SOURCE" | "FUNCNAME" | "GROUPS"
    )
}
pub(super) fn eval_arith_value(value: &str) -> i128 {
    value
        .split('+')
        .map(|part| {
            let part = part.trim();
            // GNU expr.c: hex (0x...), octal (0...), and decimal literals
            // are all valid in array subscripts (arrayfunc.c:753
            // assign_compound_array_list calls evalexp, the full
            // arithmetic evaluator). The previous split-on-'+' parser
            // only handled decimal, so [0x0020] evaluated to 0 and
            // every hex-subscripted element landed at index 0
            // (unicode1.sub C_UTF_8 array).
            if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
                i128::from_str_radix(hex, 16).unwrap_or(0)
            } else if part.len() > 1
                && part.starts_with('0')
                && part.bytes().all(|b| b.is_ascii_digit())
            {
                i128::from_str_radix(part, 8).unwrap_or(0)
            } else {
                part.parse::<i128>().unwrap_or(0)
            }
        })
        .sum()
}

/// GNU make_variable_value (variables.c:2905): a value bound to an
/// integer-attributed variable is evaluated with the FULL evalexp
/// (expr.c) — variables, `*`/`-`/`**`, parentheses and all. The
/// subscript-shaped subset in `eval_arith_value` above is NOT that
/// evaluator (rubash#1617: `declare -ia a=('2*3')` stored 0).
/// rubash#4323: this used to rebuild a VarTable from the plain value
/// map on every call (`VarTable::from_values(env_vars.clone())`) —
/// an O(#variables) rebuild per element evaluation. Every caller in
/// the declare flow already holds the typed table, so it is passed
/// directly and the conditional entry's seeded scratch does the rest.
pub(super) fn eval_integer_value(
    value: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> i128 {
    crate::executor::arithmetic::eval_conditional_arith_value(value, env_vars).unwrap_or(0)
}

/// Output boundary: stored values arrive as transport text (C0 carriers,
/// PUA sentinels, E400 literal-char escapes). GNU prints the decoded
/// value (subst.c:4807 dequote_string → strtrans.c ansic_quote), so
/// decode to user-visible text before display quoting; the $'...' arm
/// decodes raw-byte markers internally already.
fn display_text(value: &str) -> String {
    crate::locale::decode_to_visible_text(value)
}

pub(super) fn quote_declare_value(value: &str) -> String {
    // setattr.def:528-531 (show_var_attributes):
    //   if (ansic_shouldquote (value_cell (var)))
    //     x = ansic_quote (value_cell (var), 0, (int *)0);
    //   else
    //     x = sh_double_quote (value_cell (var));
    // gnu_ansic_quote is the faithful port of strtrans.c::ansic_quote and
    // already carries the $'...' shell, so there is no separate private
    // renderer here. A previous version had its own quote_ansi_c copy whose
    // named-escape arm pushed the real character instead of the escape
    // spelling ('\n' -> push "\n" rather than "\\n"), so `n=$'a\nb'` was
    // printed with a literal newline where GNU prints $'a\nb'.
    // GNU's ansic_shouldquote tests the dequoted value; stored carrier
    // bytes (CTLESC protection pairs) are transport, not data, so decode
    // to visible text first or a quoted `']'` renders as $'\'\x11]'.
    // Values carrying raw-byte marker pairs quote from the byte view
    // instead (same contract as quote_array_element_value below):
    // decoding to visible text would materialize the marker's Unicode
    // scalar and ansic_quote would re-encode it as UTF-8 octal escapes —
    // `$'\x81'` rendered as $'\302\201' where GNU strtrans.c ansic_quote
    // escapes the single byte 0x81 as \201 (rubash#540).
    // Only a genuine E000+payload pair marks stored raw bytes: a literal
    // user U+E000 is printable data (GNU renders `x="<E000>"`), so the
    // byte-view path gates on has_raw_byte_marker_pair (rubash#1060).
    if render::is_printable_ascii(value) {
        return quote_plain(value);
    }
    if crate::executor::substitution_metadata::has_raw_byte_marker_pair(value) {
        return crate::executor::ansic_quote(value);
    }
    let visible = display_text(value);
    // rubash#3921: the visible text is DECODED text — a lone U+E000 in
    // it (folded from an E400 pair) is user data, not a marker
    // introducer, but the byte-view quoters below and the stdout sink
    // both decode marker pairs exactly once, so feeding them the
    // visible text would fold U+E000 + a payload-range char into a
    // byte (`declare -p` showed `$'\000'` for a stored U+E000 U+E001).
    // Re-spell the visible text as transport text (E400-escape the
    // marker zone) so the exactly-once decode yields the visible
    // chars; the CTLESC/DATA decoding display_text already did stays
    // in force because those chars are outside the marker zone.
    let transport =
        crate::executor::substitution_metadata::escape_marker_zone_chars_for_display(&visible);
    if gnu_ansic_shouldquote(&transport) {
        return gnu_ansic_quote(&transport);
    }
    format!("\"{}\"", quote_double(&transport))
}

/// Printable ASCII without a character that is special inside `"..."`: such
/// text holds no carrier and no escape, so its quoted form is itself.
pub(super) fn is_plain_printable(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| matches!(byte, b' '..=b'~') && !matches!(byte, b'\\' | b'"' | b'$' | b'`'))
}

/// array.c array_to_assign element rule (964-968, same pair in
/// array_to_kvpair 911-915): $'...' for values holding non-printing
/// characters (ansic_shouldquote), sh_double_quote otherwise. Indexed
/// array element renders follow array.c, not the scalar setattr.def rule.
pub(super) fn quote_array_element_value(value: &str) -> String {
    if is_plain_printable(value) {
        return format!("\"{value}\"");
    }
    // Genuine control bytes ride in storage as U+E000 raw-byte marker pairs
    // (e.g. `local arr=($'\021!')`). Decoding them to visible text first
    // would materialize raw C0 bytes — including \x11, which the output
    // boundary's golden carrier assert treats as a CTLESC leak — before
    // gnu_ansic_quote re-escapes them. Quote straight from the byte view
    // instead (the same boundary executor/arrays/storage.rs ansic_quote
    // uses for storage rendering), so the element renders as $'\021!'
    // exactly like GNU array_to_assign.
    if render::is_printable_ascii(value) {
        return quote_plain(value);
    }
    if crate::executor::substitution_metadata::has_raw_byte_marker_pair(value) {
        return crate::executor::ansic_quote(value);
    }
    let visible = display_text(value);
    // rubash#3921: re-spell as transport text before the byte-view
    // quoters (see quote_declare_value) — a lone U+E000 in the visible
    // text is user data and must not be re-folded into a byte.
    let transport =
        crate::executor::substitution_metadata::escape_marker_zone_chars_for_display(&visible);
    if gnu_ansic_shouldquote(&transport) {
        return gnu_ansic_quote(&transport);
    }
    format!("\"{}\"", quote_double(&transport))
}

/// Storage roundtrip for element values: decode the full escape set
/// ansic_quote emits (named C escapes, escaped backslash/quote and
/// three-digit octal); other storage forms pass through
/// unquote_storage_value.
pub(super) fn decode_ansic_storage_value(value: &str) -> String {
    if let Some(inner) = value
        .strip_prefix("$'")
        .and_then(|value| value.strip_suffix('\''))
    {
        return decode_ansic_escapes(inner);
    }
    unquote_storage_value(value)
}

fn decode_ansic_escapes(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'\\' && index + 1 < bytes.len() {
            let escape = bytes[index + 1];
            index += 2;
            match escape {
                b'E' => out.push(0x1b),
                b'a' => out.push(0x07),
                b'b' => out.push(0x08),
                b't' => out.push(0x09),
                b'n' => out.push(0x0a),
                b'v' => out.push(0x0b),
                b'f' => out.push(0x0c),
                b'r' => out.push(0x0d),
                b'\\' => out.push(b'\\'),
                b'\'' => out.push(b'\''),
                b'0'..=b'7' => {
                    let mut decoded = (escape - b'0') as u32;
                    let mut digits = 1;
                    while digits < 3 && index < bytes.len() && matches!(bytes[index], b'0'..=b'7') {
                        decoded = decoded * 8 + (bytes[index] - b'0') as u32;
                        digits += 1;
                        index += 1;
                    }
                    out.push(decoded as u8);
                }
                other => {
                    out.push(b'\\');
                    out.push(other);
                }
            }
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    // Carrier-range bytes (0x14..=0x1f) must reach readers pair-encoded like
    // scalar assignment storage (bytes_to_assignment_shell_text); a raw
    // control byte would alias IFS_GLUE/DATA_DQUOTE/QUOTED_WORD_PREFIX and
    // compare unequal to the same byte held in a scalar (unicode1.sub).
    crate::executor::substitution_metadata::bytes_to_assignment_shell_text(&out)
}

/// The quoted form of printable ASCII, which every decode and re-spell
/// step of the quoters leaves alone in any locale.
fn quote_plain(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    render::push_double_quoted(&mut quoted, value);
    quoted
}

pub(super) fn quote_double(value: &str) -> String {
    let mut quoted = String::new();
    for ch in value.chars() {
        match ch {
            '\\' | '"' | '$' | '`' => {
                quoted.push('\\');
                quoted.push(ch);
            }
            _ => quoted.push(ch),
        }
    }
    quoted
}

// ---- GNU declare -p display quoting (assoc.c assoc_to_assign) -------------

/// strtrans.c ansic_shouldquote (341-361): `$'...'` quoting is needed
/// when the string holds a non-printing byte. Delegates to the executor's
/// byte-stream implementation so raw-byte markers decode before the test
/// (a stored 0xA2 is a PUA wide char that `char::is_control` would pass).
fn gnu_ansic_shouldquote(value: &str) -> bool {
    crate::executor::ansic_shouldquote(value)
}

/// strtrans.c ansic_quote (230-308): the `$'...'` form over the raw byte
/// stream — named escapes, `\\`/`\'` escaped, printable bytes literal,
/// every other byte a three-digit octal escape.
fn gnu_ansic_quote(value: &str) -> String {
    crate::executor::ansic_quote(value)
}

/// shquote.c sh_contains_shell_metas: shell metacharacters force quoting of
/// a bare assoc key. `~` is special only at the start or after `=`/`:` and
/// `#` only at the start of the key.
fn gnu_sh_contains_shell_metas(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    for (index, ch) in chars.iter().enumerate() {
        match ch {
            ' ' | '\t' | '\n' | '\'' | '"' | '\\' | '|' | '&' | ';' | '(' | ')' | '<' | '>'
            | '!' | '{' | '}' | '*' | '[' | '?' | ']' | '^' | '$' | '`' => return true,
            '~' => {
                if index == 0 || chars[index - 1] == '=' || chars[index - 1] == ':' {
                    return true;
                }
            }
            '#' if index == 0 => {
                return true;
            }
            _ => {}
        }
    }
    false
}

/// assoc.c assoc_to_assign key rule: `$'...'` for non-printing keys,
/// double quotes for keys with shell metas, double quotes for a bare `*`
/// or `@` key (ALL_ELEMENT_SUB), otherwise the bare key.
fn quote_assoc_display_key(key: &str) -> String {
    // Raw bytes quote from the byte view (see quote_array_element_value).
    if crate::executor::substitution_metadata::has_raw_byte_marker_pair(key) {
        return crate::executor::ansic_quote(key);
    }
    let key = display_text(key);
    // rubash#3921: re-spell as transport text before the byte-view
    // quoters (see quote_declare_value) — a lone U+E000 in the visible
    // text is user data and must not be re-folded into a byte; the
    // bare-key return below is also transport text for the same
    // reason (the stdout sink decodes exactly once).
    let key = crate::executor::substitution_metadata::escape_marker_zone_chars_for_display(&key);
    if gnu_ansic_shouldquote(&key) {
        return gnu_ansic_quote(&key);
    }
    if gnu_sh_contains_shell_metas(&key) {
        return format!("\"{}\"", quote_double(&key));
    }
    if key.len() == 1 && matches!(key.as_str(), "*" | "@") {
        return format!("\"{key}\"");
    }
    key
}

/// assoc.c assoc_to_assign value rule (setattr.def:528 uses the same pair
/// for scalars): `$'...'` when the value has non-printing characters,
/// otherwise always double quotes.
fn quote_declare_display_value(value: &str) -> String {
    if render::is_printable_ascii(value) {
        return quote_plain(value);
    }
    // Raw bytes quote from the byte view (see quote_array_element_value).
    if crate::executor::substitution_metadata::has_raw_byte_marker_pair(value) {
        return crate::executor::ansic_quote(value);
    }
    let visible = display_text(value);
    // rubash#3921: re-spell as transport text before the byte-view
    // quoters (see quote_declare_value) — a lone U+E000 in the visible
    // text is user data and must not be re-folded into a byte.
    let transport =
        crate::executor::substitution_metadata::escape_marker_zone_chars_for_display(&visible);
    if gnu_ansic_shouldquote(&transport) {
        return gnu_ansic_quote(&transport);
    }
    format!("\"{}\"", quote_double(&transport))
}
