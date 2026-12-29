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
