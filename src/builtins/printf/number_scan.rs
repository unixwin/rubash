// Integer/float subject scanners for `printf` numeric conversions.
// Included from `number.rs` (rubash#4208 split).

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
#[inline]
fn skip_leading_space(value: &str) -> &str {
    let bytes = value.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    &value[i..]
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
    // Fast u64 lane when digit count is guaranteed below 2^60 for any radix <= 16
    // (15 hex digits = 60 bits < i64::MAX < limit).
    if scan.digits.len() <= 15 {
        let mut acc: u64 = 0;
        match scan.radix {
            16 => {
                for &b in scan.digits {
                    let d = match b {
                        b'0'..=b'9' => u64::from(b - b'0'),
                        b'a'..=b'f' => u64::from(b - b'a' + 10),
                        _ => u64::from(b - b'A' + 10),
                    };
                    acc = (acc << 4) | d;
                }
            }
            8 => {
                for &b in scan.digits {
                    acc = (acc << 3) | u64::from(b - b'0');
                }
            }
            2 => {
                for &b in scan.digits {
                    acc = (acc << 1) | u64::from(b - b'0');
                }
            }
            _ => {
                for &b in scan.digits {
                    acc = acc * 10 + u64::from(b - b'0');
                }
            }
        }
        return (u128::from(acc), false);
    }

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
