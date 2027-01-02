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
pub(in crate::script_driver) struct CommentAwareScan {
    single: bool,
    double: bool,
    escaped: bool,
    in_comment: bool,
    prev: Option<char>,
}

impl CommentAwareScan {
    pub(in crate::script_driver) fn new() -> Self {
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
    pub(in crate::script_driver) fn active(&mut self, ch: char) -> bool {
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

pub(in crate::script_driver) fn first_unquoted_char(source: &str, target: char) -> Option<usize> {
    let mut scan = CommentAwareScan::new();
    for (index, ch) in source.char_indices() {
        if scan.active(ch) && ch == target {
            return Some(index);
        }
    }
    None
}

pub(in crate::script_driver) fn first_unquoted_function_body_delimiter(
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

pub(in crate::script_driver) fn unquoted_delimiter_depth(source: &str, open: char) -> usize {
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
