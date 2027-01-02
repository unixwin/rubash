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
    // Fast path for plain decimal integers up to 18 digits: every u64 fits
    // bit-exact in 80-bit extended precision without locale lookup or bignum
    // parsing. Exclude `-0` so negative zero preserves its sign bit.
    if let Some((mag, neg)) = fast_plain_decimal(value) {
        if mag > 0 || !value.starts_with('-') {
            return ParsedNumber {
                value: FloatVal::from_small_int(mag, neg),
                invalid: None,
            };
        }
    }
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

include!("number_scan.rs");
