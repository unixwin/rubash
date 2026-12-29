//! rubash#3232 R1: compiled-plan execution for simple-command loop bodies.
//!
//! A `for` / `while` / `until` / arithmetic-`for` body made only of
//! assignment-only commands and `:` / `true` / `false` simple commands is
//! re-walked by `execute_ast_inner` once per iteration, and every walk
//! re-derives the same "nothing can act here" verdicts (alias scan, trap
//! probes, option reads, the dispatch funnel). This module compiles such a
//! body once per loop execution into a flat list of command shapes and, per
//! iteration, runs only the per-command duties that CAN act for those shapes,
//! using today's helpers in the walker's order. The duty-by-duty argument,
//! with the walker line behind every skipped step, is in
//! `perf3/poteto/r1-duty-table.md`.
//!
//! Soundness rests on two things:
//!
//! * a STATIC admission (node shape: no redirects, pipes, compound fields,
//!   expansions beyond a literal or a quoted plain scalar read, ...), which
//!   depends only on the immutable AST; and
//! * a STATE admission (options, aliases, traps, shadowing functions, ...),
//!   which depends on shell state. State can change under a running loop
//!   (`set -x` in a trap, a function definition in an earlier command, ...),
//!   so every state input that the admission reads is covered by the
//!   process-global [`ARMED_EPOCH`]: each mutator of that state bumps it, the
//!   plan remembers the epoch it was admitted under, and a mismatch before
//!   any command re-runs the state admission. A failed re-admission turns the
//!   plan off for the rest of the loop execution and hands the remaining
//!   commands to the walker. When in doubt a mutator bumps: an unneeded bump
//!   costs one re-admission, never a wrong result.
//!
//! Verdicts are never cached across loop executions: a parent/child restore
//! (`set -x; ( set +x; for ...; done ); for ...`) can return state to a
//! previous value without a bump, so every loop execution admits afresh.

use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

/// Walker iterations a loop execution runs before it compiles a plan. The
/// warmup keeps short nested loops (whose compile + admission cost would not
/// amortize) on the walker, and guarantees that every body node has already
/// passed `command_parse_diagnostics` once, which is what marks it
/// `static_diag_clean` (a clean node makes that per-command call a no-op).
const PLAN_WARMUP_ITERS: u32 = 3;

/// Process-global monotonic epoch of every shell-state input the plan
/// admission reads. See the module docs and `r1-duty-table.md` section E for
/// the bump-site inventory.
static ARMED_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Advance the armed epoch. Called by every mutator of plan-relevant state.
#[inline]
pub(crate) fn bump_armed_epoch() {
    ARMED_EPOCH.fetch_add(1, Ordering::Relaxed);
}

#[inline]
fn armed_epoch() -> u64 {
    ARMED_EPOCH.load(Ordering::Relaxed)
}

/// Does a write to the env-mirror key `key` move the armed epoch? Every
/// `__RUBASH_*` key carries shell state (option bits, trap actions, posix
/// mode, attribute lists, ...) except the per-command bookkeeping keys the
/// walker and the plan themselves rewrite on every command, and the four
/// arithmetic-evaluator scratch flags listed below (set and consumed
/// inside one evaluation, read by nothing the plan admission looks at; an
/// arithmetic `for` header would otherwise move the epoch on every
/// iteration).
pub(crate) fn key_moves_armed_epoch(key: &str) -> bool {
    key.starts_with("__RUBASH_")
        && !matches!(
            key,
            "__RUBASH_CURRENT_LINE"
                | "__RUBASH_CMD_START_LINE"
                | "__RUBASH_CURRENT_COMMAND"
                | "__RUBASH_LAST_COMMAND"
                | "__RUBASH_CURRENT_FILE"
                | "__RUBASH_HASH_TABLE"
                | "__RUBASH_ARITH_EXP_EXPANDED"
                | "__RUBASH_ARITH_SUBSCRIPT_EXPR"
                | "__RUBASH_ARITH_READONLY_ERROR"
                | "__RUBASH_ARITH_NOASSIGN_ERROR"
        )
}

/// `RUBASH_PLAN=0` disables plans (read once).
fn plans_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("RUBASH_PLAN")
            .map(|value| value != "0")
            .unwrap_or(true)
    })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum BuiltinKind {
    Colon = 0,
    True = 1,
    False = 2,
}

impl BuiltinKind {
    const ALL: [(BuiltinKind, &'static str); 3] = [
        (BuiltinKind::Colon, ":"),
        (BuiltinKind::True, "true"),
        (BuiltinKind::False, "false"),
    ];
}

/// What `$_` is bound to after a generic builtin: its last word.
#[derive(Debug)]
enum LastWord {
    /// A literal word (the builtin's own name when it has no arguments).
    Literal(String),
    /// A double-quoted `"$name"` argument: the plain scalar's value at run
    /// time (unset reads as empty; `set -u` is part of the state admission).
    QuotedVar(String),
}

#[derive(Debug)]
enum PlanKind {
    /// A single assignment-only command `name=lit|$name|${name}|"$name"`.
    Assign,
    /// A bare `:` (the walker's `bare_colon_command_is_fast` entry).
    BareColon,
    /// `:` / `true` / `false` with literal or quoted-scalar arguments.
    Builtin {
        kind: BuiltinKind,
        /// Names of the NON-last `"$name"` arguments (read for resolvability
        /// only; builtins ignore argument values).
        quoted_args: Box<[String]>,
        last: LastWord,
    },
}

/// The two LINENO-family line numbers a plan command stamps, resolved once
/// at compile time (rubash#3232 R2). Both are static per AST node: an
/// admitted node is a plain simple command, so `set_current_line` always
/// takes its own-line arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::executor) struct PlannedLine {
    /// `__RUBASH_CURRENT_LINE` / `err_trap_line`: end of the first word.
    pub(in crate::executor) line: usize,
    /// `__RUBASH_CMD_START_LINE`: the command's first token line.
    pub(in crate::executor) start_line: usize,
}

/// The line data `Executor::set_current_line` would derive for `cmd`, or
/// `None` when the node is not one the plan may stamp statically (no line,
/// or a kind that does not own its line / the ERR-trap tracker).
fn planned_line(cmd: &CommandNode) -> Option<PlannedLine> {
    use crate::executor::command_text::{
        command_sets_own_line, command_stamps_err_trap_line, simple_command_first_word_end_line,
    };
    if !command_sets_own_line(cmd) || !command_stamps_err_trap_line(cmd) {
        return None;
    }
    let start_line = cmd.line?;
    let line = simple_command_first_word_end_line(cmd).or(cmd.line)?;
    Some(PlannedLine { line, start_line })
}

/// A compiled loop body: one entry per body command, admitted under `epoch`.
pub(in crate::executor) struct LoopPlan {
    epoch: u64,
    cmds: Box<[PlanKind]>,
    lines: Box<[PlannedLine]>,
}

/// Per-loop-execution plan slot, a local of the loop driver.
pub(in crate::executor) enum LoopBodyPlan {
    /// Still on the walker; `n` iterations seen.
    Idle(u32),
    Active(LoopPlan),
    /// Sticky off for the rest of this loop execution.
    Off,
}

impl LoopBodyPlan {
    pub(in crate::executor) fn new() -> Self {
        if plans_enabled() {
            LoopBodyPlan::Idle(0)
        } else {
            LoopBodyPlan::Off
        }
    }
}

enum ListOutcome {
    Done,
    /// Hand `body[at..]` to the walker; `sticky_off` also turns the plan off
    /// for the rest of the loop execution.
    Fallback {
        at: usize,
        sticky_off: bool,
    },
}

/// Option names whose being set forces the walker (7.3 state admission).
const PLAN_OFF_OPTIONS: [&str; 10] = [
    "xtrace",
    "verbose",
    "noexec",
    "nounset",
    "errexit",
    "keyword",
    "allexport",
    "functrace",
    "errtrace",
    "restricted",
];

fn plan_name_ok(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(first) if first.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Static, AST-only node shape: nothing the walker's per-command machinery
/// could act on beyond the duties the plan replays.
fn node_is_plain(cmd: &CommandNode) -> bool {
    cmd.compound_assignments.is_empty()
        && cmd.array_element_assignments.is_empty()
        && cmd.process_substitutions.is_empty()
        && cmd.extglob_patterns.is_empty()
        && cmd.pathname_patterns.is_empty()
        && cmd.redirects.is_empty()
        && cmd.redirect_in.is_none()
        && cmd.redirect_out.is_none()
        && cmd.append.is_none()
        && cmd.redirect_err.is_none()
        && cmd.redirect_err_append.is_none()
        && cmd.heredoc.is_none()
        && cmd.heredoc_body.is_none()
        && cmd.heredoc_delimiter.is_none()
        && cmd.heredoc_redirects.is_empty()
        && cmd.here_string.is_none()
        && cmd.here_string_carrier.is_none()
        && cmd.heredoc_gather_line.is_none()
        && cmd.heredoc_end_line.is_none()
        && !cmd.first_element_redirect
        && cmd.pipe.is_none()
        && !cmd.background
        && cmd.and_or.is_none()
        && !cmd.inverted
        && cmd.pipeline_command.is_none()
        && cmd.and_or_list.is_none()
        && cmd.time_command.is_none()
        && cmd.background_command.is_none()
        && cmd.inverted_command.is_none()
        && !cmd.subshell
        && !cmd.subshell_end
        && cmd.for_command.is_none()
        && cmd.arithmetic_command.is_none()
        && cmd.if_command.is_none()
        && cmd.loop_command.is_none()
        && cmd.conditional_command.is_none()
        && cmd.subshell_command.is_none()
        && cmd.case_command.is_none()
        && cmd.select_command.is_none()
        && cmd.function_command.is_none()
        && cmd.brace_group.is_none()
        && cmd.coproc_command.is_none()
}

/// `"$name"` as the parser delivers it (word `$name<PARAM_NAME_END_MARKER>`,
/// raw `"$name"`), the same shape `resolve_bare_test_operand` admits.
fn quoted_var_name<'a>(word: &'a str, raw: &str) -> Option<&'a str> {
    let inner = word.strip_suffix(crate::executor::markers::PARAM_NAME_END_MARKER)?;
    let name = inner.strip_prefix('$')?;
    if !plan_name_ok(name) {
        return None;
    }
    let raw_bytes = raw.as_bytes();
    if raw_bytes.first() != Some(&b'"')
        || raw_bytes.last() != Some(&b'"')
        || raw_bytes.len() != inner.len() + 2
        || &raw[1..raw.len() - 1] != inner
    {
        return None;
    }
    Some(name)
}

fn classify_assignment(cmd: &CommandNode) -> Option<PlanKind> {
    if cmd.assignments.len() != 1 || cmd.assignment_raws.len() != 1 {
        return None;
    }
    let (name, value) = &cmd.assignments[0];
    let raw = &cmd.assignment_raws[0];
    if !plan_name_ok(name)
        || crate::lexer::raw_has_ansi_u_escape(raw)
        || crate::lexer::raw_has_dolbrace_ansi_c(raw)
    {
        return None;
    }
    crate::executor::assignment_expansion::classify_fast_plain_scalar_rhs(value, Some(raw))?;
    Some(PlanKind::Assign)
}

fn classify_builtin(cmd: &CommandNode) -> Option<PlanKind> {
    let kind = match cmd.words[0].as_str() {
        ":" => BuiltinKind::Colon,
        "true" => BuiltinKind::True,
        "false" => BuiltinKind::False,
        _ => return None,
    };
    let words = &cmd.words;
    if cmd.word_metadata.len() != words.len()
        || cmd.word_metadata[0].raw != words[0]
        || !super::command_execute::hot_test_command_is_fast(cmd)
    {
        return None;
    }
    let mut quoted_args: Vec<String> = Vec::new();
    // `$_` after the command is its last word; with no arguments that is the
    // builtin's own name.
    let mut last = LastWord::Literal(words[0].clone());
    for (index, word) in words.iter().enumerate().skip(1) {
        let meta = &cmd.word_metadata[index];
        if !meta.process_substitutions.is_empty() || !meta.pathname_patterns.is_empty() {
            return None;
        }
        let is_last = index + 1 == words.len();
        let arg = if meta.raw == *word
            && crate::executor::assignment_helpers::is_expand_fast_literal_word(word)
            && word != "="
            && !word.starts_with('-')
        {
            LastWord::Literal(word.clone())
        } else {
            LastWord::QuotedVar(quoted_var_name(word, &meta.raw)?.to_string())
        };
        if is_last {
            last = arg;
        } else if let LastWord::QuotedVar(name) = arg {
            quoted_args.push(name);
        }
    }
    Some(PlanKind::Builtin {
        kind,
        quoted_args: quoted_args.into_boxed_slice(),
        last,
    })
}

/// Classify one body node; `None` means the whole body is not plannable.
fn classify_node(cmd: &CommandNode) -> Option<PlanKind> {
    if !node_is_plain(cmd) {
        return None;
    }
    if cmd.words.is_empty() {
        return classify_assignment(cmd);
    }
    if !cmd.assignments.is_empty() || !cmd.assignment_raws.is_empty() {
        return None;
    }
    if super::command_prepare::bare_colon_command_is_fast(cmd) {
        return Some(PlanKind::BareColon);
    }
    classify_builtin(cmd)
}

/// The static half of a compiled body: command shapes and per-command stamp
/// lines, index for index.
type CompiledBody = (Box<[PlanKind]>, Box<[PlannedLine]>);

/// All-or-nothing static compile of a loop body.
fn compile_static(body: &[CommandNode]) -> Option<CompiledBody> {
    if body.is_empty() {
        return None;
    }
    let mut cmds = Vec::with_capacity(body.len());
    let mut lines = Vec::with_capacity(body.len());
    for cmd in body {
        // A node that has not yet passed `command_parse_diagnostics` clean
        // would make that call act; the warmup walks make every reachable
        // node clean, anything else stays on the walker.
        if !cmd.static_diag_clean.is_clean() {
            return None;
        }
        cmds.push(classify_node(cmd)?);
        lines.push(planned_line(cmd)?);
    }
    Some((cmds.into_boxed_slice(), lines.into_boxed_slice()))
}

/// Copy of a resolved `"$name"` value that outlives the `&self` borrow of the
/// variable table (the `$_` bind needs `&mut self`).
struct LastArgBuf {
    buf: [u8; 128],
    len: usize,
    owned: Option<String>,
}

impl LastArgBuf {
    fn new() -> Self {
        LastArgBuf {
            buf: [0; 128],
            len: 0,
            owned: None,
        }
    }

    fn set(&mut self, value: &str) {
        if value.len() <= self.buf.len() {
            self.buf[..value.len()].copy_from_slice(value.as_bytes());
            self.len = value.len();
            self.owned = None;
        } else {
            self.owned = Some(value.to_string());
        }
    }

    fn as_str(&self) -> &str {
        match &self.owned {
            Some(owned) => owned,
            None => std::str::from_utf8(&self.buf[..self.len]).unwrap_or(""),
        }
    }
}

impl Executor {
    /// State admission (7.3): does the CURRENT shell state let the plan
    /// stand in for the walker for these command shapes? Re-run whenever the
    /// armed epoch moved. Every input read here has a bump site (see the
    /// duty table, section E); the checks that could not be proven covered
    /// are re-evaluated live at every list entry instead
    /// ([`Self::plan_list_entry_ok`]).
    fn plan_state_admits(&self, cmds: &[PlanKind]) -> bool {
        super::exec_profile::ensure_init();
        if super::exec_profile::P_ENABLED.load(Ordering::Relaxed)
            || super::profiler::session_active()
        {
            return false;
        }
        let env = &self.shell_state.env_vars;
        if PLAN_OFF_OPTIONS
            .iter()
            .any(|name| env.shell_option_enabled(name))
            || self.posix_mode_enabled()
            || crate::builtins::shopt::option_enabled(env, "extdebug")
            || !self.shell_state.aliases.is_empty()
            || self.debugger_session_here()
        {
            return false;
        }
        if env.has_loop_blocking_trap() {
            return false;
        }
        let mut used = [false; 3];
        for cmd in cmds {
            match cmd {
                PlanKind::Assign => {}
                PlanKind::BareColon => used[BuiltinKind::Colon as usize] = true,
                PlanKind::Builtin { kind, .. } => used[*kind as usize] = true,
            }
        }
        for (kind, name) in BuiltinKind::ALL {
            if used[kind as usize]
                && (self.shell_state.functions.contains_key(name)
                    || self.function_name_for_command_word(name).is_some()
                    || crate::builtins::enable::is_disabled(env, name)
                    || crate::builtins::dynamic::is_loaded(name))
            {
                return false;
            }
        }
        true
    }

    /// Per-list live gates: shell conditions that change the walker's
    /// per-list or per-command behavior and are cheap to read, so they are
    /// re-read here rather than epoch-tracked. `false` hands this whole list
    /// to the walker (not sticky).
    fn plan_list_entry_ok(&self, has_assign: bool) -> bool {
        // The walker raises evalerror_exec_depth before its depth-gated
        // blocks run. At depth >= 2 outside an eval DISCARD boundary the
        // reader-only blocks (command_number, reader_command_line, the
        // pending-signal notice flush, ...) are dead.
        let depth = self.evalerror_exec_depth.get() + 1;
        depth >= 2
            && self.eval_list_depth.get() != Some(depth)
            && !self.debug_trap_running
            && !self.error_trap_running
            && !self.return_trap_running
            && !self.signal_trap_running
            && !self.exit_trap_running
            && !self.nofork_spawn_body_candidate_pending.get()
            && !self.nofork_spawn_body_walk_pending.get()
            && self.exec_replace_stamp_hold.get() == 0
            && self.nofork_spawn_stamp_hold.get() == 0
            && !matches!(self.respawn_payload_face.get(), 1..=3)
            && !self.pipeline_stage_pre_traced.get()
            && (!has_assign
                || (self.assignment_input_process_substitution_files.is_empty()
                    && self.assignment_output_process_substitutions.is_empty()))
    }

    /// Value of a `"$name"` operand, or `None` when the plan cannot read it
    /// exactly like the walker's expansion would (non-plain scalar, marker
    /// bytes). Unset reads as empty (`set -u` is excluded by admission).
    fn plan_quoted_value(&self, name: &str) -> Option<&str> {
        // Direct operands pass plan_name_ok, but a nameref can escape
        // that domain and point to bookkeeping written by the prologue.
        // Let the walker expand it after stamping, before bind_lastarg
        // (GNU execute_cmd.c:4617,4943). No plan effects have run yet.
        if self.shell_state.env_vars.attr_of(name).nameref {
            return None;
        }
        match self.plain_scalar_value_ref(name)? {
            Some(value) => {
                if crate::executor::markers::contains_word_marker_bytes(value) {
                    None
                } else {
                    Some(value)
                }
            }
            None => Some(""),
        }
    }

    /// Run one loop body iteration through the plan slot, falling back to
    /// the walker whenever the plan cannot stand in for it. With no plan this
    /// is exactly `execute_ast_inner(body)`.
    pub(in crate::executor) fn execute_loop_body_planned(
        &mut self,
        body: &[CommandNode],
        slot: &mut LoopBodyPlan,
    ) -> Result<(), ExecuteError> {
        match slot {
            LoopBodyPlan::Off => return self.execute_ast_inner(body),
            LoopBodyPlan::Idle(seen) => {
                if *seen < PLAN_WARMUP_ITERS {
                    *seen += 1;
                    return self.execute_ast_inner(body);
                }
                // Read the epoch BEFORE the admission reads any state: a
                // bump racing the admission can only make the plan re-admit.
                let epoch = armed_epoch();
                match compile_static(body) {
                    Some((cmds, lines)) if self.plan_state_admits(&cmds) => {
                        *slot = LoopBodyPlan::Active(LoopPlan { epoch, cmds, lines });
                    }
                    _ => {
                        *slot = LoopBodyPlan::Off;
                        return self.execute_ast_inner(body);
                    }
                }
            }
            LoopBodyPlan::Active(_) => {}
        }
        let LoopBodyPlan::Active(plan) = slot else {
            return self.execute_ast_inner(body);
        };
        let has_assign = plan.cmds.iter().any(|cmd| matches!(cmd, PlanKind::Assign));
        if plan.cmds.len() != body.len() || !self.plan_list_entry_ok(has_assign) {
            return self.execute_ast_inner(body);
        }
        // List-level bookkeeping of execute_ast_inner / execute_ast_inner_walk
        // that is not dead for a planned list.
        let saved_timed_dispatch_depth = self.timed_dispatch_depth.replace(0);
        self.evalerror_exec_depth
            .set(self.evalerror_exec_depth.get() + 1);
        let outcome = self.run_planned_list(body, plan);
        self.evalerror_exec_depth
            .set(self.evalerror_exec_depth.get().saturating_sub(1));
        self.timed_dispatch_depth.set(saved_timed_dispatch_depth);
        match outcome? {
            ListOutcome::Done => Ok(()),
            ListOutcome::Fallback { at, sticky_off } => {
                if sticky_off {
                    *slot = LoopBodyPlan::Off;
                }
                self.execute_ast_inner(&body[at..])
            }
        }
    }

    /// The planned list: per command, the walker's per-command duties that
    /// can act for an admitted shape, in the walker's order.
    fn run_planned_list(
        &mut self,
        body: &[CommandNode],
        plan: &mut LoopPlan,
    ) -> Result<ListOutcome, ExecuteError> {
        for (index, command) in body.iter().enumerate() {
            // execute_ast_inner_body loop head (ast_exec.rs): one-shot flags
            // the walker consumes or acts on. Any of them set => the walker
            // owns this command.
            if self.fg_sigint_unwind
                || self.host_cancel_requested()
                || self.loop_control_pending()
                || self.stopped_loop_breaking > 0
                || self.last_command_substitution_parse_error.get()
                || self.evalerror_pending.get()
            {
                return Ok(ListOutcome::Fallback {
                    at: index,
                    sticky_off: false,
                });
            }
            self.command_expansion_failed.set(false);
            self.err_trap_fired_at_dispatch.set(false);
            self.word_expansion_comsub_exit.set(None);
            self.refresh_background_jobs()?;
            self.run_pending_signal_traps()?;
            // A trap action or the job refresh above may have changed plan
            // state: re-admit before anything below relies on it.
            let now = armed_epoch();
            if plan.epoch != now {
                if !self.plan_state_admits(&plan.cmds) {
                    return Ok(ListOutcome::Fallback {
                        at: index,
                        sticky_off: true,
                    });
                }
                plan.epoch = now;
            }
            // Belt and braces for the one admission input with many writers
            // (the alias table): re-read it live, it is a length test.
            if !self.shell_state.aliases.is_empty() {
                return Ok(ListOutcome::Fallback {
                    at: index,
                    sticky_off: true,
                });
            }
            let kind = &plan.cmds[index];
            let planned = plan.lines[index];
            // Resolve every `"$name"` operand before any state is touched, so
            // a refusal hands an untouched command to the walker.
            let mut last_buf = LastArgBuf::new();
            if let PlanKind::Builtin {
                quoted_args, last, ..
            } = kind
            {
                for name in quoted_args.iter() {
                    if self.plan_quoted_value(name).is_none() {
                        return Ok(ListOutcome::Fallback {
                            at: index,
                            sticky_off: true,
                        });
                    }
                }
                if let LastWord::QuotedVar(name) = last {
                    match self.plan_quoted_value(name) {
                        Some(value) => last_buf.set(value),
                        None => {
                            return Ok(ListOutcome::Fallback {
                                at: index,
                                sticky_off: true,
                            })
                        }
                    }
                }
            }
            // Resolve against the live registry at dispatch, just as the
            // walker does. A different session may have loaded a replacement
            // since admission. Fall back before stamping or binding anything.
            if !matches!(kind, PlanKind::Assign)
                && crate::builtins::dynamic::is_loaded(&command.words[0])
            {
                return Ok(ListOutcome::Fallback {
                    at: index,
                    sticky_off: true,
                });
            }
            self.set_current_line_planned(planned);
            // The walker sets pre_stamped_line right before execute_command,
            // which consumes it on entry: net false.
            self.pre_stamped_line.set(false);
            self.pipestatus_write_absorbed.set(false);

            // execute_command / execute_command_with_procsub_scope prologue.
            self.advance_preopened_generation();
            let command_generation = self.preopened_generation.get();
            if self.suppress_errexit == 0 {
                self.errexit_suppressed_terminal.set(false);
            }
            self.clear_command_expansion_memos();
            self.set_current_command(command);

            match kind {
                PlanKind::BareColon => {
                    // execute_bare_colon_command (command_prepare/mod.rs).
                    self.note_simple_command_dispatch(":");
                    self.note_builtin_dispatch(Self::builtin_dispatch_class(":"));
                    let _profiler_command = super::profiler::enter_prepared_command(":");
                    self.special_builtin_failed.set(false);
                    self.exit_code = crate::builtins::colon::colon();
                    self.update_underscore_parameter(command);
                    *self.shell_state.this_command_name.borrow_mut() = None;
                }
                PlanKind::Builtin { kind, last, .. } => {
                    let word = command.words[0].as_str();
                    self.note_simple_command_dispatch(word);
                    self.note_builtin_dispatch(Self::builtin_dispatch_class(word));
                    let _profiler_command = super::profiler::enter_prepared_command(word);
                    self.special_builtin_failed.set(false);
                    *self.shell_state.expansion_command_name.borrow_mut() =
                        self.shell_state.this_command_name.borrow().clone();
                    self.exit_code = match kind {
                        BuiltinKind::Colon => crate::builtins::colon::colon(),
                        BuiltinKind::True => crate::builtins::colon::true_builtin(),
                        BuiltinKind::False => crate::builtins::colon::false_builtin(),
                    };
                    if self.take_builtin_write_failed() && self.exit_code == 0 {
                        self.exit_code = 1;
                    }
                    super::shell_options::flush_process_stdout();
                    match last {
                        LastWord::Literal(text) => self.bind_underscore(text),
                        LastWord::QuotedVar(_) => self.bind_underscore(last_buf.as_str()),
                    }
                    *self.shell_state.this_command_name.borrow_mut() = None;
                }
                PlanKind::Assign => {
                    // execute_command's `words.is_empty()` arm, then the
                    // empty-words fast lane (command_prepare/mod.rs).
                    *self.shell_state.this_command_name.borrow_mut() = None;
                    *self.shell_state.expansion_command_name.borrow_mut() = None;
                    if !self.try_execute_fast_plain_scalar_assignments(command) {
                        // The lane refused (readonly, special name, non-plain
                        // source, ...). The walker re-runs the command from
                        // the top; every duty above is idempotent.
                        return Ok(ListOutcome::Fallback {
                            at: index,
                            sticky_off: true,
                        });
                    }
                    self.exit_code = 0;
                    self.bind_underscore("");
                }
            }

            // execute_command epilogue.
            if !self.shell_state.history_comment_char_armed
                && self.shell_state.env_vars.has_histtimeformat()
            {
                self.shell_state.history_comment_char_armed = true;
            }
            self.retire_preopened_from_generation(command_generation);
            // The boundary reconcile has nothing to do while no typed cell
            // named BASH_ALIASES / BASH_CMDS can exist (the store records
            // every mutator that names them), which spares two ordered-map
            // probes per command.
            if !self.shell_state.variables.dynamic_assoc_cells_untouched() {
                self.sync_dynamic_assoc_cells();
            }
            #[cfg(debug_assertions)]
            self.verify_typed_cells();

            // Walker post-dispatch: PIPESTATUS for a simple command.
            if !self.pipestatus_write_absorbed.replace(false) {
                self.set_pipestatus_slice(&[self.exit_code]);
            }
        }
        // Walker list tail: a comsub parse error recorded by the last
        // command's trap poll is the walker's to report (an empty walk runs
        // exactly that tail); otherwise the final signal-trap poll.
        if self.last_command_substitution_parse_error.get() {
            return Ok(ListOutcome::Fallback {
                at: body.len(),
                sticky_off: false,
            });
        }
        self.run_pending_signal_traps()?;
        #[cfg(test)]
        tests::COMPLETED.with(|n| n.set(n.get() + 1));
        Ok(ListOutcome::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        pub(super) static COMPLETED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn fourth_iteration_runs_plan_and_matches_walker() {
        let run = |mut slot| {
            let mut exec = Executor::new();
            exec.evalerror_exec_depth.set(1);
            let body = parse_body("for i in 1 2 3 4; do false last; done");
            COMPLETED.with(|n| n.set(0));
            for _ in 0..4 {
                exec.execute_loop_body_planned(&body, &mut slot).unwrap();
            }
            (
                COMPLETED.with(|n| n.get()),
                exec.exit_code,
                exec.shell_state.env_vars.get("_").cloned(),
                exec.shell_state.pipestatus.clone(),
            )
        };
        let walker = run(LoopBodyPlan::Off);
        let planned = run(LoopBodyPlan::Idle(0));
        assert_eq!(walker.0, 0);
        assert_eq!(planned.0, 1);
        assert_eq!(planned.1, 1);
        assert_eq!(planned.2.as_deref(), Some("last"));
        assert_eq!(
            (planned.1, planned.2, planned.3),
            (walker.1, walker.2, walker.3)
        );
    }

    #[test]
    fn nameref_to_line_bookkeeping_uses_the_current_command() {
        let source = r#"declare -n ref=__RUBASH_CURRENT_LINE
for i in 1 2 3 4; do
    true previous
    true "$ref"
done"#;
        let tokens =
            crate::lexer::tokenize_with_options(source, crate::lexer::TokenizeOptions::default());
        let mut exec = Executor::new();
        exec.execute_ast(&crate::parser::parse(&tokens)).unwrap();
        assert_eq!(
            exec.shell_state.env_vars.get("_").map(String::as_str),
            Some("4")
        );
    }

    #[test]
    fn trap_cache_follows_table_and_trap_writes() {
        let mut env = Executor::new().shell_state.env_vars.clone();
        assert!(!env.has_loop_blocking_trap());
        env.insert(format!("__RUBASH_{}", "COUNTER"), "4".to_string());
        assert!(!env.has_loop_blocking_trap());
        let mut other = env.clone();
        let trap = format!("{}DEBUG", crate::builtins::trap::TRAP_PREFIX);
        other.insert(trap.clone(), ":".to_string());
        assert!(other.has_loop_blocking_trap());
        assert!(!env.has_loop_blocking_trap());
        other.remove(&trap);
        assert!(!other.has_loop_blocking_trap());
    }

    fn parse_body(source: &str) -> Vec<CommandNode> {
        let tokens =
            crate::lexer::tokenize_with_options(source, crate::lexer::TokenizeOptions::default());
        let ast = crate::parser::parse(&tokens);
        let for_command = ast.commands[0]
            .for_command
            .as_ref()
            .expect("test source is a for loop");
        for_command.body.clone()
    }

    fn kinds(source: &str) -> Option<Vec<String>> {
        let body = parse_body(source);
        let mut out = Vec::new();
        for cmd in &body {
            let kind = classify_node(cmd)?;
            out.push(match kind {
                PlanKind::Assign => "assign".to_string(),
                PlanKind::BareColon => "colon".to_string(),
                PlanKind::Builtin { kind, .. } => format!("{kind:?}"),
            });
        }
        Some(out)
    }

    #[test]
    fn epoch_allowlist_matches_per_command_bookkeeping_keys() {
        for key in [
            "__RUBASH_CURRENT_LINE",
            "__RUBASH_CMD_START_LINE",
            "__RUBASH_CURRENT_COMMAND",
            "__RUBASH_LAST_COMMAND",
            "__RUBASH_CURRENT_FILE",
            "__RUBASH_HASH_TABLE",
        ] {
            assert!(!key_moves_armed_epoch(key), "{key}");
        }
        for key in [
            "__RUBASH_SETOPT_xtrace",
            "__RUBASH_TRAP_DEBUG",
            "__RUBASH_POSIX_MODE",
            "__RUBASH_EXPORTED_VARS",
        ] {
            assert!(key_moves_armed_epoch(key), "{key}");
        }
        for key in [
            "__RUBASH_ARITH_EXP_EXPANDED",
            "__RUBASH_ARITH_SUBSCRIPT_EXPR",
            "__RUBASH_ARITH_READONLY_ERROR",
            "__RUBASH_ARITH_NOASSIGN_ERROR",
        ] {
            assert!(!key_moves_armed_epoch(key), "{key}");
        }
        assert!(!key_moves_armed_epoch("PATH"));
        assert!(!key_moves_armed_epoch("_"));
    }

    #[test]
    fn bump_is_monotonic() {
        let before = armed_epoch();
        bump_armed_epoch();
        assert!(armed_epoch() > before);
    }

    #[test]
    fn classifies_admitted_shapes() {
        assert_eq!(
            kinds("for i in 1 2; do v=hello; :; true; false; : a b; true \"$v\"; done"),
            Some(vec![
                "assign".to_string(),
                "colon".to_string(),
                "True".to_string(),
                "False".to_string(),
                "Colon".to_string(),
                "True".to_string(),
            ])
        );
    }

    #[test]
    fn rejects_everything_else() {
        for source in [
            "for i in 1 2; do echo hi; done",
            "for i in 1 2; do : > /dev/null; done",
            "for i in 1 2; do v=$(echo x); done",
            "for i in 1 2; do v=a:b w=c; done",
            "for i in 1 2; do v+=x; done",
            "for i in 1 2; do v=1 :; done",
            "for i in 1 2; do : $v; done",
            "for i in 1 2; do : -x; done",
            "for i in 1 2; do true || false; done",
            "for i in 1 2; do ! true; done",
            "for i in 1 2; do true & :; done",
            "for i in 1 2; do : | :; done",
            "for i in 1 2; do (true); done",
            "for i in 1 2; do declare v=1; done",
            "for i in 1 2; do arr=(a b); done",
            "for i in 1 2; do : *; done",
        ] {
            assert_eq!(kinds(source), None, "{source}");
        }
    }

    #[test]
    fn names_are_plain_identifiers() {
        assert!(plan_name_ok("v"));
        assert!(plan_name_ok("line_1"));
        assert!(!plan_name_ok("_"));
        assert!(!plan_name_ok("1v"));
        assert!(!plan_name_ok(""));
        assert!(!plan_name_ok("a-b"));
    }
}
