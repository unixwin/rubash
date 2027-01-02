mod errors_and_helpers;
mod funsub_tail;

pub(super) use funsub_tail::extract_funsub_body_tail;
pub(in crate::executor) use funsub_tail::funsub_body_is_terminated;

pub(crate) use errors_and_helpers::read_time_body_error;
pub(super) use errors_and_helpers::{
    canonical_physical_dir, cdpath_search_could_apply, command_has_parse_error,
    command_parse_error_node, command_substitution_body_is_trivial,
    command_substitution_result_status, comsub_first_word, restore_old_style_backtick_markers,
    strip_command_substitution_comments,
};
pub(in crate::executor) use errors_and_helpers::{
    command_substitution_cd_pwd_shape, gnu_cat_quoted_operand,
};

use crate::executor::markers::DATA_DOLLAR;

/// Quote-state scan of a raw (quote-carrying) redirection word: mirrors the
/// lexer-level quoting that GNU expand_words_no_vars sees — an unquoted `$`
/// or backtick starts an expansion whose output field-splits and
/// pathname-expands, and an unquoted `*`/`?`/`[` makes the word a glob
/// pattern (pathexp.c:66 unquoted_glob_pattern_p). Escaped and quoted
/// characters never count.
pub(super) struct RedirectionWordQuotes {
    pub(super) unquoted_expansion: bool,
    pub(super) unquoted_glob_char: bool,
}

impl RedirectionWordQuotes {
    pub(super) fn scan(raw_word: &str) -> Self {
        let mut state = Self {
            unquoted_expansion: false,
            unquoted_glob_char: false,
        };
        let mut single_quoted = false;
        let mut double_quoted = false;
        let mut escaped = false;
        for ch in raw_word.chars() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' && !single_quoted {
                escaped = true;
                continue;
            }
            match ch {
                '\'' if !double_quoted => single_quoted = !single_quoted,
                '"' if !single_quoted => double_quoted = !double_quoted,
                '$' | '`' if !single_quoted && !double_quoted => {
                    state.unquoted_expansion = true;
                }
                '*' | '?' | '[' if !single_quoted && !double_quoted => {
                    state.unquoted_glob_char = true;
                }
                _ => {}
            }
        }
        state
    }
}

/// parser.h:85 FUNSUB_CHAR: the characters that may follow `${` to
/// introduce a bash-5.3 nofork command substitution. `|` selects the valsub
/// form (`${| cmd; }`), the others the funsub form (`${ cmd; }`).
pub(in crate::executor) fn funsub_introducer(ch: char) -> Option<bool> {
    match ch {
        ' ' | '\t' | '\n' => Some(false),
        '|' => Some(true),
        _ => None,
    }
}

/// Extract a `${ body; }` nofork-substitution body from `chars`, which is
/// positioned right after the introducer character following `{`. Returns
/// the body text and whether the form was valsub, with the closing `}`
/// consumed. Scanning mirrors the walker's `$()` arm: quotes and backslash
/// escapes are opaque, `(`/`)` nest (a `}` inside a nested substitution
/// never closes the construct), and `{`/`}` nest so an inner `${...}` or
/// brace group does not terminate the body. `None` (closing `}` never
/// found) falls through to the existing parameter diagnostics.
///
/// GNU parse.y:4451 parse_comsub parses the body with the real parser
/// (yyparse, DOLBRACE), so the closing `}` must be a LONE WORD in command
/// position — parse.y:3465-3468 special_case_tokens returns the `}' token
/// only when reserved_word_acceptable(last_read_token) holds: after `;`,
/// `&`, `|`, a newline, or a closed `{ }`/`( )` command construct, and with
/// a word-breaking character (blanks, `()<>;&|`) or end of input after it.
/// A `}` inside a word (`\"}\" in `${ echo \"}\"; }`, `a}b`, `x=}`) is word
/// text, and a `{` opens a brace group only in command position
/// (`${ echo {; }` runs `echo {`).
/// Consume one `$'-introduced unit (`${...}', `$(...)', `$((...))',
/// `$'...'') from `chars`, appending its full text to `out`. Shared by the
/// two executor funsub scanners.
///
/// GNU parse.y:5494 read_token_word (shellexp branch): `$' followed by `{',
/// `(' or `'' is read as ONE word unit at ANY word position — there is no
/// command-position gate on it, unlike the bare `{' group opener. Inside a
/// funsub body a nested `${ ... }' therefore never opens a bare brace group
/// and its matching `}' never terminates the body; only a word BEGINNING
/// with `}' does (parse.y:5400-5416, the PST_FUNSUBST special case).
pub(in crate::executor) fn consume_nested_dollar_unit(
    chars: &mut std::iter::Peekable<impl Iterator<Item = char>>,
    out: &mut String,
) {
    fn push_quoted(
        chars: &mut std::iter::Peekable<impl Iterator<Item = char>>,
        out: &mut String,
        close: char,
    ) {
        while let Some(qc) = chars.next() {
            out.push(qc);
            if qc == '\\' {
                if let Some(escaped) = chars.next() {
                    out.push(escaped);
                }
            } else if qc == close {
                break;
            }
        }
    }
    match chars.peek().copied() {
        Some('{') => {
            chars.next();
            let funsub = chars.peek().is_some_and(|c| *c == '|' || c.is_whitespace());
            if funsub {
                // extract_funsub_body's head consumes the introducer (`{'
                // or `|') and the body starts AT the blank — calling it
                // here (with `{' already consumed) would eat that blank
                // (`${ echo x; }' became `${echo x; }', and the funsub
                // introducer was lost downstream). Run the tail scan
                // directly, with the `{' already consumed above.
                if let Some(inner) = extract_funsub_body_tail(chars) {
                    out.push('{');
                    out.push_str(&inner);
                    out.push('}');
                } else {
                    out.push('{');
                }
                return;
            }
            out.push('{');
            let mut depth = 1usize;
            while let Some(pc) = chars.next() {
                match pc {
                    '\\' => {
                        out.push(pc);
                        if let Some(escaped) = chars.next() {
                            out.push(escaped);
                        }
                    }
                    '\'' | '"' => {
                        out.push(pc);
                        push_quoted(chars, out, pc);
                    }
                    '{' => {
                        depth += 1;
                        out.push(pc);
                    }
                    '}' => {
                        depth -= 1;
                        out.push(pc);
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => out.push(pc),
                }
            }
        }
        Some('(') => {
            chars.next();
            out.push('(');
            let mut depth = 1usize;
            while let Some(pc) = chars.next() {
                match pc {
                    '\\' => {
                        out.push(pc);
                        if let Some(escaped) = chars.next() {
                            out.push(escaped);
                        }
                    }
                    '\'' | '"' => {
                        out.push(pc);
                        push_quoted(chars, out, pc);
                    }
                    '(' => {
                        depth += 1;
                        out.push(pc);
                    }
                    ')' => {
                        depth -= 1;
                        out.push(pc);
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => out.push(pc),
                }
            }
        }
        Some('\'') => {
            chars.next();
            out.push('\'');
            push_quoted(chars, out, '\'');
        }
        _ => {}
    }
}

pub(in crate::executor) fn extract_funsub_body(
    chars: &mut std::iter::Peekable<impl Iterator<Item = char>>,
) -> Option<(String, bool)> {
    let introducer = *chars.peek()?;
    let valsub = funsub_introducer(introducer)?;
    chars.next();
    extract_funsub_body_tail(chars).map(|body| (body, valsub))
}

/// Consume a `<<` heredoc (header + body lines) from a funsub-body char
/// stream, pushing it verbatim into `body`. The caller has consumed both
/// `<` and verified there is no third (`<<<` is a herestring). Heredoc
/// bodies are raw lines (make_cmd.c:512): a `}` or a quote character
/// inside them must not move the extent scan, so the whole heredoc is
/// copied opaque (rubash#3823 h2/h3). The delimiter word is dequoted for
/// the line comparison — quoting inside it makes metacharacters literal
/// (a quoted `)` is delimiter text, not a closer). An empty delimiter
/// copies nothing further (the `<<` was not a heredoc after all).
/// Shared with the mut walker's funsub collector
/// (`expand_current_shell_braced_substitution`, embedded_mutations.rs).
pub(in crate::executor) fn push_funsub_heredoc(
    chars: &mut std::iter::Peekable<impl Iterator<Item = char>>,
    body: &mut String,
) {
    let mut strip_tabs = false;
    if chars.peek() == Some(&'-') {
        chars.next();
        body.push('-');
        strip_tabs = true;
    }
    while chars.peek().is_some_and(|&c| matches!(c, ' ' | '\t')) {
        if let Some(c) = chars.next() {
            body.push(c);
        }
    }
    // Delimiter word: quoting makes metacharacters literal; a backslash
    // quotes the next byte. The word ends at whitespace or `;` `|` `&`
    // `)`, mirroring the lexer's heredoc header scan.
    let mut raw_delim = String::new();
    let mut d_single = false;
    let mut d_double = false;
    while let Some(&c) = chars.peek() {
        if d_single {
            if c == '\'' {
                d_single = false;
            }
            raw_delim.push(c);
            body.push(c);
            chars.next();
            continue;
        }
        if d_double {
            if c == '"' {
                d_double = false;
            } else if c == '\\' {
                raw_delim.push(c);
                body.push(c);
                chars.next();
                if let Some(e) = chars.next() {
                    raw_delim.push(e);
                    body.push(e);
                }
                continue;
            }
            raw_delim.push(c);
            body.push(c);
            chars.next();
            continue;
        }
        match c {
            '\'' => {
                d_single = true;
                raw_delim.push(c);
                body.push(c);
                chars.next();
            }
            '"' => {
                d_double = true;
                raw_delim.push(c);
                body.push(c);
                chars.next();
            }
            '\\' => {
                raw_delim.push(c);
                body.push(c);
                chars.next();
                if let Some(e) = chars.next() {
                    raw_delim.push(e);
                    body.push(e);
                }
            }
            _ if c.is_whitespace() || matches!(c, ';' | '|' | '&' | ')') => break,
            _ => {
                raw_delim.push(c);
                body.push(c);
                chars.next();
            }
        }
    }
    let mut delimiter = crate::lexer::dequote_heredoc_delimiter(&raw_delim);
    if strip_tabs {
        delimiter = delimiter.trim_start_matches('\t').to_string();
    }
    if delimiter.is_empty() {
        return;
    }
    // Header rest (to EOL), then the newline.
    while chars.peek().is_some_and(|&c| c != '\n') {
        if let Some(c) = chars.next() {
            body.push(c);
        }
    }
    if chars.peek() == Some(&'\n') {
        chars.next();
        body.push('\n');
    }
    // Body lines, verbatim, until the delimiter line (or EOF).
    loop {
        let mut line = String::new();
        while chars.peek().is_some_and(|&c| c != '\n') {
            if let Some(c) = chars.next() {
                line.push(c);
            }
        }
        let comparable = if strip_tabs {
            line.trim_start_matches('\t')
        } else {
            line.as_str()
        };
        body.push_str(&line);
        if comparable == delimiter {
            if chars.peek() == Some(&'\n') {
                chars.next();
                body.push('\n');
            }
            break;
        }
        if chars.peek() == Some(&'\n') {
            chars.next();
            body.push('\n');
        } else {
            break; // EOF without the delimiter line.
        }
    }
}
