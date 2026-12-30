use super::super::*;

#[cfg(windows)]
use super::super::command_registry::{comsub_front_slot, ComsubFrontSlot};

/// rubash#2502: stage 0's payload delivery plan — see
/// `Executor::stage0_alias_plan` for the adjudication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage0AliasPlan {
    /// Materialize the resolved payload onto this fd and fold the
    /// stage's measured consumption back onto it.
    Deliver(u32),
    /// The fd-0 winner is an alias-spelling open whose target
    /// re-opens fresh: the descriptor is never drained, so there is
    /// nothing to materialize and nothing to fold.
    FreshOpen,
}

pub(crate) fn command_is_compound_pipeline_stage(command: &CommandNode) -> bool {
    command.for_command.is_some()
        || command.if_command.is_some()
        || command.loop_command.is_some()
        || command.select_command.is_some()
        || command.case_command.is_some()
        || command.coproc_command.is_some()
        || command.subshell_command.is_some()
        || command.brace_group.is_some()
        || command.time_command.is_some()
        || command.arithmetic_command.is_some()
        || command.conditional_command.is_some()
        || command.inverted_command.is_some()
        || command.background_command.is_some()
}

/// niubash#383: `wc -w` (and the flagless words field) must count words over
/// the payload bytes the external wc would receive. It must NOT decode
/// through `crate::locale::decode_to_visible_text`: that is an internal-text
/// decoder, and a payload control byte (e.g. piped 0x11) is decoded as the
/// CTLESC carrier that consumes the following character — silently
/// miscounting (its output-side asserts were removed by #838, so nothing
/// trips any more).
pub(super) fn inline_wc_word_count(input: &str) -> usize {
    const ASCII_WHITESPACE: [u8; 6] = [b' ', b'\t', b'\n', 0x0B, 0x0C, b'\r'];
    crate::executor::substitution_metadata::shell_text_to_raw_bytes(input)
        .split(|byte| ASCII_WHITESPACE.contains(byte))
        .filter(|word| !word.is_empty())
        .count()
}

/// Whether a `trap` pipeline element installs an EXIT trap. Mirrors the
/// option parsing of builtins/trap.rs execute_with_io (`--` separator,
/// `-l`/`-p`/`-P` clusters): queries decline nothing. A single operand is a
/// reset-or-usage, and `-`/`0` actions clear — all in-stage no-ops on the
/// subshell-reset table — so only a real install naming EXIT (or 0) declines
/// the inline arm to the subshell stage (rubash#1104).
pub(super) fn trap_stage_installs_exit(command: &CommandNode) -> bool {
    let words: Vec<&str> = command.words.iter().skip(1).map(String::as_str).collect();
    let mut index = 0;
    if words.first() == Some(&"--") {
        index = 1;
    }
    while let Some(arg) = words.get(index) {
        if *arg == "--" {
            index += 1;
            break;
        }
        if !arg.starts_with('-') || *arg == "-" {
            break;
        }
        // A query flag (`-l` list, `-p`/`-P` print) or an invalid flag (the
        // builtin errors inline): never an install.
        if arg[1..].chars().any(|c| matches!(c, 'l' | 'p' | 'P')) {
            return false;
        }
        index += 1;
    }
    let Some((action, signals)) = words.get(index..).and_then(|rest| rest.split_first()) else {
        return false;
    };
    if signals.is_empty() || *action == "-" || *action == "0" {
        return false;
    }
    signals.iter().any(|signal| {
        let signal = crate::executor::parameter_decode::strip_matching_quotes(signal);
        signal.eq_ignore_ascii_case("EXIT") || signal == "0"
    })
}

/// Line selection for the inline `head` arms. GNU `head -n -N` prints all but
/// the last N lines, which a plain `usize` cannot represent, so the count
/// carries its sign.
pub(in crate::executor) enum HeadLineCount {
    First(usize),
    AllButLast(usize),
}

impl HeadLineCount {
    /// Apply the selection to transport text. Only `\n` (never a carrier byte)
    /// delimits lines, so the split stays byte-exact.
    pub(in crate::executor) fn apply(&self, input: &str) -> String {
        match *self {
            HeadLineCount::First(count) => input.split_inclusive('\n').take(count).collect(),
            HeadLineCount::AllButLast(count) => {
                let lines = input.split_inclusive('\n').collect::<Vec<_>>();
                lines[..lines.len().saturating_sub(count)].concat()
            }
        }
    }

    /// rubash#2029: the transport length of the prefix this selection
    /// consumes — GNU head reads exactly up to the end of the last line it
    /// prints (coreutils head.c copy_fd reads blocks but head_file seeks a
    /// regular file back to that boundary), so `head -1 <&3` leaves the
    /// shared open-file offset after line 1 and a later `cat <&3` continues
    /// there. Same unit as the stage input (`str` length), i.e.
    /// `pipeline_stdin_consumed`'s transport convention.
    pub(in crate::executor) fn consumed(&self, input: &str) -> usize {
        match *self {
            HeadLineCount::First(count) => {
                input.split_inclusive('\n').take(count).map(str::len).sum()
            }
            HeadLineCount::AllButLast(count) => {
                let lines = input.split_inclusive('\n').count();
                let keep = lines.saturating_sub(count);
                input.split_inclusive('\n').take(keep).map(str::len).sum()
            }
        }
    }
}

/// Parse the inline-representable `head` argument shapes into a line
/// selection, or `None` when the invocation must run the real external `head`.
///
/// niubash#708: the arm used to skip every `-…` word and then fall through
/// `head_line_count(...).unwrap_or(10)`, so a malformed, missing or negative
/// count silently printed the first ten lines with rc 0. Only the count forms
/// that this arm can reproduce faithfully keep the fast path: `-n N` / `-nN`
/// / `--lines=N` / `--lines N` / `-N` for a non-negative `N`, plus the GNU
/// negative form `-n -N` (all but the last N lines). `-c`/`--bytes`, any
/// unknown option, any operand and a missing count operand decline.
pub(in crate::executor) fn parse_head_line_count(args: &[String]) -> Option<HeadLineCount> {
    let mut count = None;
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        if arg == "--" {
            // A trailing operand (`head -n 2 -- f`) reads the file, not the
            // pipe; this arm only represents pipe input.
            return None;
        }
        let value = if arg == "-n" || arg == "--lines" {
            index += 1;
            args.get(index)?
        } else if let Some(value) = arg.strip_prefix("--lines=") {
            value
        } else if let Some(value) = arg.strip_prefix("-n") {
            value
        } else {
            let value = arg.strip_prefix('-')?;
            if value.is_empty() || !value.chars().all(|ch| ch.is_ascii_digit()) {
                return None;
            }
            count = Some(HeadLineCount::First(value.parse::<usize>().ok()?));
            index += 1;
            continue;
        };
        count = Some(parse_head_count_operand(value)?);
        index += 1;
    }
    Some(count.unwrap_or(HeadLineCount::First(10)))
}

pub(super) fn parse_head_count_operand(value: &str) -> Option<HeadLineCount> {
    let (negative, digits) = match value.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, value),
    };
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let count = digits.parse::<usize>().ok()?;
    Some(if negative {
        HeadLineCount::AllButLast(count)
    } else {
        HeadLineCount::First(count)
    })
}

pub(in crate::executor) fn translate_tr(input: &str, source: &str, target: &str) -> String {
    let (Some(source_chars), Some(target_chars)) =
        (inline_expand_tr_set(source), inline_expand_tr_set(target))
    else {
        return input.to_string();
    };
    // niubash#707 (same class as niubash#383): `input` is transport text, so
    // carrier bytes such as 0x0C and 0x1B travel as U+E000+U+E0xx marker
    // pairs. A set built from the real characters (`[:cntrl:]`, `[:space:]`)
    // never matches those pairs, so carried control bytes escaped translation.
    // Decode to exactly the bytes the external `tr` would receive, run set
    // membership on bytes, then re-encode so the output boundary decodes once.
    let decoded = crate::executor::substitution_metadata::shell_text_to_raw_bytes(input);
    // `inline_expand_tr_set` returns only ASCII for a representable set, so the
    // char->byte narrowing is exact.
    let source_bytes: Vec<u8> = source_chars.iter().map(|ch| *ch as u8).collect();
    let target_bytes: Vec<u8> = target_chars.iter().map(|ch| *ch as u8).collect();
    if source_bytes.is_empty() || target_bytes.is_empty() {
        // `tr a ''` is a coreutils usage error and `tr '' x` a no-op; the
        // guards keep the index arithmetic below panic-free either way.
        return crate::executor::substitution_metadata::bytes_to_shell_text(&decoded);
    }
    let translated: Vec<u8> = decoded
        .into_iter()
        .map(|byte| {
            source_bytes
                .iter()
                .position(|source_byte| *source_byte == byte)
                .map(|index| target_bytes[index.min(target_bytes.len() - 1)])
                .unwrap_or(byte)
        })
        .collect();
    crate::executor::substitution_metadata::bytes_to_shell_text(&translated)
}

/// Expands a `tr` set for the inline pipeline fast path. Returns `None` for
/// syntax it does not implement (unknown POSIX classes, `[x*n]` repeats,
/// backslash escapes, non-ASCII, reversed ranges) so callers can run the real
/// external `tr` instead of silently translating nothing.
pub(in crate::executor) fn inline_expand_tr_set(spec: &str) -> Option<Vec<char>> {
    if !spec.is_ascii() {
        return None;
    }
    let chars: Vec<char> = spec.chars().collect();
    let mut expanded = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '\\' => return None,
            '[' => {
                let class = spec[index..].strip_prefix("[:")?;
                let end = class.find(":]")?;
                expanded.extend(tr_class_chars(&class[..end])?);
                index += end + 4;
            }
            current if index + 2 < chars.len() && chars[index + 1] == '-' => {
                if current > chars[index + 2] {
                    // A reversed range is an error in real `tr`; let the
                    // external binary surface it instead of eating input.
                    return None;
                }
                expanded.extend(current..=chars[index + 2]);
                index += 3;
            }
            current => {
                expanded.push(current);
                index += 1;
            }
        }
    }
    Some(expanded)
}

pub(super) fn tr_class_chars(class: &str) -> Option<Vec<char>> {
    Some(match class {
        "alpha" => ('a'..='z').chain('A'..='Z').collect(),
        "digit" => ('0'..='9').collect(),
        "lower" => ('a'..='z').collect(),
        "upper" => ('A'..='Z').collect(),
        "space" => vec![' ', '\t', '\n', '\r', '\x0b', '\x0c'],
        "blank" => vec![' ', '\t'],
        "punct" => ('!'..='/')
            .chain(':'..='@')
            .chain('['..='`')
            .chain('{'..='~')
            .collect(),
        "xdigit" => ('0'..='9').chain('a'..='f').chain('A'..='F').collect(),
        "cntrl" => (0u8..=0x1f)
            .map(|byte| byte as char)
            .chain(['\x7f'])
            .collect(),
        "graph" => ('!'..='~').collect(),
        "print" => (' '..='~').collect(),
        _ => return None,
    })
}

#[cfg(test)]
mod inline_tr_tests {
    use super::*;

    #[test]
    fn translate_tr_maps_ranges_and_classes() {
        assert_eq!(translate_tr("Hello", "a-z", "A-Z"), "HELLO");
        assert_eq!(
            translate_tr("Hello World", "[:upper:]", "[:lower:]"),
            "hello world"
        );
        assert_eq!(translate_tr("a b c", "[:space:]", "-"), "a-b-c");
        assert_eq!(translate_tr("abc123", "[:digit:]", "#"), "abc###");
        assert_eq!(translate_tr("abc", "b", "x"), "axc");
    }

    #[test]
    fn unknown_tr_syntax_is_not_supported() {
        assert!(inline_expand_tr_set("[x*n]").is_none());
        assert!(inline_expand_tr_set(r"\n").is_none());
        assert!(inline_expand_tr_set("héllo").is_none());
        assert!(inline_expand_tr_set("[:bogus:]").is_none());
        assert!(inline_expand_tr_set("z-a").is_none());
        assert!(inline_expand_tr_set("a-z").is_some());
        assert!(inline_expand_tr_set("[:upper:]").is_some());
        assert!(inline_expand_tr_set("abc").is_some());
    }
}

/// rubash#761: a pipeline stage the streaming-tail OS-pipe spawner can serve
/// with stdio alone — no shell-side redirect, tempenv, heredoc, process
/// substitution, time prefix, inversion, or background/coproc modifier.
/// Anything else keeps the shell-aware sequential machine.
#[cfg(any(windows, unix))]
pub(super) fn pipeline_streaming_plain_stage(command: &CommandNode) -> bool {
    command.time_command.is_none()
        && command.redirect_out.is_none()
        && command.append.is_none()
        && command.redirect_in.is_none()
        && command.redirect_err.is_none()
        && command.redirect_err_append.is_none()
        && command.heredoc.is_none()
        && command.heredoc_redirects.is_empty()
        && command.here_string.is_none()
        && command.redirects.is_empty()
        && command.assignments.is_empty()
        && command.process_substitutions.is_empty()
        && !command.inverted
        && command.inverted_command.is_none()
        && command.background_command.is_none()
        && command.coproc_command.is_none()
        && !command_has_pipeline_process_substitution(command)
}

/// rubash#4925: a streaming tail may carry its own output-side redirections
/// (`> o`, `>> o`, `&> o`, `> o 2>&1`, `2> err`, etc., anything not altering
/// fd 0): a compound tail applies them once inside its subshell, and a simple
/// builtin tail routes its captured streams in `write_concurrent_pipeline_output`.
/// Anything that changes fd 0 or the body's shape still forces the sequential
/// executor.
pub(super) fn pipeline_streaming_tail_stage(command: &CommandNode) -> bool {
    command.time_command.is_none()
        && command.redirect_in.is_none()
        && command.heredoc.is_none()
        && command.heredoc_redirects.is_empty()
        && command.here_string.is_none()
        && command
            .redirects
            .iter()
            .all(|redirect| redirect.is_output_side() && redirect.fd != Some(0))
        && command.assignments.is_empty()
        && command.process_substitutions.is_empty()
        && !command.inverted
        && command.inverted_command.is_none()
        && command.background_command.is_none()
        && command.coproc_command.is_none()
        && !command_has_pipeline_process_substitution(command)
}

/// rubash#761: a streaming-tail PREFIX member — a plain external command (no
/// compound/subshel/brace shape, non-empty words). Prefix members are spawned
/// as real external children, so only `pipeline_streaming_plain_stage` plus
/// the external shape qualifies.
#[cfg(any(windows, unix))]
pub(super) fn pipeline_streaming_plain_external(command: &CommandNode) -> bool {
    !command.words.is_empty()
        && command.brace_group.is_none()
        && !command.subshell
        && command.subshell_command.is_none()
        && !command_is_compound_pipeline_stage(command)
        && pipeline_streaming_plain_stage(command)
}

pub(super) fn command_has_non_concurrent_pipeline_redirects(
    command: &CommandNode,
    index: usize,
    pipeline_len: usize,
) -> bool {
    if command.redirects.is_empty() {
        return false;
    }
    let is_last_stage = index + 1 == pipeline_len;
    command.redirects.iter().any(|redirect| {
        let is_initial_heredoc = index == 0
            && matches!(
                redirect.kind,
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString
            );
        // A member's own fd-2 destination is wired by the concurrent
        // spawners on every member, not only the last one (see
        // configure_stage_stderr). Only fd 1 (or an unnumbered output
        // redirect, which defaults to fd 1) needs the final-stage capture.
        let is_stderr_output = redirect.is_output_side() && redirect.fd == Some(2);
        let is_final_output = is_last_stage
            && redirect.fd.is_none_or(|fd| fd == 1)
            && matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
            );
        !is_initial_heredoc && !is_final_output && !is_stderr_output
    })
}

/// `2>&-` needs a genuinely closed fd 2, which Rust's `Stdio` cannot
/// express (it would turn the stage's write failures into silent
/// successes). Keep such members on the sequential path, which models
/// the EBADF write-error contract.
pub(super) fn stage_closes_stderr(command: &CommandNode) -> bool {
    command
        .redirect_err
        .as_ref()
        .is_some_and(|redirect| is_closed_redirect_target(&redirect.target))
        || command
            .redirect_err_append
            .as_ref()
            .is_some_and(|redirect| is_closed_redirect_target(&redirect.target))
}

/// True when the member carries its own fd-2 destination (a `2>...` /
/// `2>&N` redirect), as opposed to inheriting the shell's stderr.
pub(super) fn stage_has_stderr_redirect(command: &CommandNode) -> bool {
    command.redirect_err.is_some()
        || command.redirect_err_append.is_some()
        || command
            .redirects
            .iter()
            .any(|redirect| redirect.is_output_side() && redirect.fd == Some(2))
}

// The native concurrent pipeline runs members through CreateProcess with
// the parsed word text as argv; it has no process-substitution
// materialization, so a member carrying <( ) / >( ) must take the
// sequential stage path, where execute_pipeline_stage materializes the
// substitutions into temp paths first.
pub(super) fn command_has_pipeline_process_substitution(command: &CommandNode) -> bool {
    !command.process_substitutions.is_empty()
        || command.word_metadata.iter().any(|metadata| {
            !metadata.process_substitutions.is_empty()
                || metadata.raw.contains("<(")
                || metadata.raw.contains(">(")
        })
        || command
            .words
            .iter()
            .any(|word| (word.starts_with("<(") || word.starts_with(">(")) && word.ends_with(')'))
        || command
            .redirects
            .iter()
            .any(|redirect| redirect.target.starts_with("<(") || redirect.target.starts_with(">("))
        || [
            command.redirect_in.as_deref(),
            command.redirect_out.as_deref(),
            command.append.as_deref(),
            command.redirect_err.as_deref(),
            command.redirect_err_append.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|redirect| redirect.target.starts_with("<(") || redirect.target.starts_with(">("))
}

/// rubash#2184: did process-substitution materialization rewrite any
/// of the stage's redirect targets from `>(...)` form into a carrier
/// path? Compares the original node against its materialized clone:
/// materialization rewrites redirect targets in place (the typed
/// output-redirect fields and the ordered redirect list), while
/// input-side `<(...)` rewrites and word-position substitutions never
/// produce an output carrier and stay out of this check.
pub(super) fn stage_redirect_rewritten_to_carrier(
    command: &CommandNode,
    materialized: &CommandNode,
) -> bool {
    fn rewritten(
        original: Option<&crate::parser::Redirect>,
        materialized: Option<&crate::parser::Redirect>,
    ) -> bool {
        match (original, materialized) {
            (Some(original), Some(materialized)) => {
                original.target.starts_with(">(") && original.target != materialized.target
            }
            _ => false,
        }
    }
    if rewritten(
        command.redirect_out.as_deref(),
        materialized.redirect_out.as_deref(),
    ) || rewritten(command.append.as_deref(), materialized.append.as_deref())
        || rewritten(
            command.redirect_err.as_deref(),
            materialized.redirect_err.as_deref(),
        )
        || rewritten(
            command.redirect_err_append.as_deref(),
            materialized.redirect_err_append.as_deref(),
        )
    {
        return true;
    }
    command
        .redirects
        .iter()
        .zip(materialized.redirects.iter())
        .any(|(original, materialized)| {
            original.is_output_side()
                && original.target.starts_with(">(")
                && original.target != materialized.target
        })
}

pub(super) struct TimePipelinePrefix {
    pub(super) command: CommandNode,
    pub(super) inverted: bool,
    pub(super) posix_format: bool,
}

/// Whether a command node's fd 2 is dup'd onto its fd 1 — a `2>&1`
/// redirect (or the `|&` desugar of one): the node's stderr belongs to
/// its stdout stream (rubash#1263).
pub(super) fn node_merges_stderr_into_stdout(node: &CommandNode) -> bool {
    let is_stdout_dup = |redirect: &crate::parser::Redirect| {
        redirect.fd == Some(2)
            && redirect.kind == crate::parser::RedirectKind::DuplicateOutput
            && redirect.target == "&1"
    };
    node.redirects.iter().any(is_stdout_dup)
        || node.redirect_err.as_deref().is_some_and(is_stdout_dup)
}

/// Whether the timed pipeline element's fd 2 is dup'd onto the pipe:
/// the time report then belongs to the pipe stream, right after the
/// element's own output (rubash#1263).
pub(super) fn timed_element_merges_stderr(prefix: &TimePipelinePrefix) -> bool {
    node_merges_stderr_into_stdout(&prefix.command)
}

/// Whether a stage carrying a `time_command` payload (the compound
/// parse of `time <compound> ...`) sends its fd 2 into the pipe — the
/// dup may sit on the stage node or on the timed command itself
/// (rubash#1263).
pub(super) fn timed_stage_merges_stderr(stage: &CommandNode) -> bool {
    node_merges_stderr_into_stdout(stage)
        || stage
            .time_command
            .as_ref()
            .is_some_and(|timed| node_merges_stderr_into_stdout(&timed.command))
}

pub(super) fn time_pipeline_prefix(command: &CommandNode) -> Option<TimePipelinePrefix> {
    if command.words.first().map(String::as_str) != Some("time") {
        return None;
    }
    // rubash#1355: an assignment prefix makes `time` a plain command
    // name (GNU parse.y), never the timing keyword.
    if !command.assignments.is_empty()
        || !command.compound_assignments.is_empty()
        || !command.array_element_assignments.is_empty()
    {
        return None;
    }
    // rubash#1218: posix mode + dash word — not the time keyword; the
    // pipeline runs an ordinary command named `time`.
    // rubash#1520: judged by the parse-time-frozen decision recorded on
    // the head node, not the live mode.
    if time_dash_word_not_keyword(command) {
        return None;
    }

    // rubash#1548: operand window per parse.y special_case_tokens —
    // a quoted '-p' is the timed command's name, never time's option
    // (see crate::parser::scan_time_prefix_words).
    let aligned_metadata = if command.word_metadata.len() == command.words.len() {
        Some(command.word_metadata.as_slice())
    } else {
        None
    };
    let scan = crate::parser::scan_time_prefix_words(&command.words, aligned_metadata);
    let index = scan.next;
    let inverted = scan.inverted;
    let posix_format = scan.posix_format;
    if index >= command.words.len() {
        return None;
    }

    let mut stripped = command.clone();
    stripped.words = command.words[index..].to_vec();
    if command.word_kinds.len() == command.words.len() {
        stripped.word_kinds = command.word_kinds[index..].to_vec();
    }
    // rubash#2237: same keyed shift as the non-pipeline time strip —
    // word_metadata entries address words by WordMetadata::word_index
    // and the vector is sparse (a process-substitution word carries no
    // entry), so drop the consumed prefix's entries and shift the
    // survivors' keys instead of slicing only the dense case.
    stripped.word_metadata = command
        .word_metadata
        .iter()
        .filter_map(|metadata| {
            metadata.word_index.checked_sub(index).map(|shifted| {
                let mut metadata = metadata.clone();
                metadata.word_index = shifted;
                metadata
            })
        })
        .collect();
    // rubash#1661: same displaced classification as the parser fold —
    // restore the stage's leading assignment words (see
    // parser::reclassify_leading_assignment_words).
    crate::parser::reclassify_leading_assignment_words(&mut stripped);
    Some(TimePipelinePrefix {
        command: stripped,
        inverted,
        posix_format,
    })
}

/// Marker stored on the `2>&1` redirect appended by
/// [`normalize_pipeerr_stage`] (carried in `operator_metadata.raw`, which is
/// never consulted at execution time — the same property that makes
/// GROUP_REDIRECT_INJECTED_MARK a safe carrier). Makes the normalization
/// idempotent and self-documenting at every consumer.
pub(super) const PIPEERR_DESUGAR_MARK: &str = "|&";

/// rubash#2693: the unread bytes a GNU pipe(2) can hold before a
/// producer's write blocks — Linux's default 64 KiB pipe capacity
/// (fcntl F_GETPIPE_SZ default, 16 pages). The sequential stage loop
/// uses it to adjudicate whether a completed producer stage was still
/// writing when its consumer closed early — the SIGPIPE (141) verdict
/// GNU's forked element would take (execute_cmd.c:1670
/// reset_signal_handlers leaves SIGPIPE at SIG_DFL).
pub(super) const PIPE_STAGE_CAPACITY: usize = 65536;

/// GNU parse.y:1470-1487 (`pipeline BAR_AND pipeline`): `cmd1 |& cmd2` is
/// `cmd1 2>&1 | cmd2` — the parser APPENDS a r_duplicating_output redirect
/// (redirector 2, destination 1) to the tail of cmd1's redirect list. The
/// pipeline binds the pipe to the element's fd 1 first (execute_cmd.c:2702),
/// so the appended dup leaves fd 2 on the same pipe open description fd 1
/// holds (redir.c:1169-1170) and the merged bytes interleave in true write
/// order through ONE pipe. rubash's parser keeps `|&` as pipe == Some(2);
/// this rewrites the stage node into the GNU shape exactly the way writing
/// `2>&1` longhand would parse: the dup goes to the TAIL of `redirects` (so
/// an existing `2>err` before it still opens/truncates its file, and the
/// later dup re-binds fd 2 onto the pipe like GNU's walk order) and mirrors
/// into `redirect_err` (the parser's `2>`-family mirror slot, which the
/// builtin buffered-output router follows). Idempotent via
/// PIPEERR_DESUGAR_MARK.
pub(super) fn normalize_pipeerr_stage(command: &CommandNode) -> CommandNode {
    if command.pipe != Some(2) {
        return command.clone();
    }
    if command
        .redirects
        .iter()
        .any(|redirect| redirect.operator_metadata.raw == PIPEERR_DESUGAR_MARK)
    {
        return command.clone();
    }
    let mut normalized = command.clone();
    let operator_metadata = crate::parser::WordMetadata::literal(
        0,
        "2>&".to_string(),
        PIPEERR_DESUGAR_MARK.to_string(),
    );
    let target_metadata = crate::parser::WordMetadata::literal(0, "1".to_string(), "1".to_string());
    let dup = crate::parser::Redirect {
        fd: Some(2),
        fd_var: None,
        operator: "2>&".to_string(),
        operator_metadata: Box::new(operator_metadata),
        kind: crate::parser::RedirectKind::DuplicateOutput,
        target: "&1".to_string(),
        target_metadata: Box::new(target_metadata),
        target_start_position: None,
        append: false,
        clobber: false,
        memo_source: None,
    };
    normalized.redirects.push(dup.clone());
    normalized.redirect_err = Some(Box::new(dup));
    normalized
}

/// Fold `{ cmd; } 2>here` (single simple body, otherwise inert wrapper)
/// into `cmd 2>here` at pipeline normalization, so the concurrent drivers,
/// which admit external members rather than brace groups, keep streaming an
/// unbounded producer. GNU applies the group's redirections before the body
/// runs, so they go first in the body's ordered list. The words still expand
/// earlier than they would in the group: `needs_group` names the bodies for
/// which that shows (see `group_body_expansion_may_diagnose`). Only fd-2
/// redirects fold; fd 0/1 or a multi-command body keep the group node for
/// the shell-aware executor.
pub(super) fn fold_trivial_group_stderr(
    command: CommandNode,
    needs_group: impl FnOnce(&CommandNode) -> bool,
) -> CommandNode {
    let Some(group) = command.brace_group.as_ref() else {
        return command;
    };
    let inert = command.words.is_empty()
        && command.assignments.is_empty()
        && command.redirect_out.is_none()
        && command.append.is_none()
        && command.redirect_in.is_none()
        && command.heredoc.is_none()
        && command.heredoc_redirects.is_empty()
        && command.here_string.is_none()
        && command.process_substitutions.is_empty()
        && command.time_command.is_none()
        && !command.subshell
        && !command.inverted
        && command.inverted_command.is_none();
    if !inert || group.body.len() != 1 {
        return command;
    }
    // Every wrapper redirect must be an fd-2 destination; anything else
    // changes the group's fd 0/1 and needs the group executor.
    if !command
        .redirects
        .iter()
        .all(|redirect| redirect.is_output_side() && redirect.fd == Some(2))
    {
        return command;
    }
    // A closed fd cannot be modeled by the concurrent spawners.
    if command
        .redirects
        .iter()
        .any(|redirect| is_closed_redirect_target(&redirect.target))
    {
        return command;
    }
    let group_stderr: Vec<_> = command.redirects.to_vec();
    if group_stderr.is_empty() {
        return command;
    }
    let inner = &group.body[0];
    if inner.brace_group.is_some()
        || inner.subshell
        || inner.subshell_command.is_some()
        || command_is_compound_pipeline_stage(inner)
        || needs_group(inner)
    {
        return command;
    }
    let mut folded = inner.clone();
    let mut redirects = group_stderr;
    redirects.append(&mut folded.redirects);
    folded.redirects = redirects;
    folded
}

/// Parse the inline grep fast-path argument list: options from the set
/// [-cinvq] (bundled or separate), an optional -- terminator, exactly one
/// non-option PATTERN, and no file operands. Returns None when anything
/// outside that subset is present so the pipeline runs the real grep.
pub(super) fn inline_grep_args(args: &[String]) -> Option<InlineGrepSpec> {
    let mut spec = InlineGrepSpec::default();
    let mut pattern: Option<&str> = None;
    let mut operands_done = false;
    for arg in args {
        if !operands_done && arg == "--" {
            operands_done = true;
            continue;
        }
        if !operands_done && arg.len() > 1 && arg.starts_with('-') && !arg.starts_with("--") {
            for flag in arg[1..].chars() {
                match flag {
                    'c' => spec.count_mode = true,
                    'i' => spec.ignore_case = true,
                    'v' => spec.invert = true,
                    'n' => spec.line_numbers = true,
                    'q' => spec.quiet = true,
                    _ => return None,
                }
            }
            continue;
        }
        if pattern.is_none() {
            let candidate = arg.as_str();
            // The inline matcher is a literal substring search with an
            // optional leading ^ anchor; it does not implement BRE. A
            // pattern carrying a regex met character must run the real
            // external grep, or `grep -c .` counts a line that has no
            // literal dots as 0 instead of 1 (probe 2026-09-09).
            if candidate.chars().any(|ch| {
                matches!(
                    ch,
                    '.' | '*' | '[' | ']' | '\\' | '?' | '+' | '|' | '(' | ')' | '{' | '}' | '$'
                )
            }) {
                return None;
            }
            pattern = Some(candidate);
            continue;
        }
        // Second operand (or an operand before --) means file input.
        return None;
    }
    Some(InlineGrepSpec {
        pattern: pattern?.to_string(),
        ..spec
    })
}

#[derive(Default)]
pub(super) struct InlineGrepSpec {
    pub(super) pattern: String,
    pub(super) invert: bool,
    pub(super) count_mode: bool,
    pub(super) quiet: bool,
    pub(super) line_numbers: bool,
    pub(super) ignore_case: bool,
}

/// #800A: the raw head word of a pipeline stage that should answer through
/// the inline tput arm instead of the direct-spawn concurrent paths. Raw
/// word on purpose: a quoted or function-shadowed shape reaches the
/// sequential dispatcher anyway, where function shadowing wins before the
/// arm (GNU execute_cmd.c classify order), so over-matching here only
/// costs concurrency, never correctness.
#[cfg(windows)]
pub(super) fn tput_inline_stage(command: &CommandNode) -> bool {
    // The form set is the tput row's registered name family, read
    // through the registry's COMSUB_FRONT table (rubash#2036 S4):
    // its tput entries are exactly the bare name plus the row's
    // Emulated slash forms, pinned against the row by the registry
    // consistency tests.
    command
        .words
        .first()
        .is_some_and(|word| comsub_front_slot(word) == Some(ComsubFrontSlot::Tput))
}

/// Non-Windows stub so `cfg!(windows) && tput_inline_stage(command)` at the
/// call sites compiles on Linux/macOS — the arm is Windows-only by design
/// (the whitelist exists to dodge the ~300ms Windows spawn floor), and the
/// predicate is always false off Windows.
#[cfg(not(windows))]
#[allow(dead_code)]
pub(super) fn tput_inline_stage(_command: &CommandNode) -> bool {
    false
}

thread_local! {
    /// Set while a concurrent-pipeline spec expansion runs: that
    /// expansion is speculative (the sequential stage executor
    /// re-expands on decline), so its failglob verdict must stay
    /// silent — the same contract `expansion_probe_active` gives the
    /// #809 async gate (rubash#1540).
    static SPECULATIVE_EXPANSION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(in crate::executor) fn speculative_expansion_active() -> bool {
    SPECULATIVE_EXPANSION.with(|flag| flag.get())
}

/// RAII scope for [`SPECULATIVE_EXPANSION`]; restores the prior value
/// on drop, so early returns inside a spec build are covered.
pub(in crate::executor) struct SpeculativeExpansionGuard(bool);

impl SpeculativeExpansionGuard {
    pub(in crate::executor) fn new() -> Self {
        Self(SPECULATIVE_EXPANSION.with(|flag| flag.replace(true)))
    }
}

impl Drop for SpeculativeExpansionGuard {
    fn drop(&mut self) {
        SPECULATIVE_EXPANSION.with(|flag| flag.set(self.0));
    }
}

/// Argv boundary for an operand the in-process pipeline stage arms
/// expand themselves: CTLESC quoting pairs are dropped and the
/// ANSI_C_IFS_GUARD split-transport (the carrier an escaped blank such as
/// `a\ b` lexes to) is stripped, the same contract
/// command_prepare::materialize_expanded_command_word applies to a
/// simple command's argv. Without the strip the guard reached the file
/// open as part of the name (`cat a\ b | wc -l`).
pub(super) fn unguard_pipeline_operand(value: &str) -> String {
    crate::executor::markers::strip_ansi_c_ifs_guard(
        &crate::executor::markers::decode_word_position_carriers(
            &value.replace(crate::executor::markers::CTLESC, ""),
        ),
    )
}
