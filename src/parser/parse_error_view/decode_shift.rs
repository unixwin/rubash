use super::*;
use crate::executor::markers::PARSE_ERROR_DIAG_SEP;

/// Recognise an indexed `__RUBASH_PARSE_ERROR_HD_WARN_{n}__` key and return
/// `n` (decimal digits only, trailing `__` required).
pub(super) fn hd_warn_index(name: &str) -> Option<usize> {
    let rest = name.strip_prefix(KEY_PARSE_ERROR_HD_WARN_PREFIX)?;
    let digits = rest.strip_suffix("__")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Collect the numeric-indexed `__RUBASH_PARSE_ERROR_HD_WARN_{n}__` payloads
/// in legacy index order (`0, 1, ...`), taking the first matching assignment
/// for each canonical key and stopping at the first missing index.
pub(super) fn indexed_heredoc_warnings(
    assignments: &[(String, String)],
) -> Vec<ParseHeredocWarning> {
    let mut warnings = Vec::new();
    let mut index = 0usize;
    loop {
        let key = format!("{KEY_PARSE_ERROR_HD_WARN_PREFIX}{index}__");
        let Some((_, value)) = assignments.iter().find(|(name, _)| name == &key) else {
            break;
        };
        let mut fields = value.split(PARSE_ERROR_FIELD_SEP);
        warnings.push(ParseHeredocWarning {
            delimiter: fields.next().unwrap_or_default().to_string(),
            gather_line: fields.next().and_then(|f| f.parse().ok()).unwrap_or(1),
            warn_line: fields.next().and_then(|f| f.parse().ok()).unwrap_or(1),
        });
        index += 1;
    }
    warnings
}

/// Decode the `__RUBASH_PARSE_ERROR_COND__` payload. Total: field fallbacks
/// mirror the executor COND arm (shape "near", aux_a empty, aux_b 1,
/// diagnostic line 1).
pub(super) fn decode_cond_spec(spec: &str) -> ParseErrorConditional {
    let mut fields = spec.split(PARSE_ERROR_FIELD_SEP);
    let shape = match fields.next().unwrap_or("near") {
        "eof" => ParseErrorCondShape::Eof,
        "bare" => ParseErrorCondShape::Bare,
        _ => ParseErrorCondShape::Near,
    };
    let aux_a = fields.next().unwrap_or_default().to_string();
    let aux_b = fields
        .next()
        .and_then(|field| field.parse::<usize>().ok())
        .unwrap_or(1);
    let diagnostics = fields
        .map(|field| match field.split_once(PARSE_ERROR_DIAG_SEP) {
            Some((line, message)) => ParseErrorDiagnostic {
                line: line.parse::<usize>().unwrap_or(1),
                message: message.to_string(),
            },
            None => ParseErrorDiagnostic {
                line: 1,
                message: field.to_string(),
            },
        })
        .collect();
    ParseErrorConditional {
        shape,
        aux_a,
        aux_b,
        diagnostics,
    }
}

/// Rebase the parse-error line fields carried in a node's assignment values
/// by `delta` (the trap action line shift, rubash#1166/#3327).
///
/// This is the typed-rebase entry point: it decodes the view, shifts the
/// typed line fields, and writes back only the fields that moved. The
/// byte-preserving contract (a rebase stays byte-identical to the legacy
/// per-field rebase):
/// * a field whose shifted value equals its parsed old value is left in
///   place with its original spelling (a non-canonical `04` stays `04` when
///   the shift is clamped back to the same number);
/// * a moved field is rewritten as its decimal number;
/// * a field that is absent or not a number is never created or
///   "repaired" — a diagnostic value is never corrupted by a rebase;
/// * how many fields a value has never changes;
/// * `__RUBASH_PARSE_ERROR_COND__` line fields are not part of the trap
///   rebase and are left untouched.
pub(crate) fn shift_parse_error_assignments(assignments: &mut [(String, String)], delta: i64) {
    if delta == 0 {
        return;
    }
    if ParseErrorView::decode_from_assignments(assignments).is_none() {
        return;
    }
    for (name, value) in assignments.iter_mut() {
        if name == KEY_PARSE_ERROR_EOF_COMPOUND {
            shift_field(value, 1, delta);
            shift_field(value, 2, delta);
        } else if name == KEY_PARSE_ERROR_EOF_SUBSHELL {
            shift_field(value, 0, delta);
            shift_field(value, 1, delta);
        } else if name == KEY_PARSE_ERROR_NEAR {
            shift_field(value, 1, delta);
        } else if name.starts_with(KEY_PARSE_ERROR_HD_WARN_PREFIX) && name.ends_with("__") {
            shift_field(value, 1, delta);
            shift_field(value, 2, delta);
        }
    }
}

/// Shift one SEP-separated line field of a parse-error value by `delta`
/// (clamped at 1). Silently leaves the value alone when the field is
/// absent or not a number.
fn shift_field(value: &mut String, index: usize, delta: i64) {
    let parts: Vec<&str> = value.split(PARSE_ERROR_FIELD_SEP).collect();
    let Some(field) = parts.get(index) else {
        return;
    };
    let Ok(line) = field.parse::<usize>() else {
        return;
    };
    let shifted = (line as i64 + delta).max(1) as usize;
    if shifted == line {
        return;
    }
    let mut out = String::with_capacity(value.len());
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push(PARSE_ERROR_FIELD_SEP);
        }
        if i == index {
            out.push_str(&shifted.to_string());
        } else {
            out.push_str(part);
        }
    }
    *value = out;
}
