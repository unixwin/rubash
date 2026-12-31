/// Keep multiline names and reusable values on one physical line.
/// Single-line values retain each caller's existing quoting rules.
pub(crate) fn quote_multiline(value: &str) -> Option<String> {
    value
        .contains('\n')
        .then(|| crate::executor::ansic_quote(value))
}

/// GNU lib/sh/shquote.c bstab, shared by printf %q and readline's
/// default filename quoting (sh_backslash_quote with a null table).
pub(crate) fn bstab_needs_quote(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n'
            | ' '
            | '!'
            | '"'
            | '$'
            | '&'
            | '\''
            | '('
            | ')'
            | '*'
            | ','
            | ';'
            | '<'
            | '>'
            | '?'
            | '['
            | '\\'
            | ']'
            | '^'
            | '`'
            | '{'
            | '|'
            | '}'
    )
}
