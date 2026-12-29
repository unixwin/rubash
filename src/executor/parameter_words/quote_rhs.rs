use super::super::*;

/// GNU has_dollar_at (subst.c:11745-11753 — set by param_expand's `@`/`*`
/// cases and `[@]`/`[*]` subscripts): does this rhs word contain an
/// expansion contributing a word LIST? Scanned on the raw rhs text; a
/// `'$@'` inside a single-quoted span is literal data, so sq spans are
/// skipped the way read_token_word does. `$@`/`$*`, `${@..}`/`${*..}`,
/// `${!..}` indirections, and `[@]`/`[*]` subscripts inside the parameter
/// name slot all count; `${#..}` counts are scalars and do not.
pub(in crate::executor::parameter_words) fn rhs_expansion_has_dollar_at(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    let mut i = 0;
    let mut in_squote = false;
    while i < chars.len() {
        match chars[i] {
            '\'' => {
                in_squote = !in_squote;
                i += 1;
            }
            _ if in_squote => i += 1,
            '\\' => i += 2,
            '$' => {
                match chars.get(i + 1).copied() {
                    Some('@') | Some('*') => return true,
                    Some('{') => {
                        let mut j = i + 2;
                        if matches!(chars.get(j), Some('!')) {
                            j += 1;
                        }
                        if matches!(chars.get(j), Some('@') | Some('*')) {
                            return true;
                        }
                        // Scan the name + subscript region only; the first
                        // non-name, non-subscript character starts the
                        // operator word, where `[@]`/`[*]` are data.
                        while let Some(&c) = chars.get(j) {
                            if is_shell_name_char(c) {
                                j += 1;
                            } else if c == '[' {
                                let mut k = j + 1;
                                while let Some(&s) = chars.get(k) {
                                    k += 1;
                                    if s == ']' {
                                        break;
                                    }
                                    if s == '@' || s == '*' {
                                        return true;
                                    }
                                }
                                j = k;
                            } else {
                                break;
                            }
                        }
                        i += 1;
                    }
                    _ => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    false
}

/// Split a fully expanded `-`/`+` rhs string on the ambient IFS the way
/// GNU's end-of-word `list_string` (subst.c:3181-3192) does: IFS whitespace
/// runs collapse into one boundary and produce no empty fields, every
/// non-whitespace IFS char is one boundary (internal empties kept), and
/// IFS_GLUE-protected bytes stay inside their field — unlike
/// `field_split_values`, the carriers are preserved in the output so the
/// caller's rejoin keeps each element's quoting intact.
pub(in crate::executor::parameter_words) fn split_operator_rhs_fields(
    text: &str,
    ifs: Option<&str>,
) -> Vec<String> {
    let ifs = ifs.unwrap_or(" \t\n");
    let is_ifs_ws = |ch: char| matches!(ch, ' ' | '\t' | '\n') && ifs.contains(ch);
    let is_ifs_nonws = |ch: char| !matches!(ch, ' ' | '\t' | '\n') && ifs.contains(ch);
    let chars: Vec<char> = text.chars().collect();
    let mut fields: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == crate::executor::markers::IFS_GLUE {
            current.push(ch);
            i += 1;
            if i < chars.len() {
                current.push(chars[i]);
                i += 1;
            }
            continue;
        }
        if is_ifs_ws(ch) {
            while i < chars.len() && is_ifs_ws(chars[i]) {
                i += 1;
            }
            // A whitespace run adjacent to a non-whitespace separator is
            // absorbed into that separator, not a boundary of its own.
            if i < chars.len() && is_ifs_nonws(chars[i]) {
                continue;
            }
            if !current.is_empty() {
                fields.push(std::mem::take(&mut current));
            }
            continue;
        }
        if is_ifs_nonws(ch) {
            fields.push(std::mem::take(&mut current));
            i += 1;
            while i < chars.len() && is_ifs_ws(chars[i]) {
                i += 1;
            }
            continue;
        }
        current.push(ch);
        i += 1;
    }
    if !current.is_empty() {
        fields.push(current);
    }
    fields
}
