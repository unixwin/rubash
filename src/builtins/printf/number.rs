use super::longdouble::{parse_long_double_subject, FloatVal};
use super::ParsedNumber;

/// Fast path for plain non-octal decimal integers up to 18 digits (guaranteed
/// in-range for both `i64` and `u64`, with no leading whitespace, quote char
/// constant, radix prefix, or trailing suffix).
#[inline]
fn fast_plain_decimal(value: &str) -> Option<(u64, bool)> {
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return Some((0, false));
    }
    let (neg, digits) = match bytes[0] {
        b'-' => (true, &bytes[1..]),
        b'+' => (false, &bytes[1..]),
        _ => (false, bytes),
    };
    if digits.is_empty() || digits.len() > 18 {
        return None;
    }
    // Leading '0' followed by more bytes selects octal/hex/binary in base 0.
    if digits[0] == b'0' {
        return if digits.len() == 1 {
            Some((0, false))
        } else {
            None
        };
    }
    let mut acc: u64 = 0;
    for &b in digits {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc * 10 + u64::from(b - b'0');
    }
    Some((acc, neg))
}

pub(super) fn parse_i64(value: &str) -> ParsedNumber<i64> {
    if let Some((mag, neg)) = fast_plain_decimal(value) {
        let signed = if neg { -(mag as i64) } else { mag as i64 };
        return ParsedNumber {
            value: signed,
            invalid: None,
        };
    }
    if let Some(ch) = printf_char_constant(value) {
        return ParsedNumber {
            value: i64::from(ch),
            invalid: None,
        };
    }
    match scan_integer(value) {
        Some(scan) => {
            let (parsed, overflow) = accumulate_signed(&scan);
            ParsedNumber {
                value: parsed,
                // printf.def:1388-1395 chk_converror(): the `*ep != '\0'`
                // branch (bytes left after the digit run) wins over ERANGE,
                // so a suffixed operand reports sh_invalidnum even when the
                // prefix also overflowed (`99999999999999999999x: invalid
                // number`, not "Numerical result out of range").
                invalid: if scan.suffixed {
                    Some(value.to_string())
                } else if overflow {
                    Some(format!("__rubash_printf_overflow__:{value}"))
                } else {
                    None
                },
            }
        }
        None => ParsedNumber {
            value: 0,
            invalid: Some(value.to_string()),
        },
    }
}

pub(super) fn parse_u64(value: &str) -> ParsedNumber<u64> {
    if let Some((mag, neg)) = fast_plain_decimal(value) {
        let unsigned = if neg { mag.wrapping_neg() } else { mag };
        return ParsedNumber {
            value: unsigned,
            invalid: None,
        };
    }
    if let Some(ch) = printf_char_constant(value) {
        return ParsedNumber {
            value: u64::from(ch),
            invalid: None,
        };
    }
    match scan_integer(value) {
        Some(scan) => {
            let (parsed, overflow) = accumulate_unsigned(&scan);
            ParsedNumber {
                value: parsed,
                invalid: if scan.suffixed {
                    Some(value.to_string())
                } else if overflow {
                    Some(format!("__rubash_printf_overflow__:{value}"))
                } else {
                    None
                },
            }
        }
        None => ParsedNumber {
            value: 0,
            invalid: Some(value.to_string()),
        },
    }
}

/// GNU printf.def:208-213 floatmax_t/strtofltmax (strtold on this
/// platform), printf.def:774-798 float conversions via getfloatmax, and
/// printf.def:1387-1398 chk_converror: the operand converts through the
/// 80-bit extended format, and a fully-consumed subject that overflows (or
/// underflows inexactly) raises ERANGE. A trailing suffix beats ERANGE
/// (`1e9999x` is a plain invalid number, not an overflow).
pub(super) fn parse_long_double(value: &str) -> ParsedNumber<FloatVal> {
    if let Some(ch) = printf_char_constant(value) {
        return ParsedNumber {
            value: longdouble_char_constant(ch),
            invalid: None,
        };
    }
    if value.is_empty() {
        return ParsedNumber {
            value: FloatVal::zero(),
            invalid: None,
        };
    }
    let dp = crate::locale::decimal_point();
    match scan_float_subject(value, dp) {
        Some(subject) => {
            let end = subject.end;
            // rubash#1531: strtod's radix character is the LC_NUMERIC
            // decimal point; the scanner above matched it in locale
            // form, so normalize it back to '.' for the (locale-free)
            // subject parser. The byte-range bookkeeping (suffix
            // detection) stays in original-input coordinates.
            let raw_subject = &value[subject.start..end];
            let normalized;
            let subject_text = if dp != '.' && raw_subject.contains(dp) {
                normalized = raw_subject.replacen(dp, ".", 1);
                &normalized
            } else {
                raw_subject
            };
            let (parsed, erange) = parse_long_double_subject(subject_text);
            // printf.def:1472-1495 getdouble(): strtod accumulates the
            // longest valid subject sequence and getdouble RETURNS it even
            // when chk_converror rejects the trailing bytes, so `printf %f
            // '5 '` prints 5.000000 (status 1) instead of 0.000000.
            ParsedNumber {
                value: parsed,
                invalid: if end < value.len() {
                    Some(value.to_string())
                } else if erange {
                    Some(format!("__rubash_printf_overflow__:{value}"))
                } else {
                    None
                },
            }
        }
        None => ParsedNumber {
            value: FloatVal::zero(),
            invalid: Some(value.to_string()),
        },
    }
}

/// The float form of an asciicode() value (see printf_char_constant).
fn longdouble_char_constant(value: u32) -> FloatVal {
    FloatVal::from_small_int(u64::from(value), false)
}

/// GNU printf.def:834-838 printf_erange()/1391-1398 chk_converror(): the
/// diagnostic is a builtin_error body (no "warning:") naming the offending
/// operand, and conversion_error makes the builtin exit status 1. The body
/// carries no shell prefix -- render_one_pass adds the `script: line N:`
/// prologue from builtin_error's error_prolog. The classification of the
/// non-ERANGE branch is builtins/common.c:214-225 sh_invalidnum(): a
/// leading `0` followed by a digit is an octal complaint, a leading `0x`
/// (lowercase x only) a hex complaint, everything else a plain number.
pub(super) fn invalid_number_error(value: &str) -> String {
    if let Some(value) = value.strip_prefix("__rubash_printf_overflow__:") {
        format!("printf: {value}: Numerical result out of range")
    } else {
        let bytes = value.as_bytes();
        let message = match (bytes.first(), bytes.get(1)) {
            (Some(b'0'), Some(second)) if second.is_ascii_digit() => "invalid octal number",
            (Some(b'0'), Some(b'x')) => "invalid hex number",
            _ => "invalid number",
        };
        format!("printf: {value}: {message}")
    }
}

/// printf.def:1416-1419 getintmax(): an operand whose first byte is a quote
/// goes to asciicode() BEFORE any numeric parse, and asciicode
/// (printf.def:1522-1547) converts arg[1] with mbrtowc without any
/// chk_converror -- so `'a ` yields 'a' (97) with no diagnostic, and a lone
/// quote yields the NUL at arg[1] (0, also no diagnostic).
///
/// asciicode is a BYTE-level reader in the locale in effect: mbrtowc
/// decodes the first character of arg+1 under the current locale, so a
/// single-byte locale yields the first byte itself (`'é` is 195, the
/// 0xC3 lead byte, under LC_ALL=C), a multibyte locale yields the
/// decoded character (233 under C.UTF-8), and a failed decode
/// (MB_INVALIDCH — invalid or incomplete sequence, include/shmbutil.h:44)
/// falls back to `(unsigned char)arg[1]`. The operand is therefore read
/// through its raw byte span (marker pairs decoded), never through the
/// text layer: a marker-carried high byte is the byte it carries, not
/// the marker character's code point (rubash#2965).
fn decode_char_constant_rest(rest: &[u8]) -> u32 {
    if rest.is_empty() {
        return 0;
    }
    if rest[0].is_ascii() {
        return u32::from(rest[0]);
    }
    if char_constant_multibyte() {
        if let Some((ch, consumed)) = crate::locale::decode_utf8_char(rest) {
            // mbrtowc also rejects overlong encodings, which decode_utf8_char
            // accepts; requiring the canonical encoding length keeps the two in
            // agreement.
            if ch.len_utf8() == consumed {
                return ch as u32;
            }
        }
    }
    u32::from(rest[0])
}

fn printf_char_constant(value: &str) -> Option<u32> {
    let bytes = value.as_bytes();
    match bytes.first() {
        // Fast reject: unless the operand begins with an ASCII quote or a
        // 0xEE lead byte (which could open a U+E000 raw-byte marker pair),
        // it cannot be a character constant; skip locale_byte_span allocation.
        Some(b'\'') | Some(b'"') => {
            if !bytes[1..].contains(&0xEE) {
                return Some(decode_char_constant_rest(&bytes[1..]));
            }
        }
        Some(&0xEE) => {}
        _ => return None,
    }
    let raw = super::value::locale_byte_span(value);
    match raw.first() {
        Some(b'\'') | Some(b'"') => Some(decode_char_constant_rest(&raw[1..])),
        _ => None,
    }
}

/// Whether the locale in effect for this builtin is multibyte: the
/// shell's variable-table locale when a dispatch guard is installed
/// (the rubash#1488 ShellLocaleGuard, installed at printf's
/// execute_with_io_and_store funnel), the process environment
/// otherwise. GNU resolves the same question through the LC_ALL
/// watcher (variables.c sv_lc_all) at the moment the builtin runs, so
/// an in-script `LC_ALL=C` assignment flips the answer at once.
fn char_constant_multibyte() -> bool {
    crate::locale::is_multi_byte_active()
}

/// One strtoimax/strtoumax subject scan (printf.def:1437 getintmax and
/// :1459 getuintmax call strtoimax/strtoumax with base 0).
struct IntScan<'a> {
    radix: u32,
    negative: bool,
    digits: &'a [u8],
    /// chk_converror's `*ep != '\0'`: bytes remain after the digit run.
    suffixed: bool,
}

#[inline]
fn ascii_digit_value(byte: u8, radix: u32) -> Option<u32> {
    let d = match byte {
        b'0'..=b'9' => u32::from(byte - b'0'),
        b'a'..=b'f' => u32::from(byte - b'a' + 10),
        b'A'..=b'F' => u32::from(byte - b'A' + 10),
        _ => return None,
    };
    (d < radix).then_some(d)
}

/// C locale isspace: the exact character set strtoimax/strtod skip as
/// LEADING white space. Trailing white space is never skipped -- it is what
/// makes `'5 '` an invalid-number operand (issue #704 R6.1; the previous
/// full `str::trim` silently accepted it).
fn skip_leading_space(value: &str) -> &str {
    value.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r'])
}

fn scan_integer(value: &str) -> Option<IntScan<'_>> {
    let body = skip_leading_space(value);
    let offset = if matches!(body.as_bytes().first(), Some(b'-') | Some(b'+')) {
        1
    } else {
        0
    };
    let negative = body.as_bytes().first() == Some(&b'-');
    let rest = &body[offset..];
    let rest_bytes = rest.as_bytes();
    // Base-0 radix selection. A 0x/0X or 0b/0B prefix only counts when a
    // digit of that radix follows; otherwise strto* falls back to the
    // leading `0` as an octal digit (`0xg` converts 0 with `xg` as the
    // rejected suffix, WSL GNU bash 5.3.0 probe). 0b/0B is the C23 binary
    // literal that glibc 2.38+ strto* accepts in base 0 (`0b101` -> 5,
    // oracle-verified).
    let (radix, digits_offset) = if matches!(rest_bytes.get(..2), Some(b"0x") | Some(b"0X"))
        && rest_bytes.get(2).is_some_and(u8::is_ascii_hexdigit)
    {
        (16, 2)
    } else if matches!(rest_bytes.get(..2), Some(b"0b") | Some(b"0B"))
        && matches!(rest_bytes.get(2), Some(b'0' | b'1'))
    {
        (2, 2)
    } else if rest_bytes.first() == Some(&b'0') {
        (8, 0)
    } else {
        (10, 0)
    };
    let tail = &rest_bytes[digits_offset..];
    let digit_len = tail
        .iter()
        .take_while(|&&b| ascii_digit_value(b, radix).is_some())
        .count();
    if digit_len == 0 {
        // No conversion: strtoimax leaves ep == nptr and chk_converror
        // reports the WHOLE original operand (`+ 5: invalid number`).
        return None;
    }
    let digits = &tail[..digit_len];
    let consumed = value.len() - body.len() + offset + digits_offset + digit_len;
    Some(IntScan {
        radix,
        negative,
        digits,
        suffixed: consumed < value.len(),
    })
}

fn accumulate_digits(scan: &IntScan<'_>, limit: u128) -> (u128, bool) {
    let mut parsed: u128 = 0;
    let mut overflow = false;
    let radix = scan.radix as u128;
    for &b in scan.digits {
        let Some(digit) = ascii_digit_value(b, scan.radix) else {
            continue;
        };
        let digit = digit as u128;
        parsed = match parsed.checked_mul(radix).and_then(|n| n.checked_add(digit)) {
            Some(value) if value <= limit => value,
            _ => {
                overflow = true;
                // strtoimax/strtoumax saturate at the type bound and raise
                // ERANGE; the returned value stays at the bound.
                limit
            }
        };
    }
    (parsed, overflow)
}

fn accumulate_signed(scan: &IntScan) -> (i64, bool) {
    let limit: u128 = if scan.negative {
        1_u128 << 63
    } else {
        (1_u128 << 63) - 1
    };
    let (magnitude, overflow) = accumulate_digits(scan, limit);
    let value = if scan.negative {
        if magnitude == 1_u128 << 63 {
            i64::MIN
        } else {
            -(magnitude as i64)
        }
    } else {
        magnitude as i64
    };
    (value, overflow)
}

fn accumulate_unsigned(scan: &IntScan) -> (u64, bool) {
    let (magnitude, overflow) = accumulate_digits(scan, u64::MAX as u128);
    // glibc saturates the magnitude at UINTMAX_MAX and signals ERANGE
    // WITHOUT negating: `printf %u -99999999999999999999` prints
    // 18446744073709551615 (oracle probe). Only an in-range magnitude is
    // negated into uintmax_t (`-1` -> 18446744073709551615).
    let value = if scan.negative && !overflow {
        (magnitude as u64).wrapping_neg()
    } else {
        magnitude as u64
    };
    (value, overflow)
}

/// One strtod subject sequence: the byte range of `value` that C grammar
/// would convert, so the caller can detect the `*ep != '\0'` suffix.
struct FloatSubject {
    start: usize,
    end: usize,
}

/// rubash#1531: the byte length of the strtod radix character at
/// `bytes[index..]` — the current LC_NUMERIC decimal point
/// (localeconv()->decimal_point), NOT a hard-coded '.': under
/// LC_NUMERIC=de_DE the subject of `1,5` is the whole string and the
/// subject of `1.5` is just `1` (the '.' becomes a rejected suffix,
/// exactly as glibc strtod leaves it). Returns None when no radix
/// character stands at `index`.
#[inline]
fn decimal_point_len_at(bytes: &[u8], index: usize, dp: char) -> Option<usize> {
    if dp == '.' {
        return (bytes.get(index) == Some(&b'.')).then_some(1);
    }
    let mut encoded = [0u8; 4];
    let dp_bytes = dp.encode_utf8(&mut encoded).as_bytes();
    if bytes.len() >= index + dp_bytes.len() && &bytes[index..index + dp_bytes.len()] == dp_bytes {
        Some(dp_bytes.len())
    } else {
        None
    }
}

fn scan_float_subject(value: &str, dp: char) -> Option<FloatSubject> {
    let leading = value.len() - skip_leading_space(value).len();
    let body = &value[leading..];
    let bytes = body.as_bytes();
    let offset = if matches!(bytes.first(), Some(b'-') | Some(b'+')) {
        1
    } else {
        0
    };
    let rest = &body[offset..];
    let rest_bytes = rest.as_bytes();

    // inf / infinity / nan[(n-char-sequence)] -- C99 7.20.1.3; glibc strtod
    // takes the case-insensitive `inf`/`nan` prefix and then the longest
    // valid continuation: `inity` completes `infinity`, and a parenthesised
    // n-char-sequence extends a `nan` subject only when it closes
    // (rubash#871; getdouble in printf.def goes through strtod, so the
    // diagnostic still fires on the rejected tail while the converted value
    // is used). `infin`/`infx` convert `inf` with suffix `in`/`x`,
    // `nann`/`nanx` convert `nan` with suffix `n`/`x`; `inf(2)` leaves `(2)`
    // as the rejected suffix while `nan(2)` consumes it. Byte patterns keep
    // multibyte input panic-free (no str slicing on unverified boundaries).
    let mut word_len = 0usize;
    let mut is_nan = false;
    if let [a, b, c, ..] = rest_bytes {
        if matches!(*a, b'i' | b'I') && matches!(*b, b'n' | b'N') && matches!(*c, b'f' | b'F') {
            word_len = 3;
            if let [d, e, f, g, h, ..] = &rest_bytes[3..] {
                if matches!(*d, b'i' | b'I')
                    && matches!(*e, b'n' | b'N')
                    && matches!(*f, b'i' | b'I')
                    && matches!(*g, b't' | b'T')
                    && matches!(*h, b'y' | b'Y')
                {
                    word_len = 8;
                }
            }
        } else if matches!(*a, b'n' | b'N')
            && matches!(*b, b'a' | b'A')
            && matches!(*c, b'n' | b'N')
        {
            word_len = 3;
            is_nan = true;
        }
    }
    if word_len > 0 {
        let mut end = leading + offset + word_len;
        if is_nan && rest_bytes.get(word_len) == Some(&b'(') {
            let close = rest_bytes[word_len..]
                .iter()
                .position(|byte| *byte == b')')
                .map(|position| word_len + position);
            if let Some(close) = close {
                end = leading + offset + close + 1;
            }
        }
        return Some(FloatSubject { start: 0, end });
    }

    // Hexadecimal significand: 0x/0X plus at least one hex digit with the
    // single dot allowed on either side of it (`0x1`, `0x.8p1`, `0x1.`).
    // Without a hex digit the x is a suffix on the octal `0` (`0xg` -> 0.0
    // + "invalid hex number").
    let hex_digits_end = if matches!(rest_bytes.get(..2), Some(b"0x") | Some(b"0X")) {
        let mut index = 2;
        let mut any = false;
        let mut seen_dot = false;
        while let Some(byte) = rest_bytes.get(index) {
            if byte.is_ascii_hexdigit() {
                any = true;
                index += 1;
            } else if !seen_dot {
                // The hex significand's radix char is the locale
                // decimal point too (strtod grammar, #1531).
                match decimal_point_len_at(rest_bytes, index, dp) {
                    Some(len) => {
                        seen_dot = true;
                        index += len;
                    }
                    None => break,
                }
            } else {
                break;
            }
        }
        any.then_some(index)
    } else {
        None
    };

    if let Some(digits_end) = hex_digits_end {
        let mut end = leading + offset + digits_end;
        // Optional binary exponent: p/P [sign] digit+ ; without a digit the
        // p stays a suffix.
        if matches!(bytes.get(end - leading), Some(b'p') | Some(b'P')) {
            let mut exp = end - leading + 1;
            if matches!(bytes.get(exp), Some(b'-') | Some(b'+')) {
                exp += 1;
            }
            if bytes.get(exp).is_some_and(u8::is_ascii_digit) {
                while bytes.get(exp).is_some_and(u8::is_ascii_digit) {
                    exp += 1;
                }
                end = leading + exp;
            }
        }
        return Some(FloatSubject { start: 0, end });
    }

    // Decimal significand: digits with an optional single dot, then an
    // optional e/E exponent that needs at least one digit (`5e` -> subject
    // `5`, suffix `e`).
    let mut index = 0_usize;
    let mut any_digits = false;
    while rest_bytes.get(index).is_some_and(u8::is_ascii_digit) {
        any_digits = true;
        index += 1;
    }
    if let Some(len) = decimal_point_len_at(rest_bytes, index, dp) {
        index += len;
        while rest_bytes.get(index).is_some_and(u8::is_ascii_digit) {
            any_digits = true;
            index += 1;
        }
    }
    if !any_digits {
        return None;
    }
    if matches!(rest_bytes.get(index), Some(b'e') | Some(b'E')) {
        let mut exp = index + 1;
        if matches!(rest_bytes.get(exp), Some(b'-') | Some(b'+')) {
            exp += 1;
        }
        if rest_bytes.get(exp).is_some_and(u8::is_ascii_digit) {
            while rest_bytes.get(exp).is_some_and(u8::is_ascii_digit) {
                exp += 1;
            }
            index = exp;
        }
    }
    Some(FloatSubject {
        start: 0,
        end: leading + offset + index,
    })
}

#[cfg(test)]
mod zero_alloc_tests {
    use super::*;

    #[test]
    fn fast_decimal_and_base0_integer_parsing_match_gnu() {
        let p = parse_i64("0");
        assert_eq!((p.value, p.invalid), (0, None));
        let p = parse_i64("-0");
        assert_eq!((p.value, p.invalid), (0, None));
        let p = parse_i64("+42");
        assert_eq!((p.value, p.invalid), (42, None));
        let p = parse_i64("-123456789012345678");
        assert_eq!((p.value, p.invalid), (-123456789012345678, None));
        let p = parse_i64("010");
        assert_eq!((p.value, p.invalid), (8, None));
        let p = parse_i64("0x1f");
        assert_eq!((p.value, p.invalid), (31, None));
        let p = parse_i64("0b101");
        assert_eq!((p.value, p.invalid), (5, None));
        let p = parse_i64("08");
        assert_eq!(p.value, 0);
        assert_eq!(p.invalid.as_deref(), Some("08"));
        let p = parse_i64("'A");
        assert_eq!((p.value, p.invalid), (65, None));
        let p = parse_i64("\"");
        assert_eq!((p.value, p.invalid), (0, None));

        let u = parse_u64("-1");
        assert_eq!((u.value, u.invalid), (u64::MAX, None));
        let u = parse_u64("18446744073709551615");
        assert_eq!((u.value, u.invalid), (u64::MAX, None));
    }
}
