use crate::executor::*;

use counter_shape::{
    counter_body_shape, counter_condition_shape, CounterBoundOperand, WhileCounterFastShape,
    WhileCounterTestKind,
};

/// rubash#1611: true when a timed command's inner is itself a time
/// frame through a "pure" chain — directly (`time time ...`) or
/// through sole-command subshells (`time (time ...)`, recursively).
/// GNU
/// prints exactly ONE report for a pure chain — the innermost
/// frame's — for completions and unwinds alike (verified against GNU
/// bash 5.3.20: `time time false`, `time time exit 3`,
/// `time (time false)`, `time ((time false))` all print one report;
/// a brace group, a function call, or a subshell with further
/// commands breaks the chain and every frame prints). The outer
/// frames therefore delegate: they still adjudicate status, traps,
/// and errexit, but emit no report of their own.
fn time_inner_is_pure_time_chain(inner: &CommandNode) -> bool {
    if inner.time_command.is_some() {
        return true;
    }
    // A pipeline inner never delegates: the pipeline frame owns the
    // single report (a stage's own time report is hoisted into it,
    // rubash#1263) — GNU `time time false | cat` prints one report,
    // from the outer frame, and `time (time false) | cat` prints two.
    if let Some(subshell) = &inner.subshell_command {
        return subshell.body.len() == 1 && time_inner_is_pure_time_chain(&subshell.body[0]);
    }
    inner.words.first().map(String::as_str) == Some("time")
}

pub(in crate::executor) fn command_is_time_prefixed_compound(cmd: &CommandNode) -> bool {
    // rubash#1218: the posix dash-word rule applies to compounds too —
    // `time -p ( ... )` parsed under posix mode is not the time keyword.
    // rubash#1520: the decision is the parse-time-frozen one recorded on
    // the node, never re-derived from the live mode.
    cmd.words.first().map(String::as_str) == Some("time")
        && !time_dash_word_not_keyword(cmd)
        && (cmd.for_command.is_some()
            || cmd.if_command.is_some()
            || cmd.loop_command.is_some()
            || cmd.select_command.is_some()
            || cmd.case_command.is_some()
            || cmd.coproc_command.is_some()
            || cmd.subshell_command.is_some()
            || cmd.brace_group.is_some())
}

/// Whitelist for the rubash#661 condition-state fast path: exactly one
/// bare `:` or `true` with every assignment/redirect/substitution channel empty
/// (shadowing is gated at the call site: a `true()` function or alias
/// makes the word execute user code that can fail).
/// (same trigger-free class as #607's literal admission — keep in sync).
/// GNU's execute_if_command (execute_cmd.c:3862) runs such a condition with
/// no observable state traffic: the literal word cannot fail expansion, it
/// exits 0 without touching variables, fds, or traps, and it observes
/// neither the compound-condition marking (consulted only on
/// ExpansionFailure paths) nor the errexit suppression (consulted only on
/// nonzero status). Anything else falls through to the marked path, so a
/// false negative only costs speed.
fn if_condition_is_side_effect_free(condition: &[CommandNode]) -> bool {
    let [command] = condition else {
        return false;
    };
    if !matches!(command.words.as_slice(), [word] if word == ":" || word == "true") {
        return false;
    }
    command.assignments.is_empty()
        && command.assignment_raws.is_empty()
        && command.compound_assignments.is_empty()
        && command.array_element_assignments.is_empty()
        && command.process_substitutions.is_empty()
        && command.extglob_patterns.is_empty()
        && command.pathname_patterns.is_empty()
        && command.redirects.is_empty()
        && command.redirect_in.is_none()
        && command.redirect_out.is_none()
        && command.append.is_none()
        && command.redirect_err.is_none()
        && command.redirect_err_append.is_none()
        && command.heredoc.is_none()
        && command.heredoc_body.is_none()
        && command.heredoc_delimiter.is_none()
        && command.heredoc_redirects.is_empty()
        && command.here_string.is_none()
        && command.here_string_carrier.is_none()
        && command.pipe.is_none()
        && !command.background
        && command.and_or.is_none()
        && !command.inverted
        && !command.subshell
        && !command.subshell_end
        && command.pipeline_command.is_none()
        && command.and_or_list.is_none()
        && command.time_command.is_none()
        && command.background_command.is_none()
        && command.inverted_command.is_none()
        && command.for_command.is_none()
        && command.arithmetic_command.is_none()
        && command.if_command.is_none()
        && command.loop_command.is_none()
        && command.conditional_command.is_none()
        && command.subshell_command.is_none()
        && command.case_command.is_none()
        && command.select_command.is_none()
        && command.function_command.is_none()
        && command.brace_group.is_none()
        && command.coproc_command.is_none()
}

/// Whitelist for the arith-for counter fast driver: exactly one bare `:`
/// command with every assignment/redirect/substitution/channel field empty —
/// the same structural admission as #661's `if_condition_is_side_effect_free`
/// (kept in sync field-for-field), narrowed to `:` alone. `Some` admits and
/// hands back the node for the fast loop's end-state replication;
/// everything else is doubt and runs the slow loop. Shadowing (a `:`
/// function, a disabled `:`) is gated at the call site.
fn for_body_is_bare_colon(body: &[CommandNode]) -> Option<&CommandNode> {
    let [command] = body else {
        return None;
    };
    if !matches!(command.words.as_slice(), [word] if word == ":") {
        return None;
    }
    if !(command.assignments.is_empty()
        && command.assignment_raws.is_empty()
        && command.compound_assignments.is_empty()
        && command.array_element_assignments.is_empty()
        && command.process_substitutions.is_empty()
        && command.extglob_patterns.is_empty()
        && command.pathname_patterns.is_empty()
        && command.redirects.is_empty()
        && command.redirect_in.is_none()
        && command.redirect_out.is_none()
        && command.append.is_none()
        && command.redirect_err.is_none()
        && command.redirect_err_append.is_none()
        && command.heredoc.is_none()
        && command.heredoc_body.is_none()
        && command.heredoc_delimiter.is_none()
        && command.heredoc_redirects.is_empty()
        && command.here_string.is_none()
        && command.here_string_carrier.is_none()
        && command.pipe.is_none()
        && !command.background
        && command.and_or.is_none()
        && !command.inverted
        && !command.subshell
        && !command.subshell_end
        && command.pipeline_command.is_none()
        && command.and_or_list.is_none()
        && command.time_command.is_none()
        && command.background_command.is_none()
        && command.inverted_command.is_none()
        && command.for_command.is_none()
        && command.arithmetic_command.is_none()
        && command.if_command.is_none()
        && command.loop_command.is_none()
        && command.conditional_command.is_none()
        && command.subshell_command.is_none()
        && command.case_command.is_none()
        && command.select_command.is_none()
        && command.function_command.is_none()
        && command.brace_group.is_none()
        && command.coproc_command.is_none())
    {
        return None;
    }
    Some(command)
}

/// True when the compound statement's own CommandNode carries any redirect,/// heredoc, here-string, or structured process substitution — i.e. when the
/// clone-and-apply machinery in the `*_with_redirects` wrappers has work to
/// do. Mirrors every field consulted by materialize_compound_output_
/// process_substitutions, apply_*_redirects, and with_command_input_redirects
/// (rubash#619 fast path).
pub(in crate::executor) fn compound_command_has_redirects(cmd: &CommandNode) -> bool {
    cmd.redirect_in.is_some()
        || cmd.redirect_out.is_some()
        || cmd.append.is_some()
        || cmd.redirect_err.is_some()
        || cmd.redirect_err_append.is_some()
        || !cmd.redirects.is_empty()
        || cmd.heredoc.is_some()
        || cmd.heredoc_body.is_some()
        || !cmd.heredoc_redirects.is_empty()
        || cmd.here_string.is_some()
        || cmd.here_string_carrier.is_some()
        || !cmd.process_substitutions.is_empty()
}

fn flatten_if_command_for_alias_scan(
    cmd: &CommandNode,
    if_command: &IfCommand,
) -> Vec<CommandNode> {
    let mut commands = Vec::new();
    push_if_condition(&mut commands, "if", &if_command.condition);
    commands.push(command_with_words(["then"]));
    commands.extend(if_command.then_body.clone());
    for branch in &if_command.elif_branches {
        push_if_condition(&mut commands, "elif", &branch.condition);
        commands.push(command_with_words(["then"]));
        commands.extend(branch.body.clone());
    }
    if let Some(body) = &if_command.else_body {
        commands.push(command_with_words(["else"]));
        commands.extend(body.clone());
    }
    let mut fi = command_with_words(["fi"]);
    fi.redirect_in = cmd.redirect_in.clone();
    fi.redirect_out = cmd.redirect_out.clone();
    fi.append = cmd.append.clone();
    fi.redirect_err = cmd.redirect_err.clone();
    fi.redirect_err_append = cmd.redirect_err_append.clone();
    fi.heredoc = cmd.heredoc.clone();
    fi.heredoc_body = cmd.heredoc_body.clone();
    fi.heredoc_delimiter = cmd.heredoc_delimiter.clone();
    fi.heredoc_redirects = cmd.heredoc_redirects.clone();
    fi.here_string = cmd.here_string.clone();
    fi.here_string_carrier = cmd.here_string_carrier.clone();
    commands.push(fi);
    commands
}

fn push_if_condition(commands: &mut Vec<CommandNode>, keyword: &str, condition: &[CommandNode]) {
    let Some((first, rest)) = condition.split_first() else {
        commands.push(command_with_words([keyword]));
        return;
    };

    let mut first = first.clone();
    first.words.insert(0, keyword.to_string());
    commands.push(first);
    commands.extend(rest.iter().cloned());
}

fn command_with_words<const N: usize>(words: [&str; N]) -> CommandNode {
    let mut command = CommandNode::new();
    command.words = words.iter().map(|word| (*word).to_string()).collect();
    command
}

struct TimePrefixParts {
    command_index: usize,
    inverted: bool,
    posix_format: bool,
}

/// GNU parse.y, posix mode (rubash#1218): `time` is a reserved word
/// only when the word after it does not begin with `-`. With a dash
/// word (`time -p cmd`, `time -- cmd`, `time -x cmd`) the command is an
/// ordinary external command named `time`, resolved through PATH —
/// oracle-verified against GNU 5.3 (a fake `time` in PATH runs with
/// those arguments; without one the report is `time: command not
/// found`, status 127).
pub(in crate::executor) fn posix_time_dash_word(words: &[String], posix_mode: bool) -> bool {
    posix_mode
        && words
            .get(1)
            .is_some_and(|word| word.len() > 1 && word.starts_with('-'))
}

/// rubash#1520: the parse-time-frozen form of the #1218 veto, for nodes
/// the parser produced. GNU decides whether `time` is the reserved word
/// when the token is READ (parse.y:3286 `time_command_acceptable`, via
/// `CHECK_FOR_RESERVED_WORD` at parse.y:3179), under the mode in effect
/// for that reader unit; the lexer freezes that outcome into the token
/// kind (see `freeze_posix_time_dash_tokens`) and the parser stamps it
/// onto the node (`time_head_plain_word`) as the head word is recorded.
/// A head token recorded as a plain Word — reclassified by the lexer
/// under a POSIX pass because a dash word followed, or quoted in the
/// source — means the command is an ordinary external command named
/// `time`, whatever follows it and no matter how the live mode changed
/// after the unit was parsed. Synthesized nodes (never stamped) keep
/// the keyword reading, matching the pre-#1520 behaviour.
pub(in crate::executor) fn time_dash_word_not_keyword(cmd: &CommandNode) -> bool {
    cmd.words.first().map(String::as_str) == Some("time") && cmd.time_head_plain_word
}

fn time_prefix_parts(cmd: &CommandNode, posix_mode: bool) -> Option<TimePrefixParts> {
    let words = &cmd.words;
    if words.first().map(String::as_str) != Some("time") {
        return None;
    }
    if posix_time_dash_word(words, posix_mode) {
        return None;
    }

    // rubash#1548: operand window per parse.y special_case_tokens —
    // a quoted '-p' is the timed command's name, never time's option
    // (see crate::parser::scan_time_prefix_words).
    let aligned_metadata = if cmd.word_metadata.len() == words.len() {
        Some(cmd.word_metadata.as_slice())
    } else {
        None
    };
    let scan = crate::parser::scan_time_prefix_words(words, aligned_metadata);
    Some(TimePrefixParts {
        command_index: scan.next,
        inverted: scan.inverted,
        posix_format: scan.posix_format,
    })
}

/// rubash#809 CR F2: does a raw word carry an assignment-typed braced
/// parameter expansion — `${x=v}` / `${x:=v}` (also `${x=[w]}`)? These assign
/// in the expanding shell, so they must expand in the wrapper child, never in
/// the parent. `${x:-v}` / `${x-v}` / `${x:?v}` are reads and stay on the
/// fast path.
pub(super) fn parameter_expansion_assigns(raw: &str) -> bool {
    // All indexing below is on the BYTE slice: every offset is a raw byte
    // position (no char counting). UTF-8 continuation bytes are >= 0x80, so
    // the two-byte "${" window can only match at a character boundary, and
    // the identifier walk only advances over ASCII bytes — both keep
    // `cursor` on a boundary by construction without slicing `raw`.
    let bytes = raw.as_bytes();
    let mut scan_from = 0usize;
    while scan_from + 1 < bytes.len() {
        let Some(rel) = bytes[scan_from..]
            .windows(2)
            .position(|window| window == b"${")
        else {
            break;
        };
        let mut cursor = scan_from + rel + 2;
        let name_start = cursor;
        while cursor < bytes.len()
            && (bytes[cursor].is_ascii_alphanumeric() || bytes[cursor] == b'_')
        {
            cursor += 1;
        }
        if cursor == name_start && cursor < bytes.len() && bytes[cursor] >= 0x80 {
            // A multibyte character sits where the parameter name would be
            // (`${中文=…}`): unicode names cannot be classified by the ASCII
            // walk, so stay conservative and keep the wrapper.
            return true;
        }
        if cursor > name_start
            && (bytes[cursor..].starts_with(b"=") || bytes[cursor..].starts_with(b":="))
        {
            return true;
        }
        scan_from = name_start.max(scan_from + 1);
    }
    false
}

/// rubash#3325: whether the command a `time` runs is a statement compound — the kinds GNU's execute_command_internal
/// never adjudicates for ERR at their own level beyond their own
/// do_redirections failure (execute_cmd.c:854-883): brace group, if,
/// for (both forms), while/until, case, select.
fn timed_root_is_statement_compound(root: &CommandNode) -> bool {
    root.brace_group.is_some()
        || root.if_command.is_some()
        || root.for_command.is_some()
        || root.loop_command.is_some()
        || root.case_command.is_some()
        || root.select_command.is_some()
}
impl Executor {
    pub(in crate::executor) fn execute_inverted_ast_command(
        &mut self,
        inverted_command: &InvertedCommand,
    ) -> Result<(), ExecuteError> {
        let commands = Ast {
            commands: vec![(*inverted_command.command).clone()],
        };
        self.with_errexit_suppressed(|executor| executor.execute_ast(&commands))?;
        // GNU execute_cmd.c:854-883 vs :1204: a compound's OWN redirect
        // failure returns before the invert step, so the flip is suppressed
        // while compound_redirect_failed is set (rubash#846). The mark is
        // left set on purpose: an outer `! ! C` wrapper suppresses in turn
        // (GNU: the inner command never runs — the outer redirect fails
        // first — so both levels observe status 1), and the owning
        // boundary consumes it (subshell-region single-inverted-body flip
        // at :1831, pipeline wait-side flip at :763, comsub/function/eval
        // completion discard, flat-loop backstop clear).
        if self.compound_redirect_failed.get() {
            return Ok(());
        }
        self.exit_code = invert_exit_status(self.exit_code);
        Ok(())
    }

    /// Record a compound's own do_redirections failure (GNU
    /// execute_cmd.c:854-883). Call only with the apply-stage IoError —
    /// never ExpansionFailure (failglob aborts before do_redirections and
    /// flips normally) and never a body write error.
    pub(in crate::executor) fn note_compound_redirect_failure(&self) {
        self.compound_redirect_failed.set(true);
    }

    /// Consume the compound-redirect-failure mark (fork/call boundaries and
    /// the pipeline wait-side flip own the adjudicated status from here).
    pub(in crate::executor) fn take_compound_redirect_failed(&self) -> bool {
        self.compound_redirect_failed.replace(false)
    }

    pub(in crate::executor) fn execute_time_ast_command(
        &mut self,
        time_command: &TimeCommand,
    ) -> Result<(), ExecuteError> {
        // rubash#1611: the errexit-conversion mark is scoped to THIS
        // timed command's inner dispatch — clear any stale value before
        // the inner runs (the mark is taken right after it below).
        self.errexit_status_converted.set(false);
        // Q6 arm B: the errexit-unwind mark travels with the
        // conversion mark — same scoping discipline.
        self.errexit_unwind_pending = false;
        // rubash#2117: the POSIX special-builtin conversion mark is
        // scoped the same way; the ast_exec time branch takes it.
        self.posix_special_status_converted.set(false);
        // rubash#3325: the ERR-ownership verdict is recomputed by this
        // frame after its inner dispatch; never inherit a stale one.
        self.timed_err_owned_by_body.set(None);
        // rubash#1218: in posix mode a dash word right after `time`
        // means `time` was never a keyword (GNU parse.y), so the
        // reconstructed command (`time`, the prefix words, then the
        // inner command's words) dispatches as an ordinary command
        // named `time` (PATH-resolved; 127 when absent). Only the simple
        // inner shape is rebuilt; pipeline/compound inners keep the
        // timed path.
        // rubash#1520: the verdict is the parse-time-frozen one recorded
        // on the node (keyword_was_plain_word), never the live mode —
        // the parser folds only keyword heads, so a same-unit `set -o
        // posix` that executed after the fold cannot reach this branch.
        if time_command.keyword_was_plain_word
            && time_command.command.pipeline_command.is_none()
            && !time_command.command.words.is_empty()
        {
            let inner = &time_command.command;
            let mut plain = CommandNode::new();
            plain.line = inner.line;
            plain.logical_line = inner.logical_line;
            let mut words = vec![time_command.keyword.clone()];
            words.extend(time_command.prefix_words.iter().cloned());
            words.extend(inner.words.iter().cloned());
            plain.words = words;
            plain.redirects = inner.redirects.clone();
            plain.redirect_in = inner.redirect_in.clone();
            plain.redirect_out = inner.redirect_out.clone();
            plain.append = inner.append.clone();
            plain.redirect_err = inner.redirect_err.clone();
            plain.redirect_err_append = inner.redirect_err_append.clone();
            return self.execute_command(&plain);
        }
        // rubash#1528: a timed coproc returns at spawn, but GNU times
        // the job's whole lifetime and reports at completion notice
        // (measured on the 5.3.20 oracle: `time coproc C { sleep 2; }`
        // + wait reports real 2.017s at the wait, an instant body
        // reports 0.000s — both at notice time, never at spawn).
        // Snapshot the child set so the spawn below can be identified
        // and its report deferred to the completion funnel.
        // rubash#1611: a pure time chain delegates its report to the
        // innermost frame (see time_inner_is_pure_time_chain) — this
        // frame adjudicates status/traps/errexit but prints nothing.
        let delegated_report = time_inner_is_pure_time_chain(&time_command.command);
        let timed_coproc_shape = time_command.command.coproc_command.is_some()
            || time_command.command.words.first().map(String::as_str) == Some("coproc");
        let children_before: std::collections::HashSet<u32> = if timed_coproc_shape {
            self.background_children.keys().copied().collect()
        } else {
            std::collections::HashSet::new()
        };
        let started = time_command_started();
        // rubash#1611: for the span of the inner dispatch below, the
        // dispatch-level errexit conversion sites convert WITHOUT
        // firing the ERR trap — the timed command completes here and
        // the ast_exec time branch performs the single trap
        // adjudication for it (the rubash#1277 design). The depth is
        // raised/lowered around the single dispatch statement; the
        // statement contains no `?` (the DEBUG-trap arm captures its
        // result instead of propagating), so the lowering cannot be
        // bypassed.
        self.timed_dispatch_depth
            .set(self.timed_dispatch_depth.get() + 1);
        // rubash#3325: scoped to this frame's root dispatch (a nested
        // time frame clears it again for its own root and leaves the
        // verdict set for this frame to read).
        self.timed_root_redirect_failure.set(false);
        // rubash#1611: clear the conversion mark immediately before the
        // inner dispatch (the DEBUG-trap call in the simple-command arm
        // below runs its own commands first; their conversions must not
        // be mistaken for the inner command's).
        self.errexit_status_converted.set(false);
        self.posix_special_status_converted.set(false);
        // Q6 arm B: same pre-dispatch clear for the unwind mark.
        self.errexit_unwind_pending = false;
        // Snapshot the parse-error latch: a parse-diagnostic ExitCode(2)
        // out of the inner dispatch means the timed command never
        // executed (GNU reports no timing for it), unlike a genuine
        // runtime unwind.
        let parse_error_before_inner = self.parse_error_occurred;
        let inner_result = if let Some(coproc_cmd) = &time_command.command.coproc_command {
            self.execute_coproc_command(&time_command.command, coproc_cmd)
        } else if time_command.command.words.is_empty()
            && command_has_no_effect(&time_command.command)
        {
            self.exit_code = 0;
            Ok(())
        } else if let Some(pipeline_command) = &time_command.command.pipeline_command {
            self.execute_pipeline_command(pipeline_command)
        } else if time_command.command.brace_group.is_some() {
            self.execute_brace_group_pipeline(&time_command.command)
                .map(|_| ())
        } else if time_command.command.words.first().map(String::as_str) == Some("coproc") {
            self.execute_time_reparsed_coproc(&time_command.command)
        } else {
            // GNU execute_time_command dispatches the inner command through
            // execute_command, so a simple/`(( ))`/`[[ ]]` inner fires its own
            // run_debug_trap (execute_cmd.c:4506/3920/4153) — `time true`
            // reports `DBG:true`, never `DBG:time true`. Compound inners
            // (for/if/while/select/case/subshell/brace/pipeline/coproc/and-or)
            // fire inside their own handlers, so they are skipped here.
            let inner = &time_command.command;
            let inner_defers_debug = inner.for_command.is_some()
                || inner.if_command.is_some()
                || inner.loop_command.is_some()
                || inner.select_command.is_some()
                || inner.case_command.is_some()
                || inner.coproc_command.is_some()
                || inner.subshell_command.is_some()
                || inner.subshell
                || inner.brace_group.is_some()
                || inner.inverted_command.is_some()
                || inner.background_command.is_some()
                || inner.pipeline_command.is_some()
                || inner.pipe.is_some()
                || inner.and_or_list.is_some()
                || inner.function_command.is_some()
                || inner.time_command.is_some();
            // rubash#1611: the trap result is captured, not `?`-
            // propagated, so the dispatch statement below the timed-
            // dispatch depth raise contains no early exit and the
            // depth lowering after it always runs. An erroring trap
            // still abandons the timed command with that error, as
            // the `?` did.
            let trap_result = if !inner_defers_debug && self.debug_trap_in_scope() {
                let inner_text = bash_command_source_text(inner);
                self.run_debug_trap(crate::debugger::SeamKind::TimeInner, &inner_text)
                    .map(|_| ())
            } else {
                Ok(())
            };
            match trap_result {
                Ok(()) => {
                    // rubash#1611: the DEBUG trap above is the time
                    // wrapper's own pre-step, not part of the inner
                    // command — a conversion inside the trap action
                    // must not be read as the inner command's
                    // conversion mark.
                    self.errexit_status_converted.set(false);
                    self.posix_special_status_converted.set(false);
                    self.execute_command(&time_command.command)
                }
                Err(error) => Err(error),
            }
        };
        self.timed_dispatch_depth
            .set(self.timed_dispatch_depth.get() - 1);
        // rubash#3325: GNU time_command (execute_cmd.c:1430) only hands
        // the command to execute_command_internal; whether the ERR trap
        // runs is decided inside that command's own execution. A
        // statement compound reaches run_error_trap at its own level
        // only for its do_redirections failure (execute_cmd.c:854-883);
        // its body's failing commands fire the trap themselves (nested
        // lists run with the timed deferral masked). The time branch's
        // final-status adjudication therefore stands only for the
        // non-compound roots (simple, pipeline, subshell, (( )), [[ ]],
        // function call) and a compound root's own redirect failure.
        let body_owns_err = timed_root_is_statement_compound(&time_command.command)
            && !self.timed_root_redirect_failure.get();
        // rubash#1611: take the errexit-conversion mark left by the
        // inner dispatch (cleared at entry above).
        let errexit_converted = self.errexit_status_converted.replace(false);
        // A `time time ...` chain: the nested frame (dispatched through
        // the execute_command funnel, rubash#1805) already computed the
        // verdict for the innermost command, with the errexit mark it
        // consumed — keep it instead of recomputing from this frame's
        // (already taken) mark.
        if time_command.command.time_command.is_none() {
            self.timed_err_owned_by_body
                .set(body_owns_err.then_some(errexit_converted));
        }
        // Q6 arm B: a converted ExitCode was adjudicated here, so
        // its unwind mark is consumed with it; the ast_exec time
        // branch's own gate re-marks if it raises the break itself.
        // A genuine unwind (mark clear / converted false) keeps its
        // mark for run_source_impl.
        if errexit_converted {
            let _ = std::mem::take(&mut self.errexit_unwind_pending);
        }
        let parse_error_during_inner = self.parse_error_occurred && !parse_error_before_inner;
        match inner_result {
            Ok(()) => {}
            // GNU execute_cmd.c execute_time_command reports the timed
            // command's status either way: a DISCARD-class expansion
            // failure inside it (expr.c evalerror / failglob) is the
            // command's failure status, not a shell unwind — time prints
            // its report and returns that status, while the armed
            // reader-level abandon still discards the rest of the line
            // (rubash#753 case 5: the discard penetrates `time`;
            // rubash#1240).
            Err(ExecuteError::ExpansionFailure(code)) => {
                self.exit_code = code;
            }
            Err(ExecuteError::ExitCode(code)) if errexit_converted => {
                // rubash#1611: the ExitCode is the dispatch-level
                // errexit conversion of a COMPLETED inner command
                // (execute_materialized_command's tail and its siblings
                // in execute_command), not a jump out of the timed
                // command. GNU's execute_time_command completes and
                // prints its report; the errexit jump belongs to ITS
                // caller (the ast_exec time branch re-adjudicates after
                // flushing the queued report). A genuine unwind (exit
                // builtin, FORCE_EOF) leaves the mark clear and takes
                // the print-and-propagate arm below.
                self.exit_code = code;
            }
            Err(ExecuteError::ExitCode(code)) if !parse_error_during_inner => {
                // rubash#1611: a genuine runtime unwind whose target is
                // NOT inside this frame — the exit builtin (and exit
                // reached through eval, a brace group, or a function).
                // GNU's execute_time_command still prints its report
                // before the jump takes effect (verified against GNU
                // bash 5.3.20: `time exit 3`, `time { exit 3; }`,
                // `time eval "exit 3"` all print, rc preserved). The
                // report cannot ride the defer queue — the caller's
                // unwind arm discards it — so print it now, then let
                // the unwind proceed. A parse-diagnostic ExitCode is
                // excluded above: the timed command never executed, and
                // GNU prints no report for it.
                self.exit_code = code;
                if !delegated_report {
                    self.print_time_shell(time_command.posix_format, started);
                }
                return Err(ExecuteError::ExitCode(code));
            }
            Err(error @ (ExecuteError::Break(_) | ExecuteError::Continue(_))) => {
                // rubash#1611: break/continue unwind to the enclosing
                // loop, outside this frame — GNU's execute_time_command
                // prints its report first (`time break` in a loop
                // prints, verified against GNU bash 5.3.20). Print now
                // (the caller's unwind arms discard the defer queue),
                // then propagate.
                if !delegated_report {
                    self.print_time_shell(time_command.posix_format, started);
                }
                return Err(error);
            }
            Err(error) => return Err(error),
        }
        // rubash#1528: when the timed inner was a coproc that is still
        // running, defer the report to the job-completion funnel
        // (flush_timed_coproc_report) instead of measuring the spawn.
        // A coproc already reaped by the time control reaches here
        // (no longer in background_children) keeps the immediate print:
        // its lifetime is the elapsed interval either way.
        let running_timed_coproc = if timed_coproc_shape {
            self.background_children.keys().copied().find(|pid| {
                !children_before.contains(pid) && self.shell_state.coproc_names.contains_key(pid)
            })
        } else {
            None
        };
        if delegated_report {
            // rubash#1611: pure time chain — the innermost frame owns
            // the report; this frame emits none (no queue entry either,
            // or the caller's flush would print it anyway).
        } else if let Some(pid) = running_timed_coproc {
            self.pending_timed_coproc_reports
                .push((pid, started, time_command.posix_format));
        } else if self.defer_list_time_report {
            // rubash#1277: under the list loop's defer flag the report is
            // queued, not printed — the loop flushes it after the ERR trap
            // adjudication (GNU fires the trap inside the inner
            // execute_command, before execute_time_command's print).
            self.pending_list_time_reports
                .push((started, time_command.posix_format));
        } else {
            self.print_time_shell(time_command.posix_format, started);
        }
        if time_command.inverted {
            // rubash#846 (GNU execute_cmd.c:854-883 vs :1204): a compound
            // inner's OWN redirect failure suppresses the `!` flip (mark
            // left set for an outer `! !` wrapper, as elsewhere).
            if !self.compound_redirect_failed.get() {
                self.exit_code = invert_exit_status(self.exit_code);
            }
        }
        Ok(())
    }

    fn execute_time_reparsed_coproc(&mut self, command: &CommandNode) -> Result<(), ExecuteError> {
        let source = bash_command_source_text(command);
        let tokens = crate::lexer::tokenize(&source);
        let reparsed = crate::parser::parse(&tokens);
        if let Some(coproc_command) = reparsed
            .commands
            .first()
            .and_then(|command| command.coproc_command.as_ref())
        {
            return self.execute_coproc_command(command, coproc_command);
        }

        self.execute_command(command)
    }

    pub(in crate::executor) fn execute_time_prefixed_compound_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        // Classification already applied the parse-time-frozen #1218
        // decision (command_is_time_prefixed_compound, rubash#1520), so
        // prefix extraction here must not re-veto against the live mode.
        let inverted = time_prefix_parts(cmd, false)
            .map(|parts| parts.inverted)
            .unwrap_or(false);
        let started = time_command_started();
        let result = if let Some(for_command) = &cmd.for_command {
            self.execute_for_command_with_redirects(for_command, cmd)
        } else if let Some(if_command) = &cmd.if_command {
            self.execute_if_command_with_redirects(cmd, if_command)
        } else if let Some(loop_command) = &cmd.loop_command {
            self.execute_loop_command_with_redirects(cmd, loop_command)
        } else if let Some(select_command) = &cmd.select_command {
            self.execute_select_command(cmd, select_command)
        } else if let Some(case_command) = &cmd.case_command {
            self.execute_case_command_with_redirects(cmd, case_command)
        } else if let Some(coproc_cmd) = &cmd.coproc_command {
            self.execute_coproc_command(cmd, coproc_cmd)
        } else if let Some(subshell_command) = &cmd.subshell_command {
            self.execute_subshell_command_with_redirects(cmd, subshell_command)
        } else if cmd.brace_group.is_some() {
            self.execute_brace_group_pipeline(cmd).map(|_| ())
        } else {
            Ok(())
        };
        self.print_time_shell(
            time_prefix_parts(cmd, false).is_some_and(|parts| parts.posix_format),
            started,
        );
        result?;
        if inverted {
            // rubash#846 (GNU execute_cmd.c:854-883 vs :1204): a compound
            // inner's OWN redirect failure suppresses the `!` flip (mark
            // left set for an outer `! !` wrapper, as elsewhere).
            if !self.compound_redirect_failed.get() {
                self.exit_code = invert_exit_status(self.exit_code);
            }
        }
        Ok(())
    }

    pub(in crate::executor) fn execute_time_prefixed_command_sequence(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        if command.words.first().map(String::as_str) != Some("time") {
            return Ok(None);
        }
        // rubash#1355: an assignment prefix makes `time` a plain command
        // name (GNU parse.y), never the timing keyword.
        if !command.assignments.is_empty()
            || !command.compound_assignments.is_empty()
            || !command.array_element_assignments.is_empty()
        {
            return Ok(None);
        }
        // rubash#1520: classification uses the parse-time-frozen #1218
        // decision recorded on the node, not the live mode.
        if time_dash_word_not_keyword(command) {
            return Ok(None);
        }
        let Some(prefix) = time_prefix_parts(command, false) else {
            return Ok(None);
        };
        if !matches!(
            command.words.get(prefix.command_index).map(String::as_str),
            Some("if" | "while" | "until")
        ) {
            return Ok(None);
        }

        let mut timed_ast = Ast {
            commands: commands[index..].to_vec(),
        };
        if let Some(first) = timed_ast.commands.first_mut() {
            first.words = command.words[prefix.command_index..].to_vec();
            if command.word_kinds.len() == command.words.len() {
                first.word_kinds = command.word_kinds[prefix.command_index..].to_vec();
            }
            // rubash#2237: same keyed shift as the other time-prefix
            // strips — word_metadata entries address words by
            // WordMetadata::word_index and the vector is sparse (a
            // process-substitution word carries no entry), so drop the
            // consumed prefix's entries and shift the survivors' keys
            // instead of slicing only the dense case.
            first.word_metadata = command
                .word_metadata
                .iter()
                .filter_map(|metadata| {
                    metadata
                        .word_index
                        .checked_sub(prefix.command_index)
                        .map(|shifted| {
                            let mut metadata = metadata.clone();
                            metadata.word_index = shifted;
                            metadata
                        })
                })
                .collect();
        }

        let started = time_command_started();
        let next_index = match timed_ast.commands[0].words.first().map(String::as_str) {
            Some("if") => crate::builtins::source::execute_simple_if(self, &timed_ast.commands, 0)?,
            Some("while" | "until") => self.execute_simple_loop(&timed_ast.commands, 0)?,
            _ => None,
        };
        let Some(next_index) = next_index else {
            return Ok(None);
        };

        self.print_time_shell(prefix.posix_format, started);
        if prefix.inverted {
            // rubash#846 (GNU execute_cmd.c:854-883 vs :1204): a compound
            // inner's OWN redirect failure suppresses the `!` flip (mark
            // left set for an outer `! !` wrapper, as elsewhere).
            if !self.compound_redirect_failed.get() {
                self.exit_code = invert_exit_status(self.exit_code);
            }
        }
        Ok(Some(index + next_index))
    }
}

mod arith_loop;
mod counter_shape;
mod if_and_loop;
