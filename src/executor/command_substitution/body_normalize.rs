use super::layout::layout_command_list;
use super::*;

// Whether the command-substitution body currently being parsed came from a
// backquote. GNU extracts `` `...` `` bodies verbatim (parse.y:3877
// parse_matched_pair — the backquote matcher) instead of re-serializing
// them through print_comsub (which only `$(`, `${` and `<(` bodies get,
// parse.y:4451 parse_comsub), so a backquote body's diagnostics number its
// RAW physical lines under the same (S - 1) base — probed as b1/b2:
// `` echo "`for f in 1 2; do\n nosuchcmd\ndone`" `` reports the raw
// nosuchcmd line, not the canonical one.
thread_local! {
    static COMSUB_BODY_RAW_TEXT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with backquote body semantics: command-substitution bodies
/// parsed inside keep their raw line numbering (no canonical layout).
pub(in crate::executor) fn with_comsub_raw_text<T>(f: impl FnOnce() -> T) -> T {
    let saved = COMSUB_BODY_RAW_TEXT.replace(true);
    let result = f();
    COMSUB_BODY_RAW_TEXT.set(saved);
    result
}

/// Canonical line layout for a parsed command-substitution body so every
/// diagnostic and `$LINENO` inside the body lands on GNU's line (rubash#136,
/// rubash#201 comsub-string half).
///
/// GNU does not execute the raw body text: at parse time `parse_comsub`
/// (parse.y:4451) fully yyparse()s the body and REPLACES it with the
/// canonical serialization of `print_comsub` (parse.y:4632 ->
/// print_cmd.c:164 make_command_string). At expansion time
/// `command_substitute` (subst.c:7143) hands that canonical text to
/// `parse_and_execute` (builtins/evalstring.c:315), which pushes the string
/// stream (evalstring.c:340 `push_stream(0)`, saving the enclosing command's
/// `line_number` stamped by execute_cmd.c:936 `SET_LINE_NUMBER(Simple->line)`)
/// and compensates `line_number--` (evalstring.c:345-346) so the string's
/// first line re-uses the enclosing command's line. The string reader then
/// counts one line per canonical newline (parse.y:2504 shell_getc line
/// fetch). Net attribution for anything inside the body:
///
///   reported line = (S - 1) + canonical_line
///
/// where S is the enclosing command's `Simple->line` — the line where its
/// FIRST WORD finished reading (parse.y:5851 `simplecmd_lineno =
/// line_number` at read_token_word end), i.e. the first word's end line for
/// multi-line assignment/quoted first words — and canonical_line is the
/// position in the print_cmd.c serialization:
///
/// - for/select (`print_for_command` print_cmd.c:618): `for v in w;` on the
///   head line, `do` on head+1, body from head+2, `done` at body_end+1;
///   arith-for (print_cmd.c:635) has the same shape.
/// - while/until (`print_until_or_while` print_cmd.c:812): `while test; do`
///   — `do` stays on the condition's last line, body at +1, `done` at
///   body_end+1.
/// - if (`print_if_command` print_cmd.c:836): `if test; then` — `then` on
///   the condition's last line, body at +1; every `elif` prints as a nested
///   `else\nif cond; then` (one elif puts the outer `fi` at body_end+2),
///   `else` at prev_body_end+1 with its body at +1, one `fi` line per
///   nesting level.
/// - case (`print_case_command` print_cmd.c:750 + print_case_clauses
///   print_cmd.c:760): the first clause's patterns share the `case w in `
///   line (comsub printing suppresses the leading newline, print_cmd.c:771),
///   action at patterns+1, `;;` at action_end+1, later clause patterns at
///   prev `;;`+1, `esac` at last terminator+1.
/// - function definitions (`print_function_def` print_cmd.c:1323): `name ()`
///   on line L, `{` on L+1, body from L+2, closing `}` at body_end+1; the
///   function-body environment line is the `{` line (execute_cmd.c:5351
///   `line_number = function_line_number = tc->line`). INSIDE the body
///   print_cmd.c sets inside_function_def (print_cmd.c:1362), and the
///   connector case then ends EVERY statement separator with `cprintf
///   ("\n")` (print_cmd.c:309): a `;`-joined statement gets its own line
///   and a newline separator leaves a blank line (probes f1/f2 — GNU
///   reports the second `;`-joined statement one line further and a
///   newline-separated one two lines further than outside a function).
///   This applies to every list nested in the body, including for/if/case
///   bodies, and `{ ... }` groups print their braces on separate lines
///   (print_cmd.c:702-712), while `( ... )` subshells keep the one-line
///   form (print_cmd.c:348 has no funcdef branch).
/// - `{ ...; }` groups (`print_group_command` print_cmd.c:693) and `( ... )`
///   subshells (print_cmd.c:348) print braces and body on ONE canonical line.
/// - statement separators: an explicit `;`/`&`/`&&`/`||`/`|` connector joins
///   the next command onto the same canonical line; a bare newline moves to
///   the next line (print_cmd.c:288-319 connector printing); runs of blank
///   lines collapse because blank lines are not in the parse tree. A
///   newline boundary is consumed by the first command starting on its raw
///   line; a `;`-joined follower on the same raw line stays put (probe g1:
///   `a <nl> b1; b2` reports b1 and b2 on the same line), and boundaries
///   pointing inside a construct's own span (its `do`/`done`, a redirect
///   target after a newline) never bump the next sibling (probe g3:
///   `done; follower` stays on the closer's line).
/// - here-documents (print_cmd.c:120 PRINT_DEFERRED_HEREDOCS,
///   print_cmd.c:1035-1043 print_heredoc_bodies): the body block prints
///   after the command as a leading `\n`, the B body lines and the
///   terminator on its own line, so the next statement lands at
///   terminator+1 (`;` join) or terminator+2 with a blank line (newline
///   join) — probes h1-h3: GNU reports cat+B+3 for a newline-separated
///   follower.
///
/// Verified against WSL GNU Bash 5.3.0 (2026-09-27,
/// target/deep201/probes/{p*,q*,v*,x*,y*,z*,e*,f*,g*,h*}.sh): for-body errors report
/// the canonical body line (p04: GNU 3; raw text numbering says 2), a
/// comsub opened on a later line of its word still numbers from the
/// ENCLOSING command's line (p11: GNU 3), `;`+newline list separators
/// collapse (v5 / issue #201 repro A: GNU 5), assignments take the
/// first-word END line as base (q4 A2/B3, q7 P5, q9 line 2), elif chains
/// follow the nested-else layout (e1 Q7, e2 Q9, e6 E8/Q11), case
/// clauses follow the first-pattern-on-case-line layout (e4 C2/Q4, e5
/// C2/Q7), function-definition bodies follow the per-statement-newline
/// layout (f1/f2/f3/f6: `;`-join +1, newline +2), and same-line joins
/// after a newline boundary keep the boundary's line (g1/g2/g5).
pub(in crate::executor) fn normalize_comsub_body_statement_lines(
    ast: &mut crate::parser::Ast,
    tokens: &[crate::lexer::Token],
) {
    // Backquote bodies keep GNU's raw line numbering (see
    // COMSUB_BODY_RAW_TEXT above); the seed-based raw numbering the callers
    // already applied is GNU's answer for them.
    if COMSUB_BODY_RAW_TEXT.get() {
        return;
    }
    let Some(first) = tokens.first() else {
        return;
    };
    let seed = first.position.max(1);
    let mut boundaries = canonical_newline_boundaries(tokens);
    let mut line = 1usize;
    // The body's first command is canonical line 1 regardless of any
    // leading blank lines in the raw text (blank lines have no node).
    layout_command_list(
        &mut ast.commands,
        seed,
        tokens,
        &mut boundaries,
        &mut line,
        false,
    );
}

/// rubash#1184 f6 follow-up: does an extracted backquote body end with
/// an ACTIVE backslash — a trailing backslash run of odd length, whose
/// last `\` would quote the character that follows it in the body's own
/// parse? The parity rule is exact for every body that reaches the
/// body parse: a trailing run inside a still-open quote is an
/// unclosed-construct verdict / parse-error path, never a body that
/// executes, and outside quotes a backslash quotes the next character
/// regardless of context (parse.y read_token_word).
///
/// The three backquote funnels append a `\n` terminator to the body
/// before parsing it (issue #515: the terminator stands in for EOF in
/// the body reader's line accounting). GNU never appends one:
/// command_substitute hands the extracted string to parse_and_execute
/// as-is (subst.c:7143, 7413), so a trailing `\` meets EOF there, and
/// read_token_word's backslash branch keeps it as literal word data —
/// only a peeked CHARACTER equal to '\n' makes the pair a line
/// continuation (parse.y:5368-5396, the '\n' arm at 5379-5384). An
/// appended terminator after an active trailing backslash therefore
/// manufactures a continuation GNU never parses and silently eats the
/// backslash (GNU tests/comsub2.sub's second printf line:
/// `${qpath//"`printf '%s' \\`"/}` must strip the backslashes, and
/// `` echo "[`echo a\\`]" `` must print `[a\]`). The funnels consult
/// this before appending: the terminator is added only when it will
/// act as a terminator, never when it would be quoted.
pub(in crate::executor) fn backtick_body_ends_with_active_backslash(source: &str) -> bool {
    source.chars().rev().take_while(|c| *c == '\\').count() % 2 == 1
}

/// Parse an inline-executed process-substitution body with GNU's line
/// attribution (rubash#1024).
///
/// GNU subst.c:6362 process_substitute forks; the child inherits the
/// parent's line_number and parse_and_execute (builtins/evalstring.c:315)
/// keeps it for a non-SEVAL_RESETLINE string (line_number--, then the
/// string reader counts up), so body diagnostics are numbered from the
/// enclosing command's line. `<(` bodies also go through the
/// parse_comsub/print_comsub canonical layout (parse.y:4451 + :4632 —
/// the body is reprinted with its own newlines): a bare newline advances
/// the canonical line, `;`-joined statements share one, blank runs
/// collapse, and leading newlines are skipped. That is exactly
/// normalize_comsub_body_statement_lines, seeded here from the enclosing
/// command's CURRENT_LINE the way the `$(...)` path seeds from its own
/// body_start_line.
pub(in crate::executor) fn parse_procsub_body(
    executor: &Executor,
    source: &str,
) -> crate::parser::Ast {
    let seed = executor
        .shell_state
        .env_vars
        .get("__RUBASH_CURRENT_LINE")
        .and_then(|line| line.parse::<usize>().ok())
        .filter(|line| *line > 0)
        .unwrap_or(1);
    let tokens = crate::lexer::tokenize_comsub_body(source, false, seed, false);
    let mut ast = crate::parser::parse(&tokens);
    normalize_comsub_body_statement_lines(&mut ast, &tokens);
    ast
}
