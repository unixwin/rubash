mod bre;

use crate::executor::markers::DATA_DOLLAR;
use bre::{bre_substitute, parse_bre_atoms};

pub(in crate::executor) fn apply_simple_sed_args(input: &str, args: &[String]) -> Option<String> {
    let scripts = sed_script_args(args)?;
    apply_simple_sed_substitutions(input, &scripts)
}

fn sed_script_args(args: &[String]) -> Option<Vec<&str>> {
    let mut scripts = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "-e" {
            scripts.push(args.get(index + 1)?.as_str());
            index += 2;
            continue;
        }
        if let Some(script) = arg.strip_prefix("-e").filter(|script| !script.is_empty()) {
            scripts.push(script);
            index += 1;
            continue;
        }
        if arg.starts_with('-') {
            return None;
        }
        if !scripts.is_empty() || index + 1 != args.len() {
            return None;
        }
        scripts.push(arg.as_str());
        index += 1;
    }
    (!scripts.is_empty()).then_some(scripts)
}

fn apply_simple_sed_substitutions(input: &str, scripts: &[&str]) -> Option<String> {
    // GNU sed `1d` (delete line N) and `s/pat/rep/` (substitute) cover the
    // upstream test pipelines that reach this bridge. Delete commands apply
    // before substitutions, exactly like sed processing order.
    let mut delete_lines = Vec::new();
    let mut substitutions = Vec::new();
    for script in scripts {
        if let Some(rest) = script.strip_suffix('d').filter(|_| script.len() > 1) {
            if let Ok(line_number) = rest.trim().parse::<usize>() {
                if line_number == 0 {
                    // GNU sed rejects address 0 outright ("invalid usage
                    // of line address 0", exit 1); decline so the real
                    // sed delivers that error instead of this engine
                    // silently treating `0d` as a no-op (rubash#2065).
                    return None;
                }
                delete_lines.push(line_number);
                continue;
            }
        }
        substitutions.extend(parse_sed_substitutions(script)?);
    }
    // A pattern this BRE engine cannot parse at all (`\{m,n\}` intervals,
    // unknown `[:name:]` classes, unterminated groups) must decline the
    // whole fast path: apply_simple_sed_line used to swallow the parse
    // failure per line and pass the input through unchanged, so the
    // internal sed silently shadowed the real one with wrong output
    // (rubash#1462). GNU sed either handles the pattern or errors —
    // both live on the external path this None selects.
    for (pattern, replacement, _) in &substitutions {
        let pattern_chars: Vec<char> = pattern.chars().collect();
        // Same acceptance as parse_bre, but keeps the group count the
        // replacement validation below is bounded by.
        let mut group_count = 0usize;
        match parse_bre_atoms(&pattern_chars, 0, &mut group_count, false) {
            Some((_, next)) if next == pattern_chars.len() => {}
            _ => return None,
        }
        if !replacement_escapes_supported(replacement, group_count) {
            return None;
        }
    }
    let mut output = input
        .lines()
        .enumerate()
        .filter(|(index, _)| !delete_lines.contains(&(index + 1)))
        .map(|line| {
            let (_, line) = line;
            substitutions
                .iter()
                .fold(line.to_string(), |line, (pattern, replacement, global)| {
                    apply_simple_sed_line(&line, pattern, replacement, *global)
                })
        })
        .collect::<Vec<_>>()
        .join("\n");
    if input.ends_with('\n') {
        output.push('\n');
    }
    Some(output)
}

/// Whether every backslash escape in an `s` replacement is one this
/// engine replicates byte-for-byte: `\n`, `\t`, `\1`-`\9` bounded by
/// the pattern's group count, and a backslash quoting an ASCII
/// non-alphanumeric (`\&`, `\\`, an escaped delimiter, ...). GNU sed
/// errors on a reference past the last group, expands `\0` to the
/// whole match, folds case for `\U \L \u \l \E`, and maps `\a \f \r
/// \v` to control characters — none of which expand_sed_replacement
/// does, so those decline here instead of being silently literalized
/// by its catch-all (rubash#2065, same flip as the pattern side).
fn replacement_escapes_supported(replacement: &str, group_count: usize) -> bool {
    let mut chars = replacement.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            continue;
        }
        match chars.next() {
            Some('n' | 't') => {}
            Some(digit @ '1'..='9') => {
                if digit as usize - '0' as usize > group_count {
                    return false;
                }
            }
            Some(other) if other.is_ascii() && !other.is_ascii_alphanumeric() => {}
            _ => return false,
        }
    }
    true
}

fn parse_sed_substitutions(script: &str) -> Option<Vec<(&str, &str, bool)>> {
    let mut substitutions = Vec::new();
    let mut saw_unparsable_line = false;
    for line in script.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match parse_sed_substitution(line) {
            Some(substitution) => substitutions.push(substitution),
            None => {
                saw_unparsable_line = true;
                break;
            }
        }
    }
    if !substitutions.is_empty() {
        // A script only partly understood must decline whole: the old
        // filter_map silently dropped lines it could not parse (a
        // `y/.../.../` or address command sharing a multi-line script
        // with one good substitution) and answered the remainder as
        // if it were the entire script (rubash#2065).
        if saw_unparsable_line {
            return None;
        }
        return Some(substitutions);
    }
    parse_sed_substitution(script).map(|substitution| vec![substitution])
}

fn parse_sed_substitution(script: &str) -> Option<(&str, &str, bool)> {
    let rest = script.strip_prefix('s')?;
    let separator = rest.chars().next()?;
    let rest = &rest[separator.len_utf8()..];
    let (pattern, rest) = split_escaped_separator(rest, separator)?;
    let (replacement, flags) = split_escaped_separator(rest, separator)?;
    let mut global = false;
    for flag in flags.chars() {
        match flag {
            'g' => global = true,
            _ => return None,
        }
    }
    Some((pattern, replacement, global))
}

fn split_escaped_separator(value: &str, separator: char) -> Option<(&str, &str)> {
    let mut escaped = false;
    for (index, ch) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == separator {
            return Some((&value[..index], &value[index + ch.len_utf8()..]));
        }
    }
    None
}

fn apply_simple_sed_line(line: &str, pattern: &str, replacement: &str, global: bool) -> String {
    // Only the rubash-internal marker bytes are unmarked here; the
    // pattern text itself is the user's, verbatim. An earlier
    // `\\.` -> `\.` rewrite corrupted the GNU shape `\\.` (escaped
    // backslash + any-char) on the verbatim argv faces in both
    // directions (rubash#2065): `s/\\./X/` matched a literal dot and
    // missed a real backslash.
    let pattern = pattern
        .replace(DATA_DOLLAR, "$")
        .replace(crate::executor::markers::CTLESC, "");
    bre_substitute(line, &pattern, replacement, global).unwrap_or_else(|| line.to_string())
}
