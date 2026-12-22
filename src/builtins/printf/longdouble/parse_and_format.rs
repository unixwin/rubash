use super::*;

/// Parse an i128-saturating decimal exponent (`[+-]?digits`).
fn parse_saturating_exp(digits: &str) -> i128 {
    let (sign, body) = match digits.strip_prefix('-') {
        Some(rest) => (-1i128, rest),
        None => (1i128, digits.strip_prefix('+').unwrap_or(digits)),
    };
    if body.is_empty() {
        return 0;
    }
    if body.len() > 19 {
        return sign * (1i128 << 62);
    }
    sign * body.parse::<i128>().unwrap_or(1 << 62)
}

/// Convert a scanned decimal subject (sign included) exactly, then round
/// once to the long-double mantissa.
fn parse_decimal_subject(unsigned: &str, neg: bool) -> (FloatVal, bool) {
    let bytes = unsigned.as_bytes();
    let mut exp_pos = bytes.len();
    for (i, &byte) in bytes.iter().enumerate() {
        if byte == b'e' || byte == b'E' {
            exp_pos = i;
            break;
        }
    }
    let (mant_part, exp_part) = (&unsigned[..exp_pos], &unsigned[exp_pos..]);
    let mut exp10 = if exp_part.is_empty() {
        0i128
    } else {
        parse_saturating_exp(&exp_part[1..])
    };
    let dot = mant_part.find('.').unwrap_or(mant_part.len());
    let (int_digits, frac_digits) = (
        &mant_part[..dot],
        &mant_part[dot + (dot < mant_part.len()) as usize..],
    );
    exp10 -= frac_digits.len() as i128;
    let int_sig = int_digits.trim_start_matches('0');
    let mut sig = String::with_capacity(int_sig.len() + frac_digits.len());
    sig.push_str(int_sig);
    sig.push_str(frac_digits);
    let leading = sig.bytes().take_while(|&b| b == b'0').count();
    let sig = &sig[leading..];
    if sig.is_empty() {
        // Exact zero (also `0e9999`): no ERANGE.
        return (
            FloatVal::Finite {
                neg,
                mant: 0,
                exp: 0,
            },
            false,
        );
    }
    // Trailing zeros fold into the exponent (value-preserving).
    let zeros = sig.bytes().rev().take_while(|&b| b == b'0').count();
    let full_digits = sig.len();
    let sig = &sig[..full_digits - zeros];
    exp10 += zeros as i128;
    // Digit-count magnitude guards (plain i128 arithmetic, no bignum).
    let digits = full_digits - zeros;
    let k_lo = digits as i128 - 1 + exp10;
    if k_lo >= 0 && 3 * k_lo >= 16384 {
        return (FloatVal::Infinite { neg }, true);
    }
    let k_hi = digits as i128 + exp10;
    if k_hi <= 0 && 3 * k_hi <= -16446 {
        return (
            FloatVal::Finite {
                neg,
                mant: 0,
                exp: 0,
            },
            true,
        );
    }
    // Bounded digit window plus sticky bit (see DECIMAL_KEEP_DIGITS).
    let (sig, exp10, sticky) = if sig.len() > DECIMAL_KEEP_DIGITS {
        let drop = sig.len() - DECIMAL_KEEP_DIGITS;
        let sticky = sig.as_bytes()[DECIMAL_KEEP_DIGITS..]
            .iter()
            .any(|&b| b != b'0');
        (&sig[..DECIMAL_KEEP_DIGITS], exp10 + drop as i128, sticky)
    } else {
        (sig, exp10, false)
    };
    let mut num = BigUint::zero();
    for byte in sig.bytes() {
        num.mul_small(10);
        num.add_small((byte - b'0') as u64);
    }
    // |exp10| is guard-bounded to a few thousand here.
    let exp10 = exp10 as i64;
    if exp10 >= 0 {
        for _ in 0..exp10 {
            num.mul_small(5);
        }
        round_scaled_to_ld(&num, &BigUint::from_u64(1), exp10, sticky, neg)
    } else {
        let mut den = BigUint::from_u64(1);
        for _ in 0..-exp10 {
            den.mul_small(5);
        }
        round_scaled_to_ld(&num, &den, exp10, sticky, neg)
    }
}

/// Convert a scanned hex-float subject (`0x...p...`, sign included) exactly,
/// then round once to the long-double mantissa.
fn parse_hex_subject(unsigned: &str, neg: bool) -> (FloatVal, bool) {
    let hex = &unsigned[2..];
    let bytes = hex.as_bytes();
    let mut p_pos = bytes.len();
    for (i, &byte) in bytes.iter().enumerate() {
        if byte == b'p' || byte == b'P' {
            p_pos = i;
            break;
        }
    }
    let (mant_hex, exp_hex) = (&hex[..p_pos], &hex[p_pos..]);
    let mut pexp: i128 = if exp_hex.is_empty() {
        0
    } else {
        parse_saturating_exp(&exp_hex[1..])
    };
    let dot = mant_hex.find('.').unwrap_or(mant_hex.len());
    let (int_hex, frac_hex) = (
        &mant_hex[..dot],
        &mant_hex[dot + (dot < mant_hex.len()) as usize..],
    );
    let frac_len = frac_hex.len();
    let int_sig = int_hex.trim_start_matches('0');
    let mut sig = String::with_capacity(int_sig.len() + frac_hex.len());
    sig.push_str(int_sig);
    sig.push_str(frac_hex);
    let leading = sig.bytes().take_while(|&b| b == b'0').count();
    let sig = &sig[leading..];
    if sig.is_empty() {
        return (
            FloatVal::Finite {
                neg,
                mant: 0,
                exp: 0,
            },
            false,
        );
    }
    // Digit-count magnitude guards.
    let digits = sig.len() as i128;
    pexp -= 4 * frac_len as i128;
    if 4 * (digits - 1) + pexp >= 16384 {
        return (FloatVal::Infinite { neg }, true);
    }
    // Below half the minimum denormal (2^-16446) always rounds to zero;
    // the exact half must reach the rounder, where tie-to-even keeps it
    // zero on its own.
    if 4 * digits + pexp <= -16446 {
        return (
            FloatVal::Finite {
                neg,
                mant: 0,
                exp: 0,
            },
            true,
        );
    }
    // Bounded digit window plus sticky bit. Dropped hex nibbles are exact
    // 4-bit groups, so the exponent compensates (`pexp += 4 * drop`) and
    // the tail can only contribute to `sticky`.
    let (sig, pexp, sticky) = if sig.len() > HEX_KEEP_DIGITS {
        let drop = sig.len() - HEX_KEEP_DIGITS;
        let sticky = sig.as_bytes()[HEX_KEEP_DIGITS..].iter().any(|&b| b != b'0');
        (&sig[..HEX_KEEP_DIGITS], pexp + 4 * drop as i128, sticky)
    } else {
        (sig, pexp, false)
    };
    let mut num = BigUint::zero();
    for byte in sig.bytes() {
        num.mul_small(16);
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            b'A'..=b'F' => byte - b'A' + 10,
            _ => 0,
        };
        num.add_small(digit as u64);
    }
    // `pexp` is guard-bounded; the shift stays small.
    round_scaled_to_ld(&num, &BigUint::from_u64(1), pexp as i64, sticky, neg)
}

/// Convert a scanned float subject (leading blanks + sign + body, exactly as
/// `scan_float_subject` delimited it) to the long-double value, with the
/// ERANGE flag (GNU chk_converror: overflow, or inexact underflow).
pub(in crate::builtins::printf) fn parse_long_double_subject(subject: &str) -> (FloatVal, bool) {
    let body = subject.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (neg, unsigned) = match body.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, body.strip_prefix('+').unwrap_or(body)),
    };
    let bytes = unsigned.as_bytes();
    // inf / nan words (the scan guarantees the shape; any continuation is
    // already outside the subject, so a prefix test is exact).
    if bytes.len() >= 3 {
        let word = |w: &[u8; 3]| {
            bytes[0].eq_ignore_ascii_case(&w[0])
                && bytes[1].eq_ignore_ascii_case(&w[1])
                && bytes[2].eq_ignore_ascii_case(&w[2])
        };
        if word(b"inf") {
            return (FloatVal::Infinite { neg }, false);
        }
        if word(b"nan") {
            return (FloatVal::Nan { neg }, false);
        }
    }
    if bytes.len() >= 2 && bytes[0] == b'0' && (bytes[1] == b'x' || bytes[1] == b'X') {
        return parse_hex_subject(unsigned, neg);
    }
    parse_decimal_subject(unsigned, neg)
}

/// Normalize a small non-negative integer to `(mant, exp)` long-double form.
pub(in crate::builtins::printf) fn normalize_small_int(value: u64) -> (u64, i32) {
    if value == 0 {
        return (0, 0);
    }
    let shift = value.leading_zeros();
    (value << shift, -(shift as i32))
}

/// Exact decimal expansion of `mant * 2^exp`: `(integer_digits, fraction_digits)`.
/// Binary fractions expand finitely, so the fraction holds at most `-exp`
/// digits and the loop always terminates.
pub(in crate::builtins::printf) fn exact_parts(mant: u64, exp: i32) -> (String, String) {
    if mant == 0 {
        return ("0".to_string(), String::new());
    }
    if exp >= 0 {
        let mut int = BigUint::from_u64(mant);
        int.shl(exp as usize);
        return (int.to_decimal_string(), String::new());
    }
    let shift = (-(exp as i64)) as usize;
    let int_part = if shift >= 64 {
        "0".to_string()
    } else {
        (mant >> shift).to_string()
    };
    let mut rem = if shift >= 64 {
        BigUint::from_u64(mant)
    } else {
        let mut masked = BigUint::from_u64(mant);
        masked.mask_low(shift);
        masked
    };
    let mut modulus = BigUint::from_u64(1);
    modulus.shl(shift);
    let mut frac = String::new();
    while !rem.is_zero() && frac.len() < shift {
        rem.mul_small(10);
        let digit = rem.shr_to_u64(shift);
        debug_assert!(digit < 10);
        let mut drop = BigUint::from_u64(digit);
        drop.shl(shift);
        rem.sub_assign(&drop);
        frac.push(decimal_digit_char(digit as u8));
    }
    (int_part, frac)
}

/// The 16 nibbles (MSB first) of a normalized 64-bit mantissa, for `%a`.
pub(in crate::builtins::printf) fn mantissa_nibbles(mant: u64) -> [u8; 16] {
    let mut nibbles = [0u8; 16];
    for (i, slot) in nibbles.iter_mut().enumerate() {
        *slot = ((mant >> (60 - 4 * i)) & 0xF) as u8;
    }
    nibbles
}

/// Render a decimal digit value (0-9) as a char. The reviewed byte->char
/// widening for the printf float engines (see the allowlist in
/// scripts/check-utf8-boundary-hygiene.sh): the operand is a digit by
/// construction, never a UTF-8 continuation byte.
pub(in crate::builtins::printf) fn decimal_digit_char(digit: u8) -> char {
    debug_assert!(digit < 10);
    (b'0' + digit) as char
}

/// Render a hex nibble (0-15) as a char (same reviewed-widening story as
/// `decimal_digit_char`).
pub(in crate::builtins::printf) fn hex_digit_char(nibble: u8, uppercase: bool) -> char {
    debug_assert!(nibble < 16);
    let base = if nibble < 10 {
        b'0'
    } else if uppercase {
        b'A' - 10
    } else {
        b'a' - 10
    };
    (base + nibble) as char
}
