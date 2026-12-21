use super::dparen_and_spans::*;

/// Shape of an unclosed `$( ...` command substitution at end of the eval
/// string (rubash#318). GNU parses the eval string as fresh parser input
/// (evalstring.c:357 with_input_from_string) continuing the caller's line
/// counter (evalstring.c:345-346 `line_number--`, no SEVAL_RESETLINE for
/// eval), so an EOF-class failure inside a comsub reports under
/// `<script>: eval: line N:` with two distinct shapes:
///
/// * `BareParen` — a subshell `(` that follows body text is immediately
///   followed by a newline or end of input. The comsub-body yyparse
///   (parse.y:4549) sees the offending newline token and
///   report_syntax_error prints `syntax error near unexpected token
///   \`newline' while looking for matching \`)'` (parse.y:6858-6859,
///   shell_eof_token == ')' from parse.y:4519) plus the offending source
///   line (parse.y:6865 print_offending_line), at the `(' line.
///   Non-interactive shells then exit 1 via parse.y:4588-4596
///   (r != 0 -> last_command_exit_value = EXECUTION_FAILURE,
///   jump_to_top_level(FORCE_EOF)). A `(` directly after the `$(` opener
///   (`$( (`) instead ends as a matched-pair EOF (parse.y:4576-4587) —
///   verified probe m8 — and falls to the plain shape.
/// * `NeverClosed` — everything else: `$(` at end of input (empty or
///   whitespace-only body) or a body that consumed input but never saw its
///   `)`. matched_pair_error propagates (parse.y:4586) and the plain
///   `unexpected EOF while looking for matching \`)'` wording reports at
///   one past the last input line of the string (caller + newlines + 1;
///   pinned vs WSL GNU 5.3.0 probes m3/m7/m9/m5/m8/m10), with eval's
///   status 2 and the script continuing.
///
/// The eval-string unclosed-paren classification, GNU Bash 5.3 taxonomy.
/// Every variant's message wording, report line, and abort class was
/// byte-verified against WSL GNU Bash 5.3.0 (probes p1-p28,
/// 2026-09-28 snaprec lane). The second tuple member returned by
/// [`unclosed_comsub_eof_shape`] is the string-relative line at which the
/// parse stopped — complete commands on earlier lines already ran
/// (evalstring.c:359-451 parses and executes command by command).
pub enum UnclosedComsubShape {
    /// `$( ...body... (` — a yacc token error inside a comsub body (the `(`
    /// follows body text; the grammar shifts it as a possible function
    /// definition and then chokes on the NEXT token). Message:
    /// "syntax error near unexpected token `<tok>' while looking for
    /// matching `)'" plus the offending source line, both at the `('s line
    /// (parse.y:6858-6865 with shell_eof_token == ')' from parse.y:4519).
    /// Abort: the comsub's own yyparse fails (r != 0) and parse.y:4588-4596
    /// jumps FORCE_EOF — exit 1, nothing after the eval runs, with NO
    /// `command'-builtin gate (verified: `command eval '$(echo ('` also
    /// dies, rc 1).
    ComsubBodyTokenError { line: usize, token: String },
    /// Unclosed command substitution at EOF — `$( `, `$(`, or `$( (` (a `(`
    /// directly after the opener opens a legal nested subshell, GNU probe
    /// m8). Message: "unexpected EOF while looking for matching `)'" at ONE
    /// PAST the last input line (parse.y:6891). Abort: the EOF_Reached arm
    /// of parse_comsub (parse.y:4576-4587) does NOT jump — the error is
    /// contained to the eval string; only the posix ERREXIT gate
    /// (evalstring.c:588-595) can exit, and `command eval` suppresses even
    /// that (executing_command_builtin, execute_cmd.c:4735).
    ComsubEof { line: usize },
    /// Unclosed arithmetic expansion `$(( ...` at EOF with grouping
    /// parens still open inside it (`$(( (echo`). GNU never reads the
    /// digraph as comsub+subshell: parse_comsub peeks the second `(`
    /// and hands the whole construct to the arithmetic matched-pair
    /// scan (parse.y:4463-4470, POSIX interp 217 — arithmetic has
    /// precedence), inside which every further `(` is a grouping
    /// count, and that scan's EOF reports its start_lineno — the
    /// arithmetic open line (parse.y:3908-3915). Message: "unexpected
    /// EOF while looking for matching `)'" at the open line. Abort:
    /// the same eval-string containment as ComsubEof.
    ArithEof { line: usize },
    /// Plain subshell `(` in command position at the eval-string main level
    /// (`( `, `( hi`, `echo a\n( hi`). Message: "syntax error: unexpected
    /// end of file from `(' command on line N" — the bash-5.3 compoundcmd
    /// report (y.tab.c:9258-9260; yyerror's EOF branch fires this shape
    /// because a plain `(` leaves shell_eof_token == 0 and pushes a
    /// compoundcmd_lineno record). Reported at ONE PAST the last input line
    /// with N = the `('s line. Abort: same contained/ERREXIT gate as
    /// ComsubEof (errors8.sub: `command eval '( '` must keep running the
    /// script — GNU prints ok 1..ok 8).
    PlainSubshellEof { line: usize, open_line: usize },
    /// `(` in an invalid position at the eval-string main level (after a
    /// complete word: `echo (`, `echo ((`, `echo (hi`). Message: "syntax
    /// error near unexpected token `<tok>'" plus the offending line, at the
    /// `('s line — yyerror branch 1 (y.tab.c:9208-9215) WITHOUT the
    /// "while looking for matching" suffix, because shell_eof_token is 0
    /// outside a comsub. The named token is the one AFTER the `(` (the
    /// function-definition shift consumes the paren first). Abort: the
    /// failing yyparse is the MAIN one, so parse_and_execute's else arm
    /// (evalstring.c:584-600) applies the posix ERREXIT gate — no
    /// unconditional exit.
    MainLevelTokenError { line: usize, token: String },
    /// A non-WORD token at a compound-assignment list's own level:
    /// parse_compound_assignment reads each element with read_token
    /// (parse.y:7141-7159) and hands anything that is not a WORD or
    /// ASSIGNMENT_WORD to yyerror, which names the token itself
    /// (error_token_from_token, parse.y:6783-6830). The class is every
    /// token read_token can return there: a BARE `(` that no
    /// word-internal construct consumes (`x=((`), a separator or pipe
    /// (`;`, `;;`, `;&`, `;;&`, `&`, `&&`, `|`, `||`, `|&`), or a
    /// redirect operator (`>`, `>>`, `>|`, `>&`, `<`, `<>`, `<&`, or
    /// the IO_NUMBER digit run of an fd redirect like `2>`).
    /// Word-internal openers — `$(`, `$((`, `<(`, `>(`, a `${` body's
    /// parens, and a pattern operator's group under the live extglob
    /// gate — are consumed by read_token_word itself (parse.y:5466,
    /// PST_COMPASSIGN) and never become tokens.
    /// `in_comsub` records whether the list sits inside a command or
    /// process substitution: the nested parse set shell_eof_token to
    /// `)' (parse.y:4727, restored at parse.y:4759), so
    /// report_syntax_error (parse.y:6858-6859) appends
    /// ` while looking for matching `)''.
    /// Abort: parse.y:7173-7179 — posix non-interactive shells jump
    /// FORCE_EOF with status 1 (no `command' gate; GNU `command eval
    /// 'x=('` posix dies rc 1), otherwise the DISCARD arm contains it and
    /// eval returns 1.
    CompassignTokenError {
        line: usize,
        token: String,
        in_comsub: bool,
    },
}

/// Whether a compound-assignment list whose frame is the stack top is
/// enclosed by a substitution whose nested parse set shell_eof_token
/// to `)' — a command substitution, or a process substitution (both
/// are parsed by the matched-pair machinery: parse.y:4727 sets
/// shell_eof_token = ')' and parse.y:4759 restores it), so
/// report_syntax_error (parse.y:6858-6859) appends the
/// ` while looking for matching `)'' suffix to a token error inside
/// the list. A plain subshell frame does NOT set it (the subshell is
/// parsed by the same yyparse), so only Comsub frames and
/// procsub-shaped Plain frames (opener immediately after an unescaped
/// `<`/`>`) count.
pub(super) fn compassign_matching_suffix(
    chars: &[char],
    stack: &[(usize, usize, OpenerKind)],
) -> bool {
    stack[..stack.len().saturating_sub(1)]
        .iter()
        .any(|&(idx, _, kind)| {
            kind == OpenerKind::Comsub
                || (kind == OpenerKind::Plain
                    && idx > 0
                    && matches!(chars.get(idx - 1), Some('<' | '>')))
        })
}

/// The IO_NUMBER token read_token returns for a redirect whose fd is
/// written explicitly: a digit run immediately before the `<`/`>` that
/// starts at a token boundary (the number is the redirect token
/// itself, and error_token_from_token names the digits — `v=(a 2>x`
/// reports `2', while `v=(a x2>x` reports `>' because there the run
/// is the tail of a word). Returns the digit run as the token text.
pub(super) fn io_number_token(chars: &[char], redirect_index: usize) -> Option<String> {
    let mut start = redirect_index;
    while start > 0 && chars[start - 1].is_ascii_digit() {
        start -= 1;
    }
    if start == redirect_index {
        return None;
    }
    let boundary = start == 0
        || chars[start - 1].is_whitespace()
        || matches!(chars[start - 1], '(' | ';' | '&' | '|');
    if !boundary {
        return None;
    }
    Some(chars[start..redirect_index].iter().collect())
}

/// Classify the unclosed-paren shape of an eval string the way GNU's parser
/// does, or return None to defer to the generic close-char scan (the `x=(`
/// compound-assignment EOF family and the `(( `/`$(( ` arithmetic roots keep
/// their own report lines there).
///
/// GNU structure being ported (all line references are the vendored
/// bash.git @b4608166 tree):
/// - a `(` immediately after `$` opens a command substitution; after `=` a
///   compound assignment; anything else is a plain subshell paren;
/// - inside a comsub, the body's own yyparse owns the diagnostic: a token
///   error exits 1 through FORCE_EOF (parse.y:4588-4596), an EOF returns
///   matched_pair_error without jumping (parse.y:4576-4587);
/// - at the eval-string main level the main yyparse fails into
///   evalstring.c:584-600, whose only exit is the posix ERREXIT gate —
///   never a reader abort (push_stream/pop_stream clear EOF_Reached per
///   stream, parse.y:1908/1915, so an eval-string parse error cannot stop
///   the outer script by itself).
///   rubash#3405: a redirect operator inside an unclosed comsub body
///   whose target word never arrives — the next meaningful character is
///   the newline ending the operator's line or the end of the input.
///   GNU's nested yyparse inside parse_comsub (parse.y:4549-4555) reads
///   the body as a token stream, so the redirection production
///   (parse.y:532) fails on that newline token BEFORE the matched-pair
///   EOF is ever reached: report_syntax_error names `newline' with the
///
/// "while looking for matching `)'" suffix (parse.y:6858-6859). The
///   scan re-walks the innermost unclosed comsub's body region with the
///   same quote/comment/paren discipline as the shape scan and returns
///   (char index, line) of the FIRST such operator at the body's own
///   nesting depth. Heredoc operators are excluded (their next word is
///   the delimiter by construction; an unterminated heredoc is the
///   warning family), as are operators inside nested frames (an arith
///   command's `>' is a comparison, and a nested frame's own streaming
///   errors belong to that frame's parse).
pub(super) fn comsub_body_dangling_redirect(
    chars: &[char],
    stack: &[(usize, usize, OpenerKind)],
) -> Option<(usize, usize)> {
    let &(open_idx, open_line, _) = stack
        .iter()
        .rev()
        .find(|&&(_, _, kind)| kind == OpenerKind::Comsub)?;
    // A `$((` digraph frame is the arithmetic matched-pair scan, not a
    // streamed comsub body (parse.y:4463-4470): no token error class.
    if chars.get(open_idx + 1) == Some(&'(') {
        return None;
    }
    let mut index = open_idx + 1;
    let mut line = open_line;
    let mut depth = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut token_boundary = true;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            if ch == '\n' {
                line += 1;
            }
            token_boundary = false;
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            } else if ch == '\n' {
                line += 1;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            } else if ch == '\n' {
                line += 1;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' => single = true,
            '"' => double = true,
            '\n' => line += 1,
            '#' if token_boundary => {
                while index + 1 < chars.len() && chars[index + 1] != '\n' {
                    index += 1;
                }
                index += 1;
                token_boundary = false;
                continue;
            }
            '(' => depth += 1,
            ')' => {
                if depth == 0 {
                    // The comsub's own close: the body ended cleanly
                    // before this point, so no dangling operator in it
                    // can be the unclosed tail's error.
                    return None;
                }
                depth -= 1;
            }
            '<' | '>' if depth == 0 => {
                // Heredoc operators (`<<`, `<<<`) take their delimiter
                // as the next word by construction — not this class.
                if ch == '<' && chars.get(index + 1) == Some(&'<') {
                    index += 2;
                    token_boundary = false;
                    continue;
                }
                let mut end = index + 1;
                // Operator extent: `>>`, `>&`, `>|`, `<&`, `<>`.
                match ch {
                    '>' if chars.get(end) == Some(&'>') => end += 1,
                    _ => {}
                }
                if matches!(chars.get(end), Some('&') | Some('|'))
                    || (ch == '<' && chars.get(end) == Some(&'>'))
                {
                    end += 1;
                }
                // Skip blanks and backslash-newline continuations: the
                // target word may legitimately live on the next line
                // after a continuation. A bare newline (or the end of
                // the input) where the target should be is the error.
                let mut probe = end;
                let mut probe_line = line;
                loop {
                    match chars.get(probe) {
                        Some(' ') | Some('\t') | Some('\r') => probe += 1,
                        Some('\\') if chars.get(probe + 1) == Some(&'\n') => {
                            probe += 2;
                            probe_line += 1;
                        }
                        _ => break,
                    }
                }
                if probe >= chars.len() || chars[probe] == '\n' {
                    return Some((index, probe_line));
                }
                index = end;
                token_boundary = false;
                continue;
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        index += 1;
    }
    None
}

mod eof_shape;
pub use eof_shape::unclosed_comsub_eof_shape;

/// Locate the innermost unclosed `${<funsub_char>...` body in `input`
/// (GNU `parse_comsub`, `parse.y:4472-4490`: `FUNSUB_CHAR` is blank,
/// newline, or `|`). Returns `(body_start_byte, body_start_line)`
/// where `body_start_byte` is right after `${<char>` (or right at `\n`
/// for `${\n...` so line numbers match `parse.y:4482-4483`).
pub fn unclosed_funsub_body_start(input: &str) -> Option<(usize, usize)> {
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut token_boundary = true;
    let mut last_unclosed: Option<(usize, usize)> = None;

    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            token_boundary = false;
            if ch == '\n' {
                line += 1;
            }
            i += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            } else if ch == '\n' {
                line += 1;
            }
            i += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            } else if ch == '\n' {
                line += 1;
            } else if ch == '`' {
                i += 1;
                while i < chars.len() {
                    match chars[i] {
                        '\\' => {
                            i += 1;
                            if chars.get(i) == Some(&'\n') {
                                line += 1;
                            }
                        }
                        '`' => break,
                        '\n' => line += 1,
                        _ => {}
                    }
                    i += 1;
                }
            } else if ch == '$'
                && chars.get(i + 1) == Some(&'{')
                && matches!(chars.get(i + 2), Some(' ' | '\t' | '\n' | '|'))
            {
                if let Some(end) = crate::lexer::alias_stream::skip_funsub_body(&chars, i + 1) {
                    line += chars[i..end].iter().filter(|&&c| c == '\n').count();
                    i = end;
                    continue;
                }
                let body_char_idx = if chars.get(i + 2) == Some(&'\n') {
                    i + 2
                } else {
                    i + 3
                };
                last_unclosed = Some((body_char_idx, line));
                double = false;
                token_boundary = true;
                i = body_char_idx;
                continue;
            }
            i += 1;
            continue;
        }

        match ch {
            '\\' => {
                escaped = true;
                token_boundary = false;
            }
            '\'' => {
                single = true;
                token_boundary = false;
            }
            '"' => {
                double = true;
                token_boundary = false;
            }
            '\n' => {
                line += 1;
                token_boundary = true;
            }
            '#' if token_boundary => {
                while i + 1 < chars.len() && chars[i + 1] != '\n' {
                    i += 1;
                }
            }
            '`' => {
                i += 1;
                while i < chars.len() {
                    match chars[i] {
                        '\\' => {
                            i += 1;
                            if chars.get(i) == Some(&'\n') {
                                line += 1;
                            }
                        }
                        '`' => break,
                        '\n' => line += 1,
                        _ => {}
                    }
                    i += 1;
                }
                token_boundary = false;
            }
            '$' if chars.get(i + 1) == Some(&'{')
                && matches!(chars.get(i + 2), Some(' ' | '\t' | '\n' | '|')) =>
            {
                if let Some(end) = crate::lexer::alias_stream::skip_funsub_body(&chars, i + 1) {
                    line += chars[i..end].iter().filter(|&&c| c == '\n').count();
                    i = end;
                    token_boundary = false;
                    continue;
                }
                let body_char_idx = if chars.get(i + 2) == Some(&'\n') {
                    i + 2
                } else {
                    i + 3
                };
                last_unclosed = Some((body_char_idx, line));
                token_boundary = true;
                i = body_char_idx;
                continue;
            }
            ' ' | '\t' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => {
                token_boundary = true;
            }
            _ => {
                token_boundary = false;
            }
        }
        i += 1;
    }

    last_unclosed.map(|(body_char_idx, body_line)| {
        let byte = input
            .char_indices()
            .nth(body_char_idx)
            .map(|(b, _)| b)
            .unwrap_or(input.len());
        (byte, body_line)
    })
}
