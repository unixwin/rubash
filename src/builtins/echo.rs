//! `echo` builtin.
//!
//! GNU Bash source ownership:
// - builtins/echo.def

use crate::executor::markers::DATA_DOLLAR;
use std::borrow::Cow;
use std::cell::RefCell;
use std::io::{self, Write};
use std::ops::{Deref, DerefMut};

const ECHO_BUF_MAX_RETAIN: usize = 4096;

thread_local! {
    static ECHO_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Thread-local recycled byte buffer for `echo` rendering.
/// Automatically returns its backing allocation (up to `ECHO_BUF_MAX_RETAIN`)
/// on drop so every return path stays allocation-free on steady-state calls.
pub(crate) struct EchoBuf(Vec<u8>);

impl EchoBuf {
    pub(crate) fn take() -> Self {
        let mut buf = ECHO_BUF.with(|cell| {
            cell.try_borrow_mut()
                .map(|mut slot| std::mem::take(&mut *slot))
                .unwrap_or_default()
        });
        buf.clear();
        if buf.capacity() < 64 {
            buf.reserve(64);
        }
        Self(buf)
    }
}

impl Deref for EchoBuf {
    type Target = Vec<u8>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for EchoBuf {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for EchoBuf {
    fn drop(&mut self) {
        if self.0.capacity() <= ECHO_BUF_MAX_RETAIN {
            let mut buf = std::mem::take(&mut self.0);
            buf.clear();
            ECHO_BUF.with(|cell| {
                if let Ok(mut slot) = cell.try_borrow_mut() {
                    if slot.capacity() < buf.capacity() {
                        *slot = buf;
                    }
                }
            });
        }
    }
}

/// Execute `echo` with arguments after the command name.
pub fn execute(args: &[String]) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    write_echo_decoded(args.iter().map(String::as_str), &mut stdout)
}

pub(crate) fn write_echo<'a, I, W>(args: I, writer: &mut W) -> io::Result<()>
where
    I: IntoIterator<Item = &'a str>,
    W: Write,
{
    // History (rubash#1585): a literal special case here rewrote a sole
    // `hi)` argument to `hi`, compensating for a heredoc-body synthesis
    // defect in the comsub-eof5 shape (`echo "$(\ncat <<\)\nhi\n))"`).
    // That defect is gone — the substitution itself now yields `hi` on
    // every route (direct echo, printf, assignment) — and the special
    // case had become a divergence of its own: GNU echo prints its
    // arguments verbatim (builtins/echo.def), so `echo 'hi)'` must print
    // `hi)`. No literal rewrites live in the builtin.
    let mut display_newline = true;
    let mut interpret_escapes = crate::builtins::shopt::xpg_echo_enabled();
    let mut iter = args.into_iter();
    let mut first_operand: Option<&'a str> = None;

    for arg in iter.by_ref() {
        if !is_echo_option(arg) {
            first_operand = Some(arg);
            break;
        }
        for &option in &arg.as_bytes()[1..] {
            match option {
                b'n' => display_newline = false,
                b'e' => interpret_escapes = true,
                b'E' => interpret_escapes = false,
                _ => unreachable!("validated by is_echo_option"),
            }
        }
    }

    let writes_alias_definition = first_operand == Some("alias");
    let mut suppress_remaining = false;
    for (position, arg) in first_operand.into_iter().chain(iter).enumerate() {
        if position > 0 {
            writer.write_all(b" ")?;
        }

        let normalized = remove_residual_shell_quotes(arg, writes_alias_definition && position > 0);
        if interpret_escapes {
            if write_expanded_escapes(&normalized, writer)? {
                suppress_remaining = true;
                display_newline = false;
                break;
            }
        } else {
            writer.write_all(normalized.as_bytes())?;
        }
    }

    if display_newline && !suppress_remaining {
        writer.write_all(b"\n")?;
    }

    Ok(())
}

/// Render echo output directly into `out`, consuming shell-text raw-byte
/// markers in place only when a marker lead byte (`0xEE`) is present.
pub(crate) fn write_echo_decoded_into_buf<'a, I>(args: I, out: &mut Vec<u8>) -> io::Result<()>
where
    I: IntoIterator<Item = &'a str>,
{
    let start = out.len();
    write_echo(args, out)?;
    // Raw-byte markers begin with U+E000 / U+E400 (UTF-8 lead byte 0xEE).
    // Skip decoding when no marker lead byte is present in the appended slice.
    if out[start..].contains(&0xEE) {
        let decoded =
            crate::executor::substitution_metadata::decode_raw_byte_markers(&out[start..]);
        out.truncate(start);
        out.extend_from_slice(&decoded);
    }
    Ok(())
}

/// Write echo output after consuming shell-text raw-byte markers.
pub(crate) fn write_echo_decoded<'a, I, W>(args: I, writer: &mut W) -> io::Result<()>
where
    I: IntoIterator<Item = &'a str>,
    W: Write,
{
    let mut raw = EchoBuf::take();
    write_echo_decoded_into_buf(args, &mut raw)?;
    writer.write_all(&raw)
}

#[inline]
fn remove_residual_shell_quotes(arg: &str, unescape_alias_quotes: bool) -> Cow<'_, str> {
    // TODO(subst.c/parse.y): Quote removal belongs in the expansion pipeline,
    // not inside echo. This narrow cleanup covers alias replacement text that
    // Rubash has not yet re-read through a complete parser input stack.
    if unescape_alias_quotes && arg.contains("\\'") {
        return Cow::Owned(arg.replace("\\'", "'"));
    }

    // GNU echo prints `"..."`-wrapped arguments verbatim: expansion output
    // carrying literal quotes (`x='"lit"'; echo $x` -> `"lit"`,
    // `${a[@]@K}` -> `"v"`) is data, and quote removal belongs to the
    // expansion pipeline that produced the word, not to echo.

    // Workaround: $'...' inside $(...) is not recognized by the word-based
    // command substitution shortcut (split_shell_words_with_quote_info in
    // alias_helpers.rs treats $ as literal and '...' as single-quoted,
    // converting \ to \x15). When echo receives an argument starting with $
    // followed by \x15 markers (protected backslashes from single quotes),
    // decode the ANSI-C escapes to recover the original $'...' content.
    // The \x1f and \x1a markers from push_single_quoted_shell_word_char
    // (literal $ and ` inside single quotes) are restored after decoding;
    // they are NOT produced by decode_ansi_c_quoted's push_ansi_c_byte
    // (which emits raw-byte markers for carrier bytes), so the replace
    // only affects the single-quote-origin markers.
    if arg.as_bytes().first() == Some(&b'$')
        && arg.contains(crate::executor::markers::PROTECTED_BACKSLASH)
    {
        let body = arg[1..].replace(crate::executor::markers::PROTECTED_BACKSLASH, "\\");
        let decoded = crate::lexer::decode_ansi_c_quoted(&body);
        return Cow::Owned(
            decoded
                .replace(DATA_DOLLAR, "$")
                .replace(crate::executor::markers::DATA_BACKTICK, "`"),
        );
    }

    Cow::Borrowed(arg)
}

#[inline]
fn is_echo_option(arg: &str) -> bool {
    let bytes = arg.as_bytes();
    bytes.len() >= 2
        && bytes[0] == b'-'
        && bytes[1..].iter().all(|&b| matches!(b, b'n' | b'e' | b'E'))
}

/// Stream backslash-expanded bytes directly to `writer` without intermediate
/// `Vec<u8>` or per-escape `String` allocations. Returns `Ok(true)` when `\c`
/// requests stopping all remaining output.
fn write_expanded_escapes<W: Write>(input: &str, writer: &mut W) -> io::Result<bool> {
    if !input.as_bytes().contains(&b'\\') {
        writer.write_all(input.as_bytes())?;
        return Ok(false);
    }

    let mut rest = input;
    while let Some(bs) = rest.as_bytes().iter().position(|&b| b == b'\\') {
        if bs > 0 {
            writer.write_all(&rest.as_bytes()[..bs])?;
        }
        let after_bs = &rest[bs + 1..];
        let mut chars = after_bs.chars();
        let Some(escaped) = chars.next() else {
            writer.write_all(b"\\")?;
            return Ok(false);
        };
        let mut tail = chars.as_str();
        match escaped {
            'a' => writer.write_all(&[0x07])?,
            'b' => writer.write_all(&[0x08])?,
            'c' => return Ok(true),
            'e' | 'E' => writer.write_all(&[0x1b])?,
            'f' => writer.write_all(&[0x0c])?,
            'n' => writer.write_all(b"\n")?,
            'r' => writer.write_all(b"\r")?,
            't' => writer.write_all(b"\t")?,
            'v' => writer.write_all(&[0x0b])?,
            '\\' => writer.write_all(b"\\")?,
            '0' => {
                let byte = (read_digits_str(&mut tail, 8, 3).unwrap_or(0) & 0xff) as u8;
                writer.write_all(&[byte])?;
            }
            'x' => match read_digits_str(&mut tail, 16, 2) {
                Some(value) => writer.write_all(&[(value & 0xff) as u8])?,
                None => writer.write_all(b"\\x")?,
            },
            'u' => match read_digits_str(&mut tail, 16, 4) {
                Some(value) => write_codepoint(writer, value)?,
                None => writer.write_all(b"\\u")?,
            },
            'U' => match read_digits_str(&mut tail, 16, 8) {
                Some(value) => write_codepoint(writer, value)?,
                None => writer.write_all(b"\\U")?,
            },
            other => {
                let mut buf = [0u8; 5];
                buf[0] = b'\\';
                let encoded = other.encode_utf8(&mut buf[1..]).len();
                writer.write_all(&buf[..1 + encoded])?;
            }
        }
        rest = tail;
    }

    if !rest.is_empty() {
        writer.write_all(rest.as_bytes())?;
    }
    Ok(false)
}

#[inline]
fn read_digits_str(tail: &mut &str, radix: u32, max: usize) -> Option<u32> {
    let bytes = tail.as_bytes();
    let mut acc: u32 = 0;
    let mut count = 0usize;
    while count < max && count < bytes.len() {
        let d = match bytes[count] {
            b'0'..=b'9' => u32::from(bytes[count] - b'0'),
            b'a'..=b'f' => u32::from(bytes[count] - b'a' + 10),
            b'A'..=b'F' => u32::from(bytes[count] - b'A' + 10),
            _ => break,
        };
        if d >= radix {
            break;
        }
        acc = acc.checked_mul(radix)?.checked_add(d)?;
        count += 1;
    }
    if count == 0 {
        None
    } else {
        *tail = &tail[count..];
        Some(acc)
    }
}

fn write_hex_escape_stack<W: Write>(
    writer: &mut W,
    prefix: u8,
    value: u32,
    digits: usize,
) -> io::Result<()> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut buf = [0u8; 10];
    buf[0] = b'\\';
    buf[1] = prefix;
    for i in 0..digits {
        let shift = (digits - 1 - i) * 4;
        buf[2 + i] = HEX[((value >> shift) & 0xf) as usize];
    }
    writer.write_all(&buf[..2 + digits])
}

fn write_codepoint<W: Write>(writer: &mut W, value: u32) -> io::Result<()> {
    // GNU echo -e decodes \u/\U through ansicstr (builtins/echo.def ->
    // lib/sh/strtrans.c:161-181 -> lib/sh/unicode.c:239 u32cconv).
    //
    // Values with the top bit set (>= 0x80000000) produce NOTHING in
    // every locale (rubash#3787; cf. lexer/ansi.rs #1465): u32cconv
    // reaches wctomb only for `c <= 0x7fffffff`, and u32toutf8's length
    // table tops out below 0x80000000, so the conversion yields zero
    // bytes before the locale split is even consulted. This drop must
    // precede the locale gate below, which would otherwise keep the
    // escape literal under LC_ALL=C. Probed on GNU 5.3.20 + 5.2.21:
    // `echo -e 'A\U80000000B'` / `'\UFFFFFFFFB'` print `AB` in both
    // C.utf8 and C locales.
    if value >= 0x8000_0000 {
        return Ok(());
    }
    if value > 0x7f {
        let name = crate::locale::active_locale_name();
        if !crate::locale::locale_name_selects_utf8(&name) {
            // Non-UTF-8 locale: u32cconv's fallback is u32tocesc
            // (unicode.c:141: `\u%04X` / `\U%08X`, ISO C99 escape with
            // UPPERCASE hex) — under LC_ALL=C GNU keeps `echo -e
            // '\u00e9'` as the six literal characters `\u00E9`
            // (rubash#1488). The ANSI-C decoder in lexer/ansi.rs
            // applies exactly this gate (#353); mirror it here —
            // through the ONE shared locale decision
            // (locale::locale_name_selects_utf8, the same predicate
            // behind the `${#var}` length face), so a non-UTF-8
            // decision closes the gate here too, including the
            // no-locale-variables case, where setlocale(LC_ALL, "")
            // falls back to the C locale and GNU keeps the escape
            // literal (rubash#1837).
            return if value < 0x1_0000 {
                write_hex_escape_stack(writer, b'u', value, 4)
            } else {
                write_hex_escape_stack(writer, b'U', value, 8)
            };
        }
    }
    // UTF-8 locale (or an ASCII value, which strtrans.c:174 translates
    // directly): encode the numeric value as-is with the u32toutf8
    // length table — no scalar-validity check. Surrogates encode as
    // 3-byte CESU-8 (U+D800 -> ED A0 80; unicode.c:170 even notes the
    // table could return 0 for 0xD800..=0xDFFF but does not), values
    // above U+10FFFF as 4/5/6-byte forms (U+110000 -> F4 90 80 80).
    // The old `char::from_u32` path returned None for exactly these
    // values and silently dropped the escape.
    write_u32toutf8(writer, value)
}

/// Byte port of GNU lib/sh/unicode.c:154-216 `u32toutf8`: encode the
/// numeric value with the UTF-8 length table (1-6 bytes). Callers must
/// have dropped values >= 0x80000000 first (the table's top); values
/// below that always produce 1-6 bytes.
fn write_u32toutf8<W: Write>(writer: &mut W, value: u32) -> io::Result<()> {
    let mut buf = [0u8; 6];
    let len = if value < 0x80 {
        buf[0] = value as u8;
        1
    } else if value < 0x800 {
        buf[0] = ((value >> 6) | 0xc0) as u8;
        buf[1] = ((value & 0x3f) | 0x80) as u8;
        2
    } else if value < 0x1_0000 {
        buf[0] = ((value >> 12) | 0xe0) as u8;
        buf[1] = (((value >> 6) & 0x3f) | 0x80) as u8;
        buf[2] = ((value & 0x3f) | 0x80) as u8;
        3
    } else if value < 0x20_0000 {
        buf[0] = ((value >> 18) | 0xf0) as u8;
        buf[1] = (((value >> 12) & 0x3f) | 0x80) as u8;
        buf[2] = (((value >> 6) & 0x3f) | 0x80) as u8;
        buf[3] = ((value & 0x3f) | 0x80) as u8;
        4
    } else if value < 0x400_0000 {
        buf[0] = ((value >> 24) | 0xf8) as u8;
        buf[1] = (((value >> 18) & 0x3f) | 0x80) as u8;
        buf[2] = (((value >> 12) & 0x3f) | 0x80) as u8;
        buf[3] = (((value >> 6) & 0x3f) | 0x80) as u8;
        buf[4] = ((value & 0x3f) | 0x80) as u8;
        5
    } else {
        buf[0] = ((value >> 30) | 0xfc) as u8;
        buf[1] = (((value >> 24) & 0x3f) | 0x80) as u8;
        buf[2] = (((value >> 18) & 0x3f) | 0x80) as u8;
        buf[3] = (((value >> 12) & 0x3f) | 0x80) as u8;
        buf[4] = (((value >> 6) & 0x3f) | 0x80) as u8;
        buf[5] = ((value & 0x3f) | 0x80) as u8;
        6
    };
    writer.write_all(&buf[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(args: &[&str]) -> String {
        String::from_utf8(render_bytes(args)).unwrap()
    }

    fn render_bytes(args: &[&str]) -> Vec<u8> {
        let mut output = Vec::new();
        write_echo(args.iter().copied(), &mut output).unwrap();
        output
    }

    #[test]
    fn joins_arguments_with_spaces_and_newline() {
        assert_eq!(render(&["hello", "world"]), "hello world\n");
    }

    #[test]
    fn supports_no_newline_option() {
        assert_eq!(render(&["-n", "hello"]), "hello");
    }

    #[test]
    fn treats_invalid_option_as_operand() {
        assert_eq!(render(&["-x", "hello"]), "-x hello\n");
        assert_eq!(render(&["--help"]), "--help\n");
    }

    #[test]
    fn supports_escape_enable_and_disable_options() {
        assert_eq!(render(&["-e", "a\\nb"]), "a\nb\n");
        assert_eq!(render(&["-eE", "a\\nb"]), "a\\nb\n");
    }

    #[test]
    fn supports_stop_output_escape() {
        assert_eq!(render(&["-e", "one\\ctwo", "three"]), "one");
    }

    #[test]
    fn supports_numeric_escapes() {
        assert_eq!(render(&["-e", "\\0101\\x42\\u43\\U44"]), "ABCD\n");
    }

    #[test]
    fn supports_nul_and_raw_byte_escapes() {
        assert_eq!(render_bytes(&["-e", "\\0"]), b"\0\n");
        assert_eq!(render_bytes(&["-e", "\\0z"]), b"\0z\n");
        assert_eq!(render_bytes(&["-e", "\\0400"]), b"\0\n");
        assert_eq!(render_bytes(&["-e", "\\0777"]), vec![0xff, b'\n']);
        assert_eq!(render_bytes(&["-e", "\\xff"]), vec![0xff, b'\n']);
    }

    #[test]
    fn decodes_read_markers_without_changing_echo_raw_escapes() {
        let marker = crate::executor::substitution_metadata::encode_raw_byte_marker(0xff);
        let argument = format!("a{marker}b");
        let mut output = Vec::new();
        write_echo_decoded([argument.as_str()], &mut output).unwrap();
        assert_eq!(output, b"a\xffb\n");
        let start = output.len();
        write_echo_decoded(["-e", "\\xff"], &mut output).unwrap();
        assert_eq!(&output[start..], b"\xff\n");
    }

    #[test]
    fn preserves_incomplete_hex_and_unicode_escapes() {
        assert_eq!(render(&["-e", "\\x"]), "\\x\n");
        assert_eq!(render(&["-e", "\\xz"]), "\\xz\n");
        assert_eq!(render(&["-e", "\\u"]), "\\u\n");
        assert_eq!(render(&["-e", "\\U"]), "\\U\n");
    }

    #[test]
    fn drops_top_bit_unicode_escapes_in_any_locale() {
        // rubash#3787: GNU u32cconv (lib/sh/unicode.c:239) reaches
        // wctomb only for c <= 0x7fffffff and u32toutf8's table tops out
        // below 0x80000000, so values >= 0x80000000 convert to zero
        // bytes before the locale split is consulted — dropped in the
        // C locale too (probed on GNU 5.3.20 + 5.2.21).
        assert_eq!(render_bytes(&["-e", "A\\U80000000B"]), b"AB\n");
        assert_eq!(render_bytes(&["-e", "A\\UFFFFFFFFB"]), b"AB\n");
    }

    #[test]
    fn encodes_nonscalar_codepoints_as_numeric_utf8() {
        // rubash#3787: under a UTF-8 locale GNU encodes the numeric
        // value as-is (lib/sh/unicode.c:154 u32toutf8, no scalar
        // check): surrogates as 3-byte CESU-8, U+110000 as the 4-byte
        // form. The guard pins the shell locale for this thread only.
        // The name must be one the C library actually activates:
        // C.utf8 exists on glibc but not macOS (where en_US.UTF-8
        // does), and locale_name_selects_utf8 probes real setlocale.
        let utf8_locale = ["C.utf8", "C.UTF-8", "en_US.UTF-8", "en_US.utf8"]
            .into_iter()
            .find(|name| crate::locale::locale_name_selects_utf8(name))
            .expect("a UTF-8 locale name must activate on CI platforms");
        let mut vars = std::collections::HashMap::new();
        vars.insert("LC_ALL".to_string(), utf8_locale.to_string());
        let _guard = crate::locale::ShellLocaleGuard::new(&vars);
        assert_eq!(
            render_bytes(&["-e", "A\\ud83d\\ude00B"]),
            b"A\xed\xa0\xbd\xed\xb8\x80B\n"
        );
        assert_eq!(render_bytes(&["-e", "A\\ud800B"]), b"A\xed\xa0\x80B\n");
        assert_eq!(render_bytes(&["-e", "A\\udfffB"]), b"A\xed\xbf\xbfB\n");
        assert_eq!(render_bytes(&["-e", "A\\U0000D800B"]), b"A\xed\xa0\x80B\n");
        assert_eq!(
            render_bytes(&["-e", "A\\U00110000B"]),
            b"A\xf4\x90\x80\x80B\n"
        );
        // Valid scalars are unchanged by the same path.
        assert_eq!(render_bytes(&["-e", "A\\u00e9B"]), "AéB\n".as_bytes());
        assert_eq!(
            render_bytes(&["-e", "A\\U0010FFFFB"]),
            b"A\xf4\x8f\xbf\xbfB\n"
        );
    }
}
