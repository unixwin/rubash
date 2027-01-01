//! Redirection/heredoc text helpers, conditional token classification,
//! ANSI-C span decoding, and top-level `--pretty-print` loop.

use super::*;

#[path = "ast_print_pretty.rs"]
mod ast_print_pretty;

pub use ast_print_pretty::{pretty_print_input, PrettyPrintOutcome};

/// print_cmd.c:1150 print_redirection — the ONE text owner for a single
/// redirection, shared by the `declare -f` printer above and the
/// print_comsub canonical serializer (executor/print_comsub.rs, the text
/// parse.y:4632 parse_comsub stores in the word). Here-documents print
/// their header through [`heredoc_header`] instead (print_cmd.c:1118).
///
/// Per instruction (print_cmd.c:1162-1306):
/// - `<`/`<>`/`<<<` omit a 0 redirector, `>`/`>|`/`>>` omit a 1;
/// - r_duplicating_input/output and r_move_input/output (numeric
///   redirectee) print BOTH fds unconditionally: `>&2` -> `1>&2`,
///   `<&0` -> `0<&0`, `3>&2-` -> `3>&2-`;
/// - r_duplicating_*_word omits the default redirector (`>&$x`, `<&$x`);
///   r_move_*_word (`>&$x-`) prints it unconditionally: `1>&$x-`;
/// - r_close_this prints `%d>&-` for BOTH `<&-` and `>&-` (the parser
///   builds one instruction, parse.y:754-789, source 0 for `<&-` and 1
///   for `>&-`): `<&-` -> `0>&-`, `2<&-` -> `2>&-`, `{v}<&-` -> `{v}>&-`;
/// - `&>`/`&>>` print `&> word`/`&>> word`.
pub(crate) fn print_redirection_text(redirect: &Redirect) -> String {
    let fd_prefix = |redirect: &Redirect, default_fd: u32| -> String {
        if let Some(var) = &redirect.fd_var {
            format!("{{{var}}}")
        } else if let Some(fd) = redirect.fd {
            if fd != default_fd {
                format!("{fd}")
            } else {
                String::new()
            }
        } else {
            String::new()
        }
    };
    // print_redirection prints `redirectee->word`, in which GNU has already
    // decoded ANSI-C spans at parse time (parse.y:5566-5575 ansiexpand +
    // sh_single_quote re-wrap). Apply the same decode to the stored raw
    // target so `> $'a\tb'` prints `> 'a<TAB>b'` (rubash#3539). Marker-zone
    // literals arrive E400-escaped from script entry (#856): fold the escape
    // back so the printed target shows the user's source chars, the same
    // post-pass render_standalone_word applies to command words.
    let target = if redirect.target_metadata.raw.is_empty() {
        redirect.target.clone()
    } else {
        crate::executor::markers::fold_literal_char_escapes(&decode_ansi_c_word_spans(
            &redirect.target_metadata.raw,
        ))
    };
    match redirect.kind {
        RedirectKind::Input => format!("{}< {target}", fd_prefix(redirect, 0)),
        RedirectKind::Output => format!("{}> {target}", fd_prefix(redirect, 1)),
        RedirectKind::ClobberOutput => format!("{}>| {target}", fd_prefix(redirect, 1)),
        RedirectKind::Append => format!("{}>> {target}", fd_prefix(redirect, 1)),
        RedirectKind::ReadWrite => format!("{}<> {target}", fd_prefix(redirect, 0)),
        RedirectKind::HereString => format!("{}<<< {target}", fd_prefix(redirect, 0)),
        RedirectKind::DuplicateInput => duplication_text(redirect, &target, '<', 0),
        RedirectKind::DuplicateOutput => duplication_text(redirect, &target, '>', 1),
        RedirectKind::CloseInput | RedirectKind::CloseOutput => {
            if let Some(var) = &redirect.fd_var {
                format!("{{{var}}}>&-")
            } else {
                let default_fd = if redirect.kind == RedirectKind::CloseInput {
                    0
                } else {
                    1
                };
                format!("{}>&-", redirect.fd.unwrap_or(default_fd))
            }
        }
        RedirectKind::CombinedOutput => format!("&> {target}"),
        RedirectKind::CombinedAppend => format!("&>> {target}"),
        RedirectKind::Unknown => {
            // Keep the operator verbatim rather than losing it.
            let fd = redirect.fd.map(|fd| fd.to_string()).unwrap_or_default();
            format!("{fd}{} {target}", redirect.operator)
        }
        // Handled by the caller (headers) and deferred bodies.
        RedirectKind::HereDoc => String::new(),
    }
}

/// The `<&`/`>&` duplication arms of print_redirection (print_cmd.c:1236-
/// 1293): `direction` is `<` or `>`, `default_fd` the redirector the
/// `_word` forms omit.
fn duplication_text(redirect: &Redirect, target: &str, direction: char, default_fd: u32) -> String {
    if let Some(var) = &redirect.fd_var {
        let fd = redirect
            .fd
            .map(|fd| fd.to_string())
            .unwrap_or_else(|| target.trim_start_matches('&').to_string());
        return format!("{{{var}}}{direction}&{fd}");
    }
    let redirectee = target.trim_start_matches('&');
    let redirector = redirect.fd.unwrap_or(default_fd);
    if let Some(bare) = redirectee.strip_suffix('-') {
        // make_cmd.c:704-717: a trailing `-` makes r_move_input/output
        // (numeric) or r_move_*_word; both print the redirector
        // unconditionally (print_cmd.c:1267-1293).
        return format!("{redirector}{direction}&{bare}-");
    }
    if redirectee.chars().all(|ch| ch.is_ascii_digit()) {
        // r_duplicating_input/output print both fds unconditionally:
        // `<&3` -> `0<&3`, `>&2` -> `1>&2`.
        format!("{redirector}{direction}&{redirectee}")
    } else if redirector == default_fd {
        // r_duplicating_*_word omits the default redirector.
        format!("{direction}&{redirectee}")
    } else {
        format!("{redirector}{direction}&{redirectee}")
    }
}

/// The HereDocRedirect record for the `heredoc_index`-th HereDoc
/// redirect of `cmd`: the parallel `heredoc_redirects` store when it
/// has the entry, else a record synthesized from the redirect itself
/// plus the legacy body fields. Shared by the parser-side printer and
/// the executor's respawn text renderer (rubash#2388) so both correlate
/// bodies to redirects the same way.
pub(crate) fn heredoc_redirect_info(
    cmd: &CommandNode,
    redirect: &Redirect,
    heredoc_index: usize,
) -> HereDocRedirect {
    if let Some(info) = cmd.heredoc_redirects.get(heredoc_index) {
        return info.clone();
    }
    HereDocRedirect {
        fd: redirect.fd,
        fd_var: redirect.fd_var.clone(),
        operator: redirect.operator.clone(),
        operator_metadata: redirect.operator_metadata.clone(),
        delimiter: redirect.target.clone(),
        delimiter_metadata: redirect.target_metadata.clone(),
        strip_tabs: redirect.operator.ends_with("<<-"),
        quoted_delimiter: false,
        here_string: false,
        body: cmd.heredoc.clone(),
        body_carrier: None,
        target_start_position: None,
        gather_line: cmd.heredoc_gather_line,
    }
}

/// The redirections of a function definition with the here-document bodies
/// gathered for them (GNU keeps the body on the REDIRECT node itself).
#[derive(Clone, Debug, Default)]
pub struct DefRedirects {
    pub list: Vec<Redirect>,
    /// One entry per `RedirectKind::HereDoc` of `list`, in order.
    pub heredocs: Vec<HereDocRedirect>,
}

/// A function without definition redirections.
pub static NO_DEF_REDIRECTS: DefRedirects = DefRedirects {
    list: Vec::new(),
    heredocs: Vec::new(),
};

impl DefRedirects {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// The delimiter is the quote-removed word, not its carrier value.
fn heredoc_delimiter_text(info: &HereDocRedirect) -> String {
    crate::lexer::dequote_heredoc_delimiter(&info.delimiter_metadata.raw)
}

pub(crate) fn heredoc_header(info: &HereDocRedirect) -> String {
    let mut prefix = String::new();
    if let Some(var) = &info.fd_var {
        prefix.push_str(&format!("{{{var}}}"));
    } else if let Some(fd) = info.fd {
        prefix.push_str(&format!("{fd}"));
    }
    let dash = if info.strip_tabs { "-" } else { "" };
    let delimiter = heredoc_delimiter_text(info);
    if info.quoted_delimiter {
        // print_cmd.c print_heredoc_header: sh_single_quote.
        format!("{prefix}<<{dash}'{}'", delimiter.replace('\'', "'\\''"))
    } else {
        format!("{prefix}<<{dash}{delimiter}")
    }
}

pub(crate) fn heredoc_body_text(fallback: Option<&str>, info: &HereDocRedirect) -> String {
    let body = info
        .body
        .clone()
        .or_else(|| fallback.map(str::to_string))
        .unwrap_or_default();
    let body = body
        .strip_prefix(crate::lexer::QUOTED_HEREDOC_MARKER)
        .unwrap_or(&body)
        .to_string();
    // print_heredoc_body prints the stored body word plus the delimiter.
    format!("{}{}", body, heredoc_delimiter_text(info))
}

/// Reconstruct the printed form of an assignment value. The lexer stores a
/// private `\x1c` marker on quoted right-hand sides plus the decoded value;
/// upstream bash prints the word verbatim, so re-quote the way bash would
/// have printed it: double quotes for values containing `$`/backtick,
/// single quotes (with `'"'"'` escaping) for shell metacharacters and
/// control characters, verbatim otherwise.
pub(super) fn render_assignment_value(value: &str) -> String {
    let Some(quoted_value) = value.strip_prefix(crate::executor::markers::IFS_GLUE) else {
        return value.to_string();
    };
    if quoted_value.chars().any(|ch| ch.is_control()) {
        return format!("'{quoted_value}'");
    }
    if quoted_value.contains('$') || quoted_value.contains('`') {
        let escaped = quoted_value.replace('"', "\\\"").replace('`', "\\`");
        return format!("\"{escaped}\"");
    }
    let needs_quoting = quoted_value.is_empty()
        || quoted_value.chars().any(|ch| {
            matches!(
                ch,
                ' ' | '\t'
                    | '\n'
                    | '\''
                    | '"'
                    | '\\'
                    | '|'
                    | '&'
                    | ';'
                    | '('
                    | ')'
                    | '<'
                    | '>'
                    | '!'
                    | '{'
                    | '}'
                    | '*'
                    | '['
                    | '?'
                    | ']'
                    | '^'
                    | '~'
                    | '#'
            )
        });
    if needs_quoting {
        format!("'{}'", quoted_value.replace('\'', "'\"'\"'"))
    } else {
        format!("'{quoted_value}'")
    }
}

/// Token classes of the flat `[[ ... ]]` argument list used to reproduce
/// parse.y's bare-term `-n` wrap at print time (see
/// print_conditional_command). Operator membership follows the exact GNU
/// tables: test.c:760 test_unop and test.c:707 test_binop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CondToken {
    Lpar,
    Rpar,
    And,
    Or,
    Not,
    Unary,
    Binary,
    /// The parser keeps the closing `]]` as the final argument.
    End,
    Term,
}

pub(super) fn classify_cond_token(word: Option<&str>) -> CondToken {
    let Some(word) = word else {
        return CondToken::Term;
    };
    match word {
        "(" => CondToken::Lpar,
        ")" => CondToken::Rpar,
        "]]" => CondToken::End,
        "&&" => CondToken::And,
        "||" => CondToken::Or,
        "!" => CondToken::Not,
        _ => {
            if cond_test_unop(word) {
                CondToken::Unary
            } else if cond_test_binop(word) {
                CondToken::Binary
            } else {
                CondToken::Term
            }
        }
    }
}

/// test.c:760 test_unop: `-` + one of the test unary letters (two chars).
fn cond_test_unop(op: &str) -> bool {
    let bytes = op.as_bytes();
    bytes.len() == 2
        && bytes[0] == b'-'
        && matches!(
            bytes[1],
            b'a' | b'b'
                | b'c'
                | b'd'
                | b'e'
                | b'f'
                | b'g'
                | b'h'
                | b'k'
                | b'n'
                | b'o'
                | b'p'
                | b'r'
                | b's'
                | b't'
                | b'u'
                | b'v'
                | b'w'
                | b'x'
                | b'z'
                | b'G'
                | b'L'
                | b'O'
                | b'S'
                | b'N'
                | b'R'
        )
}

/// test.c:707 test_binop: `=`, `<`, `>`, `==`, `!=`, `=~`, `!~` plus the
/// four-letter forms -nt -ot -lt -gt -eq -ef -ne -ge -le.
fn cond_test_binop(op: &str) -> bool {
    matches!(
        op,
        "=" | "<"
            | ">"
            | "=="
            | "!="
            | "=~"
            | "!~"
            | "-nt"
            | "-ot"
            | "-lt"
            | "-gt"
            | "-eq"
            | "-ef"
            | "-ne"
            | "-ge"
            | "-le"
    )
}

/// GNU parse.y read_token_word (5566-5575, sh_single_quote) decodes an
/// ANSI-C `$'...'` span at PARSE time and stores the decoded bytes wrapped
/// in plain single quotes in the word text — so print_cmd.c re-serializes
/// `$'a\nb'` as `'a<LF>b'` with the literal bytes (rubash#202 class 4).
/// Reproduce that transformation on the raw word/assignment text: decode
/// every ANSI-C span that sits in an UNQUOTED region and re-wrap it in
/// `'...'`. `$'` inside `"..."` or `'...'` is literal data and stays.
pub(super) fn decode_ansi_c_word_spans(text: &str) -> String {
    if !text.contains("$'") {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            out.push(ch);
            escaped = false;
            index += 1;
            continue;
        }
        if in_double {
            if ch == '\\' {
                out.push(ch);
                escaped = true;
            } else if ch == '"' {
                in_double = false;
                out.push(ch);
            } else {
                out.push(ch);
            }
            index += 1;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            out.push(ch);
            index += 1;
            continue;
        }
        match ch {
            '\\' => {
                out.push(ch);
                escaped = true;
                index += 1;
            }
            '\'' => {
                in_single = true;
                out.push(ch);
                index += 1;
            }
            '"' => {
                in_double = true;
                out.push(ch);
                index += 1;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                // Scan the span body: a backslash escapes any following
                // char (including the closing quote); a bare `'` ends it.
                let mut cursor = index + 2;
                let mut end = None;
                while cursor < chars.len() {
                    if chars[cursor] == '\\' {
                        cursor += 2;
                        continue;
                    }
                    if chars[cursor] == '\'' {
                        end = Some(cursor);
                        break;
                    }
                    cursor += 1;
                }
                match end {
                    Some(end) => {
                        let body: String = chars[index + 2..end].iter().collect();
                        out.push('\'');
                        out.push_str(&crate::lexer::decode_ansi_c_quoted(&body));
                        out.push('\'');
                        index = end + 1;
                    }
                    // Unterminated span: leave the rest untouched.
                    None => {
                        out.push_str(&chars[index..].iter().collect::<String>());
                        return out;
                    }
                }
            }
            _ => {
                out.push(ch);
                index += 1;
            }
        }
    }
    out
}
