mod command;
use command::layout_command;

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
pub(super) fn layout_command_list(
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
