use super::*;

mod compounds;

use compounds::{
    and_or_list_source_text, arithmetic_command_source_text, background_command_source_text,
    case_command_source_text, conditional_command_source_text, coproc_command_source_text,
    for_command_source_text, function_command_source_text, if_command_source_text,
    inverted_command_source_text, loop_command_source_text, pipeline_command_source_text,
    select_command_source_text, subshell_command_source_text, time_command_source_text,
};
pub(in crate::executor) use compounds::{
    append_source_redirects, bash_job_stage_commands, case_command_head_source_text,
    flat_subshell_region_source_text, push_command_separator,
};

// rubash#2388: heredoc rendering for the respawn text renderer. GNU's
// printer emits a heredoc's HEADER inline in the redirect list and
// defers its BODY past the whole command line — past `|', `&&'/`||'
// connectors and the `&' terminator — printing the collected bodies
// after the line (print_cmd.c print_redirection_list /
// print_heredoc_bodies / print_deferred_heredocs). This renderer
// dropped heredocs entirely (the headers live only in cmd.redirects
// as RedirectKind::HereDoc and no mirror field carries them), so a
// respawned async child re-parsed a body-less header-less command and
// the heredoc content vanished. The thread-locals below mirror
// print_cmd.c's deferred_heredocs queue: connector arms hold the
// queue while they render their elements, and the outermost render
// (or the list separator logic) flushes the bodies after the line.
thread_local! {
    static DEFERRED_HEREDOC_BODIES: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static HEREDOC_RENDER_HOLD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RENDER_ENDED_WITH_HEREDOC: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// RAII hold on the deferred-heredoc queue: while any hold is active,
/// rendered heredoc bodies queue instead of landing in the text, so a
/// connector arm can put its ` | ' / ` && ' / ` &' after the header
/// line and let the enclosing render flush the bodies past it.
struct HeredocRenderHold;

impl HeredocRenderHold {
    fn new() -> Self {
        HEREDOC_RENDER_HOLD.with(|hold| hold.set(hold.get() + 1));
        Self
    }
}

impl Drop for HeredocRenderHold {
    fn drop(&mut self) {
        HEREDOC_RENDER_HOLD.with(|hold| hold.set(hold.get() - 1));
    }
}

pub(in crate::executor) fn render_ended_with_heredoc() -> bool {
    RENDER_ENDED_WITH_HEREDOC.with(|flag| flag.get())
}

/// The node's OWN redirections printed the way print_redirection_list
/// walks them (print_cmd.c:1070, called from print_simple_command at
/// :1013 and from the make_command_string_internal switch tail for
/// compound commands): the ordered `redirects` list — the stdio mirror
/// fields only when the list is absent on a synthesized node
/// (collect_redirects parity) — each entry through the shared
/// print_redirection owner (print_cmd.c:1150,
/// [`crate::parser::ast_print::print_redirection_text`]) in list order,
/// and each here-document through its header/deferred-body correlation
/// (heredoc_redirect_info, the same index discipline the parser-side
/// printer keeps). Returns (redirect text parts, deferred heredoc
/// bodies) for attach_heredoc_bodies.
///
/// This replaced the mirror-field reconstruction
/// (redirect_in/out/err/append rendered in fixed fd order), which
/// re-implemented a subset of print_redirection and diverged from it:
/// it reordered the list (`2>&1 >f` printed `> f 2>&1` — a semantic
/// change when the text is re-parsed), split `&>`/`&>>` into
/// `> f 2>> f`, spelled dup/move/close wrong (`>&2` for `1>&2`,
/// `<&-` for `0>&-`), lost `<>`/`|`-clobber fidelity, and dropped
/// every redirect outside fds 0-2 (`3>&2-`, `{v}>f`) outright
/// (rubash#3539).
///
/// GNU print_cmd.c prints the command node's OWN redirection list. A
/// redirect cloned into this node by an enclosing compound's splice
/// (support_names::injected_group_redirect — the mark's own contract is
/// "NOT the command's own redirect") is fd-routing state, not text:
/// rendering it made trap-visible text inside `{ ...; } >>f 2>>f` read
/// `body_fn >> f 2>> f` where GNU reports `body_fn` (rubash#1872).
/// Every redirect-to-text funnel filters through here so no render of
/// the node can re-attach an ancestor's redirections.
fn own_redirect_parts(cmd: &CommandNode) -> (Vec<String>, Vec<String>) {
    let mut parts = Vec::new();
    let mut bodies = Vec::new();
    let mut heredoc_index = 0usize;
    for redirect in crate::parser::ast_print::collected_redirects(cmd).list {
        if crate::executor::support_names::is_injected_group_redirect(&redirect) {
            continue;
        }
        if redirect.kind == crate::parser::RedirectKind::HereDoc {
            let info =
                crate::parser::ast_print::heredoc_redirect_info(cmd, &redirect, heredoc_index);
            heredoc_index += 1;
            parts.push(crate::parser::ast_print::heredoc_header(&info));
            bodies.push(crate::parser::ast_print::heredoc_body_text(
                cmd.heredoc.as_deref(),
                &info,
            ));
        } else {
            parts.push(crate::parser::ast_print::print_redirection_text(&redirect));
        }
    }
    (parts, bodies)
}

/// Attach rendered heredoc bodies to `text`: queued while a connector
/// arm holds the render, otherwise appended after the command line
/// (and the render is marked as ending with a heredoc body, which the
/// separator/closer logic consults — a delimiter line admits only a
/// newline after it).
fn attach_heredoc_bodies(text: &mut String, bodies: Vec<String>) {
    if bodies.is_empty() {
        return;
    }
    if HEREDOC_RENDER_HOLD.with(|hold| hold.get()) > 0 {
        DEFERRED_HEREDOC_BODIES.with(|queue| queue.borrow_mut().extend(bodies));
        return;
    }
    text.push('\n');
    text.push_str(&bodies.join("\n"));
    RENDER_ENDED_WITH_HEREDOC.with(|flag| flag.set(true));
}

/// Flush the deferred queue into `text` (after the enclosing line).
/// Returns true when bodies were flushed.
fn flush_deferred_heredoc_bodies(text: &mut String) -> bool {
    let bodies = DEFERRED_HEREDOC_BODIES.with(|queue| std::mem::take(&mut *queue.borrow_mut()));
    if bodies.is_empty() {
        return false;
    }
    text.push('\n');
    text.push_str(&bodies.join("\n"));
    true
}

pub(in crate::executor) fn bash_command_text(cmd: &CommandNode) -> String {
    let mut parts = Vec::new();
    let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
    for (index, (name, value)) in cmd.assignments.iter().enumerate() {
        // GNU print_cmd.c print_simple_command prints each assignment
        // word's TEXT as lexed (rubash#202, ast_print.rs): the raw RHS
        // carries the source quotes, so `x="$(a) ($(b | cat))"` re-parses
        // as one assignment. The cooked value drops those quotes, which
        // corrupted respawned background children (rubash#1664: the
        // payload became `x=$(a) ($(b cat))`, a syntax error; rubash#1704:
        // a multi-line quoted value re-parsed as separate commands and a
        // quoted comsub lost its quotes in BASH_COMMAND and every other
        // text exposure). Prefer the raw RHS when the parser recorded
        // it; fall back to the cooked value (with the lexer's private
        // quoted-RHS marker stripped, so BASH_COMMAND never exposes
        // that sentinel). The raws are only trusted when they align with
        // the assignments; synthesized assignments carry no raw.
        let raw = raws_aligned
            .then(|| cmd.assignment_raws.get(index))
            .flatten()
            .filter(|raw| !raw.is_empty());
        let text = match raw {
            Some(raw) => format!("{name}={raw}"),
            None => {
                let value = value
                    .strip_prefix(crate::executor::markers::IFS_GLUE)
                    .unwrap_or(value);
                format!("{name}={value}")
            }
        };
        // GNU parse.y:4451/4632 (parse_comsub -> print_comsub) replaces every
        // `$()` body with the canonical print_cmd.c serialization at parse
        // time, so the enclosing command's BASH_COMMAND carries that form:
        // `v=$(echo    a   b)` exposes `v=$(echo a b)` and multi-clause
        // bodies expose the re-indented canonical text (rubash#274).
        parts.push(super::super::print_comsub::canonicalize_comsub_spans(&text));
    }
    let words = command_words_source_text_for_command(cmd);
    if !words.is_empty() {
        parts.push(words);
    }

    // print_cmd.c:1009-1014: after the words, print_simple_command runs
    // print_redirection_list over the node's OWN redirects — rendered
    // through the shared print_redirection owner (print_cmd.c:1150)
    // by own_redirect_parts; heredoc headers ride the redirect parts
    // with bodies attached after the joined line (rubash#2388).
    let (redirect_parts, heredoc_bodies) = own_redirect_parts(cmd);
    parts.extend(redirect_parts);

    let mut text = parts.join(" ");
    attach_heredoc_bodies(&mut text, heredoc_bodies);
    text
}

pub(in crate::executor) fn command_words_source_text_for_command(cmd: &CommandNode) -> String {
    let mut rendered = cmd
        .words
        .iter()
        .enumerate()
        .map(|(index, word)| command_word_source_text(index, word, &cmd.word_metadata))
        .collect::<Vec<_>>();

    for assignment in &cmd.compound_assignments {
        if let Some(index) = assignment.word_index {
            if let Some(word) = rendered.get_mut(index) {
                *word = compound_assignment_source_text(assignment);
            }
        }
    }

    rendered.join(" ")
}

pub(in crate::executor) fn command_words_source_text(
    words: &[String],
    metadata: &[WordMetadata],
) -> String {
    words
        .iter()
        .enumerate()
        .map(|(index, word)| command_word_source_text(index, word, metadata))
        .collect::<Vec<_>>()
        .join(" ")
}

fn command_word_source_text(index: usize, word: &str, metadata: &[WordMetadata]) -> String {
    let text = metadata
        .get(index)
        .filter(|metadata| metadata.value == *word && !metadata.raw.is_empty())
        .map(|metadata| metadata.raw.clone())
        .unwrap_or_else(|| shell_single_quote_assignment_value(word));
    // Every `$()` span in the word text is the canonical print_comsub
    // serialization in GNU (parse.y:4632), not the raw source text
    // (rubash#274).
    super::super::print_comsub::canonicalize_comsub_spans(&text)
}

fn compound_assignment_source_text(assignment: &crate::parser::CompoundAssignment) -> String {
    format!(
        "{}{}{}",
        assignment.name, assignment.operator, assignment.value
    )
}

pub(in crate::executor) fn bash_command_sequence_text(commands: &[CommandNode]) -> String {
    // print_cmd.c:1520-1529 semicolon(): GNU suppresses the `;' separator
    // when the printed command ends with `" &"` — after `&` the list
    // grammar admits only a newline_list (parse.y:1275/1290
    // `list1 '&' newline_list [list1]`; a `;' at list start is the
    // parse.y:1326 error arm). Joining a serialized `... &` command with
    // `"; "` produced `true &; while ...`, a syntax error that killed
    // every respawned background child whose enclosing script carried a
    // function definition (rubash#294: the async `kill $$` never ran, so
    // a trap-terminated `until` loop hung forever).
    let mut text = String::new();
    // rubash#2388: a part that ends with a heredoc delimiter line
    // takes the newline separator too — the delimiter must stand alone
    // on its line, so neither `; ' nor anything else may follow it
    // (print_cmd.c print_deferred_heredocs swallows the `;' for the
    // newline the same way).
    let mut prev_ended_with_heredoc = false;
    for part in commands.iter().map(bash_command_source_text) {
        let ended_with_heredoc = render_ended_with_heredoc();
        if part.trim().is_empty() {
            continue;
        }
        if !text.is_empty() {
            if text.ends_with('&') || prev_ended_with_heredoc {
                text.push('\n');
            } else {
                text.push_str("; ");
            }
        }
        text.push_str(&part);
        prev_ended_with_heredoc = ended_with_heredoc;
    }
    // The flag must describe THIS text for the separator/closer logic
    // of the enclosing arm (a trailing filtered-out part may have
    // reset it during its own render).
    RENDER_ENDED_WITH_HEREDOC.with(|flag| flag.set(prev_ended_with_heredoc));
    text
}

/// Whitelist raw-join render for BASH_COMMAND text (rubash#117
/// discipline): the twin of `try_render_literal_command` for words that
/// carry unquoted parameter expansions (`export BK_V$i=x`). When every
/// word's cooked text is byte-identical to its raw source, no raw holds a
/// `$(` span, no assignments/redirects/heredocs are present, and no
/// compound command shape is set, the full `bash_command_source_text`
/// pipeline provably returns `words.join(" ")`: the simple-command arm
/// renders assignments (absent here) plus per-word `metadata.raw` (equal
/// to the word by admission, and `canonicalize_comsub_spans` is the
/// identity without `$(`), joined with single spaces, with no redirects
/// to append and no compound-assignment overlay to apply. Any doubt falls
/// through to the full renderer. Owned `String` in and out.
pub(in crate::executor) fn try_render_raw_join_command(cmd: &CommandNode) -> Option<String> {
    if cmd.for_command.is_some()
        || cmd.pipeline_command.is_some()
        || cmd.and_or_list.is_some()
        || cmd.time_command.is_some()
        || cmd.background_command.is_some()
        || cmd.inverted_command.is_some()
        || cmd.arithmetic_command.is_some()
        || cmd.if_command.is_some()
        || cmd.loop_command.is_some()
        || cmd.conditional_command.is_some()
        || cmd.subshell_command.is_some()
        || cmd.select_command.is_some()
        || cmd.case_command.is_some()
        || cmd.coproc_command.is_some()
        || cmd.function_command.is_some()
        || cmd.brace_group.is_some()
    {
        return None;
    }
    if !cmd.assignments.is_empty()
        || !cmd.compound_assignments.is_empty()
        || cmd.redirect_in.is_some()
        || cmd.redirect_out.is_some()
        || cmd.append.is_some()
        || cmd.redirect_err.is_some()
        || cmd.redirect_err_append.is_some()
        || !cmd.redirects.is_empty()
        || cmd.heredoc.is_some()
        || !cmd.heredoc_redirects.is_empty()
        || cmd.here_string.is_some()
    {
        return None;
    }
    if cmd.words.is_empty() {
        return None;
    }
    for (index, word) in cmd.words.iter().enumerate() {
        // Mirror `command_word_source_text`'s own selection: the slow path
        // renders `metadata.raw` only when the recorded cooked value still
        // equals the word and the raw is non-empty; anything else takes the
        // `shell_single_quote_assignment_value` fallback, which this join
        // cannot reproduce.
        let raw_matches = cmd.word_metadata.get(index).is_some_and(|metadata| {
            !metadata.raw.is_empty() && metadata.raw == *word && metadata.value == *word
        });
        if !raw_matches {
            return None;
        }
        // `canonicalize_comsub_spans` short-circuits without `$(` and
        // leaves every other byte untouched, so the per-word slow-path
        // text is exactly `raw` here. Backticks take the same no-op
        // branch today, but admit strictly: a backtick span would still
        // render byte-identically, yet keeping it out costs nothing and
        // keeps the admission obviously sound.
        if word.contains("$(") || word.contains('`') {
            return None;
        }
    }
    Some(cmd.words.join(" "))
}

/// Whitelist fast render for BASH_COMMAND text (rubash#117 discipline):
/// when every word is fast-literal with `raw == word`, no compound command
/// shape is set, and no expandable structure exists, the full
/// `bash_command_source_text` pipeline provably returns `words.join(" ")`:
/// the simple-command arm renders assignments (absent here) plus
/// per-word `metadata.raw` (equal to the word by admission, and
/// `canonicalize_comsub_spans` is identity without `$(`), joined with
/// single spaces, and there are no redirects to append. Any doubt falls
/// through to the full renderer. Owned `String` in and out — no pointers,
/// no lifetime tracking, no way to render a stale or freed node.
pub(in crate::executor) fn try_render_literal_command(cmd: &CommandNode) -> Option<String> {
    if cmd.for_command.is_some()
        || cmd.pipeline_command.is_some()
        || cmd.and_or_list.is_some()
        || cmd.time_command.is_some()
        || cmd.background_command.is_some()
        || cmd.inverted_command.is_some()
        || cmd.arithmetic_command.is_some()
        || cmd.if_command.is_some()
        || cmd.loop_command.is_some()
        || cmd.conditional_command.is_some()
        || cmd.subshell_command.is_some()
        || cmd.select_command.is_some()
        || cmd.case_command.is_some()
        || cmd.coproc_command.is_some()
        || cmd.function_command.is_some()
        || cmd.brace_group.is_some()
    {
        return None;
    }
    if super::super::Executor::command_has_expandable_structure(cmd) {
        return None;
    }
    if cmd.words.is_empty() {
        return None;
    }
    for (index, word) in cmd.words.iter().enumerate() {
        if !super::super::assignment_helpers::is_expand_fast_literal_word(word) {
            return None;
        }
        let raw_matches = cmd
            .word_metadata
            .get(index)
            .is_some_and(|metadata| metadata.raw == *word);
        if !raw_matches {
            return None;
        }
    }
    Some(cmd.words.join(" "))
}

pub(in crate::executor) fn bash_command_source_text(cmd: &CommandNode) -> String {
    // rubash#2388: the outermost render of a command flushes the
    // heredoc bodies the connector arms deferred (print_cmd.c prints
    // them after the complete command line) and records whether the
    // text ends with a delimiter line, which the list separator and
    // closer logic consult.
    RENDER_ENDED_WITH_HEREDOC.with(|flag| flag.set(false));
    let mut text = bash_command_source_text_render(cmd);
    if HEREDOC_RENDER_HOLD.with(|hold| hold.get()) == 0 && flush_deferred_heredoc_bodies(&mut text)
    {
        RENDER_ENDED_WITH_HEREDOC.with(|flag| flag.set(true));
    }
    text
}

fn bash_command_source_text_render(cmd: &CommandNode) -> String {
    let mut text = if let Some(for_command) = &cmd.for_command {
        for_command_source_text(for_command)
    } else if let Some(pipeline_command) = &cmd.pipeline_command {
        pipeline_command_source_text(pipeline_command)
    } else if let Some(and_or_list) = &cmd.and_or_list {
        and_or_list_source_text(and_or_list)
    } else if let Some(time_command) = &cmd.time_command {
        time_command_source_text(time_command)
    } else if let Some(background_command) = &cmd.background_command {
        background_command_source_text(background_command)
    } else if let Some(inverted_command) = &cmd.inverted_command {
        inverted_command_source_text(inverted_command)
    } else if let Some(arithmetic_command) = &cmd.arithmetic_command {
        arithmetic_command_source_text(arithmetic_command)
    } else if let Some(if_command) = &cmd.if_command {
        if_command_source_text(if_command)
    } else if let Some(loop_command) = &cmd.loop_command {
        loop_command_source_text(loop_command)
    } else if let Some(conditional_command) = &cmd.conditional_command {
        conditional_command_source_text(conditional_command)
    } else if let Some(subshell_command) = &cmd.subshell_command {
        subshell_command_source_text(subshell_command)
    } else if let Some(select_command) = &cmd.select_command {
        select_command_source_text(select_command)
    } else if let Some(case_command) = &cmd.case_command {
        case_command_source_text(case_command)
    } else if let Some(coproc_command) = &cmd.coproc_command {
        coproc_command_source_text(coproc_command)
    } else if let Some(function_command) = &cmd.function_command {
        function_command_source_text(function_command)
    } else if let Some(brace_group) = &cmd.brace_group {
        let body = bash_command_sequence_text(&brace_group.body);
        // print_cmd.c:693-728 print_group_command: the closer is
        // `semicolon(); " "' before `}' — and semicolon()
        // (print_cmd.c:1520-1530) prints NOTHING when the accumulated
        // output ends with `" &"' or `\n' (only a newline_list may
        // follow `&': parse.y:1275/1290), so GNU spells a trailing
        // background command `{ ...cmd & }'. The unconditional `; }'
        // here rendered `{ ...cmd &; }' — unparseable — corrupting
        // every serialized function body that contains a
        // redirect-carrying brace group ending in `&' (the modernish
        // die trap's `{ { ...; } &; } 8<&0', rubash#2493) inside
        // respawned background children. push_command_separator is the
        // repo's #294/#2388 spelling of the same suppression: newline
        // after `&' or a heredoc delimiter line, `; ' otherwise.
        let mut text = format!("{{ {body}");
        push_command_separator(&mut text);
        text.push('}');
        text
    } else {
        // bash_command_text already appends the command's redirections;
        // routing it through append_source_redirects below would render
        // each one twice (`2> /dev/null 2> /dev/null`).
        return bash_command_text(cmd);
    };
    append_source_redirects(&mut text, cmd);
    text
}

#[cfg(test)]
mod literal_render_tests;
