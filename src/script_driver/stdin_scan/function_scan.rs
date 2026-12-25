use std::borrow::Cow;

use super::super::function_body_opener_signature;

/// Extract the NAME from the operand of a `function` keyword header.
/// parse.y:1056-1061 `function_def`: `FUNCTION WORD`, `FUNCTION WORD '(' ')'`
/// — the operand is the WORD plus at most the optional whitespace-separated
/// parens pair, so `function f()` / `function f ()` are headers awaiting a
/// body exactly like `function f` (parse.y:1058). Any trailing content
/// after the name or parens is not part of a bare header.
pub(in super::super) fn function_keyword_operand_name(operand: &str) -> &str {
    let operand = operand.trim();
    match operand.strip_suffix(')') {
        Some(before) => before
            .trim_end()
            .strip_suffix('(')
            .map(str::trim_end)
            .unwrap_or(operand),
        None => operand,
    }
}

/// Strip every word-initial unquoted `#` comment SPAN — from the `#`
/// through end of line, the newline kept as the line separator — from a
/// function-head candidate text. GNU read_token's comment rule (the `#`
/// branch of read_token's fetch loop, parse.y:3631-3644: a `#` read at
/// token start, `!interactive || interactive_comments`, discards until
/// EOL) and read_token_word's word-start test (parse.y:3937-3940:
/// `retind == 0` or the previous word char is a newline or shellblank)
/// keep `function NAME<TAB># note` a function head awaiting its body —
/// the comment never becomes a token, so the group-completeness scanners
/// must not let it defeat the signature predicate (rubash#388).
///
/// Word-initial means token-initial: after IFS blanks AND after each
/// shell metacharacter `; & | ( ) < >` (every one of those is its own
/// single-character token in read_token's dispatch, so the next `#` is
/// fetched at token start — verified `f()# c` defines f, and
/// `echo a;#b` comments, on GNU 5.3.0 script files). A `#` glued into a
/// word (`d#x`) is name text; quote interiors are inert.
///
/// Spans are cut PER LINE, never to end of text: a head line's comment
/// hides only its own line, so a complete definition whose head carries
/// a comment still fails the head-only shape once its body lines
/// follow (cutting to end of text would glue the whole script into one
/// group — `function d # c\n{ :; }\nread x` must close at `}` so the
/// trailing `read` consumes the next script line like GNU).
pub(in super::super) fn strip_word_initial_comment_spans(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut word_start = true;
    let mut stripped: Option<String> = None;
    let mut copy_from = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if escaped {
            escaped = false;
            word_start = false;
            index += 1;
            continue;
        }
        if single {
            if byte == b'\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            match byte {
                b'"' => double = false,
                b'\\' => escaped = true,
                _ => {}
            }
            index += 1;
            continue;
        }
        match byte {
            b'\\' => {
                escaped = true;
                word_start = false;
            }
            b'\'' => {
                single = true;
                word_start = false;
            }
            b'"' => {
                double = true;
                word_start = false;
            }
            b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|' | b'(' | b')' | b'<' | b'>' => {
                word_start = true
            }
            b'#' if word_start => {
                let out = stripped.get_or_insert_with(|| String::with_capacity(text.len()));
                out.push_str(&text[copy_from..index]);
                // The comment runs through EOL (parse.y:3634
                // discard_until('\n')); the newline itself stays as the
                // line separator.
                let mut end = index + 1;
                while end < bytes.len() && bytes[end] != b'\n' {
                    end += 1;
                }
                copy_from = end;
                index = end;
                continue;
            }
            _ => word_start = false,
        }
        index += 1;
    }
    match stripped {
        Some(mut out) => {
            out.push_str(&text[copy_from..]);
            Cow::Owned(out)
        }
        None => Cow::Borrowed(text),
    }
}

pub(in super::super) fn stdin_source_is_function_signature(source: &str) -> bool {
    is_function_signature_text(strip_word_initial_comment_spans(source).trim())
}

/// The shape test of [`stdin_source_is_function_signature`] on comment-free,
/// trimmed text.
fn is_function_signature_text(trimmed: &str) -> bool {
    // `name ()` / `name()` signature: peel the trailing parens with
    // optional whitespace (`'a b c' ( )' is still a signature — GNU's
    // grammar accepts any WORD; validity is judged at exec time). A
    // `function f()` header also peels here, but `function f` is not a
    // single WORD — fall through to the keyword-form check below instead
    // of returning (parse.y:1056 FUNCTION WORD '(' ')' newline_list
    // function_body).
    if let Some(before_close) = trimmed.strip_suffix(')') {
        if let Some(name) = before_close.trim_end().strip_suffix('(') {
            if is_stdin_function_name(name.trim_end()) {
                return true;
            }
        }
    }

    // Keyword form: `function NAME`, `function NAME()`, `function NAME ()`.
    trimmed
        .strip_prefix("function ")
        .map(function_keyword_operand_name)
        .is_some_and(is_stdin_function_keyword_name)
}

/// [`stdin_source_is_function_signature`] over text that only grows by
/// appends: [`strip_word_initial_comment_spans`] carried from piece to piece.
#[derive(Clone)]
pub(in super::super) struct SignatureScan {
    single: bool,
    double: bool,
    escaped: bool,
    word_start: bool,
    in_comment: bool,
    stripped: String,
}

impl SignatureScan {
    pub(in super::super) fn new() -> Self {
        Self {
            single: false,
            double: false,
            escaped: false,
            word_start: true,
            in_comment: false,
            stripped: String::new(),
        }
    }

    pub(in super::super) fn push(&mut self, text: &str) {
        let mut copy_from = 0;
        for (index, &byte) in text.as_bytes().iter().enumerate() {
            if self.in_comment {
                if byte != b'\n' {
                    continue;
                }
                self.in_comment = false;
                copy_from = index;
            }
            if self.escaped {
                self.escaped = false;
                self.word_start = false;
            } else if self.single {
                self.single = byte != b'\'';
            } else if self.double {
                match byte {
                    b'"' => self.double = false,
                    b'\\' => self.escaped = true,
                    _ => {}
                }
            } else {
                match byte {
                    b'\\' => {
                        self.escaped = true;
                        self.word_start = false;
                    }
                    b'\'' => {
                        self.single = true;
                        self.word_start = false;
                    }
                    b'"' => {
                        self.double = true;
                        self.word_start = false;
                    }
                    b' ' | b'\t' | b'\r' | b'\n' | b';' | b'&' | b'|' | b'(' | b')' | b'<'
                    | b'>' => self.word_start = true,
                    b'#' if self.word_start => {
                        self.stripped.push_str(&text[copy_from..index]);
                        self.in_comment = true;
                    }
                    _ => self.word_start = false,
                }
            }
        }
        if !self.in_comment {
            self.stripped.push_str(&text[copy_from..]);
        }
    }

    pub(in super::super) fn is_signature(&self) -> bool {
        is_function_signature_text(self.stripped.trim())
    }
}

pub(super) fn stdin_source_has_unclosed_function_body(source: &str) -> bool {
    stdin_source_has_unclosed_function_delimited_body(source, '{')
        || stdin_source_has_unclosed_function_delimited_body(source, '(')
}

pub(in super::super) fn stdin_source_has_unclosed_function_delimited_body(
    source: &str,
    delimiter: char,
) -> bool {
    let Some(open_delimiter) = first_unquoted_function_body_delimiter(source, delimiter) else {
        return false;
    };
    if unquoted_delimiter_depth(&source[open_delimiter..], delimiter) == 0 {
        return false;
    }

    let signature = source[..open_delimiter].trim_end();
    // Shared with the incremental FnBody scanner (perf9): the peeled
    // `name ()` form or the `function NAME` keyword form.
    function_body_opener_signature(signature)
}

/// `name ()` signature form: GNU accepts non-identifier words
/// (`11111 () { ...; }' is legal non-posix), but an `=`-bearing word is an
/// assignment-shaped token, not a name (`a=2 ()` is a syntax error).
/// `<( ... )` is lexed as one WORD in GNU (parse.y scans the
/// process-substitution shape inside a word), so `<( : ) () { }' is a
/// function named `<(:)' — allow the spaced form as a signature too;
/// validity is judged later by the executor.
pub(in super::super) fn is_stdin_function_name(name: &str) -> bool {
    if name == "!!" || (name.starts_with("<(") && name.ends_with(')')) {
        return true;
    }
    // A fully quoted name is one WORD in GNU's grammar (`'a b c' () { }'
    // parses as a definition and is rejected by the executor).
    if name.len() > 1
        && (name.starts_with('\'') && name.ends_with('\'')
            || name.starts_with('"') && name.ends_with('"'))
    {
        return true;
    }
    !name.is_empty()
        && !name.chars().any(|ch| {
            ch.is_whitespace() || matches!(ch, '(' | ')' | '{' | '}' | ';' | '&' | '|' | '=')
        })
}

/// `function WORD` signature form: GNU function_def takes a single WORD
/// verbatim, so `=` and digit-leading names are legal (`function a=2`,
/// `function 11111`); only shell metacharacters end the word.
pub(in super::super) fn is_stdin_function_keyword_name(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|ch| ch.is_whitespace() || matches!(ch, '(' | ')' | '{' | '}' | ';' | '&' | '|'))
}

/// Quote/comment-aware character classification for the text-layer
/// completeness scanners (`first_unquoted_char`,
/// `unquoted_delimiter_depth`, `line_paren_delta`).
///
/// GNU never lets comment text enter quote state: an unquoted `#` at the
/// start of a word discards the rest of the line (parse.y:3630 shell_getc
/// comment branch — `#` when `!interactive || interactive_comments` sets
/// PST_COMMENT and discards until EOL), and read_token_word only enters
/// LEX_INCOMMENT when the `#` begins a word (`retind == 0` or the previous
/// word char is a newline or shellblank, parse.y:3937-3940) — while
/// LEX_INCOMMENT is set, "don't bother counting parens or doing anything
/// else" (parse.y:3922-3931), so quote characters inside comments are
/// inert. Scanning raw text without that rule lets an apostrophe inside a
/// comment (`# DragonflyBSD's ...`, `# it's known`) toggle single-quote
/// state and corrupt the brace/paren depth — a complete function body is
/// then misjudged as an unclosed group (rubash#282: modernish _IN/sig).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct CommentAwareScan {
    single: bool,
    double: bool,
    escaped: bool,
    in_comment: bool,
    prev: Option<char>,
}

impl CommentAwareScan {
    pub(in super::super) fn new() -> Self {
        CommentAwareScan {
            single: false,
            double: false,
            escaped: false,
            in_comment: false,
            prev: None,
        }
    }

    /// Feed the next character; `true` when it is ACTIVE — unquoted,
    /// unescaped, and outside comment text — so the scanner may count it
    /// as a delimiter. Comment state ends at the newline itself, which is
    /// fed through normally on the next call.
    pub(in super::super) fn active(&mut self, ch: char) -> bool {
        if self.in_comment {
            if ch == '\n' {
                self.in_comment = false;
                self.prev = Some('\n');
            }
            return false;
        }
        if self.escaped {
            self.escaped = false;
            self.prev = Some(ch);
            return false;
        }
        if self.single {
            if ch == '\'' {
                self.single = false;
            }
            self.prev = Some(ch);
            return false;
        }
        if ch == '\\' {
            self.escaped = true;
            self.prev = Some(ch);
            return false;
        }
        // parse.y:3937: `#` opens a comment only at word start.
        if ch == '#' && !self.double && self.prev.is_none_or(|p| p == '\n' || p == ' ' || p == '\t')
        {
            self.in_comment = true;
            self.prev = Some(ch);
            return false;
        }
        match ch {
            '\'' if !self.double => self.single = true,
            '"' if !self.double => self.double = true,
            '"' => self.double = false,
            _ => {}
        }
        let active = !self.single && !self.double && ch != '\'' && ch != '"';
        self.prev = Some(ch);
        active
    }
}

pub(in super::super) fn first_unquoted_char(source: &str, target: char) -> Option<usize> {
    let mut scan = CommentAwareScan::new();
    for (index, ch) in source.char_indices() {
        if scan.active(ch) && ch == target {
            return Some(index);
        }
    }
    None
}

pub(in super::super) fn first_unquoted_function_body_delimiter(
    source: &str,
    target: char,
) -> Option<usize> {
    let mut search_from = 0usize;
    while let Some(relative_index) = first_unquoted_char(&source[search_from..], target) {
        let index = search_from + relative_index;
        if target == '('
            && source[index + target.len_utf8()..]
                .trim_start()
                .starts_with(')')
        {
            search_from = index + target.len_utf8();
            continue;
        }
        return Some(index);
    }
    None
}

pub(in super::super) fn unquoted_delimiter_depth(source: &str, open: char) -> usize {
    let close = match open {
        '{' => '}',
        '(' => ')',
        _ => return 0,
    };
    let mut scan = CommentAwareScan::new();
    let mut depth = 0usize;
    for ch in source.chars() {
        if scan.active(ch) {
            if ch == open {
                depth += 1;
            } else if ch == close {
                depth = depth.saturating_sub(1);
            }
        }
    }
    depth
}
