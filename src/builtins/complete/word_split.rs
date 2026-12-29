use std::collections::HashMap;
use std::hash::BuildHasher;

/// The GNU default `COMP_WORDBREAKS` (bashline.c:313
/// `bash_completer_word_break_characters`), bound at startup from
/// rl_basic_word_break_characters (init.rs). Used when the variable is
/// somehow unset.
pub(crate) const DEFAULT_COMP_WORDBREAKS: &str = " \t\n\"'@><=;|&(:";

/// The live `COMP_WORDBREAKS` value: the variable the shell bound at
/// startup (or the user rebound), falling back to the GNU default.
pub(crate) fn comp_wordbreaks<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> String {
    match env_vars.get("COMP_WORDBREAKS") {
        Some(value) if !value.is_empty() => value.clone(),
        _ => DEFAULT_COMP_WORDBREAKS.to_string(),
    }
}

/// The outcome of splitting a line for completion: the word list of
/// the command segment containing the cursor (the COMP_WORDS shape a
/// governing spec's hook is bound with), the index of the word being
/// completed, that word's text up to the cursor, and the segment text
/// with the cursor's byte offset inside it — the COMP_LINE /
/// COMP_POINT pair of pcomplete.c bind_compfunc_variables (pcomplete.c
/// :931, fed the substring of pcomplete.c:1323).
pub(crate) struct CompletionSplit {
    pub words: Vec<String>,
    pub cur_idx: usize,
    pub cur_word: String,
    pub segment_line: String,
    pub segment_point: usize,
}

/// One open substitution frame while scanning a line for command
/// separators, mirroring the delimiter handling of GNU's skip_to_delim
/// (subst.c:2199): separators inside a frame do not split commands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CompletionFrame {
    DollarParen,
    Paren,
    DollarBrace,
    Backquote,
}

/// bashline.c:1465 find_cmd_start / find_cmd_end over
/// COMMAND_SEPARATORS (bashline.c:1420 `;|&{(` and quote): the byte
/// range of the command segment containing `cursor`. Quoted spans and
/// closed command/parameter substitutions are skipped as units
/// (skip_to_delim with SD_COMPLETE, subst.c:2199) — an unterminated
/// `$(` therefore does NOT open a new segment (probed on GNU bash
/// 5.3.20: `echo $(mycmd …` completes under `echo`; no inner compspec
/// governs), while a bare `(` is a separator character of its own and
/// does. `{` splits only in reserved-word position (command position,
/// followed by a shell break character) — find_cmd_start's special
/// case. A `|` immediately after `>` is not a separator
/// (find_cmd_start's `>|` guard). Newlines separate: the engine's
/// completion surface takes whole buffers, where GNU's parser would
/// terminate the command at the newline the same way.
fn completion_segment_bounds(line: &str, cursor: usize) -> (usize, usize) {
    let mut seg_start = 0usize;
    let mut seg_end = line.len();
    let mut stack: Vec<CompletionFrame> = Vec::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut only_ws_since_boundary = true;
    let mut prev_char = '\0';
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut idx = 0usize;
    while idx < chars.len() {
        let (i, c) = chars[idx];
        idx += 1;
        if in_single {
            if c == '\'' {
                in_single = false;
            }
            prev_char = c;
            continue;
        }
        if escaped {
            escaped = false;
            prev_char = c;
            continue;
        }
        if stack.last() == Some(&CompletionFrame::Backquote) {
            match c {
                '\\' => escaped = true,
                '`' => {
                    stack.pop();
                }
                _ => {}
            }
            prev_char = c;
            continue;
        }
        let top_level = stack.is_empty() && !in_double;
        match c {
            '\\' => {
                escaped = true;
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '\'' if !in_double => {
                in_single = true;
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '"' => {
                in_double = !in_double;
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '`' => {
                stack.push(CompletionFrame::Backquote);
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '$' => {
                match chars.get(idx) {
                    Some(&(_, '(')) => {
                        stack.push(CompletionFrame::DollarParen);
                        idx += 1;
                    }
                    Some(&(_, '{')) => {
                        stack.push(CompletionFrame::DollarBrace);
                        idx += 1;
                    }
                    _ => {}
                }
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '(' if !in_double => {
                if stack.is_empty() {
                    // A bare `(` is a COMMAND_SEPARATORS character: the
                    // segment ends here and the next begins after it.
                    if i < cursor {
                        seg_start = i + 1;
                        only_ws_since_boundary = true;
                    } else {
                        seg_end = i;
                        break;
                    }
                } else {
                    stack.push(CompletionFrame::Paren);
                }
            }
            ')' if !in_double => {
                if matches!(
                    stack.last(),
                    Some(&CompletionFrame::DollarParen) | Some(&CompletionFrame::Paren)
                ) {
                    stack.pop();
                }
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            '}' if !in_double => {
                if stack.last() == Some(&CompletionFrame::DollarBrace) {
                    stack.pop();
                }
                if top_level {
                    only_ws_since_boundary = false;
                }
            }
            ';' | '|' | '&' | '\n' if top_level => {
                if c == '|' && prev_char == '>' {
                    // find_cmd_start: `>|` is a redirection, not a pipe.
                    only_ws_since_boundary = false;
                } else if i < cursor {
                    seg_start = i + 1;
                    only_ws_since_boundary = true;
                } else {
                    seg_end = i;
                    break;
                }
            }
            '{' if top_level && only_ws_since_boundary => {
                let next = chars.get(idx).map(|&(_, c)| c);
                if matches!(next, None | Some(' ' | '\t' | ';' | '\n')) {
                    if i < cursor {
                        seg_start = i + 1;
                        only_ws_since_boundary = true;
                    } else {
                        seg_end = i;
                        break;
                    }
                } else {
                    only_ws_since_boundary = false;
                }
            }
            _ => {
                if top_level && !c.is_whitespace() {
                    only_ws_since_boundary = false;
                }
            }
        }
        prev_char = c;
    }
    (seg_start, seg_end)
}

/// bashline.c:1522 find_cmd_name plus the assignment-skipping loop of
/// attempt_shell_completion (bashline.c:1718-1726): the byte offset
/// where the segment's command name begins. Leading whitespace and
/// assignment words ending at or before the cursor are skipped — the
/// word list GNU hands a hook starts at the name (pcomplete.c:1323's
/// substring starts at the name index s1; probed on GNU bash 5.3.20:
/// `X=1 mycmd sp` binds COMP_WORDS [mycmd sp]).
fn completion_name_start(line: &str, seg_start: usize, seg_end: usize, cursor: usize) -> usize {
    let seg = &line[seg_start..seg_end];
    let bytes = seg.as_bytes();
    let mut pos = 0usize;
    loop {
        while pos < seg.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= seg.len() {
            return seg_end;
        }
        let tok_end = completion_word_end(seg, pos);
        if seg_start + tok_end <= cursor && is_assignment_word(&seg[pos..tok_end]) {
            pos = tok_end;
            continue;
        }
        return seg_start + pos;
    }
}

/// Scan one word the way find_cmd_name does — until a shell break
/// character (shellbreak(): `()<>;&|` plus whitespace), with quotes
/// grouping (a quoted blank does not end the word).
fn completion_word_end(seg: &str, start: usize) -> usize {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (off, c) in seg[start..].char_indices() {
        let i = start + off;
        if in_single {
            if c == '\'' {
                in_single = false;
            }
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '\'' if !in_double => in_single = true,
            '"' => in_double = !in_double,
            _ if !in_double && (c.is_whitespace() || "()<>;&|".contains(c)) => return i,
            _ => {}
        }
    }
    seg.len()
}

/// variables.c assignment(): a word is an assignment statement when a
/// valid name, optionally carrying a [subscript], is followed by `=`.
/// Only the word's head is examined; the value may contain anything.
fn is_assignment_word(token: &str) -> bool {
    let bytes = token.as_bytes();
    if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return false;
    }
    let mut i = 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'[' {
        let mut j = i + 1;
        while j < bytes.len() && bytes[j] != b']' {
            j += 1;
        }
        if j >= bytes.len() {
            return false;
        }
        i = j + 1;
    }
    i < bytes.len() && bytes[i] == b'='
}

/// Tokenize one command segment for completion, keeping each token's
/// byte span within the segment. rubash#2578: word boundaries are the
/// COMP_WORDBREAKS characters (bashline.c:313 — readline splits the
/// completion word at rl_completer_word_break_characters, and
/// pcomplete.c bind_compfunc_variables exposes exactly this split as
/// COMP_WORDS / COMP_CWORD to -F functions). Whitespace only
/// separates; a maximal run of non-whitespace break characters is a
/// word of its own.
pub(super) fn tokenize_completion_region(
    region: &str,
    wordbreaks: &str,
) -> Vec<(usize, usize, String)> {
    tokenize_completion_region_with_kind(region, wordbreaks)
        .into_iter()
        .map(|(ts, te, text, _)| (ts, te, text))
        .collect()
}

fn tokenize_completion_region_with_kind(
    region: &str,
    wordbreaks: &str,
) -> Vec<(usize, usize, String, bool)> {
    let is_break = |c: char| wordbreaks.contains(c);
    let mut tokens: Vec<(usize, usize, String, bool)> = Vec::new();
    let mut current = String::new();
    let mut current_start = 0usize;
    let mut current_is_break_run = false;
    let mut in_token = false;
    // rubash#2905: the split must honor escaping and quoting the
    // way subst.c's split_at_delims does when building the word
    // list: an escaped character is word content whatever it is
    // (an escaped space does not separate), and a quoted span is
    // part of the word around it, quote characters included in the
    // token text (dequote owns their interpretation). The pre-fix
    // scanner treated the space in `a\ b/` as a separator, so
    // COMP_WORDS came out [f, a\, b/] with COMP_CWORD past the
    // escaped word, and every completion over an escaped or quoted
    // word computed the wrong current word.
    let mut in_single = false;
    let mut in_double = false;
    let mut escape_next = false;
    for (off, c) in region.char_indices() {
        if escape_next || in_single || in_double || c == '\\' || c == '\'' || c == '"' {
            // Word content: flush any break run, start the word if
            // needed, and take the character literally. Inside
            // single quotes a backslash is literal and never sets
            // escape_next (the in_single arm runs first).
            if in_token && current_is_break_run {
                tokens.push((
                    current_start,
                    off,
                    std::mem::take(&mut current),
                    current_is_break_run,
                ));
                in_token = false;
            }
            if !in_token {
                current_start = off;
                in_token = true;
            }
            current.push(c);
            current_is_break_run = false;
            if in_single {
                if c == '\'' {
                    in_single = false;
                }
            } else if escape_next {
                escape_next = false;
            } else if in_double {
                if c == '\\' {
                    escape_next = true;
                } else if c == '"' {
                    in_double = false;
                }
            } else if c == '\\' {
                escape_next = true;
            } else if c == '\'' {
                in_single = true;
            } else {
                in_double = true;
            }
            continue;
        }
        if c.is_whitespace() {
            if in_token {
                tokens.push((
                    current_start,
                    off,
                    std::mem::take(&mut current),
                    current_is_break_run,
                ));
                in_token = false;
            }
            current_is_break_run = false;
        } else if is_break(c) {
            // rubash#2846: a leading Windows drive prefix is not a
            // word break. When the token so far is exactly one ASCII
            // letter, a `:` from the break set belongs to the word:
            // `C:/...` completes as one word, the way the host's
            // token view already sees it. Splitting there completed
            // only the post-colon fragment and discarded the drive,
            // so a drive path could never complete. GNU has no drive
            // letters (bashline.c:313 puts `:` in the default break
            // set), so this is the engine's platform-semantics
            // carve-out, not a GNU behavior: it fires only at a
            // word's first two bytes, and a colon anywhere else —
            // after a longer head, after the drive colon itself —
            // breaks exactly as before.
            if c == ':'
                && in_token
                && !current_is_break_run
                && current.len() == 1
                && current.as_bytes()[0].is_ascii_alphabetic()
            {
                current.push(c);
                continue;
            }
            if in_token && !current_is_break_run {
                tokens.push((
                    current_start,
                    off,
                    std::mem::take(&mut current),
                    current_is_break_run,
                ));
                in_token = false;
            }
            if !in_token {
                current_start = off;
                in_token = true;
            }
            current.push(c);
            current_is_break_run = true;
        } else {
            if in_token && current_is_break_run {
                tokens.push((
                    current_start,
                    off,
                    std::mem::take(&mut current),
                    current_is_break_run,
                ));
                in_token = false;
            }
            if !in_token {
                current_start = off;
                in_token = true;
            }
            current.push(c);
            current_is_break_run = false;
        }
    }
    if in_token {
        tokens.push((current_start, region.len(), current, current_is_break_run));
    }
    tokens
}

/// Split the command segment containing the cursor into words for
/// completion purposes.
///
/// rubash#2724 (deep-audit B5-10): resolution used to anchor on the
/// line's FIRST word — the split ran over the whole line prefix, so a
/// compspec never governed a command after `;`, `|`, `&&`, a newline,
/// `(` or an assignment prefix, and the first command's spec governed
/// later segments. GNU finds the command containing the point
/// (bashline.c find_cmd_start, assignment statements skipped per
/// bashline.c:1718-1726) and builds the hook's word list from that
/// command alone.
///
/// rubash#2726 (deep-audit B5-12): the word list is built from the
/// FULL segment (pcomplete.c command_line_to_word_list over the
/// substring to the command's end, subst.c:2616 split_at_delims), not
/// truncated at the cursor: words after the cursor are present, the
/// empty word after trailing whitespace is present, and a cursor in a
/// whitespace gap completes an empty word inserted at the gap.
/// rubash#2578's token shapes are preserved (`foo a=b` -> [foo a = b]
/// cur `b`, `foo a==b` -> [foo a == b], `foo a=` -> [foo a =] cur `=`,
/// `foo a ` -> [foo a ""] cur `` — all still holding, now computed
/// over the segment).
pub(crate) fn split_for_completion(line: &str, cursor: usize, wordbreaks: &str) -> CompletionSplit {
    // The cursor is a host-supplied byte offset (the rl_point equivalent);
    // a host may legitimately hand over an offset that falls inside a
    // multi-byte character (boundary-transient editor states), and GNU
    // readline only ever slices the line at character boundaries. Clamp
    // down to the nearest boundary instead of panicking on the slice
    // (rubash#2583).
    let cursor = line.floor_char_boundary(cursor.min(line.len()));
    let (seg_start, seg_end) = completion_segment_bounds(line, cursor);
    let name_start = completion_name_start(line, seg_start, seg_end, cursor);
    // The word list starts at the command name (pcomplete.c:1323);
    // when the cursor sits before the name — inside the assignment
    // prefix — the list keeps the segment start, so the attempt
    // degrades to a segment-anchored lookup instead of inventing a
    // name the cursor is not inside.
    let list_start = if cursor >= name_start {
        name_start
    } else {
        seg_start
    };
    let region = &line[list_start..seg_end];
    let sentinel = cursor - list_start;
    let segment_line = region.to_string();
    let tokens = tokenize_completion_region(region, wordbreaks);
    // rubash#2856 (B5-11, W1/W2): GNU bashline.c arms 3-4 give the
    // EMPTYCMD (-E) arm only when the cursor is at column 0 with the
    // command name after it (arm 3: start == 0, start < s1) or the
    // line is empty (arm 4: e == 0). Any other empty-word shape — a
    // whitespace-only line with the cursor past column 0 (arm 9,
    // -I via the post-chain), a separator-followed command position
    // (arm 8) — is an empty command word, the -I arm, not -E. The
    // old `line.trim().is_empty()` test could not tell `"   "`@0
    // (-E) from `"   "`@3 (-I), and the gap-insertion arm below
    // turned `"   ls"`@0 into `["", "ls"]` (-I) where GNU takes -E.
    let empty_line_arm = cursor == 0 && (line.is_empty() || name_start > cursor);
    if tokens.is_empty() {
        // No word in the segment's name region. A blank line at
        // column 0 is the empty-line completion (-E/-D/-I arm of
        // resolve_compspec); any other empty shape is one empty word
        // (command completion / the -I arm).
        let words = if empty_line_arm {
            Vec::new()
        } else {
            vec![String::new()]
        };
        return CompletionSplit {
            words,
            cur_idx: 0,
            cur_word: String::new(),
            segment_line,
            segment_point: sentinel,
        };
    }
    // The token containing the sentinel (subst.c:2616: a token whose
    // [start, end] span holds the sentinel is the current word; on an
    // abutting boundary the earlier token wins, matching the
    // prefix-split behavior this replaces).
    if let Some((idx, (ts, _, text))) = tokens
        .iter()
        .enumerate()
        .find(|(_, (ts, te, _))| *ts <= sentinel && sentinel <= *te)
    {
        let cur_word = text[..sentinel - ts].to_string();
        let words = tokens.into_iter().map(|(_, _, text)| text).collect();
        return CompletionSplit {
            words,
            cur_idx: idx,
            cur_word,
            segment_line,
            segment_point: sentinel,
        };
    }
    // The sentinel sits in a whitespace gap or past the last token:
    // split_at_delims inserts an empty word there and completes it
    // (subst.c:2616 — the gap rule and the end-of-string special case).
    // Except at column 0 ahead of the command name: the empty-line
    // arm (see above) governs there, and the word list is empty.
    // (No token ends at or before the sentinel in that shape —
    // insert_at is necessarily 0 — because the sentinel sits
    // before the first token.)
    if empty_line_arm {
        return CompletionSplit {
            words: Vec::new(),
            cur_idx: 0,
            cur_word: String::new(),
            segment_line,
            segment_point: sentinel,
        };
    }
    let insert_at = tokens
        .iter()
        .take_while(|(_, te, _)| *te <= sentinel)
        .count();
    let mut words: Vec<String> = tokens.into_iter().map(|(_, _, text)| text).collect();
    words.insert(insert_at, String::new());
    CompletionSplit {
        words,
        cur_idx: insert_at,
        cur_word: String::new(),
        segment_line,
        segment_point: sentinel,
    }
}

/// The byte span, in `line` coordinates, of the text a completion
/// attempt at `cursor` replaces when its candidates are inserted, as a
/// `[start, end)` pair. An editor applying the attempt's candidates
/// replaces `[start, cursor)` and preserves the rest of the line
/// (including any token tail past the cursor). When the cursor sits in
/// a whitespace gap or on an empty segment — the shapes where the
/// split completes an inserted empty word — the span is the empty
/// range at the cursor.
///
/// The span follows readline's insertion range, which is NOT always
/// the split's current-word token (lib/readline/complete.c:1137
/// `_rl_find_completion_word`): readline scans back to an unquoted
/// word-break character and then advances PAST it ("If we are at an
/// unquoted word break, then advance past it" — `rl_point++`), while
/// the COMP_WORDS split reports that same break token as the current
/// word on an abutting boundary (`f a=` -> [f a =], COMP_CWORD 2;
/// split_for_completion matches GNU bash 5.3.20 there and must keep
/// doing so). With the token used as the replaced range, an ambiguous
/// attempt's empty common prefix deleted the break character from the
/// edit line (`fio --unlink=` -> `fio --unlink`; GNU repaints
/// `fio --unlink=`), and a unique match landed in front of it
/// (`f ax ` where GNU gives `f a=x `) — the rubash#2905 battery's five
/// `fio` faces timed out on that repaint. A token made of word-break
/// characters only is therefore never replaced: the text a candidate
/// replaces starts at the cursor.
pub(crate) fn completion_word_span(line: &str, cursor: usize, wordbreaks: &str) -> (usize, usize) {
    let cursor = line.floor_char_boundary(cursor.min(line.len()));
    let (seg_start, seg_end) = completion_segment_bounds(line, cursor);
    let name_start = completion_name_start(line, seg_start, seg_end, cursor);
    let list_start = if cursor >= name_start {
        name_start
    } else {
        seg_start
    };
    let region = &line[list_start..seg_end];
    let sentinel = cursor - list_start;
    for (ts, te, _text, is_break_run) in tokenize_completion_region_with_kind(region, wordbreaks) {
        if ts <= sentinel && sentinel <= te {
            if is_break_run {
                return (cursor, cursor);
            }
            return (list_start + ts, list_start + te);
        }
    }
    (cursor, cursor)
}

/// lib/readline/complete.c:1153-1202 (the scan in `_rl_find_completion_word`):
/// walk the line up to `end` looking for an unclosed quoted substring. A
/// backslash outside single quotes skips the next character; a quote
/// character opens a substring and a matching one abandons it (readline
/// then completes from the end of the line). Returns where the unclosed
/// substring's text starts (right after its opening quote) together with
/// that quote, and FOUND_QUOTE — whether the prefix holds any quoting at
/// all (a backslash, or a quote character).
fn scan_completion_quotes(line: &str, end: usize) -> (Option<(usize, char)>, bool) {
    let mut open: Option<(usize, char)> = None;
    let mut quote_char: Option<char> = None;
    let mut found_quote = false;
    let mut chars = line[..end].char_indices().peekable();
    while let Some((index, c)) = chars.next() {
        if quote_char != Some('\'') && c == '\\' {
            chars.next();
            found_quote = true;
            continue;
        }
        match quote_char {
            // Found matching close. Abandon this substring.
            Some(opening) if c == opening => {
                quote_char = None;
                open = None;
            }
            // Ignore everything until the matching close quote char.
            Some(_) => {}
            // Found start of a quoted substring.
            None if c == '\'' || c == '"' => {
                quote_char = Some(c);
                open = Some((index + c.len_utf8(), c));
                found_quote = true;
            }
            None => {}
        }
    }
    (open, found_quote)
}

/// lib/readline/complete.c:1137 `_rl_find_completion_word` for a word
/// being completed inside an unclosed quote: readline completes the text
/// that starts AFTER the opening quote (`f 'ab/` completes `ab/` from
/// offset 4) and remembers the quote character. `None` when the text
/// before `cursor` does not end inside an unclosed quote.
pub(crate) fn completion_open_quote(line: &str, cursor: usize) -> Option<(usize, char)> {
    let end = line.floor_char_boundary(cursor.min(line.len()));
    scan_completion_quotes(line, end).0
}

/// bashline.c:4211 `bash_dequote_filename`: remove the shell quoting from
/// one filename piece, reading it as if `quote_char` were already open —
/// readline hands the generators `rl_completion_quote_character`, the
/// quote the completed word sits in. Outside single quotes a backslash
/// escapes the next character (kept inside double quotes unless that
/// character is one the shell escapes there: `$`, backquote, `"`,
/// backslash, newline); quote characters open and close, never survive.
pub(crate) fn dequote_filename(text: &str, quote_char: Option<char>) -> String {
    let mut quoted = quote_char;
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if quoted != Some('\'') && c == '\\' {
            let next = chars.next();
            if quoted == Some('"') && !matches!(next, Some('$' | '`' | '"' | '\\' | '\n')) {
                out.push('\\');
            }
            match next {
                Some(next) => out.push(next),
                None => return out,
            }
            continue;
        }
        if quoted == Some(c) {
            quoted = None;
            continue;
        }
        if quoted.is_none() && (c == '\'' || c == '"') {
            quoted = Some(c);
            continue;
        }
        out.push(c);
    }
    out
}

/// The readline facts about the word a completion attempt at `cursor`
/// completes, as the generators see them: complete.c:1137
/// `_rl_find_completion_word` computes them over the line prefix and
/// complete.c:1270 `gen_completion_matches` publishes them
/// (`rl_completion_quote_character`, `rl_completion_found_quote`);
/// pcomplete.c:1526 `gen_shell_function_matches` keeps a copy of the text
/// as `pcomp_curtxt`. `token_word` is the word-list split's current word
/// (quote characters included) for the no-unclosed-quote case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CompletionQuoteContext {
    /// The text readline completes: complete.c:2103-2104 `text =
    /// rl_copy_text (start, end)` — the current word, minus the unclosed
    /// opening quote when there is one.
    pub text: String,
    /// `rl_completion_quote_character`: the unclosed opening quote.
    pub quote_char: Option<char>,
    /// `rl_completion_found_quote != 0`.
    pub found_quote: bool,
}

pub(crate) fn completion_quote_context(
    line: &str,
    cursor: usize,
    token_word: &str,
) -> CompletionQuoteContext {
    let cursor = line.floor_char_boundary(cursor.min(line.len()));
    let (open, found_quote) = scan_completion_quotes(line, cursor);
    let (text, quote_char) = match open {
        Some((start, quote)) => (line[start..cursor].to_string(), Some(quote)),
        None => (token_word.to_string(), None),
    };
    CompletionQuoteContext {
        text,
        quote_char,
        found_quote,
    }
}

/// The word the static generators of a completion attempt receive, in
/// GNU's dequoted form. The file and directory actions match directory
/// entries against the dequoted directory and filename parts whenever a
/// quote was found (complete.c:2539 and :2585, in
/// `rl_filename_completion_function`), and the list actions compare
/// against `bash_dequote_text (text)` (pcomplete.c:657
/// `gen_matches_from_itemlist`; bashline.c `bash_dequote_text`).
///
/// GNU counts a backslash as a found quote, because a backslash in a
/// POSIX word only escapes. A path word of this engine keeps its
/// backslashes — they are separators on the Windows host
/// (`path_completion_base`, rubash#2846's drive prefixes) — so a word
/// built from quote characters is dequoted and a bare backslash is left
/// alone.
pub(crate) fn completion_generators_word(quote: &CompletionQuoteContext) -> String {
    if quote.quote_char.is_some() || quote.text.contains(['\'', '"']) {
        dequote_filename(&quote.text, quote.quote_char)
    } else {
        quote.text.clone()
    }
}
