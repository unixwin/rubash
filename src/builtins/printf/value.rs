use super::escape::{expand_percent_b, shell_quote_form};
use super::float::format_float;
use super::longdouble::FloatVal;
use super::number::{invalid_number_error, parse_i64, parse_long_double, parse_u64};
use super::FormatSpec;

/// One queued diagnostic: the bare builtin_error body plus whether it is
/// fatal (GNU conversion_error -> exit status 1). The tescape missing-digit
/// messages are builtin_error without conversion_error, so they stay
/// non-fatal; every numeric parse/ERANGE diagnostic is fatal.
pub(super) type Diagnostic = (String, bool);

pub(super) fn format_value(
    value: &str,
    spec: &FormatSpec,
    arg_present: bool,
) -> (String, bool, Vec<Diagnostic>) {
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
            String::new(),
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
    let rendered = match spec.specifier {
        's' | 'S' => truncate_precision_locale(value.to_string(), effective_precision, byte_mode),
        'b' => {
            let (expanded, stop, diagnostic) = expand_percent_b(value);
            stop_output = stop;
            // GNU tescape's missing-digit diagnostic is builtin_error-only
            // (no conversion_error): non-fatal, prefixed by render_one_pass.
            if let Some(body) = diagnostic {
                diagnostics.push((body, false));
            }
            truncate_precision_locale(expanded, effective_precision, byte_mode)
        }
        'q' => truncate_precision_locale(
            shell_quote_form(value, spec.alternate_form),
            effective_precision,
            byte_mode,
        ),
        'Q' => shell_quote_form(
            &truncate_precision_locale(value.to_string(), effective_precision, byte_mode),
            spec.alternate_form,
        ),
        'c' | 'C' => first_char_or_byte(value, byte_mode),
        'd' | 'i' => {
            let parsed = parse_i64(value);
            invalid_number = parsed.invalid;
            format_signed_integer(parsed.value, spec)
        }
        'u' => {
            let parsed = parse_u64(value);
            invalid_number = parsed.invalid;
            format_unsigned_integer(parsed.value, 10, false, spec)
        }
        'x' => {
            let parsed = parse_u64(value);
            invalid_number = parsed.invalid;
            format_unsigned_integer(parsed.value, 16, false, spec)
        }
        'X' => {
            let parsed = parse_u64(value);
            invalid_number = parsed.invalid;
            format_unsigned_integer(parsed.value, 16, true, spec)
        }
        'o' => {
            let parsed = parse_u64(value);
            invalid_number = parsed.invalid;
            format_unsigned_integer(parsed.value, 8, false, spec)
        }
        'f' | 'F' | 'e' | 'E' | 'g' | 'G' | 'a' | 'A' => {
            let parsed = parse_long_double(value);
            invalid_number = parsed.invalid;
            nonfinite = !matches!(parsed.value, FloatVal::Finite { .. });
            format_float(parsed.value, spec, spec.specifier)
        }
        other => {
            let mut fallback = String::from('%');
            fallback.push(other);
            fallback
        }
    };

    let mut width_spec = spec.clone();
    if spec.precision.is_some() && matches!(spec.specifier, 'd' | 'i' | 'u' | 'x' | 'X' | 'o') {
        width_spec.zero_pad = false;
    }
    // The '0' flag has no effect on a non-finite result: glibc pads
    // inf/nan with spaces and keeps any sign adjacent to the word
    // (`%010a` of nan is `       nan`, not `0000000nan`).
    if nonfinite {
        width_spec.zero_pad = false;
    }
    // The '0' flag is defined only for numeric conversions. GNU hands
    // %s/%c to libc printf via the PF macro (builtins/printf.def), where
    // glibc ignores '0' for non-numeric conversions, and routes %b/%q/%Q
    // through printstr (printf.def:861), which honors only '-' among the
    // flags and always pads with spaces (rubash#2336).
    if matches!(spec.specifier, 's' | 'S' | 'c' | 'C' | 'b' | 'q' | 'Q') {
        width_spec.zero_pad = false;
    }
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
    (
        apply_width_locale(rendered, &width_spec, byte_mode),
        stop_output,
        diagnostics,
    )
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
fn truncate_precision_locale(value: String, precision: Option<usize>, byte_mode: bool) -> String {
    let Some(precision) = precision else {
        return value;
    };
    if !byte_mode {
        return value.chars().take(precision).collect();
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
    let raw = locale_byte_span(value);
    if raw.is_empty() {
        return crate::executor::substitution_metadata::bytes_to_shell_text(&[0]);
    }
    crate::executor::substitution_metadata::bytes_to_shell_text(&raw[..1])
}

/// Locale-aware width: counts bytes in a single-byte locale so the padding
/// reaches the byte target, not the character target.
fn apply_width_locale(value: String, spec: &FormatSpec, byte_mode: bool) -> String {
    let Some(width) = spec.width else {
        return value;
    };

    let len = if byte_mode {
        locale_byte_span(&value).len()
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
    let padding: String = std::iter::repeat(pad_char).take(pad).collect();

    if spec.left_adjust {
        format!("{value}{padding}")
    } else if spec.zero_pad {
        // glibc pads a zero-padded number after its sign and any 0x/0X
        // prefix: `%015a` of 5 is `0x000000000ap-1`, `%#010x` of 255 is
        // `0x000000ff` (oracle probes, issue #879). Only the hex-prefix
        // conversions can carry such a prefix here, so every other
        // specifier keeps the previous sign-only split byte-for-byte.
        let (sign, rest) = match value.chars().next() {
            Some('+' | '-' | ' ') => value.split_at(1),
            _ => ("", value.as_str()),
        };
        let (prefix, digits) = match spec.specifier {
            'x' | 'X' | 'a' | 'A' => {
                match rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
                    Some(stripped) => (&rest[..2], stripped),
                    None => ("", rest),
                }
            }
            _ => ("", rest),
        };
        format!("{sign}{prefix}{padding}{digits}")
    } else {
        format!("{padding}{value}")
    }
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

fn format_unsigned_integer(value: u64, radix: u32, uppercase: bool, spec: &FormatSpec) -> String {
    let mut rendered = match (radix, uppercase) {
        (10, _) => value.to_string(),
        (8, _) => format!("{value:o}"),
        (16, false) => format!("{value:x}"),
        (16, true) => format!("{value:X}"),
        _ => value.to_string(),
    };

    rendered = apply_integer_precision(rendered, value == 0, spec.precision);

    if !spec.alternate_form {
        return rendered;
    }

    match (radix, uppercase) {
        (8, _) if !rendered.starts_with('0') => format!("0{rendered}"),
        (16, false) if value != 0 => format!("0x{rendered}"),
        (16, true) if value != 0 => format!("0X{rendered}"),
        _ => rendered,
    }
}

fn format_signed_integer(value: i64, spec: &FormatSpec) -> String {
    let mut rendered =
        apply_integer_precision(value.unsigned_abs().to_string(), value == 0, spec.precision);
    if value < 0 {
        rendered.insert(0, '-');
    } else if spec.explicit_sign {
        rendered.insert(0, '+');
    } else if spec.leading_space_sign {
        rendered.insert(0, ' ');
    }
    rendered
}

fn apply_integer_precision(mut digits: String, is_zero: bool, precision: Option<usize>) -> String {
    let Some(precision) = precision else {
        return digits;
    };
    if precision == 0 && is_zero {
        return String::new();
    }
    let len = digits.chars().count();
    if len < precision {
        let padding: String = std::iter::repeat('0').take(precision - len).collect();
        digits = format!("{padding}{digits}");
    }
    digits
}

pub(super) fn apply_width(value: String, spec: &FormatSpec) -> String {
    let Some(width) = spec.width else {
        return value;
    };

    let len = value.chars().count();
    if len >= width {
        return value;
    }

    let pad = width - len;
    let pad_char = if spec.zero_pad && !spec.left_adjust {
        '0'
    } else {
        ' '
    };
    let padding: String = std::iter::repeat(pad_char).take(pad).collect();

    if spec.left_adjust {
        format!("{value}{padding}")
    } else if spec.zero_pad && matches!(value.chars().next(), Some('+' | '-' | ' ')) {
        let mut chars = value.chars();
        let sign = chars.next().unwrap_or_default();
        let rest: String = chars.collect();
        format!("{sign}{padding}{rest}")
    } else {
        format!("{padding}{value}")
    }
}
