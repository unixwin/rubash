mod errors_and_helpers;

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

/// The body scan of `extract_funsub_body` with the introducer already
/// consumed: the iterator sits at the first body character (the blank after
/// `${' or the first byte after `${|'). Consumes through the terminating
/// `}' (exclusive) and returns the verbatim body text, or None when the
/// input ended unterminated.
pub(super) fn extract_funsub_body_tail(
    chars: &mut std::iter::Peekable<impl Iterator<Item = char>>,
) -> Option<String> {
    let mut body = String::new();
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut brace_depth = 0usize;
    let mut paren_depth = 0usize;
    // Command position: true at body start and after a command terminator
    // (`;` `&` `|` newline) or a closed `{ }` group / `( )` subshell — the
    // same term model continuation.rs's funsub delimiter carries.
    let mut term = true;
    // Shell_getc token-boundary state for `#` comment recognition
    // (parse.y:3631-3645): true at the body start and after a blank,
    // newline, or operator (`;` `&` `|` `(` `)` `<` `>`); false inside
    // a word. `term` above answers a different question (is `}` a group
    // closer here) — after `echo hi ` it is false while a `#` still
    // comments — so the comment arm needs its own state (same split as
    // skip_funsub_body's `at_word_start`, #3813). Without it an
    // apostrophe inside a comment (`# don't`) opened a phantom
    // single-quote that swallowed the rest of the input (rubash#3823 f1).
    let mut at_word_start = true;
    // parse.y:5899 reserved_word_acceptable is a TOKEN-level predicate:
    // `term` alone sees only the last character class, so a body ending
    // in a compound command spelled by reserved words (`... fi`,
    // `... done`, `... esac`, `... ]]`) or a bare `)` needs the word
    // itself classified — the same tracker the other funsub extent
    // scanners carry (continuation.rs, alias_stream.rs, skip.rs,
    // embedded_mutations.rs).
    let mut word = crate::lexer::classification::FunsubWordTracker::default();
    while let Some(ch) = chars.next() {
        if escaped {
            body.push(ch);
            escaped = false;
            at_word_start = false;
            continue;
        }
        if ch == '\\' && !single {
            body.push(ch);
            escaped = true;
            // An escape makes the word quoted — never a reserved word
            // (parse.y:3170 CHECK_FOR_RESERVED_WORD's `quoted` gate).
            word.poison(term);
            if !double {
                term = false;
            }
            at_word_start = false;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            }
            body.push(ch);
            continue;
        }
        if double {
            if ch == '"' {
                double = false;
            }
            body.push(ch);
            continue;
        }
        // parse.y:3631 shell_getc: `#` at a token start discards to EOL;
        // a quote character inside the comment is inert. The comment is
        // pushed verbatim into the body (the re-parse below is the real
        // parser, which recognizes it); only the extent scan must not
        // quote-track through it. The newline itself is left for the next
        // iteration (the `;`/`&`/`|`/`\n` arm), which restores command
        // position.
        if ch == '#' && at_word_start {
            body.push(ch);
            while chars.peek().is_some_and(|&next| next != '\n') {
                if let Some(c) = chars.next() {
                    body.push(c);
                }
            }
            continue;
        }
        let mut word_text = false;
        match ch {
            '$' => {
                // parse.y:5494 read_token_word (shellexp branch): a `$'
                // unit is one word element at any position — see
                // consume_nested_dollar_unit. Without this arm
                // `${ echo X${ echo nested; }Y; }' ended the outer body at
                // the inner funsub's `}' (341bf41b follow-up).
                body.push(ch);
                // A `$` unit is expansion material: the word is quoted
                // for reserved-word purposes (parse.y:3170).
                word.poison(term);
                consume_nested_dollar_unit(chars, &mut body);
                term = false;
                at_word_start = false;
                continue;
            }
            '\'' => {
                single = true;
                word.poison(term);
                term = false;
                at_word_start = false;
            }
            '"' => {
                double = true;
                word.poison(term);
                term = false;
                at_word_start = false;
            }
            '(' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth += 1;
                term = false;
                at_word_start = true;
            }
            ')' if paren_depth > 0 => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth -= 1;
                // A closed outermost `( )` is a complete command.
                term = paren_depth == 0;
                at_word_start = true;
            }
            // A bare `)` (no open subshell) is a metacharacter, not word
            // text: `)` itself is in reserved_word_acceptable
            // (parse.y:5919), so a `}` after it is recognized.
            ')' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                term = true;
                at_word_start = true;
            }
            // A lone `{` opens a brace group at command position, at the
            // FUNCTION/COPROC-name fallback position, or under
            // PST_ALLOWOPNBRC after `function` (parse.y:3444-3451
            // `{'.tokstr is the single-char "{"' whole-token gate + parse.y:5940-5943);
            // `{x`-glued text stays word characters.
            '{' if !word.word_active()
                && (term || word.brace_open_ctx())
                && paren_depth == 0
                && crate::lexer::classification::brace_token_boundary_next(
                    chars.peek().copied(),
                ) =>
            {
                word.note_brace_open();
                brace_depth += 1;
                // A command follows the opening brace.
                term = true;
            }
            '}' if (term || word.name_ctx_fallback()) && paren_depth == 0 => {
                // parse.y:5407-5416 read_token_word: a word BEGINNING with
                // `}` in an acceptable position (reserved_word_acceptable —
                // including the FUNCTION/COPROC-name fallback,
                // parse.y:5940-5943) terminates the substitution even when
                // more characters follow (`${| REPLY=x; }-tail`); the
                // fallback arm covers `${ coproc c }`/`${ function f }`.
                // term==false covers the mid-word case (`a}b`, `\"}`) —
                // those `}` are word text.
                if brace_depth > 0 {
                    // A closed `{ }` group is a complete command: the
                    // funsub's own `}` may follow without another
                    // separator (`${ { echo x; } }`).
                    word.note_hard_token();
                    brace_depth -= 1;
                    term = true;
                    at_word_start = true;
                } else {
                    return Some(body);
                }
            }
            // Heredoc bodies are raw lines (make_cmd.c:512): a `}` or a
            // quote character inside the body must not move this scan
            // (rubash#3823 h2/h3). A second `<` starts the heredoc (the
            // helper copies the header and body lines verbatim); a third
            // `<` makes `<<<`, a herestring with no body to skip, and
            // stays for the next iteration's plain `<` arm.
            '<' if chars.peek() == Some(&'<') => {
                word.finish_into(&mut term);
                word.note_hard_token();
                body.push(ch);
                if let Some(second) = chars.next() {
                    body.push(second);
                }
                if chars.peek() == Some(&'<') {
                    // `<<<` herestring: mid-operator, not a token start.
                    at_word_start = false;
                    term = false;
                    continue;
                }
                push_funsub_heredoc(chars, &mut body);
                // A heredoc terminator ends on its own line, so the next
                // character begins a fresh token — and, at funsub level,
                // a `}` there is the body's closer. `term` stays false
                // inside a subshell (an inner group's `}` must not read
                // as this funsub's closer), mirroring skip_funsub_body
                // (#3813).
                at_word_start = true;
                if paren_depth == 0 {
                    term = true;
                }
                continue;
            }
            // A redirection operator ends the previous word: the target
            // word starts here, so a `#` there comments (parse.y:3631;
            // `echo >#f` is a comment in GNU, #2033). `term` is
            // untouched — a `}` right after `>` is the redirect's target
            // word, not this body's closer.
            '<' | '>' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                term = false;
                at_word_start = true;
            }
            ';' | '&' | '|' | '\n' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                // `term` stays false inside a subshell (an inner group's
                // `}` must not read as this funsub's closer), but the
                // token boundary is real at any depth: `#` after `;`
                // comments even inside `( ... )`.
                if paren_depth == 0 {
                    term = true;
                }
                at_word_start = true;
            }
            ' ' | '\t' | '\r' => {
                // Whitespace is not a token: the verdict a pending
                // word earned (`fi` → FI, `x` → WORD) is what a
                // following `}` sees (parse.y:5899 `term` semantics).
                word.finish_into(&mut term);
                at_word_start = true;
            }
            // A backquote span is one word element (parse.y:5494's
            // backquote branch → parse_matched_pair P_COMMAND): consume
            // it whole so `;`/`}`/quotes inside cannot move this scan.
            '`' => {
                word.poison(term);
                term = false;
                at_word_start = false;
                body.push(ch);
                while let Some(inner) = chars.next() {
                    body.push(inner);
                    match inner {
                        '\\' => {
                            if let Some(escaped_inner) = chars.next() {
                                body.push(escaped_inner);
                            }
                        }
                        '`' => break,
                        _ => {}
                    }
                }
                continue;
            }
            _ => {
                word.push(ch, term);
                word_text = true;
            }
        }
        if word_text {
            term = false;
            at_word_start = false;
        }
        body.push(ch);
    }
    None
}

/// parse.y:4475-4516 (parse_comsub / xparse_dolparen SX_FUNSUB,
/// parse.y:4713-4743) + parse.y:5407-5416 read_token_word's
/// PST_FUNSUBST `}` special case + parse.y:5899-5947
/// reserved_word_acceptable: the funsub body's closing `}` is recognized
/// iff the token before it is command-position-acceptable — a command
/// terminator (`;`, `&`, `|`, newline), a closed compound command (`)`
/// `}` `]]` `))`), or one of the reserved words themselves. A body that
/// merely ends in word text (`${ echo x }`) leaves last_read_token a
/// WORD, so GNU reads on to EOF ("unexpected EOF"); rubash's executor
/// cannot raise that read-time error, so such bodies fall back to the
/// existing parameter diagnostics instead of silently substituting.
///
/// The verdict is the same scan that extracts the body: append the
/// synthetic closing `}` and ask whether extract_funsub_body_tail would
/// have stopped on it — one mechanism for `;`/newline tails, compound
/// tails, and the empty/whitespace bodies of #3972 alike.
pub(in crate::executor) fn funsub_body_is_terminated(body: &str) -> bool {
    let mut chars = body.chars().chain(std::iter::once('}')).peekable();
    extract_funsub_body_tail(&mut chars).is_some()
}
