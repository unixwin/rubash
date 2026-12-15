use super::command_registry::{comsub_word_slot, ComsubWordSlot};
use super::*;
use crate::executor::markers::DATA_DOLLAR;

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

/// Raw source lines that a genuine newline-run statement boundary crosses
/// INTO (the raw line of the first token after the run). Mirrors the
/// connector printing of print_cmd.c:294-319: a run of physical line breaks
/// only becomes a canonical newline when the statement did not already end
/// with an explicit connector (`;` `&` `&&` `||` `|`) — `a; <newline> b`
/// re-prints as `a; b` on one line — and a run of blank lines collapses to
/// one boundary because blank lines carry no parse-tree node. Shared by the
/// comsub line model and the print_comsub text serializer (rubash#274).
pub(in crate::executor) fn canonical_newline_boundaries(
    tokens: &[crate::lexer::Token],
) -> std::collections::HashSet<usize> {
    use crate::lexer::TokenKind;
    let is_connector = |kind: &TokenKind| {
        matches!(
            kind,
            TokenKind::Pipe
                | TokenKind::PipeErr
                | TokenKind::And
                | TokenKind::Or
                | TokenKind::Background
                | TokenKind::Semicolon
        )
    };
    let is_line_break_separator =
        |kind: &TokenKind, line_break: bool| kind == &TokenKind::Semicolon && line_break;

    let mut boundaries = std::collections::HashSet::new();
    let mut previous: Option<&crate::lexer::Token> = None;
    let mut pending = false;
    for token in tokens {
        if token.kind == TokenKind::HereDocBody {
            // The here-document body is part of the PRECEDING command's
            // canonical footprint (print_cmd.c:1035-1043
            // print_heredoc_bodies), not a statement boundary; the newline
            // after the terminator closes it and starts the next run.
            previous = Some(token);
            continue;
        }
        if is_line_break_separator(&token.kind, token.line_break) {
            let starts_run = previous.is_some_and(|prev| {
                !is_connector(&prev.kind) && !is_line_break_separator(&prev.kind, prev.line_break)
            });
            if starts_run {
                pending = true;
            }
            previous = Some(token);
            continue;
        }
        if pending {
            boundaries.insert(token.position);
            pending = false;
        }
        previous = Some(token);
    }
    boundaries
}

/// Assign the canonical line to every command of a (possibly compound-body)
/// list. `line` is the 1-based canonical line where the list's first
/// command starts (the caller has applied the construct's fixed offset);
/// the first command never bumps (its position is fixed by the construct's
/// shape, print_cmd.c prints it right after the construct's header).
///
/// `funcdef` is print_cmd.c's inside_function_def state (set while printing
/// a function-definition body, print_cmd.c:1362/1380): inside it every
/// statement separator — even an explicit `;` — is followed by `cprintf
/// ("\n")` (print_cmd.c:309), so `;`-joined statements each get their own
/// canonical line and newline separators leave a blank line.
fn layout_command_list(
    commands: &mut [crate::parser::CommandNode],
    seed: usize,
    tokens: &[crate::lexer::Token],
    boundaries: &mut std::collections::HashSet<usize>,
    line: &mut usize,
    funcdef: bool,
) {
    let mut prev_heredoc = false;
    for (index, command) in commands.iter_mut().enumerate() {
        if index > 0 {
            // Consume-once: the boundary crossing into this command's raw
            // line belongs to the first command on that line; a `;`-joined
            // follower on the same raw line stays on the canonical line
            // (probe g1: `a <nl> b1; b2` prints b1,b2 on one line).
            let had_newline = command.line.is_some_and(|raw| boundaries.remove(&raw));
            // Here-document follower (print_cmd.c:120-137
            // print_deferred_heredocs + print_cmd.c:294-319 connector): the
            // body block ends with its own `\n` and was_heredoc suppresses
            // the connector's own separator, so the follower lands one line
            // past the terminator line, plus one more only through the
            // non-funcdef preserve-newline branch (print_cmd.c:315) — the
            // funcdef branch (print_cmd.c:309) already printed its newline.
            let bump = if prev_heredoc {
                1 + funcdef as usize + (!funcdef && had_newline) as usize
            } else {
                funcdef as usize + had_newline as usize
            };
            *line += bump;
        }
        let raw_start = command.line;
        let raw_end = command.end_line;
        prev_heredoc = command
            .heredoc_redirects
            .iter()
            .any(|redirect| redirect.body.is_some());
        layout_command(command, seed, tokens, boundaries, line, funcdef);
        // Drain every boundary inside this command's raw span: boundaries
        // that point at internal keywords (`do`, `done`, `then`, `fi`,
        // `esac`) or at continuation words (a redirect target after a
        // newline, probe g7) were consumed by the construct's own layout
        // and must not bump the next sibling (probe g3: `done; follower`
        // stays on the closer's canonical line).
        if let (Some(start), Some(end)) = (raw_start, raw_end.or(raw_start)) {
            boundaries.retain(|raw| *raw < start || *raw > end);
        }
    }
}

/// Number of newlines embedded in a simple command's printed text:
/// print_cmd.c prints words, assignments and redirects on one canonical
/// line, so a quoted multi-line word advances the layout by its newlines.
/// Here-document bodies are accounted separately (they print as a block
/// after the connector, print_cmd.c:1035-1043).
fn simple_command_embedded_newlines(command: &crate::parser::CommandNode) -> usize {
    let mut count = 0usize;
    for word in &command.words {
        count += word.matches('\n').count();
    }
    for (index, (_, value)) in command.assignments.iter().enumerate() {
        let raw = command
            .assignment_raws
            .get(index)
            .filter(|raw| !raw.is_empty())
            .unwrap_or(value);
        count += raw.matches('\n').count();
    }
    count
}

fn assign(line_field: &mut Option<usize>, seed: usize, canonical: usize) {
    *line_field = Some(seed - 1 + canonical);
}

/// Layout one command node at canonical line `*line`, leaving `*line` at
/// the construct's closing line (where `done`/`fi`/`esac`/`}`/`)` or the
/// command's last word lands). `funcdef` is print_cmd.c's
/// inside_function_def state, active for the whole subtree of a function
/// definition's body (print_cmd.c:1362/1380).
fn layout_command(
    command: &mut crate::parser::CommandNode,
    seed: usize,
    tokens: &[crate::lexer::Token],
    boundaries: &mut std::collections::HashSet<usize>,
    line: &mut usize,
    funcdef: bool,
) {
    let start = *line;
    let raw_start_line = command.line;
    let raw_span = command
        .line
        .zip(command.end_line)
        .map(|(s, e)| e.saturating_sub(s));
    assign(&mut command.line, seed, start);

    if let Some(for_command) = command.for_command.as_deref_mut() {
        // Head words may carry quoted newlines; `do` sits on head_end+1 and
        // the body starts on the line after `do` (print_cmd.c:618-631).
        // A brace-group for-body (`for v in x { body; }`) prints its braces
        // on that same body line, so the fixed offset covers both forms.
        let head_newlines = for_command
            .words
            .iter()
            .map(|word| word.matches('\n').count())
            .sum::<usize>();
        *line = start + head_newlines + 2;
        layout_command_list(
            &mut for_command.body,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        *line += 1; // `done` at body_end + 1
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(select_command) = command.select_command.as_deref_mut() {
        let head_newlines = select_command
            .words
            .iter()
            .map(|word| word.matches('\n').count())
            .sum::<usize>();
        *line = start + head_newlines + 2;
        layout_command_list(
            &mut select_command.body,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        *line += 1; // `done`
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(loop_command) = command.loop_command.as_mut() {
        // `while test; do` — `do` shares the condition's last line
        // (print_cmd.c:826 ` do\n`).
        layout_command_list(
            &mut loop_command.condition,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        *line += 1; // body at condition end + 1
        layout_command_list(
            &mut loop_command.body,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        *line += 1; // `done`
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(if_command) = command.if_command.as_mut() {
        // `if test; then` — `then` shares the condition's last line
        // (print_cmd.c:850 ` then\n`).
        layout_command_list(
            &mut if_command.condition,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        *line += 1; // then-body at condition end + 1
        layout_command_list(
            &mut if_command.then_body,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        for elif in &mut if_command.elif_branches {
            // An `elif` prints as a nested `else` + `if cond; then`
            // (print_cmd.c:856-864 with the false case being an if node).
            *line += 2;
            layout_command_list(&mut elif.condition, seed, tokens, boundaries, line, funcdef);
            *line += 1;
            layout_command_list(&mut elif.body, seed, tokens, boundaries, line, funcdef);
        }
        if let Some(else_body) = &mut if_command.else_body {
            *line += 2; // `else` then body at else line + 1
            layout_command_list(else_body, seed, tokens, boundaries, line, funcdef);
        }
        // One `fi` per nesting level: innermost at body_end+1, one more
        // line per elif level above it (e1/e2/e6 probes).
        *line += 1 + if_command.elif_branches.len();
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(case_command) = command.case_command.as_deref_mut() {
        let case_head_newlines = case_command.word.matches('\n').count();
        // First clause patterns share the `case w in ` line
        // (print_cmd.c:771 suppresses the newline when printing a comsub).
        let mut patterns_line = start + case_head_newlines;
        let mut terminator_line = patterns_line;
        for clause in &mut case_command.clauses {
            *line = patterns_line + 1; // `)\n` ends the patterns line
            layout_command_list(&mut clause.body, seed, tokens, boundaries, line, funcdef);
            *line += 1; // `;;` (or `;&`/`;;&`) at action end + 1
            terminator_line = *line;
            patterns_line = terminator_line + 1;
        }
        // `esac` at last terminator + 1 (or case line + 1 with no clauses).
        *line = if case_command.clauses.is_empty() {
            start + case_head_newlines + 1
        } else {
            terminator_line + 1
        };
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(function_command) = command.function_command.as_deref_mut() {
        // `name ()` at L, `{` at L+1, body from L+2, `}` at body_end+1
        // (print_cmd.c:1347-1386). execute_cmd.c:5351 stamps the function
        // environment with the `{` line (tc->line == function_bstart).
        // Everything in the body prints with inside_function_def set
        // (print_cmd.c:1362), so its list separators always end with a
        // newline (print_cmd.c:309).
        let brace_line = start + 1;
        assign(&mut function_command.body_open_line, seed, brace_line);
        *line = brace_line + 1;
        layout_command_list(
            &mut function_command.body,
            seed,
            tokens,
            boundaries,
            line,
            true,
        );
        *line += 1; // closing `}`
        assign(&mut function_command.body_end_line, seed, *line);
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(group) = command.brace_group.as_deref_mut() {
        // Outside a function definition `{ ` and the first body command
        // share the line (print_cmd.c:698-699 skip_this_indent), `; }`
        // stays on the body's last line. Inside one the braces take their
        // own lines (print_cmd.c:702-712: `cprintf ("\n")` before the body
        // and before the `}`).
        if funcdef {
            *line += 1; // `{` on its own line
            layout_command_list(&mut group.body, seed, tokens, boundaries, line, funcdef);
            *line += 1; // closing `}` on its own line
        } else {
            layout_command_list(&mut group.body, seed, tokens, boundaries, line, funcdef);
        }
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(subshell) = command.subshell_command.as_deref_mut() {
        // `( ... )` keeps the body on the braces' line even inside a
        // function definition (print_cmd.c:348-355 has no funcdef branch);
        // only the body's own list separators funcdef-advance.
        layout_command_list(&mut subshell.body, seed, tokens, boundaries, line, funcdef);
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(coproc) = command.coproc_command.as_deref_mut() {
        *line = start
            + coproc
                .words
                .iter()
                .map(|word| word.matches('\n').count())
                .sum::<usize>();
        if let Some(body) = &mut coproc.body {
            layout_command_list(body, seed, tokens, boundaries, line, funcdef);
        }
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(pipeline) = command.pipeline_command.as_mut() {
        // Stages join with ` | ` on one line (print_cmd.c:257-273).
        for stage in &mut pipeline.stages {
            let stage_span = stage
                .line
                .zip(stage.end_line)
                .map(|(s, e)| e.saturating_sub(s));
            assign(&mut stage.line, seed, *line);
            *line += stage_span.unwrap_or_else(|| simple_command_embedded_newlines(stage));
        }
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(and_or) = command.and_or_list.as_mut() {
        // ` && `/` || ` join members on one line (print_cmd.c:276-286).
        for member in &mut and_or.commands {
            layout_command(member, seed, tokens, boundaries, line, funcdef);
        }
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(background) = command.background_command.as_mut() {
        layout_command(
            &mut background.command,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(inverted) = command.inverted_command.as_mut() {
        layout_command(
            &mut inverted.command,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(timed) = command.time_command.as_mut() {
        layout_command(&mut timed.command, seed, tokens, boundaries, line, funcdef);
        assign(&mut command.end_line, seed, *line);
        return;
    }
    // Plain simple command: words, assignments and redirects print on one
    // canonical line, advanced only by newlines embedded in the text. A
    // here-document defers its body past the connector (print_cmd.c:120
    // PRINT_DEFERRED_HEREDOCS): the canonical text is `cmd <<X`, then
    // print_heredoc_bodies' leading `\n` (print_cmd.c:1035-1043), then each
    // body's lines and its terminator on its own line — leaving `*line` ON
    // the last terminator line; the follower's bump (layout_command_list)
    // accounts the terminator's trailing newline.
    let embedded = raw_span.unwrap_or_else(|| {
        let text_newlines = simple_command_embedded_newlines(command);
        match raw_start_line {
            Some(rs) => {
                let token_span = tokens
                    .iter()
                    .filter(|t| t.position == rs)
                    .map(|t| t.end_position.saturating_sub(t.position))
                    .max()
                    .unwrap_or(0);
                text_newlines.min(token_span)
            }
            None => text_newlines,
        }
    });
    *line += embedded;
    let heredocs = command
        .heredoc_redirects
        .iter()
        .filter(|redirect| redirect.body.is_some())
        .count();
    if heredocs > 0 {
        *line += 1; // print_heredoc_bodies' leading `\n`
        let mut body_lines = 0usize;
        for redirect in &command.heredoc_redirects {
            if let Some(body) = &redirect.body {
                body_lines += body.matches('\n').count();
            }
        }
        // Every heredoc contributes its body lines plus its terminator
        // line; the leading `\n` already moved past the first body's start.
        *line += body_lines + heredocs - 1;
    }
    assign(&mut command.end_line, seed, *line);
}

/// The RUBASH_DBG_TRAP debug switch is fixed for the process lifetime, so
/// read it once (same contract as trace_stdio_write's cached switch).
fn dbg_trap_enabled() -> bool {
    static DBG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DBG.get_or_init(|| std::env::var_os("RUBASH_DBG_TRAP").is_some())
}

impl Executor {
    /// Expands a command-substitution argument word. When the word was
    /// quoted in the source and starts with `~`, prefix the quote-protection
    /// marker so tilde expansion is skipped (Bash: `$(printf '%s' "~/repo")`
    /// prints `~/repo`, not the home directory).
    /// GNU bash runs brace expansion on each command word before any other
    /// expansion (subst.c expand_words -> brace expansion on the raw word).
    /// The single-command substitution shortcuts expand the raw words
    /// directly, so splice brace-expansion results in place, preserving the
    /// parent word's quote flag for the remaining per-word passes.
    fn brace_expanded_substitution_args(
        &self,
        words: &[String],
        word_parts: &[(String, bool)],
    ) -> Vec<String> {
        let mut expanded_args = Vec::new();
        for (index, word) in words[1..].iter().enumerate() {
            let quote = word_parts.get(index + 1).map(|(_, q)| *q);
            let unquoted = quote != Some(true);
            let braced = if unquoted && word.contains('{') {
                crate::expand::braces::expand_braces(word)
            } else {
                vec![word.clone()]
            };
            if braced.len() > 1 {
                for item in braced {
                    let expanded = self.expand_protected_tilde(&item, quote);
                    // GNU subst.c expand_words runs pathname expansion on
                    // each brace-expanded word when the original was unquoted
                    // (`$(echo {a,b}*)` expands `a*` and `b*` separately).
                    if unquoted {
                        expanded_args.extend(
                            self.expand_command_substitution_arg_values_quoted(&item, false),
                        );
                    } else {
                        expanded_args.push(expanded);
                    }
                }
            } else {
                // GNU expand_words field-splits an unquoted expansion word on
                // $IFS (subst.c), so the substitution body's `echo $a` hands
                // echo one arg per IFS field, not the raw joined value
                // (nquote5.tests: `$(echo $a)` with IFS=$'\001'). A fully
                // quoted word (`echo "$a"`) is one field, never split.
                let expanded = self.expand_protected_tilde(word, quote);
                if unquoted && for_word_has_unquoted_expansion(word, None) {
                    let split = self.field_split_values(&expanded);
                    // Pathname expansion after field splitting (subst.c
                    // expand_words -> pathname expansion): each field is
                    // expanded independently. `$(echo *)` yields the
                    // directory listing, `$(echo $a)` yields the IFS fields.
                    for value in split {
                        expanded_args
                            .extend(self.apply_command_substitution_pathname_expansion(&value));
                    }
                } else if unquoted {
                    // No unquoted parameter expansion, but the word may still
                    // be a literal glob pattern (`echo *`, `echo *.sh`).
                    expanded_args
                        .extend(self.apply_command_substitution_pathname_expansion(&expanded));
                } else {
                    expanded_args.push(expanded);
                }
            }
        }
        expanded_args
    }

    fn expand_protected_tilde(&self, word: &str, was_quoted: Option<bool>) -> String {
        let expanded = if was_quoted == Some(true) && word.starts_with('~') {
            self.expand_word(&format!(
                "{}{word}",
                crate::executor::markers::QUOTED_WORD_PREFIX_STR
            ))
        } else {
            self.expand_word(word)
        };
        let unescaped = unescape_remaining_shell_escapes(&expanded);
        let protected = if command_substitution_value_needs_payload_protection(word, &unescaped) {
            protect_command_substitution_output(&unescaped)
        } else {
            unescaped
        };
        decode_command_substitution_payload(&restore_old_style_backtick_markers(&protected))
    }

    pub(in crate::executor) fn expand_command_substitution(&self, source: &str) -> String {
        self.expand_command_substitution_with_context(source, SubstitutionQuoteContext::Unquoted)
    }

    /// True when an ERR trap is set and `set -E` makes the substitution
    /// child inherit it (bash's errtrace contract names command
    /// substitutions explicitly, rubash#1133): a failing body command
    /// must then run the trap in the child, with the trap's output
    /// captured — behavior only the real executor path provides.
    pub(in crate::executor) fn err_trap_inherited_into_comsub(&self) -> bool {
        self.shell_state.env_vars.shell_option_enabled("errtrace")
            && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "ERR")
                .is_some()
    }

    pub(in crate::executor) fn expand_command_substitution_with_context(
        &self,
        source: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        // rubash#815 profiler: the command-substitution frame (subst.c:7143
        // command_substitute) — the fork face of the attribution three-way
        // split. enter_comsub deduplicates the engine's nested dispatch
        // entries (the mut typed dispatcher opens its own; the typed child
        // path below routes through this one).
        let _profiler_comsub = super::profiler::enter_comsub();
        // rubash#3756: GNU's `$(`-body grammar failure is a READ-time
        // error of the enclosing input (parse.y:4451 parse_comsub ->
        // yyerror -> jump_to_top_level (DISCARD)): the command carrying
        // it is abandoned whole, and a LATER substitution in the same
        // word list cannot resurrect it. The entry reset below is the
        // per-substitution bookkeeping slot (`$?` overlay, left-to-right
        // overwrite), so it must not clear a fatal body-error latch that
        // belongs to a non-contained (`$(`, not backtick) body — doing
        // so let `echo $(case x in a|) $(echo ok)` run and print `ok`
        // where GNU reports the syntax error and executes nothing.
        // Contained bodies (backtick / arithmetic fallback, subst.c
        // string_locale -> parse_and_execute in the child) keep their
        // per-site reset: their error kills only the substitution.
        let sticky_body_error = self.last_command_substitution_parse_error.get()
            && !self.last_command_substitution_parse_error_backtick.get();
        if !sticky_body_error {
            self.last_command_substitution_status.set(Some(0));
            self.last_command_substitution_parse_error.set(false);
        }
        // A command substitution is a subshell boundary: GNU runs the body
        // in a forked child (subst.c:7143 command_substitute ->
        // execute_cmd.c:1576 execute_in_subshell), so no mutation of shell
        // state — the arithmetic/bad-substitution latches (subst.c:10277),
        // subshell_level, or the DEBUG-trap command text — can reach the
        // parent. Fast-path builtins expand on this shared executor under
        // `&self`, so the boundary is expressed as the typed interior
        // snapshot/restore (issue #67: `x=$(echo $((b)))` under `set -u`
        // prints the diagnostic, leaves x empty, keeps running).
        let saved_state = self.shell_state.snapshot_interior();
        // rubash#1551: the fork bracket also covers the process-global
        // hash-table mirror — the child's `hash -p` writes and PATH-bind
        // flushes must not reach the parent's remembered locations.
        let _hashed_fork =
            crate::executor::path::hashed_cache_fork_guard(&self.shell_state.env_vars);
        // rubash#403: subshell_depth is NOT bumped here. GNU increments
        // subshell_level exactly once per substitution — in the CHILD
        // (execute_in_subshell; variables.c get_bash_subshell reads the
        // child's counter, so `0:$(...):0` is 0:1:0) — and the fork copy
        // (command_substitution_executor) already models that single +1.
        // Bumping on the parent as well double-counted every level
        // (`$(echo $BASH_SUBSHELL)` reported 2, nested 4). The one level
        // this wrapper must still add is a textually STRIPPED `( )` group
        // (see strip_wrapping_subshell_group below).
        // execute_cmd.c:1576 execute_in_subshell marks SUBSHELL_COMSUB —
        // start_job (jobs.c:3837) refuses fg/bg inside it.
        self.shell_state.in_command_substitution.set(true);
        self.shell_state.parameter_bad_substitution.set(false);
        self.shell_state.bad_substitution_discard_only.set(false);
        // rubash#3499: the print budget clears with the verdict — the
        // body is fresh parser input whose own diagnostic deserves its
        // own report, and the interior snapshot below restores the
        // parent's budget afterwards.
        self.shell_state.bad_substitution_reported.set(false);
        // Bash evaluates BASH_COMMAND in a command substitution against the
        // substitution's own command source, rather than the outer word.
        *self.shell_state.debug_trap_command.borrow_mut() = Some(source.trim().to_string());
        let result = self.expand_command_substitution_inner(source, context);
        self.shell_state.restore_interior(&saved_state);
        // rubash#4184: that same parent wait_for (subst.c:7449,
        // inside command_substitute) is a coproc disposal point —
        // coproc_reap runs on wait_for's return path (jobs.c:3494),
        // so a coproc death recorded before the substitution retires
        // once the substitution completes. Carry
        // the emulated foreground-wait mark so the next boundary
        // refresh flushes the pending retirement on the same cadence
        // as the subshell (rubash#4181) and emulated-external faces.
        // Parent-side bookkeeping only: the substitution child's own
        // coproc endpoints are NOT severed (the comsub write face is
        // GNU-correct as-is, rubash#4181 q3).
        self.note_emulated_foreground_wait();
        // subst.c command_substitute: after wait_for (pid) in the parent, the
        // substitution child's wait status is recorded in
        // last_command_exit_value (the same rule the funsub form documents at
        // subst.c:7120-7122). Words to the RIGHT of the substitution in the
        // same command — `echo $(false) $?` — therefore observe it, each
        // substitution overwriting the previous one left-to-right
        // (`echo $(true) $(false) $?` prints 1, `echo $(false) $(true) $?`
        // prints 0), and a SUCCEEDING substitution resets a failing previous
        // status (`false; echo $(true) $?` prints 0). The overlay is only
        // bookkeeping for $? reads: the command still runs afterwards and
        // imposes its own exit status, so errexit semantics are unchanged
        // (`set -e; echo "$(false)"; echo after` keeps running). The
        // substitution cell itself stays set — the assignment paths read it
        // as substitution_status after expansion
        // (expand_assignment_value_result*).
        self.word_expansion_comsub_exit
            .set(self.last_command_substitution_status.get());
        result
    }

    pub(in crate::executor) fn expand_command_substitution_readback_with_context(
        &self,
        source: &str,
        context: SubstitutionQuoteContext,
    ) -> SubstitutionOutput {
        let output = self.expand_command_substitution_with_context(source, context);
        let status = self.last_command_substitution_status.get().unwrap_or(0);
        // expand_command_substitution_with_context returns shell TEXT (marker
        // pairs for carrier/raw bytes). readback takes raw capture bytes, so
        // decode the markers once — into_bytes() would re-encode them as
        // literal PUA glyphs at the next bytes_to_shell_text boundary.
        let readback = SubstitutionOutput::readback(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output),
            status,
            context,
        );
        if readback.dropped_nul_bytes {
            self.warn_comsub_nul_bytes();
        }
        readback
    }

    /// GNU subst.c read_comsub: discarding a NUL byte from a command
    /// substitution's captured output warns once per substitution
    /// (rubash#1280).
    pub(in crate::executor) fn warn_comsub_nul_bytes(&self) {
        self.write_diagnostic_fd2(
            format!(
                "{}warning: command substitution: ignored null byte in input\n",
                self.diagnostic_prefix()
            )
            .as_bytes(),
        );
    }

    pub(in crate::executor) fn expand_command_substitution_inner(
        &self,
        source: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        // TODO(subst.c/parse.y/execute_cmd.c): Bash command substitution runs a
        // subshell, captures stdout, removes trailing newlines, and performs
        // full parsing/execution. This handles the alias4.sub form
        // `$(eval echo b)` so alias-expanded command substitutions participate
        // in word expansion.
        // rubash#2785: the untrimmed body text is threaded to the
        // body-error report separately — its trailing blank is the
        // only evidence that a `)` closing the substitution was NOT
        // glued to the body's last token, and the conditional
        // near-token walk in the report reads exactly that.
        let raw_source = source;
        let source = source.trim();
        if source.is_empty() {
            self.last_command_substitution_status.set(Some(0));
            return String::new();
        }
        // NOTE: an earlier revision stripped a leading `eval ` here and ran
        // the remainder as a plain command. That breaks eval semantics for
        // multi-word strings: `x=$(eval "echo hi")` must re-parse the string
        // into two commands words, not execute a command named "echo hi"
        // (issue #69). Command substitutions that begin with `eval` now fall
        // through to the real parser/executor fallback below, which runs the
        // eval builtin with full re-parse semantics (alias4.sub
        // `$(eval echo b)` included).
        if let Some(inner) = strip_wrapping_subshell_group(source) {
            // rubash#403: GNU keeps the stripped `( )` as a real subshell
            // level between the comsum child and the body —
            // `$( (echo $BASH_SUBSHELL) )` reports 2 (comsub child 1 +
            // parens 1, execute_in_subshell twice), and
            // `$( ( (echo $BASH_SUBSHELL) ) )` reports 3. Removing the
            // parens textually would lose that level (the comsum level
            // itself is added by the fork copy below), so bump the depth
            // around the recursion. &self: the parent's counter is restored
            // afterwards, and the wrapper's snapshot would restore it too.
            let saved_depth = self
                .shell_state
                .subshell_depth
                .replace(self.shell_state.subshell_depth.get() + 1);
            // The stripped parens are a real execute_in_subshell
            // boundary, so they also carry its login reset
            // (execute_cmd.c:1636-1637): the comsub fork kept
            // login_shell (subst.c:7143 command_substitute never
            // clears it), but a `( )` inside the body clears it —
            // `$( (logout) )` in a login shell reports not-login
            // (rubash#2438). Save/restore with the depth above.
            let saved_login_cleared = self.shell_state.subshell_login_cleared.replace(true);
            // The same boundary erases the job_control variable
            // (jobs.c:5356-5366 without_job_control; the comsub fork
            // itself kept it, but the `( )` group inside the body is
            // a fresh execute_in_subshell) — save/restore with the
            // login reset above (rubash#2487).
            let saved_job_control = self.shell_state.job_control.replace(false);
            let result = self.expand_command_substitution_inner(inner, context);
            self.shell_state.subshell_depth.set(saved_depth);
            self.shell_state
                .subshell_login_cleared
                .set(saved_login_cleared);
            self.shell_state.job_control.set(saved_job_control);
            return result;
        }
        if let Some(rest) = source.strip_prefix('<') {
            // GNU subst.c:7162-7179 command_substitute: a body whose first
            // non-blank character is `<` (not followed by `<`, `>`, or `&`)
            // is parsed with parse_string_to_command (y.tab.c:7191,
            // SEVAL_ONECMD, whole-string consumption) and admitted by
            // can_optimize_cat_file (builtins/evalstring.c:199): exactly one
            // simple command with no words and exactly one fd-0
            // r_input_direction. Then optimize_cat_file (subst.c:6665) opens
            // the operand via open_redir_file (builtins/evalstring.c:759) —
            // a failed open reports
            // internal_error ("%s: %s", fn, strerror (errno)) there and the
            // substitution yields empty output with EXECUTION_FAILURE
            // (subst.c:7169-7173); an operand that redirection_expand
            // (redir.c:298) resolves to zero or several words is
            // AMBIGUOUS_REDIRECT (redir.c:200). Any other body — trailing
            // words, extra redirections, lists, parse errors — is an
            // ordinary subshell body that must reach the real
            // parser/executor below, never be read as one long filename
            // (rubash#196). Admission is decided by the real parser (the
            // rubash#117 whitelist discipline), not by a text heuristic.
            let heredoc_or_fdop_prefix =
                matches!(rest.chars().next(), Some('<' | '>' | '&') | None);
            let cat_file_target = if heredoc_or_fdop_prefix {
                None
            } else {
                self.comsub_cat_file_target(source)
            };
            if let Some((target, raw_word)) = cat_file_target {
                return self.comsub_cat_file_substitute(&target, &raw_word);
            }
        }
        // GNU trap.c reset_or_restore_signal_handlers (~1588): a command
        // substitution child keeps the DEBUG trap only when
        // function_trace_mode is set. When it is inherited, every inner
        // command's run_debug_trap must fire — with the trap output captured
        // into the substitution result — which none of the word-level
        // shortcuts below can express. Disqualify the whole shortcut family
        // and route the body through the real parser/executor, matching
        // subst.c:7143 command_substitute -> parse_and_execute.
        if self.shell_state.env_vars.shell_option_enabled("functrace")
            && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                .is_some()
        {
            if let Some(output) = self.command_list_substitution_output(source, context, raw_source)
            {
                return output;
            }
            return String::new();
        }
        // GNU dispatches a simple command function-first: execute_cmd.c
        // execute_simple_command finds a function before any builtin or
        // PATH search, and subst.c:7143 command_substitute runs the body
        // through parse_and_execute, so the same order applies inside
        // $(...). None of the shortcut arms below consults the function
        // table — the hardcoded true/false/:/pwd/cd arms, the
        // echo/printf/cat faces, and the external spawner would all run
        // the builtin/external instead of a function of the same name
        // (rubash#2984: `$(host)` in bats-format-junit ran /usr/bin/host
        // and its usage text polluted the junit stderr assertions).
        // Decline the whole family to the real parser/executor when the
        // body's first word names a defined function — the same
        // function-first ordering the typed evaluator's
        // run_function_command_substitution provides. A false positive is
        // impossible (the check is an exact table lookup) and routing to
        // the real executor is always correct, only slower. Aliases are
        // not spliced here, so an alias for a function whose name also
        // resolves externally stays on the shortcut path; the typed
        // evaluator, which splices before its function check, owns that
        // edge.
        if let Some(name) = comsub_first_word(source) {
            if self.shell_state.functions.contains_key(name) {
                if let Some(output) =
                    self.command_list_substitution_output(source, context, raw_source)
                {
                    return output;
                }
                return String::new();
            }
        }
        // GNU execute_cmd.c:4648-4649: every simple command — `true`,
        // `false`, `:` included — prints its xtrace head line AND fires an
        // inherited DEBUG trap inside the substitution child (the comsub
        // child keeps the trap under functrace, trap.c:1466-1474). The
        // hardcoded status shortcuts can express neither side effect, so
        // under `set -x` or under the functrace+DEBUG gate above they are
        // disqualified (the rubash#117 whitelist discipline: a shortcut must
        // be provably equivalent, and it is not when tracing or when the
        // inherited DEBUG trap fires) and the body falls to the real
        // parser/executor below (rubash#254, rubash#825).
        // The exact-body shortcuts key on the registry's COMSUB_WORD
        // projection (rubash#2036 S4): the slot is Some(False) exactly
        // for the body "false", and True/Colon exactly for "true"/":".
        if comsub_word_slot(source) == Some(ComsubWordSlot::False)
            && !self.xtrace_enabled()
            && !self.err_trap_inherited_into_comsub()
        {
            self.last_command_substitution_status.set(Some(1));
            return String::new();
        }
        if matches!(
            comsub_word_slot(source),
            Some(ComsubWordSlot::True | ComsubWordSlot::Colon)
        ) && !self.xtrace_enabled()
        {
            self.last_command_substitution_status.set(Some(0));
            return String::new();
        }
        // cd/pwd and heredoc word shortcuts predate the triviality gate and
        // likewise bypass the execute_cmd.c:4649 head-line trace; under
        // `set -x` they are disqualified so the multi-command body (`cd X &&
        // pwd` traces TWO lines, `++ cd X` then `++ pwd`) reaches the real
        // executor (rubash#254).
        if !self.xtrace_enabled() {
            if let Some(output) = self.command_substitution_cd_pwd_output(source) {
                return output;
            }
            if let Some(output) = self.command_substitution_heredoc_output(source) {
                return output;
            }
        }
        // GNU applies alias expansion while reading the substitution body
        // (parse.y alias_expand_token + push_string): expand the body text
        // at stream level once here so the whitelist below judges the same
        // words the real parser would see — an alias body can inject
        // operators or quotes the raw source did not carry.
        let word_source = strip_command_substitution_comments(source);
        let word_source = self.comsub_body_alias_splice_extracted(&word_source);

        // rubash#117 whitelist admission: GNU subst.c:7143
        // command_substitute routes every body through parse_and_execute —
        // there are no word-level shortcuts upstream. A shortcut here is
        // only equivalent when the body is provably a single simple command
        // of literal words (no quoting, no expansion, no operators), where
        // parsing cannot change the outcome. Everything else falls through
        // to the real parser/executor: a false positive only costs speed,
        // while the blacklist guards this replaced kept producing silent
        // semantic bugs for the next uncovered character class.
        // `set -x` also disqualifies the whole shortcut family: every word
        // below would skip the simple-command head line that GNU prints at
        // execute_cmd.c:4649 (`++ echo hi` for `v=$(echo hi)`), and the
        // shortcut cannot express it. Routing to the real executor costs
        // speed only (rubash#254).
        // rubash#1133: an ERR trap inherited under `set -E` fires inside
        // the substitution child for a failing body command, and its
        // output belongs to the capture — the word-level shortcuts
        // below cannot express that either, so they are disqualified
        // the same way (the real executor owns the trap machinery).
        if !command_substitution_body_is_trivial(&word_source)
            || self.xtrace_enabled()
            || self.err_trap_inherited_into_comsub()
        {
            if let Some(output) = self.command_list_substitution_output(source, context, raw_source)
            {
                return output;
            }
            return String::new();
        }

        let word_parts = split_shell_words_with_quote_info(&word_source);
        let words: Vec<String> = word_parts.iter().map(|(word, _)| word.clone()).collect();

        if let Some(output) = self.timed_command_substitution_output(&words) {
            return output;
        }

        // The first-word chain below keys on the registry's
        // COMSUB_WORD projection (rubash#2036 S4). Each arm keeps its
        // historical condition tail and fall-through exactly: an arm
        // whose inner conditions fail still declines to the shared
        // tail (the describe call, the external face, full
        // execution), never to a sibling arm.
        let word_slot = words.first().and_then(|word| comsub_word_slot(word));

        if word_slot == Some(ComsubWordSlot::Echo) {
            let expanded_args = self.brace_expanded_substitution_args(&words, &word_parts);
            let output = echo_command_substitution_output(&expanded_args);
            // The body's command is echo and echo cannot fail here: pin the
            // substitution status back to 0 even when an argument carried a
            // nested substitution that left its own status in the cell
            // (`$(echo $(false))` is status 0 — the body's final command
            // succeeded), matching the other shortcuts that set the cell.
            self.last_command_substitution_status.set(Some(0));
            return output;
        }

        if word_slot == Some(ComsubWordSlot::Printf) {
            let expanded_args: Vec<String> = words[1..]
                .iter()
                .enumerate()
                .flat_map(|(index, word)| {
                    if let Some(values) = self.array_at_word_values(word) {
                        return values;
                    }
                    if let Some(values) = self.quoted_positional_at_word_values(word, None) {
                        return values
                            .into_iter()
                            .map(|value| crate::executor::markers::dequote_ctlesc_pairs(&value))
                            .collect();
                    }
                    let was_quoted = word_parts.get(index + 1).map(|(_, q)| *q);
                    let unquoted = was_quoted != Some(true);
                    let expanded =
                        strip_matching_quotes(&self.expand_protected_tilde(word, was_quoted))
                            .to_string();
                    // Same expand_words semantics as the echo/recho/zecho
                    // paths: unquoted expansion words split on $IFS, fully
                    // quoted words stay one field.
                    let values = if unquoted && for_word_has_unquoted_expansion(word, None) {
                        self.field_split_values(&expanded)
                    } else {
                        vec![expanded]
                    };
                    // Pathname expansion (subst.c expand_words): each
                    // unquoted field is expanded independently.
                    if unquoted {
                        values
                            .into_iter()
                            .flat_map(|v| self.apply_command_substitution_pathname_expansion(&v))
                            .collect::<Vec<_>>()
                    } else {
                        values
                    }
                })
                .collect();
            let mut env_vars = self.shell_state.env_vars.clone();
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let status = crate::builtins::printf::execute_with_io(
                expanded_args.iter().map(String::as_str),
                &mut env_vars,
                &mut stdout,
                &mut stderr,
            )
            .unwrap_or(1);
            self.last_command_substitution_status.set(Some(status));
            return bytes_to_shell_text(&stdout)
                .trim_capture_terminator()
                .to_string();
        }

        // The file-operand fast path must not claim a bare `cat` (or flag/
        // `-` operands): those read fd 0, which lives in FUNCTION_STDIN and
        // shares the caller's cursor — external_cat owns that semantics.
        if word_slot == Some(ComsubWordSlot::Cat)
            && !self.emulated_external_stands_down("cat")
            && words[1..].iter().all(|word| !word.starts_with('-'))
            && words.len() > 1
            // A `/dev/fd/N` operand needs real execution when it names an
            // fd this shortcut cannot model: N>0 needs the descriptor
            // table (external_cat owns it), and fd 0 is only the
            // FUNCTION_STDIN cursor when that channel exists — otherwise
            // fd 0 is the inherited process stdin, which full execution
            // drains (subst.c:7143 shared offset).
            && !words[1..].iter().any(|word| {
                match crate::executor::dev_fd_operands::dev_operand_fd(word) {
                    Some(0) => !self.shell_state.env_vars.contains_key(FUNCTION_STDIN),
                    Some(_) => true,
                    None => false,
                }
            })
        {
            let mut output = String::new();
            let mut status = 0;
            for word in &words[1..] {
                // No `<(...)` operand arm here (redundancy R7): the
                // triviality gate above admits only the byte set
                // [A-Za-z0-9 \t_-+=.,/:@%^], which contains neither `<`
                // nor `(`, so a procsub operand can never reach this
                // loop — such bodies fall to full execution earlier.
                let path = self.expand_word(word);
                // `/dev/stdin`/`/dev/fd/0`/`/proc/self/fd/0` read fd 0 —
                // the FUNCTION_STDIN cursor (the gate above already sent
                // N>0 descriptors to full execution).
                if crate::executor::dev_fd_operands::dev_operand_fd(&path) == Some(0) {
                    output.push_str(&self.comsub_cat_function_stdin_text());
                    continue;
                }
                // Byte source: the ladder shared with the timed cat arm
                // (comsub_cat_operand_bytes). This arm's own policy is
                // unchanged: read bytes, not a decoded String — GNU cat.c
                // reads the file as raw bytes (safe_read -> write), so a
                // non-UTF-8 file is content, not an error. `read_to_string`
                // rejected any invalid sequence as ENOENT and the shortcut
                // then reported a file that plainly exists as "No such
                // file" and returned an empty value (rubash#772). The bytes
                // ride the same bytes_to_shell_text carrier contract as
                // every other substitution capture, and GNU read_comsub
                // discards NUL bytes while reading the child pipe
                // (substitution_metadata SubstitutionOutput::readback), so
                // drop NUL first; a failed read diagnoses and sets status
                // 1 — unlike the timed arm, which skips silently at
                // status 0 (that fork is deliberate and stays unfused;
                // see T2 in the redundancy audit).
                match self.comsub_cat_operand_bytes(&path) {
                    Ok(mut bytes) => {
                        bytes.retain(|byte| *byte != 0);
                        output.push_str(&bytes_to_shell_text(&bytes));
                    }
                    Err(error) => {
                        status = 1;
                        // rubash#1949: report the read's real strerror,
                        // never a blanket ENOENT — GNU cat names the actual
                        // errno (`Is a directory`, `Not a directory`, ELOOP).
                        // rubash#2027: GNU cat renders the operand through
                        // quotef (coreutils cat.c `error (0, errno, "%s",
                        // quotef (name))`), so an operand holding shell
                        // special characters prints quoted:
                        // `cat: '<(echo hi)': No such file or directory`.
                        eprintln!(
                            "cat: {}: {}",
                            gnu_cat_quoted_operand(&path),
                            crate::posix_errors::path_strerror(&path, &error)
                        );
                    }
                }
            }
            self.last_command_substitution_status.set(Some(status));
            return output.trim_capture_terminator().to_string();
        }

        if word_slot == Some(ComsubWordSlot::Basename)
            && !self.emulated_external_stands_down("basename")
        {
            // rubash#2043 A2/A3: this arm used to be a second, divergent
            // basename implementation — it silently dropped operands
            // past the second, treated option words as the path, kept a
            // suffix the simple face strips (and stripped one it keeps),
            // and never produced a diagnostic. The arm now shares the
            // simple face's exact machinery (rubash#2036 consolidation):
            // expand the argv, admit only what
            // simple_path_tool_operands admits with 1..=2 operands, and
            // compute with basename_value / strip_basename_suffix.
            // Every other shape — extra operands, option words, no
            // operand — declines to full execution below, where the
            // simple face and then the real basename answer with GNU's
            // result and diagnostics (subst.c:7143
            // command_substitute: the arm is an accelerator for exactly
            // the shapes it can answer byte-identically, nothing more).
            //
            // rubash#2046 B1 (S3-adjudicated, DECISIONS 2026-10-29):
            // the arm's gate above consults the same stand-down
            // predicate as the sibling cat arm — the projection's
            // Unchecked cell for this face is now FailClosed. When
            // PATH holds no basename the arm declines and full
            // execution answers 127 like GNU (and like this
            // evaluator's dirname shape, which has no arm at all).
            let expanded: Vec<String> = words[1..]
                .iter()
                .map(|word| self.expand_word(word))
                .collect();
            if let Some(operands) =
                super::printf_path_builtins::simple_path_tool_operands(&expanded)
            {
                if !operands.is_empty() && operands.len() <= 2 {
                    let mut value = super::printf_path_builtins::basename_value(operands[0]);
                    if let Some(suffix) = operands.get(1) {
                        value = super::printf_path_builtins::strip_basename_suffix(&value, suffix);
                    }
                    self.last_command_substitution_status.set(Some(0));
                    return value;
                }
            }
        }

        if let Some(output) = self.command_describe_substitution_output(&words) {
            return output;
        }

        if word_slot == Some(ComsubWordSlot::UMask) {
            // Run the real builtin like the ulimit branch below (rubash#1251:
            // the old canned lookup ignored the arguments entirely, so
            // `$(umask -S)` printed the octal mask and `$(umask 077)` set
            // nothing). A comsub is a fork: the env map is cloned, and on
            // unix the builtin also applies the PROCESS umask, so snapshot
            // and restore the process mask around the call or a set inside
            // the substitution would leak into the parent shell.
            let mut comsub_env = self.shell_state.env_vars.clone();
            let mut out = Vec::new();
            let mut err = Vec::new();
            #[cfg(unix)]
            let saved_mask = unsafe {
                let mask = libc::umask(0);
                libc::umask(mask);
                mask
            };
            let status = {
                let row = super::builtin_table::builtin_table_row("umask")
                    .expect("umask row in BUILTIN_TABLE");
                let mut diag = super::builtin_diag::Diag::new(row, &mut err);
                let status = crate::builtins::umask::execute_with_io(
                    row,
                    &words[1..],
                    &mut comsub_env,
                    &mut diag,
                    &mut out,
                );
                diag.flush_with(|| self.diagnostic_prolog());
                status
            }
            .unwrap_or_else(|_| 1); // Vec<u8> writes are infallible
            #[cfg(unix)]
            unsafe {
                libc::umask(saved_mask);
            }
            let _ = std::io::stderr().write_all(&err);
            self.last_command_substitution_status.set(Some(status));
            return String::from_utf8_lossy(&out)
                .trim_capture_terminator()
                .to_string();
        }

        if word_slot == Some(ComsubWordSlot::ULimit) {
            // Run the real builtin engine (getrlimit/setrlimit on unix, the
            // emulated table on Windows) instead of a canned lookup, so
            // `$(ulimit -n)` cannot drift from `ulimit -n` (rubash#261).
            // The env map is copied because a comsub is a fork: on Windows
            // the emulated limit table lives in env_vars and a set inside
            // `$(ulimit -n 2048)` must not leak into the parent (GNU
            // setrlimit in a forked child never does). Diagnostics go to
            // the shell's stderr; the comsub status is the builtin's own.
            let mut comsub_env = self.shell_state.env_vars.clone();
            let mut out = Vec::new();
            let mut err = Vec::new();
            // rubash#3605: a comsub body is a GNU fork — always model the
            // set in env cells even on unix, never the process rlimits.
            let status = crate::builtins::ulimit::execute_with_io(
                &words[1..],
                &mut comsub_env,
                true,
                &mut out,
                &mut err,
            )
            .unwrap_or_else(|_| 1); // Vec<u8> writes are infallible
            let _ = std::io::stderr().write_all(&err);
            self.last_command_substitution_status.set(Some(status));
            return String::from_utf8_lossy(&out)
                .trim_capture_terminator()
                .to_string();
        }

        if word_slot == Some(ComsubWordSlot::Pwd) {
            // rubash#3348: the old arm echoed env_vars["PWD"] verbatim —
            // the forgeable variable, not the shell's logical cwd — so
            // a forged $PWD (or `unset PWD`, which yielded the empty
            // string) leaked straight into the capture, and the arm had
            // none of pwd's own faces (invalid-option usage + status 2,
            // `set -P` physical mode). GNU's pwd_builtin prints
            // the_current_working_directory (builtins/cd.def
            // pwd_builtin; builtins/common.c:589), never the variable.
            // Route through the builtin's own session entry, exactly
            // like execute_pwd_with_io: the stored validated logical
            // cwd, the canonical spelling of a validated $PWD, else
            // the physical display. The shared --help gate lives in
            // the simple-command funnel (rubash#2753 CHECK_HELPOPT),
            // which this arm bypasses, so replay it here first: on a
            // help word the long help is the capture and the status is
            // EX_USAGE (2), exactly as the real dispatch would give.
            if let Some(row) = super::builtin_table::builtin_table_row("pwd") {
                if super::builtin_opt::help_opt_requested(row, &words[1..]) {
                    let mut out = Vec::new();
                    let _ = crate::builtins::help::print_builtin_help(row.name, &mut out);
                    self.last_command_substitution_status.set(Some(2));
                    return String::from_utf8_lossy(&out)
                        .trim_capture_terminator()
                        .to_string();
                }
            }
            // The #3349 logical-cache poison is confined to the comsub
            // fork (subst.c:7143 command_substitute) and this arm returns
            // before anything could re-read the clone's cache, so only
            // the status is taken.
            let mut out = Vec::new();
            let mut err = Vec::new();
            let status = crate::builtins::pwd::execute_with_env_and_io(
                words[1..].iter().map(String::as_str),
                &self.shell_state.env_vars,
                &self.shell_state.cwd,
                self.shell_state.logical_cwd.as_deref(),
                &mut out,
                &mut err,
            )
            .map(|outcome| outcome.status)
            .unwrap_or(1); // Vec<u8> writes are infallible
            let _ = std::io::stderr().write_all(&err);
            self.last_command_substitution_status.set(Some(status));
            return String::from_utf8_lossy(&out)
                .trim_capture_terminator()
                .to_string();
        }

        if word_slot == Some(ComsubWordSlot::Type)
            && words.get(1).map(String::as_str) == Some("-t")
            && words.len() >= 3
        {
            let mut subshell = self.command_substitution_executor();
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            if let Ok(status) = subshell.execute_type_with_io(&words[1..], &mut stdout, &mut stderr)
            {
                self.last_command_substitution_status.set(Some(status));
                return String::from_utf8_lossy(&stdout)
                    .trim_capture_terminator()
                    .to_string();
            }
        }

        if word_slot == Some(ComsubWordSlot::Kill) && words.get(1).map(String::as_str) == Some("-l")
        {
            if let Some(word) = words.get(2) {
                // The spec may reference variables set by a running trap
                // action ($(kill -l $BASH_TRAPSIG) in trap9.sub), so expand
                // before translating; a literal that names no signal keeps
                // the historical empty-output behavior.
                let expanded = self.expand_word(word);
                if let Some(signal) = crate::signals::translate_signal_for_platform(
                    self.shell_state.platform,
                    &expanded,
                ) {
                    self.last_command_substitution_status.set(Some(0));
                    return signal.to_string();
                }
                self.last_command_substitution_status.set(Some(1));
                return String::new();
            }
        }

        if word_slot == Some(ComsubWordSlot::Mktemp) {
            if let Some(path) = self.mktemp_command_substitution(&words) {
                return path;
            }
        }

        if let Some(output) = self.run_external_command_substitution(&words) {
            return output;
        }

        // No second mktemp dispatch here (redundancy R7): the in-process
        // attempt above already ran with these exact words; its decline
        // paths create nothing and are deterministic, and the external
        // attempt just declined too (it returns None for mktemp whenever
        // it must not claim the body), so a repeat call could only
        // reproduce the first result.

        // Fallback: run the source through the real parser/executor in a
        // subshell and capture stdout (function calls, pipelines, compound
        // commands that the special-case dispatch above does not cover).
        if let Some(output) = self.command_list_substitution_output(source, context, raw_source) {
            return output;
        }

        String::new()
    }

    pub(in crate::executor) fn command_substitution_cd_pwd_output(
        &self,
        source: &str,
    ) -> Option<String> {
        self.command_substitution_cd_pwd_output_impl(source)
    }

    fn command_substitution_cd_pwd_output_impl(&self, source: &str) -> Option<String> {
        let (left, right) = command_substitution_cd_pwd_shape(source)?;
        // Whether the target came from an explicit operand (vs the
        // operand-less $HOME arm): GNU's extra operand resolutions
        // (builtins/cd.def's `-'/CDPATH/cdable_vars steps) apply only to
        // operands — the operand-less branch pins lflag = 0 (cd.def:325).
        let mut operand_form = false;
        // rubash#2219: operand presence is a WORD question, not a text
        // question — the split (split_shell_words_with_quote_info) now
        // reports a quoted empty word, and the cases separate on what
        // expansion does to the word:
        //   * the raw word is already empty (`cd ""`, `cd ''`): the word
        //     exists but names nothing — GNU's cd refuses it as a null
        //     directory (builtins/cd.def:333). Decided here, before any
        //     expansion runs: decline to the real cd/pwd pair, which
        //     owns that verdict.
        //   * the word expands to nothing (`cd "$e"`, `cd $e`): quoted,
        //     that is again the null-directory refusal; unquoted, the
        //     word is removed entirely and the body is the operand-less
        //     $HOME move (cd.def:316). The two verdicts are the real
        //     builtin's to give — decline, as the set-but-empty HOME
        //     arm below already declines rather than drift.
        //   * an UNQUOTED word expands to text containing blanks: the
        //     real parse field-splits it (subst.c
        //     expand_word_list_internal), which can make the body a
        //     multi-operand cd — a shape this single-target model
        //     cannot express. Decline. (A quoted word never splits, so
        //     its blanks stay fast-path territory.)
        let target = if let Some((word, quoted)) = split_shell_words_with_quote_info(left.trim())
            .into_iter()
            .nth(1)
        {
            if word.is_empty() {
                return None;
            }
            // GNU subst.c expands the cd target with expand_string (parameter,
            // tilde) but not pathname expansion: `cd` takes a single directory,
            // so a glob pattern would be a literal path, not a match list.
            let expanded = self.expand_word(&word);
            // rubash#2211: this shortcut computes ONE thing — a pure
            // pathname resolution of the operand against the session
            // cwd. Operand forms whose GNU resolution is not that are
            // declined to the real executor (the fall-through below),
            // whose cd builtin owns them exactly:
            // - a leading `-` is cd's own syntax, never a pathname:
            //   `-` alone is the OLDPWD keyword, which substitutes
            //   $OLDPWD and PRINTS the destination into the capture
            //   (builtins/cd.def:341-352), and `-L`/`-P`/`-e` are
            //   options — bare `cd -P` is the operand-less $HOME move
            //   in physical mode, not a directory named "-P".
            // - a CDPATH-eligible relative name (not absolute, not
            //   dot-led) while CDPATH carries a nonempty unit: cd.def's
            //   step-5 search may land in a different directory and
            //   announces the found path (cd.def:356-383; the builtin's
            //   resolve_cdpath admission gates). An all-empty CDPATH
            //   tries only the as-spelled name in the session cwd with
            //   no announcement — the plain resolution computed here.
            // - an operand that expands to the empty string: GNU gives
            //   it dedicated non-resolution verdicts — a quoted empty
            //   word is the "null directory" error (cd.def:331-336),
            //   an unquoted empty expansion removes the operand
            //   entirely (the operand-less $HOME move) — and which one
            //   applies is a word-formation fact the expanded string
            //   alone cannot carry.
            if expanded.starts_with('-') || expanded.is_empty() {
                return None;
            }
            if cdpath_search_could_apply(&expanded, &self.shell_state.env_vars) {
                return None;
            }
            // rubash#2219: the unquoted-blank decline from the list
            // above — field splitting is a word-formation fact, so it
            // is decided here on the expanded text together with the
            // word's `quoted` flag.
            if !quoted && expanded.chars().any(|ch| ch == ' ' || ch == '\t') {
                return None;
            }
            operand_form = true;
            expanded
        } else {
            // GNU builtins/cd.def:316-322: the operand-less cd refuses only
            // a MISSING HOME (`dirname == 0`); a set-but-EMPTY value flows
            // on through make_absolute and lands on the cwd. Delegate that
            // case to the real cd/pwd pair (None = no fast path) so the
            // shortcut cannot drift from the builtin; only the missing case
            // takes the fast verdict (cd.def:320-321). (#754 family: one
            // HOME baseline per operation.)
            match self.shell_state.env_vars.get("HOME") {
                Some(home) if !home.is_empty() => home.clone(),
                Some(_) => return None,
                None => {
                    eprintln!("{}cd: HOME not set", self.parser_diagnostic_prefix());
                    self.last_command_substitution_status.set(Some(1));
                    return Some(String::new());
                }
            }
        };
        // The target (operand expansion or the $HOME value) is a
        // pathname from here on: fold a stored E400 pair to the raw
        // char so the existence probe and the failure diagnostics
        // name the real directory, exactly like the cd builtin's
        // resolve_target (rubash#3076).
        let target = crate::executor::substitution_metadata::fold_literal_char_escapes(&target);
        let target_display = target.clone();
        let target = shell_path_to_windows(&target, &self.shell_state.env_vars);
        // rubash#2211: a relative target anchors at the SESSION cwd —
        // the same join the cd builtin performs (builtins/cd.rs
        // execute_with_io) and every spawn performs via
        // Command::current_dir. GNU keeps exactly one cwd: cd moves the
        // process's (builtins/cd.def change_to_directory -> chdir), and
        // the child forked by subst.c:7143 command_substitute inherits
        // it, so a relative operand inside $( ) resolves against the
        // directory the shell most recently cd'd to. Under G-02 the
        // process cwd never moves after startup, so the bare
        // canonicalize this replaces resolved against the STARTUP
        // directory — after any earlier cd the shortcut failed (or
        // silently named the startup tree for `.`/`..`) while the
        // redirected and subshell forms, which run the real builtin in
        // the cloned executor, resolved correctly.
        let target = if target.is_absolute() {
            target
        } else {
            self.shell_state.cwd.join(&target)
        };
        let Some((path, is_dir)) = canonical_physical_dir(&target) else {
            // rubash#2211: with cdable_vars set, a bare name whose
            // pathname resolution failed can still be claimed by the
            // builtin's variable step (builtins/cd.def LCD_DOVARS;
            // resolve_cdable_vars) — decline so the real executor
            // runs it instead of taking the failure verdict here.
            if operand_form && self.cdable_vars_could_apply(&target_display) {
                return None;
            }
            // GNU's cd builtin reports the failure from inside the
            // substitution child too (`echo "$(cd nope && pwd)"` prints
            // `cd: nope: No such file or directory` with the enclosing
            // script's line prefix and yields status 1); the single-handle
            // shortcut must not swallow it (issue #485).
            eprintln!(
                "{}cd: {}: No such file or directory",
                self.parser_diagnostic_prefix(),
                target_display
            );
            self.last_command_substitution_status.set(Some(1));
            return Some(String::new());
        };
        if !is_dir {
            if operand_form && self.cdable_vars_could_apply(&target_display) {
                return None;
            }
            eprintln!(
                "{}cd: {}: Not a directory",
                self.parser_diagnostic_prefix(),
                target_display
            );
            self.last_command_substitution_status.set(Some(1));
            return Some(String::new());
        }
        // rubash#3788: the fast path's probe is canonicalize + is_dir —
        // the same pair the cd builtin used to probe with — and both
        // succeed on a directory without the search bit, while GNU's
        // real chdir refuses it with EACCES. The cd builtin's probe now
        // carries the access(2) check; this arm mirrors its verdict
        // instead of printing the logical display of a move that never
        // happened.
        if !crate::executor::path::directory_has_search_permission(&path) {
            eprintln!(
                "{}cd: {}: Permission denied",
                self.parser_diagnostic_prefix(),
                target_display
            );
            self.last_command_substitution_status.set(Some(1));
            return Some(String::new());
        }

        self.last_command_substitution_status.set(Some(0));
        // rubash#537: the physical directory renders in the same canonical
        // POSIX form the cd builtin binds into $PWD (bindpwd) — a raw
        // Windows path here would make `$(cd X && pwd)` disagree with the
        // very cd it embeds. The `//?/` extended-length prefix is stripped
        // BEFORE canonicalization so its `C:/…` tail lands in the same
        // /c/… domain.
        let display = path.to_string_lossy().replace('\\', "/");
        let display = display.strip_prefix("//?/").unwrap_or(&display);
        let physical_display = crate::executor::path::shell_pwd_display_path(display);
        if split_shell_words(right.trim()).len() > 1 {
            // `pwd -P` (the only multi-word spelling the shape gate
            // admits): the physical rendering is the verdict.
            return Some(physical_display.to_string());
        }
        // rubash#2220: bare `pwd` prints the logical $PWD the cd builtin
        // maintains (builtins/cd.def bindpwd; pwd_builtin echoes $PWD
        // verbatim) — the textual chain from the session's validated
        // logical cwd through the operand spelling — not the canonical
        // path: symlink components and a leading // survive in it
        // (`$(cd link && pwd)` prints the link path; `$(cd //etc &&
        // pwd)` keeps //etc). Render through the builtin's own chain
        // helpers so the shortcut cannot drift from the real cd/pwd
        // pair; the physical probe above still gates existence and
        // directory-ness, so a logical name for a missing directory is
        // never produced.
        // rubash#3348: the chain starts at the STORED logical cwd
        // (the cloned tcwd state), not at a re-derivation from the
        // $PWD variable — a forged $PWD that names no directory made
        // the old base fall back to the physical cwd and lose the
        // symlink spelling (`$(cd sub && pwd)` printed real/sub).
        let logical_display = crate::builtins::cd::logical_destination_display_from(
            self.shell_state.logical_cwd.as_deref(),
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
            std::path::Path::new(&target_display),
        );
        Some(crate::executor::path::shell_pwd_display_path(&logical_display).to_string())
    }

    /// rubash#2211: could the cd builtin's cdable_vars step
    /// (builtins/cd.def LCD_DOVARS; the builtin's resolve_cdable_vars in
    /// builtins/cd.rs) still claim this operand after its pathname
    /// resolution failed? Only a bare shell name (no slash) with
    /// cdable_vars set and a like-named variable present can be
    /// claimed; anything else takes the shortcut's own failure verdict,
    /// exactly as the builtin's fall-through reaches its error report.
    fn cdable_vars_could_apply(&self, operand: &str) -> bool {
        if operand.contains('/') || operand.contains('\\') {
            return false;
        }
        if !crate::executor::support_names::is_shell_name(operand) {
            return false;
        }
        crate::builtins::shopt::cdable_vars_enabled(&self.shell_state.env_vars)
            && self.shell_state.env_vars.get(operand).is_some()
    }

    fn command_list_substitution_output_typed(
        &self,
        source: &str,
        context: SubstitutionQuoteContext,
        body_text: &str,
    ) -> Option<SubstitutionOutput> {
        // The body was extracted from the current word; keep GNU's in-place
        // line counter so body diagnostics report the original script line
        // instead of restarting at 1 (subst.c comsub handling).
        let body_start_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok())
            .filter(|line| *line > 0)
            .unwrap_or(1);
        let (alias_spliced, comsub_marks, nested_comsubs) =
            self.comsub_body_alias_splice_extracted_marked(source);
        // Newline-terminated backtick body reader — see the run_ast path
        // (issue #515). The terminator is withheld when the body ends
        // with an active backslash: it would be quoted into a line
        // continuation instead of terminating (see
        // backtick_body_ends_with_active_backslash).
        let newline_terminated;
        let source: &str = if self.backtick_body_diagnostic.get()
            && !alias_spliced.ends_with('\n')
            && !backtick_body_ends_with_active_backslash(&alias_spliced)
        {
            newline_terminated = format!("{alias_spliced}\n");
            &newline_terminated
        } else {
            &alias_spliced
        };
        // rubash#1184 f6, layer 2: a backquote body that is itself
        // unclosed — the verdict scan over the extracted body reports
        // a pending matched-pair construct — is a BODY-parse error in
        // GNU, not a lenient execution. The body is parsed as its own
        // input (parse.y parse_comsub over the extracted text), so
        // its EOF verdict is the one the reader would give the body
        // standalone, reported through the `command substitution:`
        // diagnostic family (subst.c:7413 command_substitute's
        // parse_and_execute child): the substitution yields empty
        // with status 2 and the enclosing command line runs on. The
        // diagnostic line composes exactly like the reader path's
        // rendering (script_driver): the construct's open line when
        // the pair reports start_lineno (report_open), else the EOF
        // line, offset by the body's start line in the enclosing
        // script. Keyword pendings (`if` without `fi`) carry no
        // matched-pair verdict and fall through to the body's own
        // parser diagnostic below. Only old-style backquote bodies
        // carry the diagnostic flag; `$(` bodies are not gated here.
        if self.backtick_body_diagnostic.get() {
            if let Some(v) =
                crate::lexer::unclosed_input_close_char_posix(source, self.posix_mode_enabled())
            {
                let verdict_line = if v.report_open {
                    v.open_line
                } else {
                    v.eof_line
                };
                let line = body_start_line + verdict_line - 1;
                eprintln!(
                    "{}unexpected EOF while looking for matching `{}'",
                    self.comsub_eof_error_diagnostic(line),
                    v.close
                );
                self.record_run_diagnostic(
                    format!("unexpected EOF while looking for matching `{}'", v.close),
                    Some(line),
                );
                self.latch_command_substitution_parse_error();
                self.last_command_substitution_status.set(Some(2));
                return Some(SubstitutionOutput::readback(Vec::new(), 2, context));
            }
        }
        let tokens = crate::lexer::tokenize_comsub_body_marked(
            source,
            self.posix_mode_enabled(),
            body_start_line,
            true,
            &comsub_marks,
        );
        // GNU parse.y:3105 push_heredoc: HEREDOC_MAX applies inside the
        // substitution's own parse level too (parse.y:4524 resets the
        // pending counter at entry, the cap does not widen) — the 17th
        // pending heredoc is a fatal parse error reported before the body's
        // own EOF diagnostics could matter. The body tokenize parks the
        // condition with the outer line; abort the body here, the flag's
        // ExitCode(2) unwinds the rest of the script like any other
        // substitution parse error.
        if let Some(line) = crate::lexer::heredoc_overflow_line() {
            if std::env::var_os("RUBASH_DBG_543").is_some() {
                eprintln!("DBG543 consume at executor funsub site2 line={}", line);
            }
            if std::env::var_os("RUBASH_DBG_543").is_some() {
                eprintln!("DBG543 consume at executor comsub site1 line={}", line);
            }
            eprintln!(
                "{}maximum here-document count exceeded",
                self.parser_error_prefix_for_line(line)
            );
            self.last_command_substitution_parse_error.set(true);
            self.last_command_substitution_status.set(Some(2));
            return Some(SubstitutionOutput::readback(Vec::new(), 2, context));
        }
        // GNU parses the body as its own input (subst.c parse_and_execute)
        // and echoes the offending line verbatim (parse.y print_offending_line
        // over the body's shell_input_line) — thread the body text so the
        // near guard slices it instead of joining tokens (`( 1 + 2)x', not
        // `( 1 + 2 ) x', rubash#2677). Tokens are seeded at body_start_line,
        // so the offset maps them back to lines of the body text.
        let mut ast = crate::parser::parse_with_options(
            &tokens,
            crate::parser::ParseLoopOptions {
                source_text: Some(source.into()),
                source_line_offset: body_start_line - 1,
                ..crate::parser::ParseLoopOptions::default()
            },
        );
        normalize_comsub_body_statement_lines(&mut ast, &tokens);

        // GNU reports the body's syntax error (parse.y yyerror) even
        // though the enclosing command is what dies — emit the stored
        // diagnostic instead of silently swallowing it (case-pattern
        // `$(esac;x)` in comsub-posix6.sub).
        if self.report_comsub_body_error_if_any(&ast.commands, Some(body_text)) {
            return Some(SubstitutionOutput::readback(Vec::new(), 2, context));
        }

        // G-02: no process-cwd save/restore around the child — the comsub
        // executor is a clone whose session cwd field is independent, so a
        // `cd` in the body cannot move this session (or the process).
        let mut subshell = self.command_substitution_executor();
        if !nested_comsubs.is_empty() {
            subshell
                .shell_state
                .record_comsub_alias_newlines(nested_comsubs);
        }
        // rubash#815: the comsub frame is opened by the dispatch entries
        // (expand_command_substitution_with_context / the mut typed
        // dispatcher) — every route into this child executor passes one of
        // them, so no second frame is opened here.
        // GNU subst.c:7393-7404 (command_substitute child): the body runs
        // through parse_and_execute inside the forked child, whose top_level
        // setjmp turns a fatal word-expansion longjmp (FORCE_EOF/DISCARD)
        // into exit(EXECUTION_FAILURE) — 1. The 127 mapping lives only in
        // shell.c:1471 run_one_command, the `-c` TOP-LEVEL driver, which the
        // comsub child never runs. Mark the body so expansion_fatal_status
        // reports 1 here even when the session is `-c` (rubash#154 comsub
        // corner: `bash -c 'v=$(echo ${x:?})'` exits 1, not 127). The flag
        // lives in the clone's env only — the enclosing `-c` command keeps
        // the 127 mapping (direct fatals still exit 127), and the diagnostic
        // prolog stays driven by __RUBASH_IS_C (`bash: line 1:` inside the
        // child, GNU-measured).
        subshell
            .shell_state
            .env_vars
            .insert("__RUBASH_COMSUB_BODY".to_string(), "1".to_string());
        // GNU subst.c:7413 runs the body through parse_and_execute
        // ("command substitution"), whose reader bumps indirection_level
        // (builtins/evalstring.c:348) — every trace inside the substitution
        // child renders one PS4 level deeper (`++ echo hi` for
        // `v=$(echo hi; true)`, and the head line execute_cmd.c:4649 prints
        // for each simple command of the body). Pipeline-stage clones must
        // NOT inherit this bump, so it lives here at the body-reader
        // boundary, not in command_substitution_executor (rubash#254).
        subshell
            .shell_state
            .xtrace_indirection_level
            .set(subshell.shell_state.xtrace_indirection_level.get() + 1);
        // The body was alias-expanded at stream level by
        // comsub_body_alias_splice above (parse.y alias_expand_token on the
        // fresh input); the child must not expand those words a second time.
        if self.alias_expansion_enabled() || self.posix_mode_enabled() {
            subshell
                .shell_state
                .env_vars
                .insert("__RUBASH_ALIAS_STREAMED".to_string(), "1".to_string());
        }
        // GNU subst.c:7143 command_substitute: the forked child is a POSIX
        // subshell — every inherited non-ignored trap is reset (signals.c
        // restore/original dispositions via the fork; an `trap '' SIG`
        // ignore action survives) — and its exit path ALWAYS runs
        // run_exit_trap (subst.c:7340-7341 `rc = run_exit_trap ();
        // exit (rc);`), so an EXIT trap installed by the body runs there:
        // set directly, or indirectly through eval, a function, or a
        // sourced file (modernish fatal.sh installs `trap 'echo $PPID' 0`
        // via `command . "$MSH_AUX/fatal.sh"`, rubash#252). The previous
        // word-level gate ran the reset and the exit trap only when the
        // body text contained a literal `trap` word, so an EXIT trap set
        // by a sourced file never fired and the substitution read empty.
        // rubash#1133: the reset follows the `( )` child's errtrace rule
        // — bash's `-E` contract names command substitutions explicitly
        // ("an ERR trap is inherited by shell functions, command
        // substitutions, and commands executed in a subshell"), so
        // under `set -E` the child keeps the ERR action live and its
        // output (the trap's included) lands in the capture.
        crate::builtins::trap::reset_for_subshell_child(&mut subshell.shell_state.env_vars);
        // Keep the command source visible to BASH_COMMAND while the parsed
        // substitution body runs, including DEBUG trap actions.
        *subshell.shell_state.debug_trap_command.borrow_mut() = Some(source.trim().to_string());
        subshell.stdout_capture = Some(Vec::new());
        // GNU subst.c:7143 command_substitute: the substitution child's
        // stdout is the capture pipe, never the caller's fd 1. The forked
        // executor clones the parent's fd table, and since the compound
        // redirect binds landed there (4fe2a48f) an enclosing for/group
        // redirect surfaces as an fd-1 file binding that
        // apply_external_stdout_redirect delivered to external children —
        // their output bypassed the capture and landed in the outer
        // redirect target while the substitution read an empty pipe
        // (niubash shell-quirks Q16: inside
        // `for …; do out=$(cargo test 2>&1); …; done > summary.txt` the
        // failing round's output reached summary.txt and $out stayed
        // empty). Rebind fd 1 to the default Stdout endpoint — it resolves
        // to the active stdout_capture in write_fd_endpoint — rather than
        // removing the entry: in-shell writes consult fd_table[1] first and
        // a missing entry silently drops output. External children then hit
        // the stdout_capture pipe branch; body-level redirects rebind fd 1
        // on the child's own table. fd 2 stays inherited — $( ) does not
        // capture stderr (GNU subst.c:7149).
        subshell.fd_table.entries.insert(
            1,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(FdWriteEndpoint::Stdout),
                closed: false,
                dynamic: false,
            },
        );

        // GNU subst.c:7356-7359 command_substitute: without inherit_errexit
        // the substitution child runs `builtin_ignoring_errexit = 0` and
        // `change_flag ('e', FLAG_OFF)` — it clears the -e *flag itself*, so
        // an explicit `set -e` inside the body re-enables it (set-e.tests
        // `x=$(set -e; false; echo bad)` prints nothing). A suppression
        // counter would keep -e dead even after `set -e`. POSIX mode
        // enables inherit_errexit (set-e1.sub).
        let posix_mode = subshell
            .shell_state
            .env_vars
            .get("__RUBASH_POSIX_MODE")
            .map(String::as_str)
            == Some("1");
        let inherit_errexit = crate::builtins::shopt::option_enabled(
            &subshell.shell_state.env_vars,
            "inherit_errexit",
        );
        // Builtins inside the body that write the process stdout directly
        // consult the thread-local capture — which belongs to an enclosing
        // pipeline stage when this substitution runs inside one, leaking
        // the substitution's output into the stage's pipe. Give the body
        // its own thread-local capture and merge both buffers.
        // rubash#3401: arm the comsub conduit for the body span (the
        // clone's blocked-wait drain notices a parent-death delivery
        // and aborts the wait; the teardown below hands it back).
        subshell.comsub_drain_permit.set(true);
        // rubash#3387: the body runs in a forked child (GNU subst.c:7143
        // command_substitute) — its `times` reads from this body's entry
        // baseline. The guard lives for the body execution below and
        // pops when it ends.
        let _times_baseline = crate::executor::read_helpers::TimesBaselineGuard::enter(
            crate::executor::read_helpers::TimesBaselineKind::ComsubBody,
            subshell.shell_state.subshell_depth.get(),
        );
        let (captured, status) = crate::executor::shell_options::capture_stdout(|| {
            if dbg_trap_enabled() {
                eprintln!(
                    "[CS] body-pre trapEXIT={:?} reset={:?}",
                    subshell.shell_state.env_vars.get("__RUBASH_TRAP_EXIT"),
                    subshell.shell_state.env_vars.get("__RUBASH_TRAP_RESET")
                );
            }
            // rubash#3932: GNU runs the substitution body through
            // parse_and_execute in the forked child, whose single plain
            // command takes the fork-suppression mark
            // (evalstring.c:532-536 should_suppress_fork) and exports
            // live-1 (execute_cmd.c:5816-5817). The child's trap table
            // was reset above (reset_for_subshell_child, trap.c
            // reset_or_restore_signal_handlers), so a parent-set trap
            // does not block the mark while one armed inside the body
            // does — the seam re-checks at spawn time. Redirects block:
            // the comsub face passes subshell==0 to should_optimize_fork
            // (should_suppress_fork, evalstring.c:126).
            subshell.nofork_spawn_face_allows_redirects.set(false);
            subshell.nofork_spawn_body_walk_pending.set(true);
            subshell.nofork_spawn_body_candidate_pending.set(
                super::Executor::nofork_spawn_body_tail_ok(&ast.commands, false),
            );
            let result = if posix_mode || inherit_errexit {
                subshell.execute_ast(&ast)
            } else {
                // rubash#3605: GNU does NOT clear the flag model at the
                // comsub boundary — evalstring.c:496 stamps
                // CMD_IGNORE_RETURN on every body command while
                // comsub_ignore_return is held (execute_cmd.c:4616
                // raised it during the exempt command's expand_words).
                // Only a comsub spawned outside an exempt expansion
                // resets the counter.
                if subshell.comsub_ignore_return == 0 {
                    subshell.suppress_errexit = 0;
                }
                // rubash#1563: subst.c:7356-7360 — the child also clears
                // builtin_ignoring_errexit (and its own 'e' flag below),
                // so an inherited CMD_IGNORE_RETURN frame ends at the
                // substitution boundary.
                subshell.errexit_ignore_frame = 0;
                crate::builtins::set::set_shell_option(
                    &mut subshell.shell_state.env_vars,
                    "errexit",
                    false,
                );
                subshell.execute_ast(&ast)
            };
            if dbg_trap_enabled() {
                eprintln!(
                    "[CS] body-post trapEXIT={:?} reset={:?}",
                    subshell.shell_state.env_vars.get("__RUBASH_TRAP_EXIT"),
                    subshell.shell_state.env_vars.get("__RUBASH_TRAP_RESET")
                );
            }
            // GNU parse.y: a syntax error inside the substitution body is a
            // read-time failure of the ENCLOSING command — after this command
            // finishes the reader stops (`$( esac ; ...)` in a case pattern:
            // the `*)` arm prints, `echo we should not see this` is skipped).
            // The body ast carried a __RUBASH_PARSE_ERROR__ node past the
            // early command_has_parse_error screen, so propagate the child's
            // parse_error latch onto the parent's abort flag here.
            if subshell.parse_error_occurred {
                self.latch_command_substitution_parse_error();
                // rubash#2751: an inner substitution whose diagnostic
                // was already printed keeps this level silent too —
                // GNU prints one diagnostic for the whole nesting.
                if subshell.comsub_error_reported_out.get() {
                    self.last_command_substitution_error_reported.set(true);
                    self.comsub_error_reported_out.set(true);
                }
            }
            let mut status = command_substitution_result_status(result, subshell.exit_code);
            // Bash runs EXIT in the command-substitution child, so an
            // EXIT trap installed by the body contributes its output to
            // captured stdout (subst.c:7340 — unconditional run_exit_trap).
            if let Ok(exit_status) = subshell.run_exit_trap_for_status(status) {
                status = exit_status;
            }
            status
        });
        subshell.comsub_drain_permit.set(false);
        // rubash#3401 (face 1): hand a termsig death the conduit
        // recorded back to the parent for adjudication — re-queue the
        // raw signal so the parent's next boundary poll (ast_exec,
        // before the following command) takes it against the parent's
        // own trap table and dies in GNU order (EXIT trap first, then
        // death by the signal; jobs.c:3064 wait_for CHECK_TERMSIG).
        // The clone never adjudicates: its table was reset for the
        // subshell child. The mailbox is the chain through nesting —
        // an outer clone's own drain re-records the re-queued delivery
        // and its teardown re-queues it again, so the signal reaches
        // the top shell whatever the nesting depth.
        if let Some(sig) = subshell
            .comsub_termsig_pending
            .get()
            .or(subshell.termsig_death_pending)
        {
            self.handoff_comsub_termsig_to_parent(sig);
        }
        let mut output = subshell.stdout_capture.take().unwrap_or_default();
        output.extend_from_slice(&captured);

        // GNU subst.c:7143 command_substitute forks sharing the parent's
        // fd 0 — input the body consumed is gone for the caller too. The
        // child's cursor lives in its env clone; fold it back when both
        // sides still name the same FUNCTION_STDIN buffer.
        if let (Some(parent_input), Some(child_input)) = (
            self.shell_state.env_vars.get(FUNCTION_STDIN).cloned(),
            subshell.shell_state.env_vars.get(FUNCTION_STDIN).cloned(),
        ) {
            if parent_input == child_input {
                if let Some(child_offset) = subshell
                    .shell_state
                    .env_vars
                    .get(FUNCTION_STDIN_OFFSET)
                    .and_then(|value| value.parse::<usize>().ok())
                {
                    self.comsub_stdin_writeback.set(Some((
                        child_offset,
                        Self::function_stdin_fingerprint(&parent_input),
                    )));
                }
            }
        }

        let readback = SubstitutionOutput::readback(output, status, context);
        if readback.dropped_nul_bytes {
            self.warn_comsub_nul_bytes();
        }
        self.last_command_substitution_status
            .set(Some(readback.status));
        Some(readback)
    }

    /// Legacy String boundary for callers that still build AST words as text.
    /// `body_text` is the untrimmed extracted body, carried only for
    /// the body-error report (rubash#2785).
    fn command_list_substitution_output(
        &self,
        source: &str,
        context: SubstitutionQuoteContext,
        body_text: &str,
    ) -> Option<String> {
        self.command_list_substitution_output_typed(source, context, body_text)
            .map(|output| output.text_lossy())
    }

    pub(in crate::executor) fn command_substitution_executor(&self) -> Executor {
        let saved_thread_locale = crate::locale::snapshot_synced_thread_locale();
        // The fork copy: every mutable shell datum arrives through the
        // cloned state boundary (execute_cmd.c:1576 execute_in_subshell /
        // subst.c:7143 command_substitute), so new semantic fields are
        // isolated automatically — no per-field list to maintain.
        let mut shell_state = self.shell_state.clone();
        // GNU forks carry the parent's loop_level into the child, and the
        // substitution body / a simple pipeline element runs through
        // parse_and_execute there — NOT execute_in_subshell — so a
        // break/continue in the child is meaningful (no "only meaningful"
        // diagnostic) and ends only the child's own command list
        // (builtins/break.def check_loop_level; subst.c:7143
        // command_substitute). The clone cannot unwind the parent's live
        // loop frames, so the depth crosses as `inherited_loop_depth`:
        // execute_loop_control validates against it and ends the child's
        // list instead of raising Break into the parent (rubash#1064,
        // rubash#1065). Compound boundaries that DO pass
        // execute_in_subshell (execute_cmd.c:1642 resets loop_level) clear
        // it again at their own entry.
        shell_state.inherited_loop_depth =
            self.shell_state.loop_depth + self.shell_state.inherited_loop_depth;
        shell_state.loop_depth = 0;
        shell_state
            .subshell_depth
            .set(self.shell_state.subshell_depth.get() + 1);
        // rubash#1115: the substitution child reseeds RANDOM
        // (variables.c:1418-1423 get_random_number) — on the CLONE, so
        // the parent's sequence is untouched.
        shell_state.random_state.reseed_fresh();
        shell_state.in_command_substitution.set(true);
        // Mid-expansion error latches belong to the parent's in-flight word
        // expansion; the forked child starts with a clean slate (same as a
        // real fork, where no such rubash-internal latch exists).
        shell_state.arithmetic_expansion_error.set(false);
        shell_state.arithmetic_nonfatal_error.set(false);
        shell_state.arithmetic_fatal_error.set(false);
        shell_state.arithmetic_nounset_error.set(false);
        shell_state.arithmetic_last_error_category.set(None);
        shell_state.parameter_bad_substitution.set(false);
        shell_state.bad_substitution_discard_only.set(false);
        // rubash#3499: the forked child starts with a clean print
        // budget as well as a clean verdict.
        shell_state.bad_substitution_reported.set(false);
        // The substitution body is fresh parser input (subst.c:7143
        // command_substitute re-reads the collected text): GNU expands its
        // aliases at that read, so the driver's streamed-batch marker must
        // not reach the child's executor-level expansion.
        shell_state.env_vars.remove("__RUBASH_ALIAS_STREAMED");
        let mut fd_table = self.fd_table.saved_table();
        // GNU subst.c:7320 command_substitute: after the fork the child
        // installs the capture pipe with `dup2 (fildes[1], 1)` — fd 1
        // becomes a NEW open file description and inherits none of the
        // parent fd 1's dup2 aliases. Every caller of this constructor runs
        // its body against a fresh capture as the child's fd 1 (the
        // substitution buffer here; pipeline elements likewise get the pipe
        // bound to fd 1 first, execute_cmd.c:2702-2723), so the alias-
        // generation record a parent `1>&N` left on fd 1 must not survive
        // the boundary: a `Some(None)` record would route the body's plain
        // stdout writes to the REAL process stdout (escaping the capture,
        // rubash#368) and a `Some(gen)` record to the parent's capture
        // generation instead of this child's buffer (the #335 residue the
        // function-call fast path already clears — see
        // embedded_mutations.rs). Descriptor bindings on every OTHER fd
        // survive verbatim: GNU's fork keeps fd >= 3 at the parent's
        // binding, which is exactly what `{ v=$(cmd 3>&1 1>&4); } 4>&1`
        // needs (rubash#368).
        fd_table.stdout_alias_generation.remove(&1);
        Executor {
            shell_state,
            fd_table,
            exit_code: self.exit_code,
            parse_error_occurred: false,
            signal_discard_pending: false,
            errexit_unwind_pending: false,
            errexit_unwind_armed: false,
            errexit_suppressed_terminal: Cell::new(false),
            unit_signal_discard: false,
            unit_cancelled: false,
            unit_expansion_error_discard: false,
            termsig_death_pending: None,
            termsig_death_trap_status: None,
            // rubash#3401: the comsub conduit snapshot — the clone's own
            // trap table is reset for the subshell child below, so its
            // termsig_death_armed can never fire; snapshot the parent's
            // EXIT-armed bit here (OR the outer clone's snapshot, so a
            // nested comsub still knows the top shell is armed).
            comsub_drain_permit: Cell::new(false),
            comsub_parent_exit_armed: Cell::new(
                self.comsub_parent_exit_armed.get()
                    || crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "EXIT")
                        .is_some(),
            ),
            comsub_termsig_pending: Cell::new(None),
            comsub_untrapped_termsig_pending: Cell::new(None),
            // GNU exit.def bash_logout: subshells never source ~/.bash_logout
            // (subshell_environment check); inherit the parent's latch so a
            // subshell logout cannot double-source it either.
            bash_logout_sourced: true,
            shell_pid: self.shell_pid,
            // rubash#1095: a fork copy shares this process's pid, so the
            // spawn-realized BASHPID level carries over unchanged.
            bashpid_origin_depth: self.bashpid_origin_depth,
            owns_signal_mailbox: false,
            // rubash#2084: a fork copy holds no signal-policy share
            // and journals no umask — it is not a root session.
            owns_session_process_state: false,
            birth_process_umask: self.birth_process_umask,
            session_set_umask: None,
            is_process_exit_executor: false,
            arithmetic_last_error_expression: std::cell::RefCell::new(String::new()),
            arithmetic_last_eval_input: std::cell::RefCell::new(String::new()),
            assignment_command_name: None,
            getopts_optind_arith_fatal: false,
            defer_stage_time_report: false,
            pending_stage_time_report: None,
            defer_list_time_report: false,
            pending_list_time_reports: Vec::new(),
            parameter_assignment_failure: Cell::new(false),
            parameter_assignment_failure_prev_status: Cell::new(None),
            no_closing_brace_failure: Cell::new(false),
            tempenv_names: Vec::new(),
            tempenv_marks: Vec::new(),
            tempenv_bound_frames: Vec::new(),
            applying_temporary_assignments: false,
            tempenv_promoted_names: Vec::new(),
            tempenv_previous: HashMap::new(),
            tempenv_propagated_names: Vec::new(),
            function_tempenv_names: Vec::new(),
            evalerror_pending: Cell::new(false),
            nounset_force_eof: Cell::new(false),
            conditional_expansion_fatal: Cell::new(false),
            conditional_fatal_status: Cell::new(None),
            conditional_expansion_error_status: Cell::new(None),
            conditional_procsub_span_targets: Vec::new(),
            evalerror_subscript_pending: Cell::new(false),
            evalerror_failglob_pending: Cell::new(false),
            evalerror_arith_pending: Cell::new(false),
            evalerror_exit_toomany_pending: Cell::new(false),
            eval_list_depth: Cell::new(None),
            evalerror_line: Cell::new(None),
            command_expansion_failed: Cell::new(false),
            err_trap_fired_at_dispatch: Cell::new(false),
            exit_trap_ran: Cell::new(false),
            err_trap_armed_sample: Cell::new(None),
            evalerror_exec_depth: Cell::new(0),
            reader_command_line: Cell::new(None),
            break_failure_status: Cell::new(None),
            procsub_carrier_memo: std::cell::RefCell::new(HashMap::new()),
            // current_command_number rides shell_state (fork-copied); the
            // reader-list line marker and the -c suppression are reader
            // transients of the parent, not fork state.
            reader_last_list_line: Cell::new(None),
            command_string_mode: Cell::new(false),
            command_string_final_pending: Cell::new(false),
            exec_replace_final_frame: Cell::new(false),
            exec_replace_dispatch_stamp: Cell::new(0),
            root_line_span_run_armed: Cell::new(false),
            source_run_active: Cell::new(false),
            exec_replace_stamp_counter: Cell::new(0),
            exec_replace_stamp_hold: Cell::new(0),
            exec_replace_shlvl_snapshot: Cell::new(None),
            nofork_spawn_dispatch_stamp: Cell::new(0),
            nofork_spawn_stamp_counter: Cell::new(0),
            nofork_spawn_stamp_hold: Cell::new(0),
            nofork_spawn_body_candidate_pending: Cell::new(false),
            nofork_spawn_body_candidate: Cell::new(false),
            nofork_spawn_tail_chain: Cell::new(false),
            nofork_spawn_body_walk_pending: Cell::new(false),
            nofork_spawn_body_walk: Cell::new(false),
            nofork_spawn_face_allows_redirects: Cell::new(false),
            nofork_spawn_face_unconditional: Cell::new(false),
            nofork_spawn_face_child_trap_reset: Cell::new(false),
            respawn_payload_face: Cell::new(0),
            line_lex_locales: std::cell::RefCell::new(HashMap::new()),
            unit_lex_locale: std::cell::RefCell::new(None),
            line_lex_extquotes: std::cell::RefCell::new(HashMap::new()),
            ambient_line: Cell::new(None),
            err_trap_line: Cell::new(None),
            conditional_invert_pending: Cell::new(false),
            inside_compound_condition: Cell::new(false),
            inside_assignment_rhs: Cell::new(false),
            background_children: HashMap::new(),
            subshell_process_saves: Vec::new(),
            procsub_feed_handles: Vec::new(),
            procsub_stream_children: HashMap::new(),
            pending_job_completions: Vec::new(),
            pending_coproc_retirements: Vec::new(),
            pending_timed_coproc_reports: Vec::new(),
            timed_coproc_death_instants: std::collections::HashMap::new(),
            reap_prev_mark: Cell::new((0, None, 0)),
            execute_generation: Cell::new(0),
            foreground_wait_count: Cell::new(0),
            disposal_wait_count: Cell::new(0),
            disposal_prev_mark: Cell::new(0),
            pipe_read_drained_coprocs: Vec::new(),
            coproc_stderr_forwarders: HashMap::new(),
            assignment_output_process_substitutions: Vec::new(),
            assignment_input_process_substitution_files: Vec::new(),
            defer_locale_assignment_warnings: Cell::new(false),
            deferred_locale_assignment_binds: Vec::new(),
            external_dispatch_ran: Cell::new(false),
            dispatch_net_bound_fds: Vec::new(),
            pipestatus_write_absorbed: Cell::new(false),
            tempenv_pipestatus_state: None,
            command_scoped_procsub_input_fds: Vec::new(),
            conditional_output_procsubs: Vec::new(),
            current_conditional_redirects: None,
            pending_scalar_assignment: false,
            suppress_errexit: self.suppress_errexit,
            comsub_ignore_return: self.comsub_ignore_return,
            // rubash#1563: a fork copy inherits the parent's GNU frame
            // state verbatim (builtin_ignoring_errexit is process memory);
            // the parse_and_execute frame entries renumber with the
            // child's subshell_depth (+1 above), so an inherited frame
            // still compares current inside a pipeline element — GNU's
            // element child keeps the parent's parse_and_execute catch
            // (evalstring.c:423-450) and folds there. The command-
            // substitution child proper resets the ignore frame where it
            // clears the option (subst.c:7356-7360), at the body sites
            // below, not here.
            errexit_ignore_frame: self.errexit_ignore_frame,
            parse_and_execute_frames: self
                .parse_and_execute_frames
                .iter()
                .map(|depth| depth + 1)
                .collect(),
            command_builtin_depth: self.command_builtin_depth,
            builtin_wrapper_depth: self.builtin_wrapper_depth,
            compound_redirect_scope_depth: self.compound_redirect_scope_depth,
            compound_binder_saves: None,
            exec_walk_save_slots: Vec::new(),
            exec_scoped_redirect_walk_depth: self.exec_scoped_redirect_walk_depth,
            standard_path_scope: self.standard_path_scope.clone(),
            // rubash#2991: the fork copy inherits the DEBUG trap's
            // in-progress state verbatim, the way GNU's fork image
            // carries SIG_INPROGRESS — run_debug_trap fires only
            // while that bit is clear (trap.c:1272), reset_signal
            // clears only SIG_TRAPPED (`/* XXX - SIG_INPROGRESS? */`,
            // trap.c:1410), and the nofork path threads
            // `was_trap = running_trap` into parse_and_execute
            // (subst.c:7090). Resetting it here let the body's first
            // command re-fire the handler whenever functrace kept the
            // DEBUG action live in the child (reset_for_subshell_inner),
            // and the handler's own substitution forked another
            // cleared copy — unbounded re-entry (the filed hang).
            debug_trap_running: self.debug_trap_running,
            // debug_action_running stays false: it is this executor's
            // call-frame mark (the DEBUG action's own AST executing,
            // rubash#2969), and the child has no action frame — a
            // break/continue in the child's own loops is a plain loop
            // exit there (GNU prints the post-loop body verbatim).
            debug_action_running: false,
            suppress_debug_trap_verbose: std::cell::Cell::new(false),
            debug_trap_action_cache: std::cell::RefCell::new(None),
            runtime_parse_cache: std::cell::RefCell::new(RuntimeParseCache::new()),
            // WP-3: a command-substitution child never inherits the
            // debug session (DE-12: its frames are synthesized in a
            // later work package; stops stay on the owning executor).
            debug_driver: None,
            // WP-8: nor a pending syntax-unit identity — a child's
            // units are its own text, never the parent's file.
            debug_syntax_unit_file: None,
            line_session_env_value: std::cell::RefCell::new(None),
            file_session_env_value: std::cell::RefCell::new(None),
            pre_stamped_line: std::cell::Cell::new(false),
            expansion_probe_active: std::rc::Rc::new(std::cell::Cell::new(false)),
            return_trap_running: false,
            signal_trap_running: false,
            error_trap_running: false,
            exit_trap_running: false,
            // rubash#2824: a fork copy is a fresh GNU process image; the
            // parent's SEVAL_NOHIST unit depth never propagates — the
            // child's own units raise it as they run.
            nohist_parse_depth: std::cell::Cell::new(0),
            subshell_element_root_depth: std::cell::Cell::new(None),
            subshell_fork_collapse: std::cell::Cell::new(false),
            trap_saved_exit_value: None,
            trap_saved_exit_context: 0,
            // A forked child is a fresh GNU process image: the parent's
            // exec-replacement latch never propagates (a post-reset exec
            // always exits its own frame, so a live parent cannot carry it).
            exec_replaced: false,
            subshell_signal_death: None,
            fg_sigint_unwind: false,
            // rubash#2810: the fork copy is the same host run — it
            // inherits the cancellation token so a `$(while ...)` body
            // unwinds with the parent's run.
            cancel_token: self.cancel_token.clone(),
            stopped_loop_breaking: 0,
            // rubash#1175: a fork copy shares the parent shell's process;
            // it must never execve that process away.
            owns_process_image: false,
            emulated_child_depth: std::cell::Cell::new(0),
            source_nest_depth: 0,
            sigchld_notifications_pending: std::cell::Cell::new(0),
            // jobs.c:4607-4612: a comsub child (startup_state 2 +
            // SUBSHELL_COMSUB) never prints job-status notices, so the
            // fork copy starts with an empty notice list.
            pending_signal_notices: std::cell::RefCell::new(Vec::new()),
            wait_notice_pids: Vec::new(),
            host_internal_depth: std::cell::Cell::new(self.host_internal_depth.get()),
            debug_trap_function_line: None,
            last_command_substitution_status: Cell::new(None),
            // A forked comsub child starts with no in-flight parent word
            // expansion (same rule as last_command_substitution_status above).
            word_expansion_comsub_exit: Cell::new(None),
            comsub_stdin_writeback: Cell::new(None),
            pipeline_stdin_consumed: Cell::new(None),
            pipeline_stage_fds_pre_wired: std::cell::Cell::new(false),
            stage_dup_channel_payloads: std::cell::RefCell::new(Vec::new()),
            pipeline_stage_ordered_chunks: std::cell::RefCell::new(None),
            pipeline_final_stage: std::cell::Cell::new(false),
            pipeline_stage_pre_traced: std::cell::Cell::new(false),
            pipeline_stage_restricted_refused: std::cell::Cell::new(false),
            pipeline_stage_bad_substitution_discarded: std::cell::Cell::new(false),
            pipeline_stage_word_memo: std::cell::RefCell::new(None),
            pipeline_stage_added_errexit_suppression: std::cell::Cell::new(false),
            last_heredoc_warning_source: RefCell::new(None),
            heredoc_admission_declined_source: RefCell::new(None),
            comsub_leading_newlines: Cell::new(0),
            comsub_site_frame: Cell::new(None),
            comsub_site_mark: Cell::new(None),
            heredoc_warning_sites: RefCell::new(std::collections::HashSet::new()),
            heredoc_warning_sites_generation: Cell::new(0),
            current_shell_substitution_exit: Cell::new(self.current_shell_substitution_exit.get()),
            last_command_substitution_parse_error: Cell::new(false),
            last_command_substitution_error_reported: Cell::new(false),
            comsub_error_reported_out: Cell::new(false),
            last_command_substitution_parse_error_backtick: Cell::new(false),
            backtick_body_diagnostic: Cell::new(false),
            arith_fallback_comsub_body: Cell::new(false),
            parser_error_errexited: Cell::new(false),
            last_command_inverted: Cell::new(false),
            // rubash#846: a forked comsub child is a fresh GNU frame with no
            // :1831-equivalent — an inner compound's own redirect failure is
            // status 1, never flipped (`x=$(! { :; } > bad)` is 1). The child
            // starts clean and anything it sets stays inside (separate
            // Executor); the parent never observes it.
            compound_redirect_failed: Cell::new(false),
            noclobber_prepared_targets: std::cell::RefCell::new(std::collections::HashSet::new()),
            pending_preopened_redirects: std::cell::RefCell::new(std::collections::HashMap::new()),
            preopened_pending_preserved_once: std::cell::Cell::new(false),
            preopened_generation: std::cell::Cell::new(0),
            open_files_limit_snapshot: std::cell::Cell::new(None),
            cwd_anchor_verdict_memo: std::cell::RefCell::new(None),
            redirect_probe_verdicts: std::cell::RefCell::new(std::collections::HashMap::new()),
            exit_jump_pending: Cell::new(false),
            run_diagnostics: std::cell::RefCell::new(None),
            errexit_status_converted: Cell::new(false),
            posix_special_status_converted: Cell::new(false),
            exec_do_redirections_failed: Cell::new(false),
            timed_dispatch_depth: Cell::new(0),
            timed_root_redirect_failure: Cell::new(false),
            timed_err_owned_by_body: Cell::new(None),
            special_builtin_failed: Cell::new(false),
            last_builtin_write_failed: Cell::new(false),
            external_write_diagnosed: Cell::new(false),
            alias_introduced_words: Cell::new(0),
            redirect_target_memo: RefCell::new(HashMap::new()),
            redirect_target_single_glob_match: RefCell::new(std::collections::HashSet::new()),
            redirect_target_arith_error: RefCell::new(std::collections::HashMap::new()),
            redirect_target_transport_spellings: RefCell::new(HashMap::new()),
            redirect_target_node_spellings: RefCell::new(HashMap::new()),
            assignment_expansion_memo: RefCell::new(HashMap::new()),
            alias_select_scan_memo: RefCell::new(None),
            fd_var_external_undo: Vec::new(),
            fd_var_deferred_closes: Vec::new(),
            fd_var_pending_closes: Vec::new(),
            fd_var_close_generation: 0,
            fd_var_apply_snapshot: self.fd_var_apply_snapshot.clone(),
            fd_var_pending_close_generation: 0,
            fd_var_close_restore: Vec::new(),
            deferred_varredir_closes: Vec::new(),
            read_deadline: None,
            read_timed_out: false,
            read_interrupted_signal: None,
            read_sigint_guard_armed: false,
            read_eof_no_delimiter: false,
            read_process_stdin_eof: false,
            read_delim_word_byte: None,
            read_edit_armed: false,
            read_edit_initial_text: None,
            read_edit_prompt: None,
            // rubash#1141: the fork copy reads the SAME staged input
            // stream as its parent (FUNCTION_STDIN crosses in the cloned
            // shell state), so its production timing crosses too — the
            // shared skipped-wait clock belongs to the stream, not to
            // either executor.
            timed_stdin: self.timed_stdin.clone(),
            stdout_capture: None,
            stderr_capture: None,
            // niubash#345: a command-substitution fork captures its stdout;
            // it must NOT inherit the outer pipeline producer's fd-1 stream
            // target. The pipeline stage helpers (execute_compound/
            // function/builtin_pipeline_stage) opt in explicitly after this
            // boundary.
            pipeline_stdout_stream: None,
            pipeline_stdin_stream: None,
            pipeline_stage_stderr_live: false,
            pipeline_stage_dead_pipe: false,
            pipeline_stage_feed_sigpipe: Cell::new(false),
            pipeline_stage_spawn_dead: Cell::new(false),
            external_stdio_outcome: None,
            external_stdio_piped_fallback: false,
            host_external_command_handler: None,
            own_input_bindings: std::collections::HashMap::new(),
            // A forked comsub child starts with no pending stdin fold:
            // the fold belongs to the parent's in-flight external
            // dispatch, whose child description the fork does not own.
            pending_stdin_fold: None,
            // rubash#2590: same boundary for own-binding folds — the
            // fork does not own the parent's in-flight carriers.
            pending_own_binding_folds: Vec::new(),
            #[cfg(windows)]
            elevation_handler: None,
            external_command_backend: self.external_command_backend,
            saved_thread_locale,
            // rubash#4205: the fork copy shares its parent's session
            // environment handle — exactly the sharing it had when the
            // view was the one process block (its body's mirror writes
            // landed there, attributed to the parent's G-03 journal, and
            // its readers saw the parent's writes). GNU subst.c:7143
            // command_substitute's child starts from the parent's
            // CURRENT environment at fork time, so a variable the parent
            // unset stays unset in it (rubash#182 — `unset LANG;
            // Y="$(dirname "D:/x")"` must not revive LANG through the
            // bare-$NAME fallback): the shared view carries the parent's
            // removal records, and nothing is restored at the copy's
            // Drop because nothing outside the session was written.
            session_env: self.session_env.clone(),
            // The fork copy's spawns never projected the lineage's
            // `__RUBASH_*` writes (its own G-03 journal stayed empty).
            session_env_owner: false,
            history_provider: self.history_provider.clone(),
            // The stamp ledger rides the same Rc the provider does (see
            // the field docs): a fork copy must not fork the stamps off
            // the parent's list.
            provider_stamp_ledger: self.provider_stamp_ledger.clone(),
        }
    }

    /// subst.c:6917 function_substitute: the bash-5.3 nofork command
    /// substitution `${ cmd; }` (funsub) runs the body with fd 1 captured
    /// to an anonymous file whose contents — trailing newlines stripped by
    /// read_comsub — become the substitution text
    /// (subst.c:7100-7107/7133-7136). `${| cmd; }` (valsub) captures
    /// nothing: the body's fd 1 stays the shell's own stdout and the
    /// substitution value is the body's final $REPLY (subst.c:7041-7045
    /// make_local_variable("REPLY"), 7112-7115 — the local binding dies
    /// with the unwind frame). Status in both forms:
    /// last_command_subst_status = the body's parse_and_execute result,
    /// and last_command_exit_value follows it outside POSIX mode
    /// (subst.c:7120-7122).
    ///
    /// Persistence: GNU runs the body in the CURRENT shell, so variable
    /// assignments, unsets and function definitions inside the body
    /// outlive the substitution. rubash's subshell executor forwards those
    /// mutations back (verified against WSL GNU Bash 5.3.0, probes
    /// target/p196/fresh/f4a.sh: `x=1; r=${ x=7; }` -> x=7,
    /// `${ unset y; }` -> y unset, `${ f2() {...}; }` -> f2 defined —
    /// all byte-identical to GNU). The parser-level admission
    /// (parser.h:85 FUNSUB_CHAR, and the required `;`/newline terminator
    /// before `}`) is enforced exactly; an escaped quote inside the body
    /// when the whole word is double-quoted (`"${ echo \"}\"; }"`) still
    /// mis-scans (documented gap).
    pub(in crate::executor) fn function_substitute(&self, body: &str, valsub: bool) -> String {
        let body = body.trim();
        if body.is_empty() {
            // subst.c:6931-6935: a body of only blanks is no command to
            // run; the substitution is empty with success status.
            self.last_command_substitution_status.set(Some(0));
            return String::new();
        }
        let start_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok())
            .filter(|line| *line > 0)
            .unwrap_or(1);
        let noncounting_newlines = self
            .shell_state
            .comsub_alias_newlines
            .get(body)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let tokens = crate::lexer::tokenize_comsub_body_marked(
            body,
            self.posix_mode_enabled(),
            start_line,
            true,
            noncounting_newlines,
        );
        // Same in-level HEREDOC_MAX fatality as the `$(` path above
        // (parse.y:3105 push_heredoc; parse.y:4524 resets the counter at
        // entry without widening the cap).
        if let Some(line) = crate::lexer::heredoc_overflow_line() {
            eprintln!(
                "{}maximum here-document count exceeded",
                self.parser_error_prefix_for_line(line)
            );
            self.last_command_substitution_parse_error.set(true);
            self.last_command_substitution_status.set(Some(2));
            return String::new();
        }
        let mut ast = crate::parser::parse(&tokens);
        normalize_comsub_body_statement_lines(&mut ast, &tokens);
        if ast.commands.iter().any(command_has_parse_error) {
            if let Some(command) = ast.commands.iter().find_map(command_parse_error_node) {
                self.report_command_parse_error(command);
            }
            self.latch_command_substitution_parse_error();
            self.last_command_substitution_status.set(Some(2));
            return String::new();
        }
        // G-02: no process-cwd save/restore (see the comsub site above).
        let mut subshell = self.command_substitution_executor();
        // rubash#815 profiler: the `${ ... }` funsub runs as "nofork comsub"
        // (subst.c:7101) — same independent fork-face frame as `$(...)`.
        let _profiler_comsub = super::profiler::enter_comsub();
        // GNU subst.c:7101 runs the funsub body through parse_and_execute
        // ("nofork comsub") → evalstring.c:348 indirection_level++, so the
        // body's traces render one PS4 level deeper (`${ echo cur; }` under
        // `set -x` prints `++ echo cur`). Same body-reader bump as
        // command_list_substitution_output_typed (rubash#254).
        subshell
            .shell_state
            .xtrace_indirection_level
            .set(subshell.shell_state.xtrace_indirection_level.get() + 1);
        let posix_mode = self.posix_mode_enabled();
        let inherit_errexit =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "inherit_errexit");
        let run_body = |subshell: &mut Executor| -> Result<(), ExecuteError> {
            if posix_mode || inherit_errexit {
                subshell.execute_ast(&ast)
            } else {
                // subst.c:7023-7029: without inherit_errexit the funsub
                // clears the -e flag for the body (same adjustment as
                // command_substitute's fork). rubash#3605: but the
                // CMD_IGNORE_RETURN flag model survives through
                // comsub_ignore_return (evalstring.c:496), so the
                // counter resets only outside an exempt expansion.
                if subshell.comsub_ignore_return == 0 {
                    subshell.suppress_errexit = 0;
                }
                // rubash#1563: subst.c:7356-7360 — the child also clears
                // builtin_ignoring_errexit (and its own 'e' flag below),
                // so an inherited CMD_IGNORE_RETURN frame ends at the
                // substitution boundary.
                subshell.errexit_ignore_frame = 0;
                crate::builtins::set::set_shell_option(
                    &mut subshell.shell_state.env_vars,
                    "errexit",
                    false,
                );
                subshell.execute_ast(&ast)
            }
        };
        // rubash#3401: arm the comsub conduit for the body span (same
        // mechanism as the `$( )` typed site above).
        subshell.comsub_drain_permit.set(true);
        // rubash#3387: the funsub body runs in a forked child (GNU
        // subst.c:7101 "nofork comsub") — its `times` reads from this
        // body's entry baseline. The guard lives for the body
        // execution below and pops when it ends.
        let _times_baseline = crate::executor::read_helpers::TimesBaselineGuard::enter(
            crate::executor::read_helpers::TimesBaselineKind::ComsubBody,
            subshell.shell_state.subshell_depth.get(),
        );
        let (result, captured) = if valsub {
            (run_body(&mut subshell), None)
        } else {
            subshell.stdout_capture = Some(Vec::new());
            let (thread_captured, result) =
                crate::executor::shell_options::capture_stdout(|| run_body(&mut subshell));
            let mut output = subshell.stdout_capture.take().unwrap_or_default();
            output.extend_from_slice(&thread_captured);
            (result, Some(output))
        };
        subshell.comsub_drain_permit.set(false);
        // rubash#3401 (face 1): hand a termsig death the conduit
        // recorded back to the parent — re-queue the raw signal so the
        // parent's next boundary poll adjudicates it (see the typed
        // site for the full note).
        if let Some(sig) = subshell
            .comsub_termsig_pending
            .get()
            .or(subshell.termsig_death_pending)
        {
            self.handoff_comsub_termsig_to_parent(sig);
        }
        if subshell.parse_error_occurred {
            self.latch_command_substitution_parse_error();
            // rubash#2751: propagate "already reported" (see the typed
            // comsub site) so nested failures print one diagnostic.
            if subshell.comsub_error_reported_out.get() {
                self.last_command_substitution_error_reported.set(true);
                self.comsub_error_reported_out.set(true);
            }
        }
        let status = command_substitution_result_status(result, subshell.exit_code);
        self.last_command_substitution_status.set(Some(status));
        match captured {
            Some(bytes) => crate::executor::substitution_metadata::bytes_to_shell_text(&bytes)
                .trim_capture_terminator()
                .to_string(),
            // valsub: the value is the body's final $REPLY, quote-protected
            // the way comsub output is (subst.c:7113 comsub_quote_string).
            None => protect_command_substitution_output(&substitution_result_visible_text(
                subshell
                    .shell_state
                    .env_vars
                    .get("REPLY")
                    .map(String::as_str)
                    .unwrap_or(""),
            )),
        }
    }

    /// y.tab.c:7191 parse_string_to_command (SEVAL_ONECMD, whole-string
    /// consumption) plus builtins/evalstring.c:199 can_optimize_cat_file:
    /// the `$(< file)` shortcut admits only a body that parses as exactly
    /// one simple command with no words, no assignments, and exactly one
    /// fd-0 r_input_direction. Anything else (trailing words, extra or
    /// non-input redirections, `;` lists, parse errors) returns None so the
    /// body reaches the real parser/executor below. The admission parse
    /// uses the real lexer/parser, not a text heuristic, so nested
    /// substitutions in the operand (`$(< $(echo f))`) and comment quirks
    /// (`$(< f # c)` is a read-time EOF error, not a cat) behave exactly as
    /// the fallback parse would. Returns the dequoted redirect target word
    /// and the raw (quote-carrying) form used for quote-state decisions.
    fn comsub_cat_file_target(&self, source: &str) -> Option<(String, String)> {
        let start_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok())
            .filter(|line| *line > 0)
            .unwrap_or(1);
        let tokens =
            crate::lexer::tokenize_comsub_body(source, self.posix_mode_enabled(), start_line, true);
        let ast = crate::parser::parse(&tokens);
        let [command] = ast.commands.as_slice() else {
            return None;
        };
        if command_has_parse_error(command) {
            return None;
        }
        if !command.words.is_empty() || !command.assignments.is_empty() {
            return None;
        }
        let [redirect] = command.redirects.as_slice() else {
            return None;
        };
        if redirect.kind != crate::parser::RedirectKind::Input {
            return None;
        }
        if redirect.fd.is_some_and(|fd| fd != 0) {
            return None;
        }
        Some((
            redirect.target.clone(),
            redirect.target_metadata.raw.clone(),
        ))
    }

    /// Render bytes read by the `$(< file)` quick-read. GNU reads them
    /// through read_comsub (subst.c:6682), whose byte loop drops NULs and
    /// warns once (subst.c:6720-6729) rather than validating UTF-8; the
    /// surviving bytes use the same shell-text carrier as every other
    /// substitution capture. Trailing capture terminators are removed by
    /// the caller-visible conversion below.
    fn comsub_quickread_bytes_output(&self, bytes: &[u8]) -> String {
        self.last_command_substitution_status.set(Some(0));
        if bytes.contains(&0) {
            self.warn_comsub_nul_bytes();
            let bytes: Vec<u8> = bytes.iter().copied().filter(|byte| *byte != 0).collect();
            return bytes_to_shell_text(&bytes)
                .trim_capture_terminator()
                .to_string();
        }
        bytes_to_shell_text(bytes)
            .trim_capture_terminator()
            .to_string()
    }

    /// Runs the admitted `$(< file)` body: builtins/evalstring.c:759
    /// open_redir_file on the redirect operand. Expansion follows
    /// redir.c:298 redirection_expand — expand_words_no_vars on the single
    /// word: an unquoted expansion field-splits its output, unquoted glob
    /// characters (or glob characters produced by an unquoted expansion)
    /// pathname-expand, and zero or several resulting words return NULL,
    /// which open_redir_file reports as redirection_error (r,
    /// AMBIGUOUS_REDIRECT, 0) with the dequoted word text (redir.c:168-174
    /// redirection_error falls back to redirectee.filename->word). A single
    /// word is opened with open(2); failure prints internal_error
    /// ("%s: %s", fn, strerror (errno)) and the substitution yields empty
    /// output with EXECUTION_FAILURE (subst.c:7169-7173).
    fn comsub_cat_file_substitute(&self, target: &str, raw_word: &str) -> String {
        let ambiguity = |word: &str| -> String {
            let diagnostic = format!("{}{}: ambiguous redirect\n", self.error_prefix(), word);
            self.write_diagnostic_fd2(diagnostic.as_bytes());
            self.last_command_substitution_status.set(Some(1));
            String::new()
        };
        // A failed read reports exactly like the plain filesystem arm
        // below: path_error already formats "<word>: <strerror>" (and
        // maps the Windows wildcard-path EINVAL to the ENOENT text
        // Linux open(2) reports — posix_errors.rs), so it is the whole
        // internal_error payload; the substitution is empty, rc 1.
        let fail = |file_word: &str, error: std::io::Error| -> String {
            let payload =
                crate::posix_errors::message(&crate::posix_errors::path_error(file_word, error));
            let diagnostic = format!("{}{}\n", self.error_prefix(), payload);
            self.write_diagnostic_fd2(diagnostic.as_bytes());
            self.last_command_substitution_status.set(Some(1));
            String::new()
        };
        // redirection_expand materializes a process-substitution operand
        // as /dev/fd/N (subst.c process_substitute); the cat then reads the
        // substitution's output. Mirror that by running the substitution
        // and reading its captured stdout.
        if let Some(source) = target
            .strip_prefix("<(")
            .or_else(|| target.strip_prefix(">("))
            .and_then(|target| target.strip_suffix(')'))
        {
            let mut subshell = self.command_substitution_executor();
            let content = subshell
                .process_substitution_output(source)
                .unwrap_or_default();
            self.last_command_substitution_status.set(Some(0));
            return content.trim_capture_terminator().to_string();
        }
        let posix_no_glob = self.posix_mode_enabled();
        let quote_state = RedirectionWordQuotes::scan(raw_word);
        let expanded = strip_matching_quotes(&self.expand_word(target)).to_string();
        // Field split only output that came from an unquoted expansion; a
        // quoted or literal word is one field even when it contains IFS
        // characters.
        let fields = if quote_state.unquoted_expansion {
            self.field_split_values(&expanded)
        } else {
            vec![expanded]
        };
        // Pathname expansion: unquoted glob characters in the word, or glob
        // characters produced by an unquoted expansion (pathexp.c
        // unquoted_glob_pattern_p walks the word's quoting); posixly_correct
        // disables globbing for the operand (evalstring.c:763-766
        // open_redir_file sets disallow_filename_globbing).
        let glob_allowed =
            !posix_no_glob && (quote_state.unquoted_glob_char || quote_state.unquoted_expansion);
        let mut words: Vec<(String, bool)> = Vec::new();
        for field in fields {
            if glob_allowed && !field.is_empty() {
                match glob::pathname_expand_word(
                    &field,
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                    &self.open_fds(),
                ) {
                    glob::PathnameExpansion::Matches(matches) => {
                        words.extend(matches.into_iter().map(|matched| (matched, true)));
                    }
                    glob::PathnameExpansion::NoMatch | glob::PathnameExpansion::Fail(_) => {
                        words.push((field, false));
                    }
                }
            } else {
                words.push((field, false));
            }
        }
        // redirection_expand returned NULL: zero words (empty unquoted
        // expansion) or several words (field split / glob match).
        let [(file_word, from_glob_match)] = words.as_slice() else {
            return ambiguity(&super::expand_word::redirect_operand_literal(
                strip_matching_quotes(target),
            ));
        };
        // The finalized word is a FILENAME from here on: GNU
        // open_redir_file (builtins/evalstring.c:759) opens the
        // expanded word verbatim, so strip CTLESC (\x11), decode
        // word-position carriers, and fold any carrier pair it
        // carries through the shared name-boundary gate + decoder
        // (subst.c:12645-12688 / 4807 dequote_string, rubash#3104).
        // Glob matches already hold literal disk names.
        // Whether the word carried transport is recorded before the
        // fold (rubash#3104 p23): the folded string cannot tell a
        // byte char from a genuine char of the same code point, so a
        // high-byte name must probe as raw bytes here.
        let dequoted_file_word;
        let pre_fold_word: &str = if *from_glob_match {
            file_word
        } else {
            dequoted_file_word = super::expand_word::redirect_operand_pre_fold_dequoted(file_word);
            &dequoted_file_word
        };
        let file_word_had_transport =
            crate::executor::markers::contains_decodable_transport(pre_fold_word);
        // rubash#3372: the byte spelling is computed from the pre-fold
        // word — folding first and converting afterwards
        // (path_buf_from_folded_name) cannot tell a folded byte char
        // from a genuine char of the same code point, so a name mixing
        // both (genuine `é` beside a raw byte 0x9C) misspelled the
        // genuine char as its single byte (see
        // `transport_name_spelling_bytes`). A pure raw-byte name
        // spelled the same either way; the mixed name is the face
        // this changes.
        let file_word_spelling = file_word_had_transport.then(|| {
            crate::executor::substitution_metadata::transport_name_spelling_bytes(pre_fold_word)
        });
        let folded_file_word =
            crate::executor::substitution_metadata::fold_literal_char_escapes(pre_fold_word);
        let file_word: &str = &folded_file_word;
        // Model the Linux open(dir, O_RDONLY)+read dance: open succeeds and
        // the first zread fails EISDIR, so read_comsub (subst.c:6700-6712)
        // returns NULL with EXECUTION_SUCCESS — a directory operand is
        // silent, empty, rc 0. Windows CreateFile on a directory would
        // surface "Permission denied" instead.
        let read_path = match file_word_spelling {
            Some(ref spelling) => {
                // rubash#3372: on unix the pre-fold byte spelling IS
                // the path (the redirect faces' transport_spelling_path
                // rule); off unix the folded string is already the
                // WTF-8 spelling, so the old folded route stands.
                #[cfg(unix)]
                {
                    use std::os::unix::ffi::OsStrExt;
                    std::path::PathBuf::from(std::ffi::OsStr::from_bytes(spelling))
                }
                #[cfg(not(unix))]
                {
                    let _ = spelling;
                    crate::executor::path::path_buf_from_folded_name(
                        &shell_path_to_windows(file_word, &self.shell_state.env_vars)
                            .to_string_lossy(),
                    )
                }
            }
            None => shell_path_to_windows(file_word, &self.shell_state.env_vars),
        };
        // A materialized input process substitution resolves to /dev/fd/N
        // (subst.c process_substitute + move_to_high_fd): the bytes live in
        // the fd table's ProcessSubstitution endpoint, not on disk. Reading
        // the path with fs would fail with ENOENT where GNU reads the fd.
        // The spelling judgment is the registry's fd-alias family
        // (redundancy audit R3/D6): this face used to strip only the
        // `/dev/fd/` prefix and parse the tail itself, so
        // `$(</proc/self/fd/N)` missed the fd table and fell to the
        // filesystem (ENOENT on Windows, where GNU reads the fd), while
        // `/dev/fd/+3` was accepted here even though GNU rejects that
        // spelling on every face.
        if let Some(fd) = crate::special_paths::fd_alias_target(file_word) {
            let enoent =
                || std::io::Error::new(std::io::ErrorKind::NotFound, "No such file or directory");
            // GNU open_redir_file performs the plain open(fn, O_RDONLY)
            // (builtins/evalstring.c:780); for an fd spelling on a
            // HAVE_DEV_STDIN/HAVE_DEV_FD host the kernel resolves that
            // open against the descriptor. A closed or absent descriptor
            // therefore fails in the OPEN with ENOENT — the spelling must
            // never fall through to the host filesystem (on Windows that
            // path maps /dev/stdin to CONIN$, which is the console rather
            // than STD_INPUT_HANDLE and blocks even when fd 0 is a pipe,
            // a file, or NUL).
            if self.fd_table.is_closed(fd) {
                return fail(file_word, enoent());
            }
            // A socket's magic-link open fails ENXIO before any stream
            // service (rubash#2276; fd_alias_spelling_open_error owns the
            // endpoint-kind judgment).
            if let Some(error) = self.fd_alias_spelling_open_error(fd) {
                return fail(file_word, error);
            }
            if let Some((data, offset)) = self.fd_table.input_snapshot_bytes(fd) {
                if let Some(content) = data.get(offset..).map(<[u8]>::to_vec) {
                    return self.comsub_quickread_bytes_output(&content);
                }
            }
            // rubash#3964: the enclosing context's fd 0 can ride the
            // FUNCTION_STDIN channel instead of the fd table — a
            // pipeline stage's input for in-process stages (brace
            // groups, subshells), a function's stdin. Presence of the
            // channel is the fd-0 binding (rubash#2111), shadowed by a
            // virtual or File fd-0 endpoint and never serving a closed
            // fd 0. This must precede the inherited-process-stdin serve:
            // FdTable::new seeds fd 0 as InheritedProcessStdin even when
            // the logical fd arrives through this channel.
            if fd == 0
                && self.virtual_fd_stdin_remaining(0).is_none()
                && !matches!(
                    self.fd_table.read_endpoint(0),
                    Some(FdReadEndpoint::File(_))
                )
                && self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
            {
                let text = self.comsub_cat_function_stdin_text();
                self.last_command_substitution_status.set(Some(0));
                return text.trim_capture_terminator().to_string();
            }
            // A regular-file endpoint re-opens through the magic link as
            // a fresh open file description at offset 0 (the #2256 alias
            // rule): `read a; x=$(</dev/stdin)` with stdin on a file
            // serves the whole file again instead of only the unread
            // tail. fd_alias_reopen_path also answers fd 0 and inherited
            // stdin dups. A failed fresh open falls through to the stream
            // serve, as the alias open does for an unlinked target.
            if let Some(path) = self.fd_alias_reopen_path(fd) {
                if let Ok(content) = fs::read(&path) {
                    return self.comsub_quickread_bytes_output(&content);
                }
            }
            // rubash#1952: a streamed procsub binds a live File endpoint
            // instead of a buffered one — pipes and other non-reopenable
            // File endpoints drain through their shared handle (reads to
            // EOF, the quick-read's defining semantics).
            if let Some(content) = self.fd_table.read_file_endpoint_bytes(fd) {
                return self.comsub_quickread_bytes_output(&content);
            }
            let drain_handle_bytes = |handle| -> std::io::Result<Vec<u8>> {
                let mut bytes = Vec::new();
                loop {
                    match crate::fd::read_some(handle, 65536) {
                        Ok(chunk) if chunk.is_empty() => break Ok(bytes),
                        Ok(chunk) => bytes.extend_from_slice(&chunk),
                        Err(error) if error.kind() == std::io::ErrorKind::IsADirectory => {
                            break Ok(bytes);
                        }
                        Err(error) if bytes.is_empty() => break Err(error),
                        Err(_) => break Ok(bytes),
                    }
                }
            };
            match self.fd_table.read_endpoint(fd) {
                Some(FdReadEndpoint::InheritedProcessStdin) => {
                    // fd 0 (and every dup carrying this endpoint) names
                    // the process stdin stream. A pipe cannot be
                    // re-opened, so GNU's magic-link open attaches to the
                    // same stream: drain it here and advance the shared
                    // cursor for a later `read`. Windows console input is
                    // the one source that needs the canonical line
                    // discipline; pipes, files already served above, and
                    // NUL take the raw handle drain.
                    let drained = if self.console_line_discipline_armed() {
                        self.disciplined_process_stdin_bytes()
                    } else {
                        drain_handle_bytes(crate::fd::process_std_handle(0))
                    };
                    match drained {
                        Ok(content) => return self.comsub_quickread_bytes_output(&content),
                        Err(error) => return fail(file_word, error),
                    }
                }
                Some(FdReadEndpoint::Directory) => {
                    return self.comsub_quickread_bytes_output(&[]);
                }
                Some(FdReadEndpoint::CoprocStdout { fd: file, .. }) => {
                    match drain_handle_bytes(file.handle) {
                        Ok(content) => return self.comsub_quickread_bytes_output(&content),
                        Err(error) => return fail(file_word, error),
                    }
                }
                _ => {}
            }
            if let Some(FdWriteEndpoint::File(file)) = self.fd_table.write_endpoint(fd) {
                if is_null_device(&file.path.to_string_lossy()) {
                    return self.comsub_quickread_bytes_output(&[]);
                }
            }
            // Every fd spelling is an open of the descriptor's alias,
            // never a filesystem fallback. If no endpoint above could
            // serve it (most importantly an unopened number), GNU's open
            // fails ENOENT.
            return fail(file_word, enoent());
        }
        // rubash#2359: there is deliberately NO net arm in this
        // ladder. GNU's $(<file) shortcut is optimize_cat_file
        // (subst.c:6666), reached from command_substitute
        // (subst.c:7165-7168), over open_redir_file
        // (builtins/evalstring.c:759) — a plain open(fn, O_RDONLY)
        // (evalstring.c:781) that never consults redir.c's
        // special-filename table, so a /dev/tcp|udp spelling fails
        // here ENOENT ("No such file or directory", substitution
        // status 1) even while a server answers on the port;
        // netopen (redir.c:611) belongs only to the redirection
        // faces proper. The #1904 ladder step this removes claimed
        // read_comsub collects "from the descriptor the netopen
        // produced" — its descriptor comes from open_redir_file,
        // and no netopen is involved; the arm made rubash CONNECT
        // where GNU errors (and block reading a UDP peer forever).
        // The spelling falls through to the plain filesystem read
        // below and fails there like any other unopenable name.
        // The remaining special classes in this ladder (the fd
        // table above, the null device, synthetic /proc content)
        // are plain-open-faithful: the OS open behind GNU's call
        // resolves those spellings itself on a HAVE_DEV_FD /
        // HAVE_DEV_STDIN build.
        // The null device reads as immediate EOF: empty, rc 0.
        if is_null_device(file_word) {
            self.last_command_substitution_status.set(Some(0));
            return String::new();
        }
        // Synthetic /proc content (registry-served snapshot bytes).
        // Before, Windows had no /proc file for the mapped path to
        // land on, so `$(</proc/meminfo)` silently read empty.
        if let Some(bytes) = crate::special_paths::synthetic_proc_content(file_word) {
            return self.comsub_quickread_bytes_output(&bytes);
        }
        // rubash#2211: the plain filesystem read anchors a relative
        // operand at the SESSION cwd, like every other comsub face
        // (glob above already expands against shell_state.cwd; GNU's
        // child inherits the shell's one cwd, subst.c:7143). The bare
        // read this replaces resolved against the process cwd, which
        // under G-02 stays at the startup directory — after any
        // earlier cd, `$(<file)` read (or failed to find) the startup
        // tree's file while `$(cat file)` read the current one.
        // The anchor is a resolution CONTEXT, not a concatenation: an
        // empty operand names nothing in any directory. GNU's
        // open_redir_file (builtins/evalstring.c:759) opens the
        // expanded word as spelled — open("", O_RDONLY) fails ENOENT
        // and internal_error reports ": No such file or directory"
        // with EXECUTION_FAILURE — while joining "" onto the session
        // cwd would manufacture the cwd directory itself and hand it
        // to the is_dir arm below (silent, rc 0). The empty word
        // therefore reaches the open attempt un-joined, exactly as
        // spelled, and fails there like any other unopenable name.
        // The pre-join form is the operand the anchored read below
        // spends; the joined spelling is the plain route's form.
        let operand_path = read_path.clone();
        let read_path = if read_path.is_absolute() || file_word.is_empty() {
            read_path
        } else {
            self.shell_state.cwd.join(&read_path)
        };
        if read_path.is_dir() {
            self.last_command_substitution_status.set(Some(0));
            return String::new();
        }
        // rubash#3268(a): the read itself spends the cwd anchor, in
        // the emulated-cat operand shape — a relative operand
        // escaping a deleted session cwd via `..` died on the joined
        // string, where GNU's open_redir_file (builtins/
        // evalstring.c:759) opens the word inside the forked comsub
        // child sitting in the cwd inode (subst.c:7143). Two shapes
        // around the route keep their existing modelling:
        // - The empty word stays on the plain read: it names nothing
        //   in any directory, and the anchor walk would substitute
        //   the anchor directory itself for it — it keeps its
        //   as-spelled ENOENT (see the join comment above).
        // - A directory the anchor walk reaches: its open succeeds
        //   and the read fails EISDIR, which is GNU's read_comsub
        //   shape (subst.c:6700-6712) — the is_dir arm above models
        //   it for spellings whose stat still resolves; the EISDIR
        //   mapping below models it for the anchored route, where
        //   the joined spelling's stat is dead.
        // The anchored read returns bytes. read_comsub consumes bytes
        // rather than validating UTF-8 (subst.c:6706-6719); the output
        // conversion above preserves non-UTF-8 bytes through the shell-text
        // carrier and applies read_comsub's NUL drop.
        let read = if file_word.is_empty() {
            fs::read(&read_path)
        } else {
            self.read_session_anchored(&operand_path, &read_path)
        };
        match read {
            Ok(bytes) => self.comsub_quickread_bytes_output(&bytes),
            Err(error) if error.kind() == std::io::ErrorKind::IsADirectory => {
                self.last_command_substitution_status.set(Some(0));
                String::new()
            }
            Err(error) => fail(file_word, error),
        }
    }
}

/// Quote-state scan of a raw (quote-carrying) redirection word: mirrors the
/// lexer-level quoting that GNU expand_words_no_vars sees — an unquoted `$`
/// or backtick starts an expansion whose output field-splits and
/// pathname-expands, and an unquoted `*`/`?`/`[` makes the word a glob
/// pattern (pathexp.c:66 unquoted_glob_pattern_p). Escaped and quoted
/// characters never count.
struct RedirectionWordQuotes {
    unquoted_expansion: bool,
    unquoted_glob_char: bool,
}

impl RedirectionWordQuotes {
    fn scan(raw_word: &str) -> Self {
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
fn extract_funsub_body_tail(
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

fn command_has_parse_error(command: &CommandNode) -> bool {
    command_parse_error_node(command).is_some()
}

fn command_parse_error_node(command: &CommandNode) -> Option<&CommandNode> {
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
fn command_parse_error_node_any(command: &CommandNode) -> Option<&CommandNode> {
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
fn command_word_texts<'a>(command: &'a CommandNode) -> Vec<&'a str> {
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
fn command_substitution_body_is_trivial(source: &str) -> bool {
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
fn comsub_first_word(source: &str) -> Option<&str> {
    let first = source.trim_start().split_whitespace().next()?;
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

fn strip_command_substitution_comments(source: &str) -> String {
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

fn restore_old_style_backtick_markers(value: &str) -> String {
    value
        .replace(DATA_DOLLAR, "$")
        .replace(crate::executor::markers::DATA_BACKTICK, "`")
        .replace(crate::executor::markers::PROTECTED_BACKSLASH, "\\")
        .replace(crate::executor::markers::DATA_BACKSLASH, "\\")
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

fn command_substitution_result_status(result: Result<(), ExecuteError>, exit_code: i32) -> i32 {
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
fn canonical_physical_dir(target: &std::path::Path) -> Option<(std::path::PathBuf, bool)> {
    crate::fd::windows_impl::canonical_physical_dir(target)
}

#[cfg(unix)]
fn canonical_physical_dir(target: &std::path::Path) -> Option<(std::path::PathBuf, bool)> {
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
fn cdpath_search_could_apply(operand: &str, env_vars: &crate::shell::var_table::VarTable) -> bool {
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
