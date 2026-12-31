use super::escape::{expand_percent_b, shell_quote_form};
use super::float::format_float;
use super::longdouble::FloatVal;
use super::number::{invalid_number_error, parse_i64, parse_long_double, parse_u64};
use super::FormatSpec;
use std::borrow::Cow;

/// One queued diagnostic: the bare builtin_error body plus whether it is
/// fatal (GNU conversion_error -> exit status 1). The tescape missing-digit
/// messages are builtin_error without conversion_error, so they stay
/// non-fatal; every numeric parse/ERANGE diagnostic is fatal.
pub(super) type Diagnostic = (String, bool);

pub(super) fn format_value<'a>(
    value: &'a str,
    spec: &FormatSpec,
    arg_present: bool,
    scratch: &'a mut [u8; 64],
) -> (Cow<'a, str>, bool, Vec<Diagnostic>) {
    let mut stop_output = false;
    let mut diagnostics: Vec<Diagnostic> = Vec::new();
    let mut invalid_number: Option<String> = None;
    let mut nonfinite = false;
    // GNU printf.def units model (printf_builtin + printstr/printwidestr):
    //   * `%ls`/`%S`/`%lc`/`%C` (longform or the uppercase conversion) go
    //     through printwidestr and count CHARACTERS, but only when the
    //     locale is multibyte (locale_mb_cur_max > 1, printf.def:496-547);
    //   * plain `%s`/`%c` are handed to the C library printf via the PF
    //     macro / take arg[0] in getchr, so width and precision count
    //     BYTES in every locale;
    //   * `%b`/`%q`/`%Q` go through printstr over the byte string, so
    //     their precision is a BYTE count as well.
    let wide = spec.wide || matches!(spec.specifier, 'S' | 'C');
    // rubash#2979: the multibyte question is asked of the ACTIVE locale
    // (the dispatch funnel's ShellLocaleGuard), not the process env —
    // GNU's printwidestr decision reads locale_mb_cur_max, which the
    // sv_locale watchers keep equal to the shell's variable table.
    let byte_mode = !(wide && crate::locale::is_multi_byte_active());
    // rubash#3008: `%S` in a single-byte locale never reaches the wide
    // path (printf.def:532 gates it on locale_mb_cur_max > 1); the
    // directive falls to the PF macro (printf.def:153), which hands
    // the "%S" format and the byte-string argument to libc printf —
    // glibc reads the argument as a wchar_t *, the conversion fails
    // with EILSEQ, and PF reports strerror(EILSEQ) via builtin_error
    // and PRETURNs: the directive emits nothing (not even width
    // padding), output already produced stays, and the builtin stops
    // with EXECUTION_FAILURE. The failure is keyed on the `S`
    // specifier alone: the modstart rewrite (printf.def:490) turns
    // `%ls` into "%s" before PF, and `%C` takes the narrow getchr
    // path, so both still print in a single-byte locale. In a
    // multibyte locale getwidestr cannot fail (an invalid sequence
    // widens byte-wise, printf.def:1570), so this is the only
    // failing direction.
    if spec.specifier == 'S' && !crate::locale::is_multi_byte_active() {
        return (
            Cow::Borrowed(""),
            true,
            vec![(
                "printf: Invalid or incomplete multibyte or wide character".to_string(),
                true,
            )],
        );
    }
    // GNU printf.def:681-694: a %Q precision that overflows decodes to -1
    // (no truncation of the unquoted argument); the effective precision is
    // then re-derived from the quoted length in printstr.
    let effective_precision = if spec.specifier == 'Q' && spec.inline_precision_overflow {
        None
    } else {
        spec.precision
    };
    let rendered: Cow<'_, str> = match spec.specifier {
        's' | 'S' => truncate_precision_str(value, effective_precision, byte_mode),
        'b' => {
            let (expanded, stop, diagnostic) = expand_percent_b(value);
            stop_output = stop;
            // GNU tescape's missing-digit diagnostic is builtin_error-only
            // (no conversion_error): non-fatal, prefixed by render_one_pass.
            if let Some(body) = diagnostic {
                diagnostics.push((body, false));
            }
            match expanded {
                Cow::Borrowed(text) => truncate_precision_str(text, effective_precision, byte_mode),
                Cow::Owned(text) => {
                    truncate_precision_locale(text, effective_precision, byte_mode).into()
                }
            }
        }
        'q' => truncate_precision_locale(
            shell_quote_form(value, spec.alternate_form),
            effective_precision,
            byte_mode,
        )
        .into(),
        'Q' => {
            let truncated = truncate_precision_str(value, effective_precision, byte_mode);
            shell_quote_form(&truncated, spec.alternate_form).into()
        }
        'c' | 'C' => first_char_or_byte(value, byte_mode).into(),
        'd' | 'i' => {
            let parsed = parse_i64(value);
            invalid_number = parsed.invalid;
            format_integer(parsed.value.unsigned_abs(), parsed.value < 0, spec, scratch)
        }
        'u' | 'x' | 'X' | 'o' => {
            let parsed = parse_u64(value);
            invalid_number = parsed.invalid;
            format_integer(parsed.value, false, spec, scratch)
        }
        'f' | 'F' | 'e' | 'E' | 'g' | 'G' | 'a' | 'A' => {
            let parsed = parse_long_double(value);
            invalid_number = parsed.invalid;
            nonfinite = !matches!(parsed.value, FloatVal::Finite { .. });
            format_float(parsed.value, spec, spec.specifier).into()
        }
        other => {
            let mut fallback = String::from('%');
            fallback.push(other);
            fallback.into()
        }
    };

    // GNU getintmax/getuintmax (printf.def:1416+): a PRESENT but empty
    // numeric operand makes strtoimax leave ep==s, so chk_converror calls
    // sh_invalidnum (`printf: : invalid number') and renders 0; a MISSING
    // argument silently converts as 0. Checked after the match arms because
    // parse_i64("") itself reports no issue.
    let numeric_specifier = matches!(
        spec.specifier,
        'd' | 'i' | 'u' | 'x' | 'X' | 'o' | 'f' | 'F' | 'e' | 'E' | 'g' | 'G' | 'a' | 'A'
    );
    if numeric_specifier && arg_present && value.is_empty() && invalid_number.is_none() {
        invalid_number = Some(String::new());
    }
    if let Some(value) = invalid_number {
        diagnostics.push((invalid_number_error(&value), true));
    }
    // Integer fields already include precision and width. For all other
    // fields only finite floats honor the zero flag (printf.def PF/printstr).
    let rendered = if matches!(spec.specifier, 'd' | 'i' | 'u' | 'x' | 'X' | 'o') {
        rendered
    } else {
        apply_width_locale(
            rendered,
            spec.width,
            spec.left_adjust,
            spec.zero_pad && numeric_specifier && !nonfinite,
            spec.specifier,
            byte_mode,
        )
    };
    (rendered, stop_output, diagnostics)
}

pub(super) fn truncate_precision(value: String, precision: Option<usize>) -> String {
    let Some(precision) = precision else {
        return value;
    };
    value.chars().take(precision).collect()
}

/// Locale-aware precision: character count in a multibyte locale, raw byte
/// count otherwise. Byte truncation is not rewound to a character boundary,
/// which is why a cut can leave a dangling multibyte lead byte behind.
#[inline]
fn has_raw_byte_marker(value: &str) -> bool {
    if value.is_ascii() {
        return false;
    }
    char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
        .is_some_and(|sentinel| value.contains(sentinel))
}

fn truncate_precision_str<'a>(
    value: &'a str,
    precision: Option<usize>,
    byte_mode: bool,
) -> Cow<'a, str> {
    let Some(precision) = precision else {
        return Cow::Borrowed(value);
    };
    if !byte_mode {
        if value.is_ascii() {
            return if value.len() <= precision {
                Cow::Borrowed(value)
            } else {
                Cow::Borrowed(&value[..precision])
            };
        }
        return Cow::Borrowed(
            value
                .char_indices()
                .nth(precision)
                .map_or(value, |(end, _)| &value[..end]),
        );
    }
    if !has_raw_byte_marker(value) {
        if value.len() <= precision {
            return Cow::Borrowed(value);
        }
        if value.is_char_boundary(precision) {
            return Cow::Borrowed(&value[..precision]);
        }
        return Cow::Owned(crate::executor::substitution_metadata::bytes_to_shell_text(
            &value.as_bytes()[..precision],
        ));
    }
    let raw = locale_byte_span(value);
    if raw.len() <= precision {
        return Cow::Borrowed(value);
    }
    Cow::Owned(crate::executor::substitution_metadata::bytes_to_shell_text(
        &raw[..precision],
    ))
}

/// Locale-aware precision: character count in a multibyte locale, raw byte
/// count otherwise. Byte truncation is not rewound to a character boundary,
/// which is why a cut can leave a dangling multibyte lead byte behind.
fn truncate_precision_locale(
    mut value: String,
    precision: Option<usize>,
    byte_mode: bool,
) -> String {
    let Some(precision) = precision else {
        return value;
    };
    if !byte_mode {
        if value.is_ascii() {
            if value.len() > precision {
                value.truncate(precision);
            }
            return value;
        }
        return value.chars().take(precision).collect();
    }
    if !has_raw_byte_marker(&value) {
        if value.len() <= precision {
            return value;
        }
        if value.is_char_boundary(precision) {
            value.truncate(precision);
            return value;
        }
        return crate::executor::substitution_metadata::bytes_to_shell_text(
            &value.as_bytes()[..precision],
        );
    }
    let raw = locale_byte_span(&value);
    if raw.len() <= precision {
        return value;
    }
    crate::executor::substitution_metadata::bytes_to_shell_text(&raw[..precision])
}

/// `%c`/`%lc`: GNU getchr returns arg[0] -- the first raw BYTE for the
/// narrow form in every locale; the wide form (%lc/%C, multibyte locale)
/// converts the first CHARACTER (getwidechar/mbrtowc). Both an empty and a
/// missing argument yield a NUL byte (getchr's `return ('\0')`, PF prints
/// it), so `%c` with no argument emits one NUL (printf.tests `printf
/// '%c\n'` case).
fn first_char_or_byte(value: &str, byte_mode: bool) -> String {
    if !byte_mode {
        return value.chars().next().unwrap_or('\0').to_string();
    }
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return crate::executor::substitution_metadata::bytes_to_shell_text(&[0]);
    }
    if bytes[0] < 0x80 && bytes[0] != 0 {
        return char::from(bytes[0]).to_string();
    }
    let raw = locale_byte_span(value);
    if raw.is_empty() {
        return crate::executor::substitution_metadata::bytes_to_shell_text(&[0]);
    }
    crate::executor::substitution_metadata::bytes_to_shell_text(&raw[..1])
}

/// Locale-aware width: counts bytes in a single-byte locale so the padding
/// reaches the byte target, not the character target.
fn apply_width_locale(
    value: Cow<'_, str>,
    width: Option<usize>,
    left_adjust: bool,
    zero_pad: bool,
    specifier: char,
    byte_mode: bool,
) -> Cow<'_, str> {
    let Some(width) = width else {
        return value;
    };

    let len = if byte_mode {
        if !has_raw_byte_marker(&value) {
            value.len()
        } else {
            locale_byte_span(&value).len()
        }
    } else if value.is_ascii() {
        value.len()
    } else {
        value.chars().count()
    };
    if len >= width {
        return value;
    }

    let pad = width - len;
    let pad_char = if zero_pad && !left_adjust { '0' } else { ' ' };
    let mut out = String::with_capacity(value.len() + pad);

    if left_adjust {
        out.push_str(&value);
        out.extend(std::iter::repeat_n(pad_char, pad));
    } else if zero_pad {
        // glibc pads a zero-padded number after its sign and any 0x/0X
        // prefix: `%015a` of 5 is `0x000000000ap-1`, `%#010x` of 255 is
        // `0x000000ff` (oracle probes, issue #879). Only the hex-prefix
        // conversions can carry such a prefix here, so every other
        // specifier keeps the previous sign-only split byte-for-byte.
        let (sign, rest) = match value.as_bytes().first() {
            Some(b'+' | b'-' | b' ') => value.split_at(1),
            _ => ("", value.as_ref()),
        };
        let (prefix, digits) = match specifier {
            'x' | 'X' | 'a' | 'A' => {
                match rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
                    Some(stripped) => (&rest[..2], stripped),
                    None => ("", rest),
                }
            }
            _ => ("", rest),
        };
        out.push_str(sign);
        out.push_str(prefix);
        out.extend(std::iter::repeat_n(pad_char, pad));
        out.push_str(digits);
    } else {
        out.extend(std::iter::repeat_n(pad_char, pad));
        out.push_str(&value);
    }
    Cow::Owned(out)
}

/// The byte view of a word: raw-byte marker pairs (substitution_metadata)
/// decode back to the bytes they carry, everything else keeps its UTF-8 bytes.
/// Shared with the numeric getters (number.rs): GNU's asciicode reads
/// arg[1] as bytes, so a marker-carried high byte must be seen as the
/// byte it carries, not as the marker character.
pub(super) fn locale_byte_span(value: &str) -> Vec<u8> {
    let Some(sentinel) =
        char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
    else {
        return value.as_bytes().to_vec();
    };
    if value.contains(sentinel) {
        crate::executor::substitution_metadata::decode_raw_byte_markers(value.as_bytes())
    } else {
        value.as_bytes().to_vec()
    }
}

/// Format an unsigned integer into a stack buffer (base 8, 10, or 16) and
/// return the slice of ASCII digits.
#[inline]
fn format_u64_stack(mut value: u64, radix: u64, uppercase: bool, buf: &mut [u8; 32]) -> &str {
    const LOWER: &[u8; 16] = b"0123456789abcdef";
    const UPPER: &[u8; 16] = b"0123456789ABCDEF";
    let table = if uppercase { UPPER } else { LOWER };
    if value == 0 {
        buf[31] = b'0';
        return "0";
    }
    let mut pos = buf.len();
    while value > 0 {
        pos -= 1;
        buf[pos] = table[(value % radix) as usize];
        value /= radix;
    }
    std::str::from_utf8(&buf[pos..]).unwrap_or("0")
}

/// GNU printf.def:730-771 passes integer directives to libc. Lay out the
/// sign/base prefix, precision, width and digits together so a padded field
/// needs no intermediate String. Only an oversized field needs a heap buffer.
fn format_integer<'a>(
    magnitude: u64,
    negative: bool,
    spec: &FormatSpec,
    scratch: &'a mut [u8; 64],
) -> Cow<'a, str> {
    // Fast path for unpadded, unprefixed plain integer conversions (%d, %i, %u, %x, %X, %o).
    if spec.width.is_none()
        && spec.precision.is_none()
        && !spec.explicit_sign
        && !spec.leading_space_sign
        && !spec.alternate_form
    {
        const LOWER: &[u8; 16] = b"0123456789abcdef";
        const UPPER: &[u8; 16] = b"0123456789ABCDEF";
        let (radix, table) = match spec.specifier {
            'x' => (16u64, LOWER),
            'X' => (16u64, UPPER),
            'o' => (8u64, LOWER),
            _ => (10u64, LOWER),
        };
        if magnitude == 0 {
            return Cow::Borrowed("0");
        }
        let mut pos = scratch.len();
        let mut v = magnitude;
        while v > 0 {
            pos -= 1;
            scratch[pos] = table[(v % radix) as usize];
            v /= radix;
        }
        if negative && matches!(spec.specifier, 'd' | 'i') {
            pos -= 1;
            scratch[pos] = b'-';
        }
        return Cow::Borrowed(std::str::from_utf8(&scratch[pos..]).unwrap_or("0"));
    }
    let mut buf = [0u8; 32];
    let digits = if magnitude == 0 && spec.precision == Some(0) {
        ""
    } else {
        match spec.specifier {
            'x' | 'X' => format_u64_stack(magnitude, 16, spec.specifier == 'X', &mut buf),
            'o' => format_u64_stack(magnitude, 8, false, &mut buf),
            _ => format_u64_stack(magnitude, 10, false, &mut buf),
        }
    };
    let precision_zeros = spec.precision.unwrap_or(0).saturating_sub(digits.len());
    let prefix = match spec.specifier {
        'd' | 'i' if negative => "-",
        'd' | 'i' if spec.explicit_sign => "+",
        'd' | 'i' if spec.leading_space_sign => " ",
        'o' if spec.alternate_form && precision_zeros == 0 && !digits.starts_with('0') => "0",
        'x' if spec.alternate_form && magnitude != 0 => "0x",
        'X' if spec.alternate_form && magnitude != 0 => "0X",
        _ => "",
    };
    let len = prefix.len() + precision_zeros + digits.len();
    let width = spec.width.unwrap_or(0).max(len);
    let pad = width - len;
    let zero_pad = spec.zero_pad && !spec.left_adjust && spec.precision.is_none();
    let write = |field: &mut [u8]| {
        let start = if spec.left_adjust || zero_pad { 0 } else { pad };
        let end = if spec.left_adjust { len } else { width };
        let zeros = start + prefix.len();
        let number = end - digits.len();
        field[start..zeros].copy_from_slice(prefix.as_bytes());
        field[zeros..number].fill(b'0');
        field[number..end].copy_from_slice(digits.as_bytes());
    };
    if width <= scratch.len() {
        let field = &mut scratch[..width];
        field.fill(b' ');
        write(field);
        Cow::Borrowed(std::str::from_utf8(field).expect("integer field is ASCII"))
    } else {
        let mut field = vec![b' '; width];
        write(&mut field);
        Cow::Owned(String::from_utf8(field).expect("integer field is ASCII"))
    }
}

pub(super) fn apply_width(value: String, spec: &FormatSpec) -> String {
    let Some(width) = spec.width else {
        return value;
    };

    let len = if value.is_ascii() {
        value.len()
    } else {
        value.chars().count()
    };
    if len >= width {
        return value;
    }

    let pad = width - len;
    let pad_char = if spec.zero_pad && !spec.left_adjust {
        '0'
    } else {
        ' '
    };
    let mut out = String::with_capacity(value.len() + pad);

    if spec.left_adjust {
        out.push_str(&value);
        out.extend(std::iter::repeat_n(pad_char, pad));
    } else if spec.zero_pad && matches!(value.as_bytes().first(), Some(b'+' | b'-' | b' ')) {
        let (sign, rest) = value.split_at(1);
        out.push_str(sign);
        out.extend(std::iter::repeat_n(pad_char, pad));
        out.push_str(rest);
    } else {
        out.extend(std::iter::repeat_n(pad_char, pad));
        out.push_str(&value);
    }
    out
}

#[cfg(test)]
mod printf_value_zero_alloc_tests {
    use super::format_value;
    use crate::builtins::printf::FormatSpec;

    fn spec(specifier: char) -> FormatSpec {
        FormatSpec {
            specifier,
            ..FormatSpec::default()
        }
    }

    #[test]
    fn precision_width_and_integer_formatting_match_gnu() {
        let mut s = spec('s');
        s.precision = Some(5);
        s.width = Some(8);
        s.left_adjust = true;
        assert_eq!(
            format_value("hello world", &s, true, &mut [0; 64]).0,
            "hello   "
        );

        let mut d = spec('d');
        d.width = Some(6);
        d.zero_pad = true;
        assert_eq!(format_value("-42", &d, true, &mut [0; 64]).0, "-00042");

        let mut d_prec = spec('d');
        d_prec.precision = Some(0);
        assert_eq!(format_value("0", &d_prec, true, &mut [0; 64]).0, "");

        let mut x = spec('x');
        x.alternate_form = true;
        x.width = Some(8);
        x.zero_pad = true;
        assert_eq!(format_value("255", &x, true, &mut [0; 64]).0, "0x0000ff");

        let mut o = spec('o');
        o.alternate_form = true;
        o.precision = Some(0);
        assert_eq!(format_value("0", &o, true, &mut [0; 64]).0, "0");

        let c = spec('c');
        assert_eq!(format_value("hello", &c, true, &mut [0; 64]).0, "h");
    }
}
