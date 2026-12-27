use super::super::*;

/// subst.c:2616 split_at_delims with delims == NULL, as driven by
/// pcomplete.c:863 gen_wordlist_matches for the -W wordlist: the
/// delimiter set is the current $IFS; a maximal run of delimiter
/// characters separates two fields and leading/trailing runs vanish,
/// so no empty fields are ever produced (with delims == NULL the d2
/// empty-field branch of split_at_delims never fires). Grouping
/// follows subst.c:2199 skip_to_delim: a backslash quotes the next
/// character before any delimiter test, and single/double quotes,
/// backquotes, $'...', $(...) and ${...} spans group — delimiter
/// characters inside a span are field content. Pieces keep their
/// quote characters for the shellexp expansion arms; a piece is
/// reported quoted when it carries top-level quoting (a quote, an
/// escape, or a $'...' span), which is what keeps its expansion
/// unsplit (rubash#1797).
pub(super) fn split_compgen_wordlist(wordlist: &str, ifs: &str) -> Vec<(String, bool)> {
    CompgenWordlistScanner {
        chars: wordlist.chars().collect(),
        ifs,
        pos: 0,
    }
    .split()
}

struct CompgenWordlistScanner<'a> {
    chars: Vec<char>,
    ifs: &'a str,
    pos: usize,
}

impl CompgenWordlistScanner<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<char> {
        self.chars.get(self.pos + 1).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn is_delim(&self, c: char) -> bool {
        self.ifs.contains(c)
    }

    fn split(mut self) -> Vec<(String, bool)> {
        let mut words = Vec::new();
        loop {
            // A delimiter run is one separator; leading runs vanish.
            while matches!(self.peek(), Some(c) if self.is_delim(c)) {
                self.pos += 1;
            }
            if self.peek().is_none() {
                break;
            }
            let (piece, quoted) = self.field();
            if !piece.is_empty() {
                words.push((piece, quoted));
            }
        }
        words
    }

    /// One field: consume until an unquoted delimiter or end of input.
    /// The test order mirrors skip_to_delim: backslash and backquote
    /// are recognized before the delimiter test; quotes and dollar
    /// spans after it.
    fn field(&mut self) -> (String, bool) {
        let mut piece = String::new();
        let mut quoted = false;
        while let Some(c) = self.peek() {
            match c {
                '\\' => {
                    // A top-level escape quotes the field. The escaped
                    // character is decoded with the same carrier
                    // encoding the alias_helpers splitter produces, so
                    // the shellexp arms see the piece in the form they
                    // already handle (a raw backslash would survive
                    // expand_word verbatim: `a\ b` must yield `a b`).
                    quoted = true;
                    self.bump();
                    match self.bump() {
                        None => piece.push('\\'),
                        Some('\n') => {}
                        Some('\\') => piece.push(crate::executor::markers::DATA_BACKSLASH),
                        Some('$') => piece.push(crate::executor::markers::DATA_DOLLAR),
                        Some('`') => piece.push(crate::executor::markers::DATA_BACKTICK),
                        Some('\'') => piece.push(crate::executor::markers::DATA_SQUOTE),
                        Some('"') => piece.push(crate::executor::markers::DATA_DQUOTE),
                        Some(other) => piece.push(other),
                    }
                }
                '`' => self.backquote_span(&mut piece),
                _ if self.is_delim(c) => break,
                '\'' => {
                    quoted = true;
                    self.squote_span(&mut piece);
                }
                '"' => {
                    quoted = true;
                    self.dquote_span(&mut piece);
                }
                '$' if self.peek_next() == Some('\'') => {
                    quoted = true;
                    self.ansi_c_span(&mut piece);
                }
                '$' if self.peek_next() == Some('"') => {
                    quoted = true;
                    self.push_bump(&mut piece);
                    self.dquote_span(&mut piece);
                }
                '$' if self.peek_next() == Some('(') => self.dollar_paren_span(&mut piece),
                '$' if self.peek_next() == Some('{') => self.dollar_brace_span(&mut piece),
                _ => self.push_bump(&mut piece),
            }
        }
        (piece, quoted)
    }

    fn push_bump(&mut self, piece: &mut String) {
        if let Some(ch) = self.bump() {
            piece.push(ch);
        }
    }

    fn squote_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('\''));
        while let Some(c) = self.peek() {
            self.push_bump(piece);
            if c == '\'' {
                break;
            }
        }
    }

    fn ansi_c_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('$'));
        piece.push(self.bump().unwrap_or('\''));
        while let Some(c) = self.peek() {
            if c == '\\' {
                self.push_bump(piece);
                if let Some(escaped) = self.bump() {
                    piece.push(escaped);
                }
                continue;
            }
            self.push_bump(piece);
            if c == '\'' {
                break;
            }
        }
    }

    fn dquote_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('"'));
        while let Some(c) = self.peek() {
            match c {
                '"' => {
                    self.push_bump(piece);
                    break;
                }
                '\\' => {
                    self.push_bump(piece);
                    // Inside double quotes a backslash quotes only
                    // $, `, ", \ and newline (skip_double_quoted).
                    if matches!(self.peek(), Some('$' | '`' | '"' | '\\' | '\n')) {
                        self.push_bump(piece);
                    }
                }
                '`' => self.backquote_span(piece),
                '$' if self.peek_next() == Some('(') => self.dollar_paren_span(piece),
                '$' if self.peek_next() == Some('{') => self.dollar_brace_span(piece),
                _ => self.push_bump(piece),
            }
        }
    }

    fn backquote_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('`'));
        while let Some(c) = self.peek() {
            if c == '\\' {
                self.push_bump(piece);
                if let Some(escaped) = self.bump() {
                    piece.push(escaped);
                }
                continue;
            }
            self.push_bump(piece);
            if c == '`' {
                break;
            }
        }
    }

    fn dollar_paren_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('$'));
        piece.push(self.bump().unwrap_or('('));
        let mut depth = 1usize;
        while depth > 0 {
            let Some(c) = self.peek() else { break };
            match c {
                '\\' => {
                    self.push_bump(piece);
                    if let Some(escaped) = self.bump() {
                        piece.push(escaped);
                    }
                }
                '\'' => self.squote_span(piece),
                '"' => self.dquote_span(piece),
                '`' => self.backquote_span(piece),
                '$' if self.peek_next() == Some('\'') => self.ansi_c_span(piece),
                '$' if self.peek_next() == Some('(') => {
                    self.push_bump(piece);
                    self.push_bump(piece);
                    depth += 1;
                }
                '$' if self.peek_next() == Some('{') => self.dollar_brace_span(piece),
                '(' => {
                    self.push_bump(piece);
                    depth += 1;
                }
                ')' => {
                    self.push_bump(piece);
                    depth -= 1;
                }
                _ => self.push_bump(piece),
            }
        }
    }

    fn dollar_brace_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('$'));
        piece.push(self.bump().unwrap_or('{'));
        let mut depth = 1usize;
        while depth > 0 {
            let Some(c) = self.peek() else { break };
            match c {
                '\\' => {
                    self.push_bump(piece);
                    if let Some(escaped) = self.bump() {
                        piece.push(escaped);
                    }
                }
                '\'' => self.squote_span(piece),
                '"' => self.dquote_span(piece),
                '`' => self.backquote_span(piece),
                '$' if self.peek_next() == Some('\'') => self.ansi_c_span(piece),
                '$' if self.peek_next() == Some('(') => self.dollar_paren_span(piece),
                '$' if self.peek_next() == Some('{') => {
                    self.push_bump(piece);
                    self.push_bump(piece);
                    depth += 1;
                }
                '{' => {
                    self.push_bump(piece);
                    depth += 1;
                }
                '}' => {
                    self.push_bump(piece);
                    depth -= 1;
                }
                _ => self.push_bump(piece),
            }
        }
    }
}

/// Whether a command node carries its own fd 1 / fd 2 output
/// redirection (an ordered `redirects` entry with an output kind
/// naming fd 1 or 2, or defaulting to fd 1) — the trigger for running
/// compgen's dynamic resolution under a bound fd frame
/// (rubash#1798). fd_var entries bind a fresh descriptor, never
/// fd 1/2, and input-side kinds name fd 0; neither installs a stdio
/// frame in GNU either (do_redirections binds exactly the listed
/// descriptors).
pub(super) fn compgen_stdio_redirected(cmd: &CommandNode) -> bool {
    use crate::parser::RedirectKind;
    cmd.redirects.iter().any(|redirect| {
        if redirect.fd_var.is_some() {
            return false;
        }
        match redirect.kind {
            RedirectKind::Output
            | RedirectKind::Append
            | RedirectKind::ClobberOutput
            | RedirectKind::CombinedOutput
            | RedirectKind::CombinedAppend
            | RedirectKind::DuplicateOutput
            | RedirectKind::CloseOutput => matches!(redirect.fd, None | Some(1) | Some(2)),
            _ => false,
        }
    })
}
