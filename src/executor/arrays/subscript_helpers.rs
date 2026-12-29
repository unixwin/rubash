use super::*;

/// Returns true if `name` is a dynamic/special shell variable whose arithmetic
/// evaluation may depend on live shell state or have side effects (e.g. `RANDOM`),
/// so it must not bypass the full `evalexp` pipeline.
#[inline]
pub(super) fn is_dynamic_subscript_var(name: &str) -> bool {
    matches!(
        name,
        "RANDOM"
            | "SRANDOM"
            | "SECONDS"
            | "LINENO"
            | "EPOCHSECONDS"
            | "EPOCHREALTIME"
            | "BASHPID"
            | "PPID"
            | "UID"
            | "EUID"
            | "SHLVL"
            | "BASH_SUBSHELL"
            | "OPTIND"
            | "PIPESTATUS"
            | "FUNCNAME"
            | "BASH_LINENO"
            | "BASH_ARGC"
            | "BASH_ARGV"
            | "BASH_SOURCE"
            | "DIRSTACK"
            | "GROUPS"
            | "COMP_WORDS"
            | "BASH_REMATCH"
            | "HISTCMD"
            | "PWD"
            | "OLDPWD"
    )
}

/// Strict decimal integer parser (`0`, `[1-9][0-9]*`, or `-[1-9][0-9]*`, up to
/// 18 digits) with no octal leading-zero ambiguity, whitespace, or overflow risk.
/// Any other form returns `None` and falls back to full `evalexp`.
#[inline]
pub(super) fn parse_clean_decimal_i64(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let (neg, digits) = if bytes[0] == b'-' {
        (true, &bytes[1..])
    } else {
        (false, bytes)
    };
    if digits.is_empty() || digits.len() > 18 {
        return None;
    }
    if digits.len() > 1 && digits[0] == b'0' {
        return None;
    }
    if neg && digits == b"0" {
        return None;
    }
    let mut acc: i64 = 0;
    for &b in digits {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc * 10 + (b - b'0') as i64;
    }
    Some(if neg { -acc } else { acc })
}

/// Parse a simple variable or `<var> <op> <uint>` subscript expression (with
/// optional `$` prefix on `<var>` and optional ASCII spaces around `<op>`).
/// Returns `(var_name, Option<(op_byte, rhs_nonneg_i64)>)`.
#[inline]
pub(super) fn parse_simple_var_arith_subscript(key: &str) -> Option<(&str, Option<(u8, i64)>)> {
    let trimmed = key.trim_matches(|c: char| c == ' ' || c == '\t');
    let rest = trimmed.strip_prefix('$').unwrap_or(trimmed);
    let bytes = rest.as_bytes();
    if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return None;
    }
    let mut name_end = 1usize;
    while name_end < bytes.len()
        && (bytes[name_end].is_ascii_alphanumeric() || bytes[name_end] == b'_')
    {
        name_end += 1;
    }
    let var_name = &rest[..name_end];
    let after_name = rest[name_end..].trim_start_matches([' ', '\t']);
    if after_name.is_empty() {
        return Some((var_name, None));
    }
    let op = after_name.as_bytes()[0];
    if !matches!(op, b'+' | b'-' | b'*' | b'/' | b'%') {
        return None;
    }
    let rhs_str = after_name[1..].trim_start_matches([' ', '\t']);
    if rhs_str.starts_with('-') {
        return None;
    }
    let rhs = parse_clean_decimal_i64(rhs_str)?;
    if matches!(op, b'/' | b'%') && rhs == 0 {
        return None;
    }
    Some((var_name, Some((op, rhs))))
}

pub(super) fn array_value_transform_splits_words(transform: ParameterTransform) -> bool {
    matches!(
        transform,
        ParameterTransform::Quote
            | ParameterTransform::Escape
            | ParameterTransform::Prompt
            | ParameterTransform::Upper
            | ParameterTransform::UpperFirst
            | ParameterTransform::Lower
            // GNU list_transform (subst.c:8906) applies @a per element, so
            // `${arr[@]@a}` yields one attribute string per element.
            | ParameterTransform::Attributes
    )
}

/// The separator set for a quoted `[@]` assignment-transform result, per GNU
/// expand_word_internal (subst.c:12099-12135): `ifs_chars = ifs_value`, so
/// list_string splits on the current IFS characters; setifs (subst.c:12322)
/// substitutes `" \t\n"` when IFS is unset, and a set-but-null IFS hits the
/// `*ifs_chars ? ifs_chars : " "` fallback at subst.c:12134 — a literal
/// space, not "no split".
pub(super) fn assignment_transform_split_separator_from_ifs(ifs: Option<&str>) -> String {
    match ifs {
        None => " \t\n".to_string(),
        Some("") => " ".to_string(),
        Some(value) => value.to_string(),
    }
}

/// Split a quoted `[@]` `@A` transform result the way GNU's final
/// list_string does: only the plain `declare -<flags> name` prefix is
/// breakable, because array_var_assignment (subst.c:8703) CTLESC-carries the
/// whole `=(...)` body. Attribute letters and shell names cannot contain
/// `=`, so the first `=` is the body boundary; the body stays attached to
/// the last prefix field (list_string drops empty fields like the IFS
/// splitter does).
pub(super) fn split_assignment_transform_words_on_ifs(
    value: &str,
    ifs_separator: &str,
) -> Vec<String> {
    let (prefix, body) = match value.split_once('=') {
        Some((prefix, body)) => (prefix, Some(body)),
        None => (value, None),
    };
    let mut fields: Vec<String> = prefix
        .split(|ch: char| ifs_separator.contains(ch))
        .filter(|field| !field.is_empty())
        .map(str::to_string)
        .collect();
    match (body, fields.last_mut()) {
        (Some(body), Some(last)) => {
            last.push('=');
            last.push_str(body);
        }
        (Some(body), None) => fields.push(format!("={body}")),
        (None, _) => {}
    }
    fields
}
