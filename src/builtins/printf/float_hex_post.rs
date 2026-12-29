//! Hex-float formatting (`%a`/`%A`) and decimal-point/zero-trimming helpers.

use super::super::longdouble::{hex_digit_char, mantissa_nibbles};
use super::super::FormatSpec;

/// `%a`/`%A`: the 64-bit long-double mantissa as hex nibbles (glibc `%La`
/// style) — point after the first nibble, trailing-zero nibbles stripped
/// unless a precision is given, exponent `D = exp + 60` so that
/// `lead.rest * 2^D` is the value (oracle: `%a` of 5 -> `0xap-1`,
/// `%.2a` of 4.2 -> `0x8.66p-1`).
pub(super) fn format_hex_ld(mant: u64, exp: i32, spec: &FormatSpec, uppercase: bool) -> String {
    let (prefix, exponent_marker) = if uppercase { ("0X", 'P') } else { ("0x", 'p') };
    let hex = |nibble: u8| hex_digit_char(nibble, uppercase);
    let nibbles = mantissa_nibbles(mant);
    let mut lead = nibbles[0];
    let mut frac: Vec<u8> = nibbles[1..].to_vec();
    // D is guard-bounded: exp in [-16445, ~16321] keeps D in i64 range.
    // An exact zero prints exponent +0 (glibc %La of 0.0L -> 0x0p+0).
    let mut d = if mant == 0 { 0 } else { exp as i64 + 60 };
    match spec.precision {
        None => {
            while frac.last() == Some(&0) {
                frac.pop();
            }
        }
        Some(n) => {
            if frac.len() > n {
                let guard = frac[n];
                let sticky = frac[n + 1..].iter().any(|&x| x != 0);
                let kept_odd = if n == 0 {
                    lead % 2 == 1
                } else {
                    frac[n - 1] % 2 == 1
                };
                let round_up = guard > 8 || (guard == 8 && (sticky || kept_odd));
                frac.truncate(n);
                if round_up {
                    let mut carry = true;
                    for slot in frac.iter_mut().rev() {
                        if !carry {
                            break;
                        }
                        if *slot < 0xF {
                            *slot += 1;
                            carry = false;
                        } else {
                            *slot = 0;
                        }
                    }
                    if carry {
                        lead += 1;
                        if lead == 0x10 {
                            // Carried past the leading nibble:
                            // renormalize (0x1.0 * 2^(D+4)).
                            lead = 1;
                            frac = vec![0; n];
                            d += 4;
                        }
                    }
                }
            } else {
                while frac.len() < n {
                    frac.push(0);
                }
            }
        }
    }
    let mut rendered = format!("{prefix}{}", hex(lead));
    if !frac.is_empty() || spec.alternate_form || spec.precision.unwrap_or(0) > 0 {
        rendered.push('.');
        rendered.extend(frac.iter().map(|&nibble| hex(nibble)));
    }
    rendered.push(exponent_marker);
    if d >= 0 {
        rendered.push('+');
    }
    rendered.push_str(&d.to_string());
    rendered
}

pub(super) fn ensure_float_decimal_point(rendered: &mut String) {
    let exponent_index = rendered.find(['e', 'E']);
    let mantissa_end = exponent_index.unwrap_or(rendered.len());
    if !rendered[..mantissa_end].contains('.') {
        rendered.insert(mantissa_end, '.');
    }
}

pub(super) fn ensure_general_alternate_form(rendered: &mut String, precision: usize) {
    ensure_float_decimal_point(rendered);

    let exponent_index = rendered.find(['e', 'E']).unwrap_or(rendered.len());
    let mantissa = &rendered[..exponent_index];
    let digits = mantissa.chars().filter(|ch| ch.is_ascii_digit()).count();

    if digits >= precision {
        return;
    }

    let padding: String = std::iter::repeat_n('0', precision - digits).collect();
    rendered.insert_str(exponent_index, &padding);
}

pub(super) fn trim_general_trailing_zeroes(rendered: &mut String) {
    let exponent_index = rendered.find(['e', 'E']).unwrap_or(rendered.len());
    let exponent = rendered[exponent_index..].to_string();
    let mut mantissa = rendered[..exponent_index].to_string();

    if mantissa.contains('.') {
        while mantissa.ends_with('0') {
            mantissa.pop();
        }
        if mantissa.ends_with('.') {
            mantissa.pop();
        }
    }

    *rendered = format!("{mantissa}{exponent}");
}
