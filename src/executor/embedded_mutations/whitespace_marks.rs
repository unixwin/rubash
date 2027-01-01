//! Whitespace-marking helpers for unquoted expansion outputs.

// Whitespace that an expansion produced inside a quoted region of an
// alternate word must survive field splitting (GNU carries CTLESC on
// quoted expansion results); the \x1c prefix marks it for the splitter.
pub(in crate::executor) fn mark_alternate_whitespace(value: &str) -> String {
    let mut marked = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, ' ' | '\t' | '\n') {
            marked.push(crate::executor::markers::IFS_GLUE);
        }
        marked.push(ch);
    }
    marked
}

// GNU arrayfunc.c: an associative compound word is expanded with
// expand_assignment_string_to_string / expand_subscript_string (line 652,
// 817, 865), which never field-splits, while indexed elements go through
// expand_words_no_vars (line 610), which does. In preserve_quotes mode the
// walker therefore tags whitespace produced by an expansion in an unquoted
// region: the associative storage pass keeps it glued inside the element
// and the indexed pass re-splits on it. Alternate rhs words keep their
// existing quoted-region marking.
pub(super) fn expansion_ws_marked(alternate: bool, preserve_quotes: bool, in_double: bool) -> bool {
    (alternate && in_double) || (preserve_quotes && !in_double)
}

// The compound tag must NOT be \x1c: that byte is the IFS-protection
// sentinel (command_prepare.rs mark_literal_ifs_chars /
// strip_ifs_protection_markers), and the assignment-builtin boundary
// strips it before the value reaches storage. U+E309 is disjoint from the
// DATA_* quote sentinels (E301-E308) and survives to split_storage_words,
// where it glues its whitespace into the element word.
pub(crate) const COMPOUND_EXPANSION_WS_TAG: char =
    crate::executor::markers::COMPOUND_EXPANSION_WS_TAG;

pub(in crate::executor) fn mark_expansion_whitespace(value: &str, preserve_quotes: bool) -> String {
    if !preserve_quotes {
        return mark_alternate_whitespace(value);
    }
    let mut marked = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        // An IFS_GLUE pair is whitespace that was QUOTED inside the
        // expansion result (the alternate-rhs walker's marking, posixexp2
        // 37): it must stay glued — GNU arrayfunc.c:610 expand_words_no_vars
        // field-splits only unquoted expansion whitespace, so
        // `${v:-"a b"}` as a compound element is ONE field (rubash#212).
        // Tag only bare whitespace with the splitting tag.
        if ch == crate::executor::markers::IFS_GLUE {
            marked.push(ch);
            if let Some(next) = chars.next() {
                marked.push(next);
            }
            continue;
        }
        if matches!(ch, ' ' | '\t' | '\n') {
            marked.push(COMPOUND_EXPANSION_WS_TAG);
        }
        marked.push(ch);
    }
    marked
}
