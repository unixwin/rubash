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

mod runtime;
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

/// A compiled loop body: one entry per body command, admitted under `epoch`.
pub(in crate::executor) struct LoopPlan {
    epoch: u64,
    cmds: Box<[PlanKind]>,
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

/// All-or-nothing static compile of a loop body.
fn compile_static(body: &[CommandNode]) -> Option<Box<[PlanKind]>> {
    if body.is_empty() {
        return None;
    }
    let mut cmds = Vec::with_capacity(body.len());
    for cmd in body {
        // A node that has not yet passed `command_parse_diagnostics` clean
        // would make that call act; the warmup walks make every reachable
        // node clean, anything else stays on the walker.
        if !cmd.static_diag_clean.is_clean() {
            return None;
        }
        cmds.push(classify_node(cmd)?);
    }
    Some(cmds.into_boxed_slice())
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
