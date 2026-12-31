use super::number::{invalid_number_error, parse_i64};
use super::{Argument, FormatSpec, ParsedFormat, ParsedNumber};

#[path = "spec_raw.rs"]
mod raw;

use raw::{read_i32_or_overflow, StackRaw};

// Only consume a complete N$ selector. Without the '$', leading digits
// still belong to the flags and inline width (including overflow handling).
fn parse_argument<I>(chars: &mut std::iter::Peekable<I>, raw: &mut StackRaw) -> Argument
where
    I: Iterator<Item = char> + Clone,
{
    if !chars.peek().is_some_and(char::is_ascii_digit)
        || chars.clone().find(|ch| !ch.is_ascii_digit()) != Some('$')
    {
        return Argument::Next;
    }
    let mut number = 0usize;
    while let Some(ch) = chars.next_if(char::is_ascii_digit) {
        raw.push_char(ch);
        number = number
            .saturating_mul(10)
            .saturating_add((ch as u8 - b'0') as usize);
    }
    chars.next();
    raw.push_char('$');
    Argument::Numbered(number)
}

pub(super) fn parse_format_spec<I>(chars: &mut std::iter::Peekable<I>) -> ParsedFormat
where
    I: Iterator<Item = char> + Clone,
{
    let mut raw = StackRaw::new();
    let mut spec = FormatSpec {
        argument: parse_argument(chars, &mut raw),
        ..FormatSpec::default()
    };

    while let Some(flag) = chars.peek().copied() {
        match flag {
            '-' => spec.left_adjust = true,
            '0' => spec.zero_pad = true,
            '#' => spec.alternate_form = true,
            '+' => spec.explicit_sign = true,
            ' ' => spec.leading_space_sign = true,
            '\'' => {}
            _ => break,
        }
        raw.push_char(flag);
        chars.next();
    }

    if chars.peek() == Some(&'*') {
        chars.next();
        raw.push_char('*');
        spec.width_from_arg = Some(parse_argument(chars, &mut raw));
    } else {
        let (width, overflow_digits) = read_i32_or_overflow(chars, &mut raw);
        // GNU printf.def:897-901 decodeint(): inline field width is an
        // int; values outside i32 range return 0 (overflow_retval). Clamp
        // to avoid huge padding allocation (issue #90).
        if let Some(digits) = overflow_digits {
            spec.width = Some(0);
            spec.inline_width_overflow = true;
            spec.width_digits = Some(digits);
        } else if let Some(w) = width {
            spec.width = Some(w as usize);
        }
    }
    if chars.peek() == Some(&'.') {
        chars.next();
        raw.push_char('.');
        if chars.peek() == Some(&'*') {
            chars.next();
            raw.push_char('*');
            spec.precision_from_arg = Some(parse_argument(chars, &mut raw));
        } else {
            let (precision, overflow_digits) = read_i32_or_overflow(chars, &mut raw);
            // GNU printf.def:912-918 decodeint(): inline precision is an
            // int; values outside i32 range return -1 (overflow_retval,
            // meaning "no precision"). A missing digit string is treated
            // as precision 0.
            if let Some(digits) = overflow_digits {
                // Overflow: GNU's printstr adjusts pr back to
                // `precision` (0 from printf_builtin), yielding
                // precision 0, not -1. The %Q adjustment in
                // printf_builtin instead decodes to -1 (no truncation)
                // and re-derives the precision from the quoted length,
                // so the overflow flag -- not this clamp -- drives it.
                spec.precision = Some(0);
                spec.inline_precision_overflow = true;
                spec.precision_digits = Some(digits);
            } else if let Some(p) = precision {
                spec.precision = Some(p as usize);
            } else {
                spec.precision = Some(0);
            }
        }
    }

    if chars.peek() == Some(&'(') {
        chars.next();
        raw.push_char('(');
        let mut time_format = String::new();
        let mut depth = 1;
        for ch in chars.by_ref() {
            raw.push_char(ch);
            match ch {
                '(' => {
                    depth += 1;
                    time_format.push(ch);
                }
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    time_format.push(ch);
                }
                _ => time_format.push(ch),
            }
        }
        if depth != 0 {
            // GNU printf.def:598-614: the scan for the closing paren ran
            // off the end of the format (*fmt == '\0'), so the warning
            // names '\0' and the directive is rescanned as literal text
            // (rubash#1490).
            return ParsedFormat::InvalidTime {
                rescan: raw.into_rescan_after_percent(),
            };
        }
        spec.time_format = Some(time_format);
    }

    // GNU printf.def:472-477: `longform' is set when the `l' length
    // modifier precedes the conversion character; it selects the wide
    // (%ls/%lc) code path whenever the locale is multibyte.
    while let Some(length @ ('h' | 'j' | 'l' | 'L' | 't' | 'z')) = chars.peek().copied() {
        if length == 'l' {
            spec.wide = true;
        }
        raw.push_char(length);
        chars.next();
    }

    let Some(specifier) = chars.next() else {
        // A `%(...)` directive whose format ends right after the closing
        // paren hits the same GNU printf.def:609 arm as the unterminated
        // scan (*fmt == '\0' after the paren): warning naming '\0', `%`
        // printed, rest rescanned (rubash#1490). Any other truncated
        // directive is the printf.def:483 missing-format-character error.
        if spec.time_format.is_some() {
            return ParsedFormat::InvalidTime {
                rescan: raw.into_rescan_after_percent(),
            };
        }
        return ParsedFormat::Missing(raw.into_string());
    };
    spec.specifier = specifier;
    // `spec.raw` is only consulted when a `%(...)` directive is followed by a
    // specifier other than `T` (to rescan `&spec.raw[1..]`). Skip allocating it
    // on every ordinary conversion.
    if spec.time_format.is_some() && specifier != 'T' {
        raw.push_char(specifier);
        spec.raw = raw.into_string();
    }
    ParsedFormat::Spec(spec)
}

pub(super) fn resolve_dynamic_format_args(
    spec: &mut FormatSpec,
    width_arg: Option<&str>,
    precision_arg: Option<&str>,
) -> Vec<String> {
    let mut errors = Vec::new();
    if let Some(raw) = width_arg {
        let ParsedNumber {
            value: width,
            invalid,
        } = parse_i64(raw);
        if let Some(invalid) = invalid {
            errors.push(invalid_number_error(&invalid));
        }
        // GNU printf.def:1400-1424 getint(): field width is an int, so
        // values outside i32 range return 0 (the overflow_retval for
        // width) after chk_converror reports the argument with
        // printf_erange (conversion_error -> exit status 1). Without this
        // clamp, a huge width argument causes apply_width to allocate
        // gigabytes of padding, hanging the process (issue #90,
        // printf7.sub overflow tests).
        let width = match i32::try_from(width) {
            Ok(w) => w,
            Err(_) => {
                if !errors.iter().any(|error| error.contains(raw)) {
                    errors.push(invalid_number_error(&format!(
                        "__rubash_printf_overflow__:{raw}"
                    )));
                }
                0
            }
        };
        if width < 0 {
            spec.left_adjust = true;
            spec.width = Some(width.unsigned_abs() as usize);
        } else {
            spec.width = Some(width as usize);
        }
    }

    if let Some(raw) = precision_arg {
        let ParsedNumber {
            value: precision,
            invalid,
        } = parse_i64(raw);
        if let Some(invalid) = invalid {
            errors.push(invalid_number_error(&invalid));
        }
        // GNU printf.def:1400-1424 getint(): precision is an int, so
        // values outside i32 range return -1 (the overflow_retval for
        // precision, meaning "no precision") after the same
        // chk_converror/printf_erange diagnostic.
        let precision = match i32::try_from(precision) {
            Ok(p) => p,
            Err(_) => {
                if !errors.iter().any(|error| error.contains(raw)) {
                    errors.push(invalid_number_error(&format!(
                        "__rubash_printf_overflow__:{raw}"
                    )));
                }
                -1
            }
        };
        spec.precision = (precision >= 0).then_some(precision as usize);
    }
    errors
}

pub(super) fn valid_format_specifier(specifier: char) -> bool {
    matches!(
        specifier,
        's' | 'S'
            | 'b'
            | 'q'
            | 'Q'
            | 'c'
            | 'C'
            | 'd'
            | 'i'
            | 'u'
            | 'x'
            | 'X'
            | 'o'
            | 'f'
            | 'F'
            | 'e'
            | 'E'
            | 'g'
            | 'G'
            | 'a'
            | 'A'
            | 'n'
            | 'T'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_format_spec_inline_overflow_matches_usize_then_i32() {
        // Fits in usize but exceeds i32::MAX -> inline overflow flagged.
        let mut chars = "3000000000.3000000001s".chars().peekable();
        match parse_format_spec(&mut chars) {
            ParsedFormat::Spec(spec) => {
                assert!(spec.inline_width_overflow);
                assert_eq!(spec.width, Some(0));
                assert_eq!(spec.width_digits.as_deref(), Some("3000000000"));
                assert!(spec.inline_precision_overflow);
                assert_eq!(spec.precision, Some(0));
                assert_eq!(spec.precision_digits.as_deref(), Some("3000000001"));
            }
            _ => panic!("expected ParsedFormat::Spec"),
        }

        // Overflows usize -> the same overflow verdict: GNU decodeint's
        // ckd_mul fails either way, so bash 5.3.20 prints "Value too large
        // for defined data type" for `%99999999999999999999s` too.
        let mut chars = "99999999999999999999.99999999999999999999s"
            .chars()
            .peekable();
        match parse_format_spec(&mut chars) {
            ParsedFormat::Spec(spec) => {
                assert!(spec.inline_width_overflow);
                assert_eq!(spec.width, Some(0));
                assert_eq!(spec.width_digits.as_deref(), Some("99999999999999999999"));
                assert!(spec.inline_precision_overflow);
                assert_eq!(spec.precision, Some(0));
                assert_eq!(
                    spec.precision_digits.as_deref(),
                    Some("99999999999999999999")
                );
            }
            _ => panic!("expected ParsedFormat::Spec"),
        }
    }
}
