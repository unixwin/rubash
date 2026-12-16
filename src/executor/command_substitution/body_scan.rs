use super::super::*;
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

pub(super) fn command_has_parse_error(command: &CommandNode) -> bool {
    command_parse_error_node(command).is_some()
}

pub(super) fn command_parse_error_node(command: &CommandNode) -> Option<&CommandNode> {
    if command.has_assignment("__RUBASH_PARSE_ERROR__") {
        return Some(command);
    }
    command
        .and_or_list
        .as_ref()
        .and_then(|list| list.commands.iter().find_map(command_parse_error_node))
        .or_else(|| {
            command
                .pipeline_command
                .as_ref()
                .and_then(|pipeline| pipeline.stages.iter().find_map(command_parse_error_node))
        })
}

/// Every parse-error marker class, for the comsub body screen
/// (rubash#2751): GNU's read-time body parse fails the whole body
/// however the error is encoded, so the screen must see NEAR, COND
/// and both EOF shapes as well as the plain message marker.
pub(super) fn command_parse_error_node_any(command: &CommandNode) -> Option<&CommandNode> {
    if command.has_assignment("__RUBASH_PARSE_ERROR__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_NEAR__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_COND__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_EOF__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_EOF_COMPOUND__")
    {
        return Some(command);
    }
    command
        .and_or_list
        .as_ref()
        .and_then(|list| list.commands.iter().find_map(command_parse_error_node_any))
        .or_else(|| {
            command.pipeline_command.as_ref().and_then(|pipeline| {
                pipeline
                    .stages
                    .iter()
                    .find_map(command_parse_error_node_any)
            })
        })
}

impl Executor {
    /// The comsub body parse-error screen shared by every body
    /// execution route (rubash#2751): GNU parses the body at read
    /// time, so a body carrying a parse error — in ANY marker
    /// encoding — runs NOTHING and reports the error once, in the
    /// child shape. A route that executes such an AST instead lets
    /// the body's early commands run and leaves the enclosing
    /// command's escalation to print a second, wrong-shaped line.
    /// A lone NEAR `(' node is exempt — it is the rubash#1093
    /// extglob recovery candidate, whose verdict belongs to the
    /// execute arm's live-gate reparse. Returns true when an error
    /// was found (and reported + latched + status 2 set).
    pub(in crate::executor) fn report_comsub_body_error_if_any(
        &self,
        commands: &[CommandNode],
        body_text: Option<&str>,
    ) -> bool {
        let Some(command) = commands
            .iter()
            .find_map(command_parse_error_node_any)
            .filter(|command| !command_is_extglob_recovery_candidate(command))
        else {
            return false;
        };
        if self.comsub_body_parse_is_contained() {
            self.report_command_parse_error(command);
        } else {
            // GNU's read-time shape — suffixed / re-presented at the
            // body boundary, exactly one diagnostic; the escalation in
            // execute_command stands down because the error is already
            // reported. This screen only sees `$(`/backtick bodies —
            // their shell_eof_token is `)' (parse.y:4727).
            self.report_comsub_body_parse_error(command, body_text, false);
            self.last_command_substitution_error_reported.set(true);
            self.comsub_error_reported_out.set(true);
        }
        self.latch_command_substitution_parse_error();
        self.last_command_substitution_status.set(Some(2));
        true
    }

    /// rubash#2789: the READ-TIME counterpart of the execution screen
    /// above. GNU validates a substitution body when the enclosing
    /// command is read (parse.y:4451 parse_comsub hands the body to
    /// the grammar while the word is being lexed), so a body grammar
    /// failure kills the input unit before anything in it executes —
    /// a body the program would skip (`false && echo $(a |)`) fails
    /// exactly like an executed one. The grouped reader calls this on
    /// each freshly parsed non-interactive unit; on a hit the error
    /// is reported ONCE here, in the same read-time shape the
    /// execution screen produces, and the abort status is the
    /// driver's own (comsub_parse_error_abort_status: a `-c` string
    /// takes shell.c:1471-1472's 127 remap, a file takes 2) — the
    /// caller returns it without executing the unit, and the
    /// parse-error latch keeps the driver's own reporting stood down,
    /// so the execution screen never double-reports if the unit is
    /// reached anyway. Returns the abort status on a hit.
    /// rubash#3306: whether the freshly parsed unit already carries a
    /// hard command-substitution body error — the read-time verdict
    /// GNU's parse_comsub reaches at the `)` that closed the
    /// substitution (parse.y:4549-4555). The unclosed-input router and
    /// the interactive pending check consult this so a doomed body
    /// reports through the screen instead of the generic EOF route.
    pub fn comsub_body_error_pending(&self, commands: &[CommandNode]) -> bool {
        read_time_body_error(commands, 0).is_some()
    }

    pub fn screen_comsub_bodies_at_read(&mut self, commands: &[CommandNode]) -> Option<i32> {
        let (command, body_text, funsub) = read_time_body_error(commands, 0)?;
        self.report_comsub_body_parse_error(&command, Some(&body_text), funsub);
        self.last_command_substitution_error_reported.set(true);
        self.comsub_error_reported_out.set(true);
        self.latch_command_substitution_parse_error();
        self.last_command_substitution_status.set(Some(2));
        let status = self.comsub_parse_error_abort_status();
        self.exit_code = status;
        self.mark_parse_error();
        Some(status)
    }
}

/// rubash#2789: first substitution-body parse error in a freshly read
/// command list, as (marker node, failing body text, funsub). The walk
/// is recursive over everything a reader unit can contain: process
/// substitutions carry parsed bodies directly; substitutions inside
/// word-shaped text are re-extracted on demand (the AST stores no
/// substitution nodes); nested command bodies are walked in the
/// descent shape of script_driver's command_tree_walk_nested.
/// Backquote bodies are NOT screened — GNU parses those in the
/// substituted child at execution time, so a bad one kills only the
/// child (see command_substitution_node). Here-document bodies are
/// data and are never walked: they live in dedicated fields, not in
/// any text collected here.
/// The funsub flag is the node's `current_shell` (`${ cmds; }` /
/// `${| cmds; }`): GNU's parse_comsub sets shell_eof_token to `}' for
/// it (parse.y:4727 `closer = shell_eof_token = funsub ? '}' : ')'')
/// instead of the `)' a `$(` body reports.
/// `pub(crate)`: the eval string route screens freshly parsed units
/// with the same read-time verdict (rubash#4440).
pub(crate) fn read_time_body_error(
    commands: &[CommandNode],
    frame_offset: usize,
) -> Option<(CommandNode, String, bool)> {
    commands
        .iter()
        .find_map(|command| read_time_body_error_in_command(command, frame_offset))
}

fn read_time_body_error_in_command(
    command: &CommandNode,
    frame_offset: usize,
) -> Option<(CommandNode, String, bool)> {
    // A command's own line is recorded in the frame it was parsed in:
    // the reader unit's frame at the top level (frame_offset 0), a
    // substitution body's frame below it (body line 1 maps to unit
    // line frame_offset + 1). A substitution hanging off this command
    // opens on the command's absolute line, so its body's frame
    // offset in unit lines is the command's absolute line minus one.
    let command_offset = frame_offset + command.line.unwrap_or(1).saturating_sub(1);
    for procsub in &command.process_substitutions {
        if let Some(marker) = comsub_body_error_marker(&procsub.commands) {
            let mut marker = marker.clone();
            adjust_marker_line_frame(&mut marker, command_offset);
            return Some((marker, procsub.source.clone(), false));
        }
        if let Some(hit) = read_time_body_error(&procsub.commands, command_offset) {
            return Some(hit);
        }
    }
    // rubash#4322: walk each distinct substitution body once per
    // command. command_word_texts collects the raw and value
    // spellings of every word because either can expose a
    // substitution the other hides — but when both spellings expose
    // the SAME substitution (the quoted nesting shape: raw
    // `"$(...)"` next to its dequoted twin `$(...)`), the second
    // walk re-walks an identical parsed body, doubling the walk at
    // every nesting level (2^depth walks for a depth-nested quoted
    // comsub, so depth 20 never returned). The first spelling's
    // walk already decides the body — same source, same parse, same
    // marker verdict — and it runs first, so the first hit and its
    // line frame are unchanged.
    let mut walked_body_sources: Vec<String> = Vec::new();
    for text in command_word_texts(command) {
        for node in crate::parser::command_substitutions_in_word_live_public(text) {
            if node.backtick {
                continue;
            }
            if walked_body_sources
                .iter()
                .any(|source| source == &node.source)
            {
                continue;
            }
            walked_body_sources.push(node.source.clone());
            let node_offset = command_offset + substitution_line_offset(text, &node);
            if let Some(marker) = comsub_body_error_marker(&node.commands) {
                let mut marker = marker.clone();
                adjust_marker_line_frame(&mut marker, node_offset);
                return Some((marker, node.source.clone(), node.current_shell));
            }
            if let Some(hit) = read_time_body_error(&node.commands, node_offset) {
                return Some(hit);
            }
        }
    }
    let mut bodies: Vec<&[CommandNode]> = Vec::new();
    if let Some(pipeline) = &command.pipeline_command {
        bodies.push(&pipeline.stages);
    }
    if let Some(list) = &command.and_or_list {
        bodies.push(&list.commands);
    }
    if let Some(for_command) = &command.for_command {
        bodies.push(&for_command.body);
    }
    if let Some(select) = &command.select_command {
        bodies.push(&select.body);
    }
    if let Some(if_command) = &command.if_command {
        bodies.push(&if_command.condition);
        bodies.push(&if_command.then_body);
        for branch in &if_command.elif_branches {
            bodies.push(&branch.condition);
            bodies.push(&branch.body);
        }
        if let Some(else_body) = &if_command.else_body {
            bodies.push(else_body);
        }
    }
    if let Some(loop_command) = &command.loop_command {
        bodies.push(&loop_command.condition);
        bodies.push(&loop_command.body);
    }
    if let Some(subshell) = &command.subshell_command {
        bodies.push(&subshell.body);
    }
    if let Some(case_command) = &command.case_command {
        for clause in &case_command.clauses {
            bodies.push(&clause.body);
        }
    }
    if let Some(function) = &command.function_command {
        bodies.push(&function.body);
    }
    if let Some(brace_group) = &command.brace_group {
        bodies.push(&brace_group.body);
    }
    if let Some(coproc) = &command.coproc_command {
        if let Some(body) = &coproc.body {
            bodies.push(body);
        }
    }
    for body in bodies {
        if let Some(hit) = read_time_body_error(body, frame_offset) {
            return Some(hit);
        }
    }
    if let Some(time) = &command.time_command {
        if let Some(hit) = read_time_body_error_in_command(&time.command, frame_offset) {
            return Some(hit);
        }
    }
    if let Some(background) = &command.background_command {
        if let Some(hit) = read_time_body_error_in_command(&background.command, frame_offset) {
            return Some(hit);
        }
    }
    if let Some(inverted) = &command.inverted_command {
        if let Some(hit) = read_time_body_error_in_command(&inverted.command, frame_offset) {
            return Some(hit);
        }
    }
    None
}

/// Line offset of a substitution's body within its enclosing word:
/// the body's first line sits on the word line the substitution span
/// starts on, so the offset is the number of newlines in the word
/// text before the span (`node.text` is the full extracted span; the
/// body `source` is the fallback locator).
fn substitution_line_offset(text: &str, node: &crate::parser::CommandSubstitutionNode) -> usize {
    let span = if node.text.is_empty() {
        node.source.as_str()
    } else {
        node.text.as_str()
    };
    match text.find(span) {
        Some(pos) => text[..pos].chars().filter(|ch| *ch == '\n').count(),
        None => 0,
    }
}

/// Translate a cloned substitution-body parse-error marker from the
/// body's own line frame into the reader unit's frame (rubash#2789):
/// a body is parsed standalone at intake, so its markers record
/// body-relative lines — a bad body on unit line 2 parks line 1 — but
/// the report names unit lines, exactly as GNU's read-time report
/// and the execution screen's re-parse do (a skipped bad body on a
/// later unit line must report that line, rubash#2783). `offset` is
/// the unit line of the body's first line minus one. Applied to the
/// marker node's own line (the plain / EOF report arms read it) and
/// to the line fields of the NEAR and COND spec encodings; the
/// stored parse source text is already in the unit frame, so the
/// echoed offending line follows the same translation. The parked
/// original is untouched — the execution screen consumes it in its
/// own frame.
fn adjust_marker_line_frame(marker: &mut CommandNode, offset: usize) {
    if offset == 0 {
        return;
    }
    if let Some(line) = marker.line {
        marker.line = Some(line + offset);
    }
    let sep = crate::executor::markers::PARSE_ERROR_FIELD_SEP;
    for (name, value) in marker.assignments.iter_mut() {
        // NEAR spec: `{token}{SEP}{line}` — the line is field 1.
        // COND spec: `{shape}{SEP}{near}{SEP}{line}` followed by
        // `{line}\u{1}{message}` fields — the line is field 2 and
        // each message field carries its own line prefix.
        let field = match name.as_str() {
            "__RUBASH_PARSE_ERROR_NEAR__" => 1,
            "__RUBASH_PARSE_ERROR_COND__" => 2,
            _ => continue,
        };
        let mut fields: Vec<String> = value.split(sep).map(str::to_string).collect();
        let mut changed = false;
        if let Some(slot) = fields.get_mut(field) {
            if let Ok(n) = slot.parse::<usize>() {
                *slot = (n + offset).to_string();
                changed = true;
            }
        }
        if field == 2 {
            for extra in fields.iter_mut().skip(3) {
                if let Some((line, message)) = extra.split_once('\u{1}') {
                    if let Ok(n) = line.parse::<usize>() {
                        *extra = format!("{}{}{}", n + offset, '\u{1}', message);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            *value = fields.join(&sep.to_string());
        }
    }
}

/// First parse-error marker in a substitution body for the read-time
/// screen. Unlike the execution screen's first-marker filter (which
/// stands down entirely when the first marker found is an extglob
/// recovery candidate), the read-time search SKIPS a candidate at
/// every level and keeps looking: at read time there is no live gate
/// reparse yet, and a real grammar error later in the same body must
/// not be masked by an earlier candidate (rubash#2789).
fn comsub_body_error_marker(commands: &[CommandNode]) -> Option<&CommandNode> {
    commands
        .iter()
        .find_map(command_parse_error_marker_non_candidate)
}

fn command_parse_error_marker_non_candidate(command: &CommandNode) -> Option<&CommandNode> {
    let carries_marker = command.has_assignment("__RUBASH_PARSE_ERROR__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_NEAR__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_COND__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_EOF__")
        || command.has_assignment("__RUBASH_PARSE_ERROR_EOF_COMPOUND__");
    if carries_marker && !command_is_extglob_recovery_candidate(command) {
        return Some(command);
    }
    command
        .and_or_list
        .as_ref()
        .and_then(|list| {
            list.commands
                .iter()
                .find_map(command_parse_error_marker_non_candidate)
        })
        .or_else(|| {
            command.pipeline_command.as_ref().and_then(|pipeline| {
                pipeline
                    .stages
                    .iter()
                    .find_map(command_parse_error_marker_non_candidate)
            })
        })
}

/// Every word-shaped text a command carries, for on-demand
/// substitution extraction. Raw spellings (which keep their quotes)
/// and expanded values are both collected, deduplicated: extraction
/// is text-level, and either form can be the one that exposes a
/// substitution the other hides. Here-documents are deliberately
/// absent: a here-document redirect is skipped as a whole, so
/// neither its body (data, never screened) nor its target word
/// is collected.
fn command_word_texts(command: &CommandNode) -> Vec<&str> {
    fn push<'a>(texts: &mut Vec<&'a str>, text: &'a str) {
        if !text.is_empty() && !texts.contains(&text) {
            texts.push(text);
        }
    }
    let mut texts: Vec<&str> = Vec::new();
    for (index, word) in command.words.iter().enumerate() {
        if let Some(metadata) = command.word_metadata.get(index) {
            push(&mut texts, metadata.raw.as_str());
        }
        push(&mut texts, word.as_str());
    }
    for (index, (_, value)) in command.assignments.iter().enumerate() {
        push(&mut texts, value.as_str());
        if let Some(raw) = command.assignment_raws.get(index) {
            push(&mut texts, raw.as_str());
        }
    }
    for compound in &command.compound_assignments {
        push(&mut texts, compound.value.as_str());
        for element in &compound.elements {
            push(&mut texts, element.value.as_str());
            if let Some(subscript) = &element.subscript {
                push(&mut texts, subscript.as_str());
            }
        }
    }
    for element in &command.array_element_assignments {
        push(&mut texts, element.value.as_str());
        push(&mut texts, element.raw_value.as_str());
        push(&mut texts, element.subscript.as_str());
    }
    for redirect in &command.redirects {
        if redirect.kind != crate::parser::RedirectKind::HereDoc {
            push(&mut texts, redirect.target.as_str());
            push(&mut texts, redirect.target_metadata.raw.as_str());
        }
    }
    for redirect in [
        command.redirect_in.as_deref(),
        command.redirect_out.as_deref(),
        command.append.as_deref(),
        command.redirect_err.as_deref(),
        command.redirect_err_append.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        if redirect.kind != crate::parser::RedirectKind::HereDoc {
            push(&mut texts, redirect.target.as_str());
            push(&mut texts, redirect.target_metadata.raw.as_str());
        }
    }
    if let Some(here_string) = &command.here_string {
        push(&mut texts, here_string.as_str());
    }
    if let Some(conditional) = &command.conditional_command {
        for arg in &conditional.args {
            push(&mut texts, arg.as_str());
        }
    }
    if let Some(arithmetic) = &command.arithmetic_command {
        push(&mut texts, arithmetic.expression.as_str());
    }
    if let Some(for_command) = &command.for_command {
        for word in &for_command.words {
            push(&mut texts, word.as_str());
        }
    }
    if let Some(select) = &command.select_command {
        for word in &select.words {
            push(&mut texts, word.as_str());
        }
    }
    if let Some(case_command) = &command.case_command {
        push(&mut texts, case_command.word.as_str());
        for clause in &case_command.clauses {
            for pattern in &clause.patterns {
                push(&mut texts, pattern.as_str());
            }
        }
    }
    if let Some(coproc) = &command.coproc_command {
        for word in &coproc.words {
            push(&mut texts, word.as_str());
        }
    }
    if let Some(time) = &command.time_command {
        for word in &time.prefix_words {
            push(&mut texts, word.as_str());
        }
    }
    texts
}

/// The rubash#1093 candidate: a NEAR node blaming `(' may be a
/// closed-extglob-gate artifact that the execute arm reparses away
/// when an earlier line opened the gate at runtime — the comsub body
/// screen leaves those to execution, exactly as before.
fn command_is_extglob_recovery_candidate(command: &CommandNode) -> bool {
    command
        .get_assignment("__RUBASH_PARSE_ERROR_NEAR__")
        .is_some_and(|spec| {
            spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP)
                .next()
                == Some("(")
        })
}

/// rubash#117 whitelist admission for the word-level command-substitution
/// shortcuts. GNU subst.c:7143 command_substitute sends every body through
/// parse_and_execute; a shortcut is only equivalent when the body is
/// provably a single simple command of literal words — no quoting
/// (`'` `"` `\` `` ` ``), no expansion (`$` `~` glob `[` `*` `?`), no
/// operators or redirections (`;` `|` `&` `<` `>` `(` `)` `{` `}`), no
/// comment/negation introducers (`#` `!`), and no control or non-ASCII
/// bytes (which can carry in-band markers). Anything else must reach the
/// real parser/executor.
pub(super) fn command_substitution_body_is_trivial(source: &str) -> bool {
    let source = source.trim();
    !source.is_empty()
        && source.bytes().all(|byte| {
            matches!(byte,
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9'
                | b' ' | b'\t'
                | b'_' | b'-' | b'+' | b'=' | b'.' | b',' | b'/' | b':' | b'@'
                | b'%' | b'^')
        })
}

/// First word of a command-substitution body for the function-first
/// disqualification above: the leading whitespace-delimited token with one
/// layer of matching quotes stripped (`"host"` and `'host'` still name the
/// function `host`). Only the exact name is looked up, so a token that is
/// not a plain name can never false-positive into the decline.
pub(super) fn comsub_first_word(source: &str) -> Option<&str> {
    let first = source.split_whitespace().next()?;
    let first = first
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
        .or_else(|| {
            first
                .strip_prefix('"')
                .and_then(|rest| rest.strip_suffix('"'))
        })
        .unwrap_or(first);
    (!first.is_empty()).then_some(first)
}

pub(super) fn strip_command_substitution_comments(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    let mut single = false;
    let mut double = false;
    let mut comment = false;
    let mut boundary = true;
    let mut escaped = false;

    for ch in source.chars() {
        if comment {
            if ch == '\n' {
                comment = false;
                boundary = true;
                output.push(ch);
            }
            continue;
        }
        if escaped {
            escaped = false;
            boundary = false;
            output.push(ch);
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            output.push(ch);
            continue;
        }
        if !double && ch == '\'' {
            single = !single;
            boundary = false;
            output.push(ch);
            continue;
        }
        if !single && ch == '"' {
            double = !double;
            boundary = false;
            output.push(ch);
            continue;
        }
        if !single && !double && ch == '#' && boundary {
            comment = true;
            continue;
        }
        // GNU read_token: `#` starts a comment only at a token boundary —
        // after whitespace or a separator, not mid-word (`$#`, `a#b`).
        boundary = ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        output.push(ch);
    }

    output
}

pub(super) fn restore_old_style_backtick_markers(value: &str) -> String {
    value
        .replace(DATA_DOLLAR, "$")
        .replace(crate::executor::markers::DATA_BACKTICK, "`")
        .replace(
            [
                crate::executor::markers::PROTECTED_BACKSLASH,
                crate::executor::markers::DATA_BACKSLASH,
            ],
            "\\",
        )
}

/// GNU cat's quotef rendering of an operand in its open/read diagnostics
/// (rubash#2027; coreutils gnulib quotearg shell-escape style, measured
/// against coreutils 9.4: `/tmp`, `./missing`, `a+b`, `a,b`, `a@b`, `a%b`,
/// `a~b`, `a#b`, `a{b` print bare, while `a:b`, `a=b`, `a^b`, `a[b`, `a b`,
/// `a"b`, `x*y`, `<(echo hi)` print single-quoted). An operand is printed
/// verbatim only when every character is in that shell-safe set; anything
/// else wraps the WHOLE operand in `'...'`, with an embedded `'` broken as
/// `'` + `\'` + `'` the way shell single-quote escaping does.
pub(in crate::executor) fn gnu_cat_quoted_operand(path: &str) -> String {
    let safe = |ch: char| {
        ch.is_alphanumeric()
            || matches!(
                ch,
                '_' | '.' | '/' | '-' | '+' | ',' | '@' | '%' | '~' | '#' | '{' | '}'
            )
    };
    if path.chars().all(safe) {
        return path.to_string();
    }
    let mut quoted = String::with_capacity(path.len() + 2);
    quoted.push('\'');
    for ch in path.chars() {
        if ch == '\'' {
            // `'` cannot appear inside a single-quoted shell string; the
            // escape spelling quotearg emits is `'\''`.
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

pub(super) fn command_substitution_result_status(
    result: Result<(), ExecuteError>,
    exit_code: i32,
) -> i32 {
    match result {
        Ok(()) => exit_code,
        Err(ExecuteError::Return(status)) => status,
        Err(ExecuteError::ExitCode(status)) | Err(ExecuteError::ExpansionFailure(status)) => status,
        Err(_) => 1,
    }
}

/// Physical-path resolution for the `$(cd X && pwd)` fast path: canonicalize
/// plus a directory test. On Windows the two facts come off ONE handle open
/// (crate::fd::canonical_physical_dir, rubash#375); `fs::canonicalize` +
/// `Path::is_dir` pay two `CreateFileW` round trips per call (~120µs measured
/// on NTFS under a DEBUG-trap loop — 95% of the whole fast path). POSIX
/// canonicalize is a cheap getcwd walk there, so the std pair stays.
#[cfg(windows)]
pub(super) fn canonical_physical_dir(
    target: &std::path::Path,
) -> Option<(std::path::PathBuf, bool)> {
    crate::fd::windows_impl::canonical_physical_dir(target)
}

#[cfg(unix)]
pub(super) fn canonical_physical_dir(
    target: &std::path::Path,
) -> Option<(std::path::PathBuf, bool)> {
    let path = fs::canonicalize(target).ok()?;
    let is_dir = path.is_dir();
    Some((path, is_dir))
}

/// The `$(cd X && pwd)` / `$(cd X; pwd[-P])` fast-path SHAPE gate (one source
/// of truth shared by the real expansion
/// (`Executor::command_substitution_cd_pwd_output_impl`) and the admission
/// probe (embedded_mutations.rs `command_substitution_uses_specialized_path`).
///
/// rubash#375 second cut: the admission probe used to run the FULL helper
/// (`command_substitution_cd_pwd_output_quiet_probe`) — expand_word on the
/// target, `shell_path_to_windows`, the single-handle
/// `canonical_physical_dir` round trip (CreateFileW +
/// GetFileInformationByHandle + GetFinalPathNameByHandleW) — and threw the
/// result away; the real expansion then paid the whole round trip a second
/// time. Admission never needed any of that: the helper returns `Some` for
/// EVERY body passing this shape gate (the missing-target and not-a-directory
/// arms both return `Some(String::new())` with status 1), so "would the
/// helper claim this body" is decidable from the word shape alone. The probe
/// also used to expand the cd target and mutate
/// `last_command_substitution_status` before the real pass — side effects GNU
/// does not have (subst.c expands the cd target exactly once, at cd
/// execution); shape-only admission removes the duplicate expansion and the
/// premature status write as well.
pub(in crate::executor) fn command_substitution_cd_pwd_shape(source: &str) -> Option<(&str, &str)> {
    let (left, right) =
        split_unquoted_and_and(source).or_else(|| split_unquoted_semicolon(source))?;
    let right_words = split_shell_words(right.trim());
    if !matches!(right_words.as_slice(), [cmd] if cmd == "pwd")
        && !matches!(right_words.as_slice(), [cmd, option] if cmd == "pwd" && option == "-P")
    {
        return None;
    }
    let left_words = split_shell_words(left.trim());
    if left_words.first().map(String::as_str) != Some("cd") || left_words.len() > 2 {
        return None;
    }
    Some((left, right))
}

/// rubash#2211: could GNU's CDPATH search (builtins/cd.def step 5) send
/// this operand somewhere other than the as-spelled session-cwd
/// resolution the `$(cd X && pwd)` shortcut computes? Mirrors the
/// builtin's resolve_cdpath admission gates (builtins/cd.rs): absolute
/// spellings and dot-led operands are never searched, and only a CDPATH
/// carrying at least one nonempty unit can redirect the move — an
/// empty unit is the as-spelled name itself, tried in the session cwd
/// with no announcement (resolve_cdpath's PrintPath::Never arm).
pub(super) fn cdpath_search_could_apply(
    operand: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> bool {
    if operand.starts_with('/') {
        return false;
    }
    let path = std::path::Path::new(operand);
    if path.is_absolute()
        || matches!(
            path.components().next(),
            Some(std::path::Component::CurDir | std::path::Component::ParentDir)
        )
    {
        return false;
    }
    match env_vars.get("CDPATH") {
        Some(cdpath) => cdpath.split(':').any(|unit| !unit.is_empty()),
        None => false,
    }
}
