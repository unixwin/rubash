use super::scan_skip::{
    skip_backtick_body, skip_dollar_brace_body_expansion, skip_dollar_paren_body,
    skip_single_quoted,
};

/// Byte index in `text` of the backquote GNU's expansion scan would
/// reject, if any — the product-level port of `expand_word_internal`'s
/// `` ` `` case (subst.c:11568-11593). brace_expand_word_list hands
/// every brace product to expansion as a fresh word (subst.c:12750-
/// 12763 -> make_word_flags, make_cmd.c:101); the expansion scan then
/// string_extracts from a raw backquote to its closing backquote
/// honoring ONLY backslash escapes (string_extract, subst.c:791 — a
/// quote byte inside a backquote body is ordinary text). SX_REQMATCH
/// turns an unclosed backquote into the expansion failure
/// `bad substitution: no closing "`" in …` — expand_word_error, which
/// abandons the whole word list (subst.c:13093-13110
/// exp_jump_to_top_level(DISCARD)) — UNLESS the backquote is the word's
/// last character, which passes through as literal data for backwards
/// compatibility ("bare instances of `", subst.c:11574-11576).
///
/// The scan mirrors expand_word_internal's top-level cases for every
/// byte that changes where a backquote is seen:
/// - `\x` quotes x — never opens a construct.
/// - `'...'` is one quoted unit; an unclosed `'` swallows the rest of
///   the word as quoted data (string_extract_single_quoted), so a
///   backquote inside single quotes is never reached.
/// - `"..."` keeps backquotes live: string_extract_double_quoted hands
///   the quoted content to a recursive expand_word_internal
///   (subst.c:11692-11724) where the same `` ` `` case applies, and a
///   `"` cannot close while a backquote span is open. An unclosed
///   inner backquote therefore reports the same tail-to-end-of-word
///   the recursive call's string+t_index shows.
/// - `$(...)`, `${...}`, `$'...'` and `<(...)`/`>(...)` are extracted
///   atomically by their own cases (extract_delimited_string passes
///   `` ` `` bodies through verbatim, subst.c:1469-1474); a backquote
///   inside belongs to that body's own parse, never this scan.
///
/// Data-carrier bytes (DATA_DOLLAR, the PUA quote sentinels) are
/// literal text here — none of them opens a construct for this scan.
pub(crate) fn unclosed_backquote_index(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'\'' => {
                // Plain single quote: everything to the next `'` (or to
                // the end of the word) is quoted data.
                {
                    let offset = bytes[i + 1..].iter().position(|&b| b == b'\'')?;
                    i += offset + 2
                }
            }
            b'"' => match double_quoted_unclosed_backquote(bytes, i + 1) {
                DoubleQuotedScan::Closed(end) => i = end,
                DoubleQuotedScan::Unclosed => return None,
                DoubleQuotedScan::Backquote(at) => return Some(at),
            },
            b'`' => match skip_backtick_body(bytes, i) {
                Some(close) => i = close,
                // Bare trailing backquote: literal data (subst.c:11574).
                None if i + 1 == bytes.len() => i += 1,
                None => return Some(i),
            },
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                i = skip_dollar_paren_body(bytes, i);
            }
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'{' => {
                i = skip_dollar_brace_body_expansion(bytes, i);
            }
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'\'' => {
                i = skip_single_quoted(bytes, i + 1);
            }
            b'<' | b'>' if i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                i = skip_dollar_paren_body(bytes, i);
            }
            _ => i += 1,
        }
    }
    None
}

/// Result of scanning the inside of a `"..."` span for the
/// `unclosed_backquote_index` port.
enum DoubleQuotedScan {
    /// Index just past the closing `"`.
    Closed(usize),
    /// The `"` never closed; the rest of the word is quoted content and
    /// no unclosed backquote was seen inside it.
    Unclosed,
    /// Byte index of a backquote the recursive expansion scan of the
    /// quoted content would reject.
    Backquote(usize),
}

/// Scan the inside of a `"..."` span (starting just past the opening
/// `"` at `open`) for `unclosed_backquote_index`. Mirrors
/// string_extract_double_quoted's discipline (subst.c:846+): `\x` skips
/// x, a `"` outside an open `` ` `` span closes, and `` ` `` bodies are
/// their own unit — inside the double-quoted content a single quote is
/// ordinary data (subst.c:11882-11886) but `$`/`(`, `${` and backquote
/// expansions are live.
fn double_quoted_unclosed_backquote(bytes: &[u8], open: usize) -> DoubleQuotedScan {
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return DoubleQuotedScan::Closed(i + 1),
            b'`' => match skip_backtick_body(bytes, i) {
                Some(close) => i = close,
                None if i + 1 == bytes.len() => i += 1,
                None => return DoubleQuotedScan::Backquote(i),
            },
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'(' => {
                i = skip_dollar_paren_body(bytes, i);
            }
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'{' => {
                i = skip_dollar_brace_body_expansion(bytes, i);
            }
            _ => i += 1,
        }
    }
    DoubleQuotedScan::Unclosed
}
