//! rubash#879: 80-bit extended (long double) float semantics for printf.
//!
//! GNU bash converts printf float operands with strtold and formats the
//! long double with glibc: `%f` of `1e999` is the full ~1000-digit decimal
//! expansion (not `inf`), and `%a` prints the 64-bit mantissa nibble-style
//! (`5` -> `0xap-1`). Rust has no 80-bit float and the host libc differs per
//! platform (MSVC `long double` is just `double`), so this module emulates
//! the x86-64 80-bit extended format in pure Rust.
//!
//! A finite value is `mant * 2^exp` with a 64-bit `mant` (explicit leading 1
//! for normals; denormals pin `exp` to [`LD_DENORM_EXP`] with `mant < 2^63`).
//! Decimal/hex literals convert exactly (small [`BigUint`]) and round once
//! to 64 mantissa bits (round-half-even), mirroring strtold; every formatter
//! then works from exact digits (binary fractions expand finitely), so all
//! rounding is exact. Absurd inputs are decided by digit-count magnitude
//! guards or capped to a bounded digit window with a sticky bit, so no path
//! builds a giant bignum.

use std::cmp::Ordering;

mod biguint;
mod parse_and_format;
use biguint::BigUint;

pub(super) use parse_and_format::{
    decimal_digit_char, exact_parts, hex_digit_char, mantissa_nibbles, normalize_small_int,
    parse_long_double_subject,
};

/// A printf float operand in long-double terms.
pub(super) enum FloatVal {
    Finite { neg: bool, mant: u64, exp: i32 },
    Infinite { neg: bool },
    Nan { neg: bool },
}

impl FloatVal {
    /// Positive zero (empty and unconvertible operands; printf.def
    /// getfloatmax returns 0 for a missing argument).
    pub(super) fn zero() -> Self {
        FloatVal::Finite {
            neg: false,
            mant: 0,
            exp: 0,
        }
    }

    /// An exact small integer (quote-constant operands via asciicode).
    pub(super) fn from_small_int(value: u64, neg: bool) -> Self {
        let (mant, exp) = normalize_small_int(value);
        FloatVal::Finite {
            neg: neg && mant != 0,
            mant,
            exp,
        }
    }
}

/// Largest unbiased binary exponent of a finite long double (2^16384 is inf).
const LD_MAX_UNBIASED_EXP: i64 = 16383;
/// Smallest unbiased binary exponent of a normal (`2^-16382`).
const LD_MIN_NORMAL_UNBIASED_EXP: i64 = -16382;
/// Denormal value = `mant * 2^LD_DENORM_EXP` with `mant < 2^63`.
const LD_DENORM_EXP: i32 = -16445;
/// Significant digits kept for decimal conversion. Unlike hex nibbles a
/// dropped decimal digit is not bit-aligned, so truncating the tail can
/// shift the value across a binary rounding boundary that `sticky` alone
/// cannot rescue (only `low3 == 0b100` consults it): the window is wide
/// enough that a boundary counterexample needs a >2048-significant-digit
/// literal, while still bounding the bignum. The dropped tail folds into
/// `sticky`.
const DECIMAL_KEEP_DIGITS: usize = 2048;
/// Significant hex digits kept for hex conversion (same rationale).
const HEX_KEEP_DIGITS: usize = 100;

/// `floor(log2(n / d))` for `n, d > 0`.
fn floor_log2_ratio(n: &BigUint, d: &BigUint) -> i64 {
    let bn = n.bit_len() as i64;
    let bd = d.bit_len() as i64;
    if bn >= bd {
        let diff = (bn - bd) as usize;
        let mut shifted = d.clone();
        shifted.shl(diff);
        if n.cmp(&shifted) != Ordering::Less {
            diff as i64
        } else {
            diff as i64 - 1
        }
    } else {
        let diff = (bd - bn) as usize;
        let mut shifted = n.clone();
        shifted.shl(diff);
        if shifted.cmp(d) != Ordering::Less {
            -(diff as i64)
        } else {
            -(diff as i64) - 1
        }
    }
}

/// `floor(n * 2^shift / d)` with `shift` possibly negative (then the
/// denominator shifts instead, keeping the floor exact).
fn scaled_divmod(n: &BigUint, d: &BigUint, shift: i64) -> (BigUint, BigUint) {
    if shift >= 0 {
        let mut numerator = n.clone();
        numerator.shl(shift as usize);
        numerator.divmod(d)
    } else {
        let mut denominator = d.clone();
        denominator.shl((-shift) as usize);
        n.divmod(&denominator)
    }
}

/// Round the exact positive value `n * 2^shift / d` (`n > 0`, `d > 0`) to a
/// 64-bit long-double mantissa (round-half-even). `sticky_in` covers value
/// dropped before this call (capped digit windows). Returns the value and
/// the ERANGE flag (overflow, or inexact underflow).
fn round_scaled_to_ld(
    n: &BigUint,
    d: &BigUint,
    shift: i64,
    sticky_in: bool,
    neg: bool,
) -> (FloatVal, bool) {
    debug_assert!(!n.is_zero() && !d.is_zero());
    let binary_exp = floor_log2_ratio(n, d) + shift;
    if binary_exp > LD_MAX_UNBIASED_EXP {
        // At or above 2^16384: rounds to infinity (ERANGE always: the
        // rounded result differs from any finite value here).
        return (FloatVal::Infinite { neg }, true);
    }
    if binary_exp < LD_MIN_NORMAL_UNBIASED_EXP {
        // Denormal range: round value * 2^16445 to an integer.
        let (doubled, rem) = scaled_divmod(n, d, shift + 16446);
        debug_assert!(doubled.bit_len() <= 64);
        let q = doubled.low_u64();
        let guard = q & 1;
        // Round-half-even at the integer: the dropped fraction is
        // guard/2 + rem/(2*d) plus anything truncated earlier.
        let round_up = guard == 1 && (!rem.is_zero() || sticky_in || ((q >> 1) & 1) == 1);
        let rounded = (q >> 1).wrapping_add(round_up as u64);
        let inexact = guard == 1 || !rem.is_zero() || sticky_in;
        if rounded == 0 {
            // Positive value rounding to zero is always inexact (ERANGE).
            return (
                FloatVal::Finite {
                    neg,
                    mant: 0,
                    exp: 0,
                },
                true,
            );
        }
        // `rounded == 2^63` is the smallest normal, carried in the same
        // representation (mant MSB set, exp pinned).
        return (
            FloatVal::Finite {
                neg,
                mant: rounded,
                exp: LD_DENORM_EXP,
            },
            inexact,
        );
    }
    // Normal range: extract the top 64 bits plus guard and sticky.
    let (wide, rem) = scaled_divmod(n, d, shift + 66 - binary_exp);
    debug_assert!(wide.bit_len() <= 67);
    let kept = wide.shr_to_u64(3);
    let low3 = wide.low_u64() & 0b111;
    let guard = (low3 >> 2) & 1;
    // Dropped fraction: low3/8 + rem/(8*d) plus truncated-earlier value.
    // A bare `100` rest is the halfway tie, broken towards even.
    let tie = low3 == 0b100 && rem.is_zero() && !sticky_in;
    let round_up = guard == 1 && (!tie || (kept & 1) == 1);
    let (mut mant, mut exp) = (kept, binary_exp - 63);
    if round_up {
        mant = mant.wrapping_add(1);
        if mant == 0 {
            // Carried past 2^64: renormalize; reaching 2^16384 is infinity.
            // The renormalized value is `2^63 * 2^exp`, unbiased exponent
            // `exp + 63`; only binary_exp == 16383 can reach 16384 here
            // (larger values returned early above).
            mant = 1u64 << 63;
            exp += 1;
            if exp + 63 > LD_MAX_UNBIASED_EXP {
                return (FloatVal::Infinite { neg }, true);
            }
        }
    }
    debug_assert!(mant >> 63 == 1);
    (
        FloatVal::Finite {
            neg,
            mant,
            exp: exp as i32,
        },
        false,
    )
}

/// Powers of five that fit the u128 fast path (5^0 ..= 5^27 < 2^63).
const POW5: [u64; 28] = {
    let mut table = [1u64; 28];
    let mut i = 1;
    while i < 28 {
        table[i] = table[i - 1] * 5;
        i += 1;
    }
    table
};

/// `floor(log2(n / d))` for `n, d > 0` (u128 twin of floor_log2_ratio).
fn floor_log2_ratio_u128(n: u128, d: u128) -> i64 {
    let bn = 128 - n.leading_zeros() as i64;
    let bd = 128 - d.leading_zeros() as i64;
    if bn >= bd {
        let diff = (bn - bd) as u32;
        if n >= d << diff {
            diff as i64
        } else {
            diff as i64 - 1
        }
    } else {
        let diff = (bd - bn) as u32;
        if n << diff >= d {
            -(diff as i64)
        } else {
            -(diff as i64) - 1
        }
    }
}

/// Decimal subject `sig * 10^exp10` (sig: significant digits, no leading
/// or trailing zeros) rounded once to the long-double mantissa, computed
/// in u128 when every intermediate provably fits; `None` hands the value
/// to the exact BigUint path. Mirrors round_scaled_to_ld's normal-range
/// arm step for step (the operands here are far from the denormal and
/// overflow ranges: |value| lies within [1e-45, 1e47]).
///
/// Bounds: sig < 10^19 < 2^64. exp10 >= 0: n = sig * 5^exp10 < 2^127,
/// d = 1. exp10 < 0: n = sig, d = 5^-exp10 < 2^61 (exp10 >= -26), and
/// the scaled numerator n * 2^(66 - floor_log2(n/d)) has at most
/// 67 + bits(d) <= 128 bits.
fn parse_decimal_small(sig: &str, exp10: i128, neg: bool) -> Option<FloatVal> {
    if sig.is_empty() || sig.len() > 19 || !(-26..=27).contains(&exp10) {
        return None;
    }
    let mut digits: u64 = 0;
    for byte in sig.bytes() {
        digits = digits * 10 + u64::from(byte - b'0');
    }
    let (n, d): (u128, u128) = if exp10 >= 0 {
        (u128::from(digits) * u128::from(POW5[exp10 as usize]), 1)
    } else {
        (u128::from(digits), u128::from(POW5[(-exp10) as usize]))
    };
    let shift = exp10 as i64;
    let fl = floor_log2_ratio_u128(n, d);
    let binary_exp = fl + shift;
    let t = 66 - fl;
    let (wide, rem_nonzero) = if t >= 0 {
        let numerator = n << t;
        (numerator / d, !numerator.is_multiple_of(d))
    } else {
        // Only reachable with d == 1 (n wider than 67 bits).
        let drop = (-t) as u32;
        (n >> drop, n & ((1u128 << drop) - 1) != 0)
    };
    debug_assert!(wide >> 67 == 0);
    let kept = (wide >> 3) as u64;
    let low3 = (wide & 0b111) as u64;
    let guard = (low3 >> 2) & 1;
    let tie = low3 == 0b100 && !rem_nonzero;
    let round_up = guard == 1 && (!tie || (kept & 1) == 1);
    let (mut mant, mut exp) = (kept, binary_exp - 63);
    if round_up {
        mant = mant.wrapping_add(1);
        if mant == 0 {
            mant = 1u64 << 63;
            exp += 1;
        }
    }
    debug_assert!(mant >> 63 == 1);
    Some(FloatVal::Finite {
        neg,
        mant,
        exp: exp as i32,
    })
}
