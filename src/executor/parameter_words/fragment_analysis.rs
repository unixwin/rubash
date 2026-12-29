use super::*;

/// The EAGER secondary texts of a `${...}` body (rubash#1588): the
/// spans GNU expands while computing the fragment's own value, before
/// and regardless of the operator outcome — the leading name's
/// subscript, a substring's offset and length texts, and the pattern
/// (and replacement) texts of the trim / patsub / case-modification
/// operators. An operator's WORD (`:-`, `=`, `:?`, ...) is NOT eager:
/// it expands only when the operator selects it (rubash#1564), so it
/// is deliberately absent here. Extraction mirrors the value side's
/// own parsers (split_top_level_colon, parse_parameter_replacement,
/// parse_parameter_case_mod) so the apply view cannot drift from the
/// value view.
pub(super) fn secondary_assignment_texts(inner: &str) -> Vec<&str> {
    // Both consumers only visit nested assignment fragments. No eager
    // span can introduce bytes absent from the enclosing source. Keep
    // lazy operator words out of this pass (subst.c:10346-10438).
    if !inner.contains('=') || !inner.contains("${") {
        return Vec::new();
    }
    let mut texts = Vec::new();
    // The leading name ends at the earliest top-level operator: every
    // operator split is tried and the shortest left-hand side wins
    // (string_extract, subst.c:9805, stops at the first operator
    // character outside a subscript).
    fn shorter<'a>(current: &'a str, candidate: &'a str) -> &'a str {
        if candidate.len() < current.len() {
            candidate
        } else {
            current
        }
    }
    let mut name = inner;
    for op in [":-", ":+", ":=", ":?", "##", "%%"] {
        if let Some((lhs, _)) =
            super::expand_braced_ops::split_once_outside_subscript_str(inner, op)
        {
            name = shorter(name, lhs);
        }
    }
    for op in ['-', '+', '=', '?', '#', '%'] {
        if let Some((lhs, _)) = super::expand_braced_ops::split_once_outside_subscript(inner, op) {
            name = shorter(name, lhs);
        }
    }
    if let Some((lhs, _, _, _)) = super::parameter_ops::parse_parameter_replacement(inner) {
        name = shorter(name, lhs);
    }
    if let Some((lhs, _, _)) = super::parameter_case::parse_parameter_case_mod(inner) {
        name = shorter(name, lhs);
    }
    let (colon_name, colon_rest, has_colon) = super::parameter_core::split_top_level_colon(inner);
    if has_colon {
        name = shorter(name, colon_name.trim_end());
    }
    // Subscript of the leading name (a `#` length prefix or `!`
    // indirect prefix may precede the name proper).
    for candidate in [
        name,
        name.strip_prefix('#').unwrap_or(name),
        name.strip_prefix('!').unwrap_or(name),
    ] {
        if let Some((_, subscript)) = parse_array_subscript(candidate) {
            texts.push(subscript);
            break;
        }
    }
    let rest = &inner[name.len()..];
    if rest.starts_with('/') {
        // Patsub: pattern and replacement are both eager.
        if let Some((_, pattern, replacement, _)) =
            super::parameter_ops::parse_parameter_replacement(inner)
        {
            texts.push(pattern);
            texts.push(replacement);
        }
    } else if rest.starts_with(['^', ',', '~']) {
        if let Some((_, _, pattern)) = super::parameter_case::parse_parameter_case_mod(inner) {
            texts.push(pattern);
        }
    } else if rest.starts_with("##") || rest.starts_with("%%") {
        texts.push(&rest[2..]);
    } else if rest.starts_with(['#', '%']) {
        texts.push(&rest[1..]);
    } else if has_colon
        && !matches!(colon_rest.chars().next(), Some('=' | '+' | '?'))
        && !colon_rest.starts_with('-')
        && !colon_name.trim_end().is_empty()
        && !colon_name
            .trim_end()
            .chars()
            .any(|c| matches!(c, '/' | '%' | '^' | ',' | '~'))
        && crate::executor::parameter_ops::is_parameter_error_name(colon_name.trim_end())
    {
        // Substring: offset and length texts are arithmetic-expanded
        // eagerly (same admission as parse_parameter_substring).
        let (offset, length, has_length) = super::parameter_core::split_top_level_colon(colon_rest);
        texts.push(offset);
        if has_length {
            texts.push(length);
        }
    }
    texts
}

/// The assignment targets bound through a body's eager secondary
/// texts (rubash#1588) — the #1169 freeze must cover these too, since
/// the pre-scan now applies them before the word's real pass.
pub(super) fn secondary_assignment_targets<'a>(texts: &[&'a str]) -> Vec<&'a str> {
    fn collect<'a>(text: &'a str, out: &mut Vec<&'a str>) {
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            let after = &rest[start + 2..];
            let Some(end) = matching_parameter_brace(after) else {
                break;
            };
            let nested = &after[..end];
            if let Some(target) = parameter_assignment_target(nested) {
                out.push(target);
            }
            for text in secondary_assignment_texts(nested) {
                collect(text, out);
            }
            rest = &after[end + 1..];
        }
    }
    let mut targets = Vec::new();
    for &text in texts {
        collect(text, &mut targets);
    }
    targets
}

/// The variable a `${...}` body assigns through a top-level `:=` or `=`
/// operator (base name, subscript stripped), when it is a plain shell
/// name — the target whose later assignment can leak into earlier
/// fragments of the same word (rubash#1169).
pub(super) fn parameter_assignment_target(inner: &str) -> Option<&str> {
    // rubash#1960: the `:=` split's left-hand side is not always the
    // target — in `${v=x:=y}` the first operator is `=` and the `:=`
    // is word text, so a `:=` candidate whose base is not a shell name
    // falls through to the `=` split instead of reporting no target.
    for (name, _word) in [
        super::expand_braced_ops::split_once_outside_subscript_str(inner, ":="),
        super::expand_braced_ops::split_once_outside_subscript(inner, '='),
    ]
    .into_iter()
    .flatten()
    {
        let base = name.split('[').next().unwrap_or(name);
        if is_shell_name(base) {
            return Some(base);
        }
    }
    None
}

/// Whether `word` carries a top-level `${...}` fragment that assigns —
/// through a top-level `=`/`:=` or an eager secondary text (subscript /
/// substring / pattern spans), the same targets the assignment pre-scan
/// in `apply_parameter_assignment_expansions_in_word` hoists
/// (rubash#1169). Command-substitution bodies are skipped: their
/// assignments belong to the child context, exactly as the pre-scan
/// skips them. The quoted reroutes added for rubash#4004 consult this:
/// a word with an assignment fragment keeps the master's routing,
/// because the #1169 freeze/apply machinery keys on those routes — a
/// quoted-entry render bypasses the frozen-fragment consult, so an
/// earlier fragment would read the post-assignment value
/// (issue3045's `case_subject_left_to_right_freeze`).
pub(in crate::executor) fn word_has_assignment_fragment(word: &str) -> bool {
    if !word.contains('=') {
        return false;
    }
    let mut quotes = WordPrefixScanner::new(word.starts_with(STORAGE_WORD_PREFIX));
    let mut consumed = 0usize;
    while let Some(rel) = word[consumed..].find("${") {
        let start = consumed + rel;
        let (_, inside_cs) = quotes.scan(&word[..start]);
        let body_start = start + 2;
        let Some(end) = matching_parameter_brace(&word[body_start..]) else {
            break;
        };
        if inside_cs {
            consumed = body_start + end + 1;
            continue;
        }
        let inner = &word[body_start..body_start + end];
        if parameter_assignment_target(inner).is_some()
            || !secondary_assignment_targets(&secondary_assignment_texts(inner)).is_empty()
        {
            return true;
        }
        consumed = body_start + end + 1;
    }
    false
}

/// Whether `name` — the left-hand side of a top-level `=`/`:=` split of
/// a `${...}` body — is syntactically an assignment target: a plain shell
/// name, a subscripted name (`name[sub]`, the admission
/// apply_array_element_parameter_assignment itself uses), or either form
/// behind the `!` indirect prefix. GNU parameter_brace_expand
/// (subst.c:9777) extracts the parameter name first and dispatches on the
/// FIRST operator character (subst.c:9886-9917), so an `=`/`:=` that sits
/// inside another operator's word is word text, never an assignment
/// operator: in `${a:-x=...}` the body's operator is `:-` and the `x=`
/// segment is literal default-word text. The pre-scan's split finds that
/// `=` anyway; without this form check it expanded the split's "value" —
/// the rest of the default word, nested fragment included — as if
/// applying a bind, then discarded it when every apply arm rejected the
/// name. That phantom evaluation ran side effects GNU never runs (the
/// word expands only when its operator selects it, subst.c:7663
/// parameter_brace_expand_word) and recurred at every nesting level,
/// multiplying the inner expansion into the rubash#1953 exponential.
pub(super) fn parameter_assignment_target_form(name: &str) -> bool {
    let bare = name.strip_prefix('!').unwrap_or(name);
    if is_shell_name(bare) {
        return true;
    }
    if matches!(parse_array_subscript(bare), Some((base, _)) if is_shell_name(base)) {
        return true;
    }
    // GNU parameter_brace_expand_rhs with an indirect parameter binds the
    // parameter the SOURCE VALUE names (subst.c:8529 get_var_and_type ->
    // parameter_brace_find_indir, subst.c:8151 bind_variable), so a
    // positional/special source is an assignment form too:
    // `${!0:=d}` binds the parameter $0 names (rubash#3784).
    name.starts_with('!')
        && (!bare.is_empty() && bare.chars().all(|c| c.is_ascii_digit())
            || matches!(bare, "#" | "?" | "@" | "*"))
}

/// Whether a `${...}` body is side-effect-free to evaluate during the
/// assignment pre-scan: no command substitution and no backticks, and
/// not a bad-substitution shape whose diagnostic must stay with the
/// real pass (rubash#1169 freeze admission). `$((...))` arithmetic is
/// admitted only when it plainly carries no side effect: no `++`/`--`
/// and no `=` anywhere (which also excludes assignment expressions;
/// comparison `==` is excluded too, conservatively).
pub(super) fn fragment_is_pure(inner: &str) -> bool {
    if inner.contains('`') {
        return false;
    }
    if inner.contains("$(") {
        let comsubs = inner.matches("$(").count();
        let ariths = inner.matches("$((").count();
        if comsubs != ariths || inner.contains("++") || inner.contains("--") || inner.contains('=')
        {
            return false;
        }
        // An assignment operator in the body itself (`${v:=...}` as the
        // frozen candidate) is handled by the `:=` memo, not the freeze.
        if super::expand_braced_ops::split_once_outside_subscript_str(inner, ":=").is_some()
            || super::expand_braced_ops::split_once_outside_subscript(inner, '=').is_some()
        {
            return false;
        }
    }
    !super::expand_word::braced_name_is_bad_substitution(inner)
        && !super::expand_word::braced_name_ends_on_quote(inner)
}

/// Whether a `${...}` body reads variable `var`: as its subject
/// (`${var}`, `${var:-...}`, `${var[...]}`, `${!var...}`, `${#var}`), or
/// as a nested `$var` / `${var...}` expansion in its word part
/// (rubash#1169 freeze admission).
pub(super) fn fragment_references_var(inner: &str, var: &str) -> bool {
    let is_name_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut subject = inner;
    if let Some(rest) = subject.strip_prefix('!') {
        subject = rest;
    } else if let Some(rest) = subject.strip_prefix('#') {
        // `${#var}` length form; `${#}`/`${#@}` are special parameters.
        if rest
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        {
            subject = rest;
        }
    }
    if let Some(rest) = subject.strip_prefix(var) {
        if rest.is_empty() || !rest.chars().next().is_some_and(is_name_char) {
            return true;
        }
    }
    // Nested reads anywhere in the body (`${x:-$var}`, `${x:-${var}}`).
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let mut j = i + 1;
            if bytes.get(j) == Some(&b'{') {
                j += 1;
            }
            if inner[j..].starts_with(var) {
                let after = inner[j + var.len()..].chars().next();
                if after.is_none() || !after.is_some_and(is_name_char) {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

/// Whether a `${...}` body's expansion consults IFS even though it does
/// not textually name it: positional/array list expansions. GNU evaluates
/// a word's fragments strictly left-to-right, so a mid-word `${IFS=}` /
/// `${IFS:=-}` bind only affects fragments AFTER it (subst.c:9777
/// parameter_brace_expand → `case '='`); the assignment pre-scan hoists
/// the bind ahead of the whole word, and the rubash#1169 freeze must
/// cover these fragments exactly like a textual `$IFS` read
/// (dollar-star7.sub: `${*}${IFS=}${*}${IFS:=-}"${*}"` — the first `${*}`
/// renders under the unset IFS, the second under the set-null IFS).
pub(super) fn fragment_depends_on_ifs(inner: &str) -> bool {
    // `${*}`/`${@}` subjects (after a `!` indirection prefix) join and
    // protect elements on the live IFS. `${#*}`/`${#@}` are COUNTS — the
    // `#` subject arm does not consult IFS.
    let mut subject = inner;
    if let Some(rest) = subject.strip_prefix('!') {
        subject = rest;
    }
    if matches!(subject.chars().next(), Some('*' | '@')) {
        return true;
    }
    // `name[@]`/`name[*]` array-list subscripts anywhere in the body
    // (subject or nested expansion word) expand per IFS join/split.
    if inner.contains("[@]") || inner.contains("[*]") {
        return true;
    }
    // Nested bare `$*`/`$@`/`${*}`/`${@}` inside the body.
    let bytes = inner.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        if bytes[i] == b'$' {
            match bytes[i + 1] {
                b'*' | b'@' => return true,
                b'{' if matches!(bytes.get(i + 2), Some(b'*' | b'@')) => return true,
                _ => {}
            }
        }
    }
    false
}
