//! One-pass `declare -p` rendering straight from canonical array storage.
//!
//! WHITELIST: only the exact shapes the storage writers emit are rendered
//! here. Any other byte or token (a transport carrier, a U+E000..U+FFFF
//! char, a bare substitution opener, an unusual separator) declines the
//! whole value, and the caller falls back to the parse-and-requote path
//! that defines the behaviour.

use super::{decode_ansic_storage_value, quote_assoc_display_key, quote_declare_display_value};

/// Printable ASCII that is literal in every storage and display form.
const PLAIN: u8 = 1;
/// Printable ASCII that may stand unescaped inside `"..."`.
const IN_DQUOTE: u8 = 2;
/// Never a reason to quote an assoc key, at any position.
const KEY_BARE: u8 = 4;

const CLASS: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut byte = 0x20usize;
    while byte <= 0x7e {
        let b = byte as u8;
        if !matches!(b, b'"' | b'\\' | b'$' | b'`') {
            table[byte] |= IN_DQUOTE;
            if !matches!(b, b' ' | b'\'') {
                table[byte] |= PLAIN;
                if b.is_ascii_alphanumeric()
                    || matches!(
                        b,
                        b'_' | b'-' | b'.' | b',' | b'/' | b':' | b'=' | b'+' | b'%'
                    )
                {
                    table[byte] |= KEY_BARE;
                }
            }
        }
        byte += 1;
    }
    table
};

#[inline]
fn has_class(byte: u8, class: u8) -> bool {
    CLASS[byte as usize] & class != 0
}

/// Whether every byte is printable ASCII: such text holds no carrier, no
/// marker and nothing ansic_shouldquote reacts to, in any locale.
#[inline]
pub(super) fn is_printable_ascii(value: &str) -> bool {
    value.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
}

/// `sh_double_quote`: wrap in `"` and escape `"`, `\`, `$` and `` ` ``.
pub(super) fn push_double_quoted(out: &mut String, value: &str) {
    out.push('"');
    let mut copied = 0;
    for (index, byte) in value.bytes().enumerate() {
        if matches!(byte, b'"' | b'\\' | b'$' | b'`') {
            out.push_str(&value[copied..index]);
            out.push('\\');
            copied = index;
        }
    }
    out.push_str(&value[copied..]);
    out.push('"');
}

/// Quote ASCII text as `declare -p` does: `$'...'` when it holds a control
/// byte, else `"..."`. False, with nothing pushed, for a high-bit byte
/// (locale-dependent) or a control byte with transport meaning.
pub(super) fn push_ascii_quoted(out: &mut String, value: &str) -> bool {
    let mut control = false;
    for byte in value.bytes() {
        match byte {
            0x20..=0x7e => {}
            // 0x03 marks a deferred compound body.
            0x01 | 0x02 | 0x04..=0x0b | 0x0d | 0x7f => control = true,
            _ => return false,
        }
    }
    if !control {
        push_double_quoted(out, value);
        return true;
    }
    out.push_str("$'");
    for byte in value.bytes() {
        match byte {
            0x07 => out.push_str("\\a"),
            0x08 => out.push_str("\\b"),
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            0x0b => out.push_str("\\v"),
            b'\r' => out.push_str("\\r"),
            b'\\' => out.push_str("\\\\"),
            b'\'' => out.push_str("\\'"),
            0x20..=0x7e => out.push(char::from(byte)),
            _ => {
                out.push('\\');
                for shift in [6, 3, 0] {
                    out.push(char::from(b'0' + ((byte >> shift) & 7)));
                }
            }
        }
    }
    out.push('\'');
    true
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Bare,
    /// `"..."`; the span excludes the quotes.
    Quoted,
    /// `$'...'`; the span includes the quoting.
    Ansic,
}

#[derive(Clone, Copy)]
struct Token {
    start: u32,
    end: u32,
    form: Form,
    /// Holds bytes >= 0x80 (never U+E000..U+FFFF).
    wide: bool,
    /// Holds a control byte, so the display form is `$'...'`.
    control: bool,
}

impl Token {
    fn new(start: usize, form: Form) -> Self {
        Token {
            start: start as u32,
            end: 0,
            form,
            wide: false,
            control: false,
        }
    }

    fn text<'a>(&self, storage: &'a str) -> &'a str {
        &storage[self.start as usize..self.end as usize]
    }

    /// Classify a byte that is not plain text at this position. False
    /// means it may have transport meaning, so the value must decline:
    /// leads 0xee/0xef cover every registry marker, and the C0 carriers
    /// are 0x0c, 0x0e and up.
    #[inline]
    fn admit(&mut self, byte: u8) -> bool {
        match byte {
            0xee | 0xef => return false,
            0x80..=0xff => self.wide = true,
            0x01..=0x0b | 0x0d | 0x7f => self.control = true,
            _ => return false,
        }
        true
    }
}

/// Scan `"..."` at `open`; returns the token and the offset past it.
#[inline]
fn scan_quoted(bytes: &[u8], open: usize) -> Option<(Token, usize)> {
    let mut token = Token::new(open + 1, Form::Quoted);
    let mut index = open + 1;
    loop {
        let byte = *bytes.get(index)?;
        if has_class(byte, IN_DQUOTE) {
            index += 1;
        } else if byte == b'"' {
            token.end = index as u32;
            return Some((token, index + 1));
        } else if byte == b'\\' {
            // The writers escape exactly these four, and the display form
            // repeats them verbatim.
            if !matches!(bytes.get(index + 1)?, b'"' | b'\\' | b'$' | b'`') {
                return None;
            }
            index += 2;
        } else if token.admit(byte) {
            index += 1;
        } else {
            return None;
        }
    }
}

/// Scan a bare word: up to `]` for a key, up to a space or the end for a
/// value. A nested `[` moves a key's close, so it declines.
#[inline]
fn scan_bare(bytes: &[u8], start: usize, key: bool) -> Option<(Token, usize)> {
    let mut token = Token::new(start, Form::Bare);
    let mut index = start;
    while let Some(&byte) = bytes.get(index) {
        if key {
            match byte {
                b']' => break,
                b'[' => return None,
                _ => {}
            }
        } else if byte == b' ' {
            break;
        }
        // A bare control byte could be whitespace to the splitter.
        if !has_class(byte, PLAIN) && (!token.admit(byte) || token.control) {
            return None;
        }
        index += 1;
    }
    if index == start {
        return None;
    }
    token.end = index as u32;
    Some((token, index))
}

/// Scan `$'...'` at `open`. The storage splitter closes the span at the
/// first `'`, escaped or not, and so must this.
#[inline]
fn scan_ansic(bytes: &[u8], open: usize) -> Option<(Token, usize)> {
    if bytes.get(open + 1) != Some(&b'\'') {
        return None;
    }
    let mut token = Token::new(open, Form::Ansic);
    let mut index = open + 2;
    loop {
        let byte = *bytes.get(index)?;
        if byte == b'\'' {
            token.end = index as u32 + 1;
            return Some((token, index + 1));
        }
        if !(0x20..=0x7e).contains(&byte) && !token.admit(byte) {
            return None;
        }
        index += 1;
    }
}

/// Strip the `"..."` escapes; the scan admitted no other backslash.
fn push_unescaped(out: &mut String, inner: &str) {
    let mut rest = inner;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        out.push_str(&rest[at + 1..at + 2]);
        rest = &rest[at + 2..];
    }
    out.push_str(rest);
}

/// The UTF-8 locale answer, read at most once per rendered value.
struct Locale(Option<bool>);

impl Locale {
    /// Whether ansic_shouldquote passes this text (no `$'...'` needed).
    fn printable(&mut self, wide: bool, control: bool, text: &str) -> bool {
        if control {
            return false;
        }
        !wide
            || (*self.0.get_or_insert_with(crate::locale::is_utf8)
                && !text.chars().any(crate::locale::is_glibc_cntrl))
    }
}

struct Entry {
    /// The decoded key: a span of `decoded` when the key was quoted,
    /// else of the storage itself.
    key: Token,
    value: Token,
    hash: u32,
    /// Next entry in the same bucket chain.
    next: u32,
}

impl Entry {
    fn key_text<'a>(&self, storage: &'a str, decoded: &'a str) -> &'a str {
        self.key.text(if self.key.form == Form::Quoted {
            decoded
        } else {
            storage
        })
    }
}

const NIL: u32 = u32::MAX;

/// The hash table `bash_assoc_order` documents: head-insertion chains.
struct Buckets {
    heads: Vec<u32>,
    /// One bit per non-empty bucket, so a small array in a 1024-bucket
    /// table is walked without visiting the empty ones.
    occupied: Vec<u64>,
}

impl Buckets {
    fn new(count: usize) -> Self {
        Buckets {
            heads: vec![NIL; count],
            occupied: vec![0; count.div_ceil(64)],
        }
    }

    fn head(&self, hash: u32) -> u32 {
        self.heads[hash as usize & (self.heads.len() - 1)]
    }

    fn push(&mut self, entries: &mut [Entry], index: u32) {
        let entry = &mut entries[index as usize];
        let bucket = entry.hash as usize & (self.heads.len() - 1);
        entry.next = self.heads[bucket];
        self.heads[bucket] = index;
        self.occupied[bucket / 64] |= 1 << (bucket % 64);
    }

    fn walk(&self, entries: &[Entry]) -> Vec<u32> {
        let mut order = Vec::with_capacity(entries.len());
        for (at, &word) in self.occupied.iter().enumerate() {
            let mut word = word;
            while word != 0 {
                let mut item = self.heads[at * 64 + word.trailing_zeros() as usize];
                while item != NIL {
                    order.push(item);
                    item = entries[item as usize].next;
                }
                word &= word - 1;
            }
        }
        order
    }
}

/// Append the `declare -p` form of an assoc storage string to `out`.
/// Returns false, with `out` untouched, for any non-canonical value.
pub(super) fn push_assoc_display(value: &str, nbuckets: usize, out: &mut String) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 3
        || bytes[0] != b'('
        || bytes[bytes.len() - 1] != b')'
        || bytes.len() >= NIL as usize
        || !nbuckets.is_power_of_two()
    {
        return false;
    }
    let inner = &bytes[..bytes.len() - 1];
    let mut entries: Vec<Entry> = Vec::with_capacity(inner.len() / 8);
    let mut decoded = String::new();
    let mut buckets = Buckets::new(nbuckets);
    let mut index = 1;
    loop {
        if inner.get(index) != Some(&b'[') {
            return false;
        }
        let scanned = match inner.get(index + 1) {
            Some(b'"') => scan_quoted(inner, index + 1),
            Some(_) => scan_bare(inner, index + 1, true),
            None => None,
        };
        let Some((mut key, after)) = scanned else {
            return false;
        };
        if inner.get(after) != Some(&b']') || inner.get(after + 1) != Some(&b'=') {
            return false;
        }
        index = after + 2;
        let scanned = match inner.get(index) {
            Some(b'"') => scan_quoted(inner, index),
            Some(b'$') => scan_ansic(inner, index),
            Some(_) => scan_bare(inner, index, false),
            None => None,
        };
        let Some((token, after)) = scanned else {
            return false;
        };
        index = after;

        if key.form == Form::Quoted {
            let start = decoded.len() as u32;
            push_unescaped(&mut decoded, key.text(value));
            key.start = start;
            key.end = decoded.len() as u32;
        }
        let mut entry = Entry {
            key,
            value: token,
            hash: 0,
            next: NIL,
        };
        let key_text = entry.key_text(value, &decoded);
        entry.hash = crate::executor::bash_hash_string(key_text);

        // A repeated key keeps its first slot and takes the last value.
        let mut at = buckets.head(entry.hash);
        while at != NIL {
            let seen = &entries[at as usize];
            if seen.hash == entry.hash && seen.key_text(value, &decoded) == key_text {
                break;
            }
            at = seen.next;
        }
        if at != NIL {
            entries[at as usize].value = token;
        } else {
            if entries.len() >= buckets.heads.len() * 2 {
                let order = buckets.walk(&entries);
                buckets = Buckets::new(buckets.heads.len() * 4);
                for item in order {
                    buckets.push(&mut entries, item);
                }
            }
            entries.push(entry);
            let newest = entries.len() as u32 - 1;
            buckets.push(&mut entries, newest);
        }

        match inner.get(index) {
            None => break,
            Some(b' ') => index += 1,
            Some(_) => return false,
        }
    }

    let mut locale = Locale(None);
    out.reserve(value.len() + entries.len() * 3 + 8);
    out.push('(');
    for item in buckets.walk(&entries) {
        let entry = &entries[item as usize];
        out.push('[');
        push_key(
            out,
            &entry.key,
            entry.key_text(value, &decoded),
            &mut locale,
        );
        out.push_str("]=");
        push_value(out, &entry.value, value, &mut locale);
        out.push(' ');
    }
    out.push(')');
    true
}

fn push_key(out: &mut String, token: &Token, key: &str, locale: &mut Locale) {
    if key.bytes().all(|byte| has_class(byte, KEY_BARE)) {
        out.push_str(key);
    } else if !locale.printable(token.wide, token.control, key) {
        if !push_ascii_quoted(out, key) {
            out.push_str(&quote_assoc_display_key(key));
        }
    } else if key == "@" || super::gnu_sh_contains_shell_metas(key) {
        push_double_quoted(out, key);
    } else {
        out.push_str(key);
    }
}

fn push_value(out: &mut String, token: &Token, storage: &str, locale: &mut Locale) {
    let text = token.text(storage);
    if token.form == Form::Ansic {
        let raw = token.wide || token.control;
        if !raw && ansic_body(text).is_some_and(|body| body.settled) {
            out.push_str(text);
        } else {
            let plain = decode_ansic_storage_value(text);
            out.push_str(&quote_declare_display_value(&plain));
        }
    } else if locale.printable(token.wide, token.control, text) {
        // Quoted storage already carries sh_double_quote's escapes, and a
        // bare word holds nothing to escape.
        out.push('"');
        out.push_str(text);
        out.push('"');
    } else {
        let mut plain = String::new();
        if token.form == Form::Quoted {
            push_unescaped(&mut plain, text);
        } else {
            plain.push_str(text);
        }
        if !push_ascii_quoted(out, &plain) {
            out.push_str(&quote_declare_display_value(&plain));
        }
    }
}

struct AnsicBody {
    /// Decoding and re-quoting gives the same bytes back.
    settled: bool,
    /// A decoded byte may be a carrier, which storage re-reads as a
    /// registry pair.
    may_carry: bool,
}

/// Judge a `$'...'` token by its escapes. None for an escape whose decode
/// the display rules may treat specially: NUL, 0x03 (a transport marker),
/// or anything ansic_quote never writes.
fn ansic_body(token: &str) -> Option<AnsicBody> {
    let body = token.strip_prefix("$'")?.strip_suffix('\'')?.as_bytes();
    let mut control = false;
    let mut canonical = true;
    let mut may_carry = false;
    let mut high = false;
    let mut index = 0;
    while index < body.len() {
        if body[index] != b'\\' {
            index += 1;
            continue;
        }
        match body.get(index + 1)? {
            b'\\' => {}
            b'n' | b't' | b'r' | b'a' | b'b' | b'v' => control = true,
            b'f' | b'E' => {
                control = true;
                may_carry = true;
            }
            b'0'..=b'3' => {
                let digits = body.get(index + 1..index + 4)?;
                if !digits.iter().all(|digit| (b'0'..=b'7').contains(digit)) {
                    return None;
                }
                let byte = digits
                    .iter()
                    .fold(0, |value, digit| value * 8 + (digit - b'0'));
                match byte {
                    0 | 0x03 => return None,
                    // ansic_quote names these or writes them literally.
                    0x07..=0x0d | 0x1b | 0x20..=0x7e => canonical = false,
                    0x80.. => high = true,
                    _ => {
                        control = true;
                        may_carry = true;
                    }
                }
                index += 2;
            }
            _ => return None,
        }
        index += 2;
    }
    // High-bit octal spells either ordinary UTF-8 (the C-locale form of
    // accented text) or stray bytes and registry chars; the locale decides
    // how it re-quotes.
    let may_carry = may_carry
        || (high
            && decode_ansic_storage_value(token)
                .contains(crate::executor::markers::is_marker_zone_char));
    Some(AnsicBody {
        settled: control && canonical && !high,
        may_carry,
    })
}

/// Whether rendered indexed storage is already its own display form:
/// strictly ascending `[N]=value` segments and no registry char. When an
/// element may decode to a carrier the fold path re-quotes ALL elements,
/// so then each one must also re-quote to itself.
pub(super) fn indexed_storage_is_display(rendered: &str) -> bool {
    let bytes = rendered.as_bytes();
    if bytes.len() < 3
        || bytes[0] != b'('
        || bytes[bytes.len() - 1] != b')'
        || bytes.len() >= NIL as usize
    {
        return false;
    }
    let inner = &bytes[..bytes.len() - 1];
    let mut previous: Option<u64> = None;
    let mut may_carry = false;
    let mut all_settled = true;
    let mut index = 1;
    loop {
        if inner.get(index) != Some(&b'[') {
            return false;
        }
        index += 1;
        let digits = index;
        let mut subscript = 0u64;
        while let Some(byte @ b'0'..=b'9') = inner.get(index) {
            subscript = subscript.wrapping_mul(10) + u64::from(byte - b'0');
            index += 1;
        }
        // 18 digits cannot overflow; anything longer declines.
        if index == digits
            || index - digits > 18
            || inner.get(index) != Some(&b']')
            || inner.get(index + 1) != Some(&b'=')
            || previous.is_some_and(|last| subscript <= last)
        {
            return false;
        }
        previous = Some(subscript);
        index += 2;
        let scanned = match inner.get(index) {
            Some(b'"') => scan_quoted(inner, index),
            Some(b'$') => scan_ansic(inner, index),
            _ => None,
        };
        let Some((token, after)) = scanned else {
            return false;
        };
        if token.control {
            return false;
        }
        all_settled &= !token.wide;
        if token.form == Form::Ansic {
            let Some(body) = ansic_body(token.text(rendered)) else {
                return false;
            };
            all_settled &= body.settled;
            may_carry |= body.may_carry;
        }
        index = after;
        match inner.get(index) {
            None => return all_settled || !may_carry,
            Some(b' ') => index += 1,
            Some(_) => return false,
        }
    }
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
