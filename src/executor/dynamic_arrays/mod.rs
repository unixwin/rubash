use super::*;
use std::hash::BuildHasher;

#[cfg(test)]
thread_local! {
    // Test-only count of full snapshots built on this thread, pinning
    // that call-heavy plain-decimal arithmetic skips the snapshot.
    pub(crate) static ARITH_DYNAMIC_CONTEXT_BUILDS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// Lazy dynamic-parameter context for arithmetic evaluation — the port of
/// GNU's read-time `dynamic_value` getters (variables.c:1844
/// initialize_dynamic_variables / INIT_DYNAMIC_VAR at :1202, resolved
/// through find_variable at expr.c:1150 expr_streval). See
/// [`Executor::arith_dynamic_context`] for the cost model.
#[derive(Debug, Clone)]
pub(crate) struct ArithDynamicContext {
    bashpid: u32,
    subshell_depth: usize,
    histcmd: usize,
    funcname_top: Option<String>,
    debug_trap_command: Option<String>,
    pipestatus_first: i32,
    /// Sparse (index, status) snapshot of the live PIPESTATUS cell
    /// (rubash#1364 R3); empty unless the cell shape is LiveArray.
    /// Arithmetic element reads consult it because the env mirror
    /// never carries pipeline results — the completion writer updates
    /// the cell state only.
    pipestatus_entries: Vec<(i64, i32)>,
    /// The PIPESTATUS cell's scalar text when its shape is Scalar
    /// (rubash#1555): a tempenv/local scalar shadow is VT_VARIABLE in
    /// arithmetic too (get_array_value -> array_value_internal), so
    /// element 0 is the text and a negative subscript is INDEX_ERROR
    /// rather than a dense rebase onto the value.
    pipestatus_scalar: Option<String>,
    /// Dynamic names a plain binding owns at context construction
    /// (rubash#2720, Executor::dynamic_name_shadowed): find_variable
    /// reaches the local/tempenv cell before the global dynamic cell,
    /// so the evaluator must read (and write) the plain cell for these
    /// names instead of consulting the dynamic getters or running the
    /// dynamic assignment hooks. PIPESTATUS is not listed: its shape
    /// pair above already encodes its shadow state.
    shadowed_names: Vec<String>,
}

impl ArithDynamicContext {
    /// Resolve one of the nine Executor-injected dynamic names, mirroring
    /// the arms of [`Executor::dynamic_parameter_value`] for exactly those
    /// names (RANDOM/SRANDOM/LINENO/SECONDS/EPOCH* are resolved by the
    /// evaluator itself and never reach here). `env_vars` is the
    /// evaluator's own map — SHELLOPTS/BASHOPTS read the maintained entry
    /// first (identical to what `dynamic_parameter_value` returned), with
    /// the pure-env recompute as the absent-entry fallback for unit-test
    /// maps that never ran the Executor::new binding.
    pub(in crate::executor) fn resolve<S: BuildHasher>(
        &self,
        env_vars: &HashMap<String, String, S>,
        name: &str,
    ) -> Option<String> {
        // rubash#2720: a shadowed name belongs to its plain binding;
        // the evaluator's stored-value legs answer for it.
        if name != "PIPESTATUS" && self.name_shadowed(name) {
            return None;
        }
        match name {
            "BASHPID" => Some(self.bashpid.to_string()),
            "BASH_SUBSHELL" => Some(self.subshell_depth.to_string()),
            "HISTCMD" => Some(self.histcmd.to_string()),
            // variables.c:1526 get_bash_argv0 returns dollar_vars[0]; the
            // script-name chain below is rubash's dollar_vars[0] model.
            "BASH_ARGV0" => Some(script_name_value_from_env(env_vars)),
            // GNU FUNCNAME carries att_invisible and reads unset at
            // function depth 0 (variables.c:1812 make_funcname_visible);
            // the dynamic snapshot omitted it there — funcname_top is None.
            "FUNCNAME" => self.funcname_top.clone(),
            // groups_words() is the single GROUPS source (general.c
            // get_groupset port); keep both readers on it.
            "GROUPS" => Some(groups_words().first().cloned().unwrap_or_default()),
            "BASH_COMMAND" => Some(
                self.debug_trap_command
                    .clone()
                    .or_else(|| env_vars.get("__RUBASH_CURRENT_COMMAND").cloned())
                    .unwrap_or_default(),
            ),
            "SHELLOPTS" => Some(
                env_vars
                    .get("SHELLOPTS")
                    .cloned()
                    .unwrap_or_else(|| crate::builtins::set::shellopts_value(env_vars)),
            ),
            "BASHOPTS" => Some(
                env_vars
                    .get("BASHOPTS")
                    .cloned()
                    .unwrap_or_else(|| crate::builtins::shopt::bashopts_value(env_vars)),
            ),
            "PIPESTATUS" => Some(self.pipestatus_first.to_string()),
            _ => None,
        }
    }

    /// Whether a plain (local/tempenv) binding owned `name` when this
    /// context was built (rubash#2720).
    pub(in crate::executor) fn name_shadowed(&self, name: &str) -> bool {
        self.shadowed_names.iter().any(|bound| bound == name)
    }

    /// Arithmetic `${PIPESTATUS[i]}` / `PIPESTATUS[i]` element read
    /// over the live-cell snapshot (rubash#1364 R3): the outer None
    /// means "no live snapshot — fall back to the env mirror" (scalar
    /// or frozen shapes keep their existing arithmetic posture); the
    /// inner Option is the element verdict, with a negative subscript
    /// resolving against the maximum index exactly like
    /// array_reference (a miss reads as unset, i.e. empty text).
    pub(in crate::executor) fn pipestatus_element(&self, index: i128) -> Option<Option<String>> {
        if let Some(scalar) = &self.pipestatus_scalar {
            // VT_VARIABLE cell (arrayfunc.c array_value_internal via
            // get_array_value): element 0 is the whole string, every
            // other subscript is unset — negatives never rebase.
            return Some(if index == 0 {
                Some(scalar.clone())
            } else {
                None
            });
        }
        if self.pipestatus_entries.is_empty() {
            return None;
        }
        let resolved: i128 = if index < 0 {
            let max_index = self
                .pipestatus_entries
                .last()
                .map(|(index, _)| *index as i128)?;
            max_index + 1 + index
        } else {
            index
        };
        if resolved < 0 {
            return Some(None);
        }
        Some(
            self.pipestatus_entries
                .iter()
                .find(|(entry_index, _)| *entry_index as i128 == resolved)
                .map(|(_, status)| status.to_string()),
        )
    }

    /// Whether a negative subscript on the PIPESTATUS cell is the
    /// INDEX_ERROR case (arrayfunc.c:1580-1586 via get_array_value):
    /// scalar and absent/valueless cells never rebase, so every
    /// negative subscript is bad; a live array rebases against its
    /// maximum index and is bad only when the resolution still
    /// falls below zero (rubash#1555).
    pub(in crate::executor) fn pipestatus_negative_is_bad(&self, index: i128) -> bool {
        if index >= 0 {
            return false;
        }
        if self.pipestatus_scalar.is_some() {
            return true;
        }
        match self.pipestatus_entries.last() {
            Some((max_index, _)) => *max_index as i128 + 1 + index < 0,
            None => true,
        }
    }
}

/// Env-only form of [`Executor::script_name_value`] (GNU
/// variables.c:1526-1545 get_bash_argv0/assign_bash_argv0): the
/// dollar_vars[0] chain lives entirely in env entries, so the arithmetic
/// context can resolve BASH_ARGV0 without an Executor handle.
pub(in crate::executor) fn script_name_value_from_env<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> String {
    env_vars
        .get("BASH_ARGV0")
        .or_else(|| env_vars.get("__RUBASH_ARGV0_AFTER_UNSET"))
        .or_else(|| env_vars.get("__RUBASH_TOP_LEVEL_NAME"))
        .or_else(|| env_vars.get("__RUBASH_SCRIPT_NAME"))
        .or_else(|| env_vars.get("__RUBASH_SHELL_NAME"))
        .cloned()
        .unwrap_or_else(|| "rubash".to_string())
}

/// Resolves dynamic parameters whose values derive solely from `env_vars`
/// (plus the wall clock). Shared between `$SECONDS`-style parameter
/// expansion (via [`Executor::dynamic_parameter_value`]) and arithmetic
/// evaluation, whose parser carries no [`Executor`] handle.
pub(in crate::executor) fn env_derived_dynamic_parameter_value<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    name: &str,
) -> Option<String> {
    match name {
        "EPOCHSECONDS" => Some(current_epoch_seconds().to_string()),
        "EPOCHREALTIME" => {
            let micros = current_epoch_micros();
            Some(format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000))
        }
        // rubash#1649: GNU variables.c get_monoseconds (bash 5.3) —
        // CLOCK_MONOTONIC seconds, gettimeofday fallback inside
        // current_monotonic_seconds.
        "BASH_MONOSECONDS" => Some(current_monotonic_seconds().to_string()),
        "SECONDS" => {
            let start = env_vars
                .get(SHELL_START_EPOCH)
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or_else(current_epoch_seconds);
            let offset = env_vars
                .get(SECONDS_OFFSET)
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(0);
            // GNU variables.c get_seconds: the value is a plain
            // time_t difference plus the assignment offset — a negative
            // assignment (`SECONDS=-100`) reads back negative and ticks
            // up through zero; there is no clamp at 0 (rubash#1083).
            Some((current_epoch_seconds() - start + offset).to_string())
        }
        _ => None,
    }
}

/// GROUPS word list — the process group set (GNU general.c:1281
/// initialize_group_array / variables.c:1637 get_groupset). Shared by
/// the Executor accessors and the arithmetic dynamic context.
/// shquote.c sh_double_quote: wrap in `"` and backslash-escape `\`, `"`,
/// `` ` `` and `$` — the declare -p renderer for dynamic variable values.
fn sh_double_quote_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        if matches!(ch, '\\' | '"' | '`' | '$') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

pub(in crate::executor) fn groups_words() -> Vec<String> {
    // GNU general.c:1281 initialize_group_array feeding variables.c:1637
    // get_groupset: the process group set from getgroups(), with the
    // primary gid guaranteed present and moved to element 0 (an empty
    // getgroups result degrades to just the primary gid). Cached by GNU
    // for the shell's lifetime (group_set is built once); the process
    // group set cannot change under a running shell except through
    // setgroups by the process itself, which rubash never calls.
    // rubash#1046 (the old stub always returned ["0"]).
    #[cfg(unix)]
    {
        use std::sync::OnceLock;
        static GROUPS: OnceLock<Vec<String>> = OnceLock::new();
        GROUPS
            .get_or_init(|| {
                let gid = unsafe { libc::getgid() };
                let mut groups: Vec<libc::gid_t> = vec![0; 64];
                let count = unsafe { libc::getgroups(64, groups.as_mut_ptr()) };
                let mut gids: Vec<u32> = if count > 0 {
                    groups.truncate(count as usize);
                    groups
                } else {
                    Vec::new()
                };
                if gids.is_empty() {
                    gids.push(gid);
                } else if let Some(pos) = gids.iter().position(|&g| g == gid) {
                    if pos != 0 {
                        gids.swap(0, pos);
                    }
                } else {
                    gids.insert(0, gid);
                }
                gids.iter().map(u32::to_string).collect()
            })
            .clone()
    }
    #[cfg(not(unix))]
    {
        vec!["0".to_string()]
    }
}

impl Executor {
    /// Whether a plain binding currently OWNS `name` in place of the
    /// dynamic variable of the same name (rubash#2720).
    ///
    /// GNU registers the dynamic variables as ordinary SHELL_VAR cells
    /// in the global table (variables.c:1844
    /// initialize_dynamic_variables) and every read resolves through
    /// find_variable, which walks the variable-context stack FIRST: a
    /// `local` binding is a separate plain cell that owns reads and
    /// writes while it is visible, and a command-prefix (tempenv)
    /// binding likewise installs its own cell for the command's
    /// duration (variables.c push_context / the temporary-environment
    /// bindings in execute_cmd.c). The dynamic get/set hooks live on the
    /// global cell, so they answer only when no such plain binding
    /// shadows them.
    ///
    /// Rubash's provider instead answers BY NAME, so every dynamic face
    /// must yield when this predicate holds. The precedent in-tree is
    /// DIRSTACK's dirstack_shadowed (same three sources); PIPESTATUS is
    /// exempt at its own faces because its cell-shape machinery
    /// (pipestatus_shape) already encodes the shadow state.
    pub(in crate::executor) fn dynamic_name_shadowed(&self, name: &str) -> bool {
        self.visible_local_scope_index(name).is_some()
            || self.tempenv_names.iter().any(|bound| bound == name)
            || self
                .function_tempenv_names
                .iter()
                .any(|frame| frame.iter().any(|bound| bound == name))
    }

    /// The write-side twin of dynamic_name_shadowed (rubash#2720):
    /// whether a bind of `name` at this moment lands on a plain cell
    /// rather than the global dynamic cell — because a shadow owns the
    /// name, or because the bind is itself a tempenv bind in flight
    /// (apply_temporary_assignments raises the flag; the name reaches
    /// tempenv_names only after its bind lands). The dynamic assignment
    /// hooks (SECONDS offset, RANDOM seed, the provider swallows) live
    /// on the dynamic cell, so they stand down when this holds and the
    /// generic store runs — the DIRSTACK arm's !dirstack_shadowed()
    /// gate (rubash#2424) is the in-tree precedent.
    pub(in crate::executor) fn dynamic_bind_targets_plain_cell(&self, name: &str) -> bool {
        self.applying_temporary_assignments || self.dynamic_name_shadowed(name)
    }

    /// Every by-name read of a dynamic variable passes through here.
    /// GNU's find_variable_internal (variables.c:1175-1189) fires the
    /// getter on each by-name lookup and the getter STORES its result
    /// into the variable's cell — so a later enumeration renders the
    /// cached value, not a fresh computation (rubash#2973). Record
    /// the materialization for the getter-backed scalar cells; the
    /// live-maintained faces (PIPESTATUS, the stack arrays, the
    /// option strings) keep their own storage and are not cached here.
    /// BASH_ARGV0 is stored too: its GNU cell is an ordinary
    /// INIT_DYNAMIC_VAR (variables.c:1850) that is absent from
    /// listings only while value_cell is NULL (print_assignment's
    /// early return, variables.c:1097-1100), and get_bash_argv0's
    /// set_string_value (variables.c:1520-1524) binds dollar_vars[0]
    /// into the cell on every find_variable read — the `values` entry
    /// here is that cell's contents (a stale snapshot after a later
    /// assign_bash_argv0 swallow, exactly like GNU's).
    pub(in crate::executor) fn dynamic_parameter_value(&self, name: &str) -> Option<String> {
        let value = self.dynamic_parameter_value_live(name)?;
        match name {
            "SECONDS" => {
                let mut cells = self.shell_state.dynamic_cells.borrow_mut();
                cells.values.insert(name.to_string(), value.clone());
                // get_seconds earns att_integer on fire
                // (variables.c:1294-1295 via set_int_value).
                cells.integer_earned.insert(name.to_string());
            }
            "EPOCHSECONDS" | "EPOCHREALTIME" | "BASH_MONOSECONDS" | "RANDOM" | "SRANDOM"
            | "BASHPID" | "BASH_SUBSHELL" | "HISTCMD" | "LINENO" | "BASH_COMMAND"
            | "BASH_ARGV0" => {
                self.shell_state
                    .dynamic_cells
                    .borrow_mut()
                    .values
                    .insert(name.to_string(), value.clone());
            }
            "GROUPS" => {
                // A read regenerates the cell (variables.c
                // regen_pgroups); listings show the real elements
                // from then on instead of the empty fresh cell.
                self.shell_state
                    .dynamic_cells
                    .borrow_mut()
                    .groups_materialized = true;
            }
            _ => {}
        }
        Some(value)
    }

    /// GNU's attribute builtins resolve every name-only operand
    /// through find_variable (the operand walks of builtins/
    /// setattr.def export/readonly and builtins/declare.def), and
    /// find_variable_internal fires a dynamic variable's getter,
    /// storing the value into its cell (variables.c:1175-1189). So
    /// `export RANDOM`, `readonly SECONDS` and `declare RANDOM` all
    /// materialize the dynamic cell even though they bind nothing —
    /// a later listing renders the drawn value (rubash#2973; the
    /// behavior rubash#2700's export row pins). Callers gate this on
    /// non-print invocations: assignment operands bind instead of
    /// looking up, and print forms render through the live views.
    pub(in crate::executor) fn fire_dynamic_operand_lookups(&self, args: &[String]) {
        for arg in args {
            if arg.starts_with('-') || arg.starts_with('+') || arg.contains('=') {
                continue;
            }
            let _ = self.dynamic_parameter_value(arg);
        }
    }

    fn dynamic_parameter_value_live(&self, name: &str) -> Option<String> {
        // Hot-path reorder: the UNSET_DYNAMIC_VARS probe below is a
        // SipHash over the name, paid on EVERY variable read (the assoc
        // `k$i` key/value fast lanes resolve `i` through here twice per
        // iteration). A non-dynamic name can never produce a value here —
        // the match below yields None for it either way — so admit only
        // the dynamic-name class first and keep the mark check (GNU
        // variables.c:3839 unbind_variable) for that class. Outcomes are
        // identical in all four combinations (dynamic/non-dynamic x
        // marked/unmarked); only the hash count changes.
        if !matches!(
            name,
            "SECONDS"
                | "EPOCHSECONDS"
                | "EPOCHREALTIME"
                | "BASH_MONOSECONDS"
                | "RANDOM"
                | "SRANDOM"
                | "BASHPID"
                | "BASH_SUBSHELL"
                | "BASH_ARGV0"
                | "FUNCNAME"
                | "BASH_SOURCE"
                | "GROUPS"
                | "LINENO"
                | "BASH_COMMAND"
                | "SHELLOPTS"
                | "BASHOPTS"
                | "PIPESTATUS"
                | "HISTCMD"
        ) {
            return None;
        }
        // GNU variables.c:3839 unbind_variable: `unset -v` unbinds a
        // dynamic variable for the rest of the shell's lifetime.
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            return None;
        }
        // rubash#2720: a visible local or tempenv binding owns the name
        // (find_variable's context stack precedes the global dynamic
        // cell) — the stored read layered after this provider answers.
        if self.dynamic_name_shadowed(name) {
            return None;
        }
        match name {
            "SECONDS" | "EPOCHSECONDS" | "EPOCHREALTIME" | "BASH_MONOSECONDS" => {
                env_derived_dynamic_parameter_value(&self.shell_state.env_vars, name)
            }
            "RANDOM" => Some(self.next_random_value().to_string()),
            "SRANDOM" => Some(self.next_srandom_value().to_string()),
            "BASHPID" => Some(self.bashpid_value().to_string()),
            "BASH_SUBSHELL" => Some(self.shell_state.subshell_depth.get().to_string()),
            // GNU bashhist.c: HISTCMD is always defined — the history
            // number of the current command, i.e. of the most recent
            // history entry (history_base + history_length - 1); the
            // pre-execution add makes that the current line whenever the
            // line was recorded, and it is 0 before anything is recorded
            // (rubash#1071: it read as entirely unset).
            "HISTCMD" => Some(self.histcmd_value().to_string()),
            "BASH_ARGV0" => Some(self.script_name_value()),
            // GNU FUNCNAME carries att_invisible and only becomes visible
            // while a function is executing (variables.c:1812
            // make_funcname_visible, set from execute_cmd.c:5257 on entry
            // and cleared at 5167 on unwind). The "source" frame pushed by
            // evalfile.c:257 does NOT flip visibility, so at the top level
            // (even mid-source) $FUNCNAME reads as unset.
            "FUNCNAME"
                if self.shell_state.function_depth > 0
                    || self.shell_state.exit_unwind_leaked_frames.get() > 0 =>
            {
                Some(self.funcname_stack().first().cloned().unwrap_or_default())
            }
            // GNU variables.c:1892: BASH_SOURCE is an INIT_DYNAMIC_VAR
            // whose get_self reads the live ARRAY object — a scalar read
            // is element 0 of the same array element reads see. Rubash's
            // env mirror cell is only refreshed where the stack is pushed
            // for a `source` frame or a script-name bind, NOT on function
            // entry/exit, so after any function call the scalar read kept
            // returning the frame the cell last froze (rubash#1872:
            // bats' DEBUG trap argument "$BASH_SOURCE" stuck at the
            // loader's file for the whole run). Read the composed view,
            // exactly like the element/storage arms below.
            // GNU subst.c:10131 (parameter_brace_expand): a bare array
            // name's scalar fetch is element 0 (get_string_value) — NULL
            // when the array has no element 0. Under `-c` the array is
            // empty, so the name is UNSET for the operator tests, not
            // set-but-empty: fabricating Some("") here made
            // `${BASH_SOURCE-word}` keep the empty value and
            // `${BASH_SOURCE?err}` pass silently (rubash#2334).
            "BASH_SOURCE" => self
                .dynamic_stack_array_scalar("BASH_SOURCE")
                .unwrap_or_default(),
            "GROUPS" => self.group_value_at(0),
            "LINENO" => Some(
                self.shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_LINE")
                    .cloned()
                    .unwrap_or_else(|| "1".to_string()),
            ),
            "BASH_COMMAND" => Some(
                self.shell_state
                    .debug_trap_command
                    .borrow()
                    .clone()
                    .or_else(|| {
                        self.shell_state
                            .env_vars
                            .get("__RUBASH_CURRENT_COMMAND")
                            .cloned()
                    })
                    .unwrap_or_default(),
            ),
            // GNU has no per-read re-render for SHELLOPTS/BASHOPTS: they are
            // ordinary (readonly) variables whose VALUES are rewritten at
            // every option change (builtins/set.def set_option ->
            // reset_option_vars rebinds SHELLOPTS; builtins/shopt.def
            // toggle_shopts -> set_bashopts rebinds BASHOPTS), and every
            // read — parameter expansion or find_variable via
            // expr.c:1150 expr_streval — returns the stored value. Rubash's
            // flip sites maintain the stored entry the same way
            // (set_shell_option / sync_shell_option_flag rewrite
            // SHELLOPTS after every __RUBASH_SETOPT_* write — those two are
            // the only production writers of the option keys; shopt.rs's
            // single SHOPT_STATE mutation site rewrites BASHOPTS at :383).
            // Read the maintained entry; render only when it is absent
            // (fresh unit-test maps without Executor::new's init binding).
            // This keeps `(( x ))`/`$(( SHELLOPTS ... ))` from re-walking
            // the whole option table on every arithmetic evaluation.
            "SHELLOPTS" => Some(
                self.shell_state
                    .env_vars
                    .get("SHELLOPTS")
                    .cloned()
                    .unwrap_or_else(|| {
                        crate::builtins::set::shellopts_value(&self.shell_state.env_vars)
                    }),
            ),
            "BASHOPTS" => Some(
                self.shell_state
                    .env_vars
                    .get("BASHOPTS")
                    .cloned()
                    .unwrap_or_else(|| {
                        crate::builtins::shopt::bashopts_value(&self.shell_state.env_vars)
                    }),
            ),
            // GNU: $PIPESTATUS is element 0 of the array cell — an
            // absent or valueless cell (before the first command, or
            // frozen by a valueless declaration) reads as unset, not
            // as a fabricated 0 (rubash#1363/#1364).
            "PIPESTATUS" => match self.shell_state.pipestatus_shape {
                // Element 0 BY INDEX (rubash#1364 R3): on a sparse
                // live array whose smallest index is above 0 the
                // element is unset — the first entry's value is some
                // other pipeline slot's status, never $PIPESTATUS.
                crate::shell::state::PipestatusShape::LiveArray => self
                    .shell_state
                    .pipestatus
                    .iter()
                    .find(|(index, _)| *index == 0)
                    .map(|(_, status)| status.to_string()),
                crate::shell::state::PipestatusShape::Scalar => {
                    self.shell_state.env_vars.get("PIPESTATUS").cloned()
                }
                crate::shell::state::PipestatusShape::Valueless
                | crate::shell::state::PipestatusShape::ValuelessArray
                | crate::shell::state::PipestatusShape::Absent => None,
            },
            _ => None,
        }
    }

    pub(in crate::executor) fn shell_pid_value(&self) -> u32 {
        self.shell_pid
    }

    pub(in crate::executor) fn last_background_pid_value(&self) -> String {
        self.shell_state
            .last_background_pid
            .map(|pid| pid.to_string())
            .unwrap_or_default()
    }

    /// Joins positional parameters with the first character of IFS, matching
    /// Bash's `$*` / `"$*"` semantics: default IFS => space, empty IFS =>
    /// no separator.
    pub(in crate::executor) fn positional_params_star_joined(&self) -> String {
        let ifs = self
            .shell_state
            .env_vars
            .get("IFS")
            .cloned()
            .unwrap_or_else(|| " \t\n".to_string());
        match ifs.chars().next() {
            Some(separator) => self
                .shell_state
                .positional_window()
                .join(&separator.to_string()),
            None => self.shell_state.positional_window().concat(),
        }
    }

    /// GNU variables.c:1393-1408 assign_random: a numeric bind to RANDOM
    /// reseeds the generator (rseed = seed, last_random_value = 0); a
    /// non-numeric value fails valid_number and leaves the state alone.
    /// Applied on the declare/typeset/local bind path, whose assignment
    /// operands bypass apply_shell_assignment's own seed (rubash#541).
    /// A RANDOM seed written as a canonical decimal integer (optional
    /// sign, no leading zero) seeds directly; anything else (`010`,
    /// `0x10`, `abc`, `42x`) goes through evalexp like GNU assign_random
    /// (rubash#1082).
    pub(in crate::executor) fn canonical_decimal_seed(value: &str) -> Option<i64> {
        let trimmed = value.trim();
        let digits = trimmed
            .strip_prefix('-')
            .or_else(|| trimmed.strip_prefix('+'))
            .unwrap_or(trimmed);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if digits.len() > 1 && digits.starts_with('0') {
            return None;
        }
        trimmed.parse::<i64>().ok()
    }

    /// The declare-family dynamic bind hooks (rubash#541, rubash#2720).
    ///
    /// GNU variables.c:1393-1408 assign_random: RANDOM is
    /// INIT_DYNAMIC_VAR with assign_random, so a declare/typeset bind
    /// reseeds the generator exactly like a plain `RANDOM=<n>`
    /// assignment (rubash#541's declare -p getter read exposed the
    /// missing seed as a shifted exp.tests ${#RANDOM} sequence); a
    /// SECONDS bind likewise moves the offset (get_seconds'
    /// assignment base). The hooks live on the global dynamic cell, so
    /// they run only when the declare bind actually targets that cell:
    /// `binds_global` is the caller's locality verdict (a declare in a
    /// function without -g creates/binds a LOCAL plain cell — no hook;
    /// the local builtin without -g likewise), a print invocation
    /// never binds, and a tempenv shadow owns the name even for a
    /// global-shaped declare. -g names the global cell explicitly and
    /// overrides a local shadow (but not a print).
    pub(in crate::executor) fn apply_declare_dynamic_hooks(
        &mut self,
        args: &[String],
        binds_global: bool,
    ) {
        if declare_args_request_print(args) {
            return;
        }
        if !binds_global && !declare_args_force_global(args) {
            return;
        }
        let force_global = declare_args_force_global(args);
        for arg in args {
            let Some((name, value)) = arg.split_once('=') else {
                continue;
            };
            if name.ends_with('+') || !matches!(name, "RANDOM" | "SECONDS") {
                continue;
            }
            if !force_global && self.dynamic_name_shadowed(name) {
                continue;
            }
            // variables.c:3839: an unset dynamic name binds as an
            // ordinary variable — the builtin's plain storage owns it.
            if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
                continue;
            }
            match name {
                "RANDOM" => {
                    if let Some(seed) = Self::canonical_decimal_seed(value) {
                        self.shell_state.random_state.rseed.set(seed as u32);
                        self.shell_state.random_state.last_value.set(0);
                    } else if let Some(seed) =
                        crate::executor::arithmetic::eval_conditional_arith_value(
                            value,
                            &self.shell_state.env_vars,
                        )
                    {
                        // Same evalexp seeding as the plain assignment path
                        // (rubash#1082); a failed evaluation leaves the seed
                        // alone — declare's caller surfaces the evalerror.
                        self.shell_state.random_state.rseed.set(seed as u32);
                        self.shell_state.random_state.last_value.set(0);
                    }
                    // A failed evaluation leaves the seed alone; the evalerror
                    // record stays for the declare caller's diagnostic path.
                }
                "SECONDS" => {
                    // The apply_shell_assignment arm's offset computation,
                    // verbatim: the assigned value becomes the new base.
                    let assigned = value.trim().parse::<i64>().unwrap_or(0);
                    let start = self
                        .shell_state
                        .env_vars
                        .get(SHELL_START_EPOCH)
                        .and_then(|value| value.parse::<i64>().ok())
                        .unwrap_or_else(current_epoch_seconds);
                    let elapsed = current_epoch_seconds() - start;
                    self.shell_state
                        .env_vars
                        .insert(SECONDS_OFFSET.to_string(), (assigned - elapsed).to_string());
                }
                _ => unreachable!(),
            }
            // The declare-family bind stores the literal into the
            // dynamic cell like any bind_variable (rubash#2973).
            self.shell_state
                .dynamic_cells
                .borrow_mut()
                .values
                .insert(name.to_string(), value.to_string());
        }
    }

    /// The attribute class (integer, array) of a dynamic variable's
    /// declaration cell — the same per-name split
    /// dynamic_declaration_view's render arms encode (integer:
    /// RANDOM/SECONDS/SRANDOM/BASHPID/HISTCMD via their att_integer
    /// registration, variables.c:1858-1875; array: the stack/group
    /// carriers, FUNCNAME included — its INIT_DYNAMIC_ARRAY_VAR cell
    /// carries att_array, variables.c:1835-1839). Listing filters
    /// adjudicate dynamic names by this class (rubash#2700).
    pub(in crate::executor) fn dynamic_declaration_class(name: &str) -> (bool, bool) {
        match name {
            "RANDOM" | "SECONDS" | "SRANDOM" | "BASHPID" | "HISTCMD" => (true, false),
            "GROUPS" | "PIPESTATUS" | "BASH_ARGC" | "BASH_ARGV" | "BASH_SOURCE" | "BASH_LINENO"
            | "FUNCNAME" => (false, true),
            _ => (false, false),
        }
    }

    /// The assignment-form listing supply for the dynamic registry's
    /// VISIBLE class (GROUPS, PIPESTATUS and the source-stack
    /// arrays): `set` and bare `declare` enumerate them from the
    /// cell contents, like GNU's print_var_list over real cells
    /// (rubash#2700). A shadowed or unset name is skipped — its plain
    /// binding (or absence) owns the listing line. The GROUPS cell
    /// is empty until a read regenerates it (rubash#2973). The
    /// PIPESTATUS cell holds the last pipeline's statuses once a
    /// command has run, and print_var_list shows it
    /// (`PIPESTATUS=([0]="0")`); only its live-array shape is a cell
    /// enumeration renders — the scalar/valueless shapes are plain
    /// bindings the table walk already owns. The invisible provider
    /// scalars never appear in print_var_list (their cells are
    /// value-less until read, and print_assignment skips unset-valued
    /// cells), so they stay out of this supply. FUNCNAME joins the
    /// supply on the same rule GNU's print_var_list applies
    /// (variables.c:1066-1073 skips att_invisible cells): at depth 0
    /// the array is invisible and empty, so no line; inside a
    /// function the live stack renders (rubash#2770).
    pub(in crate::executor) fn dynamic_set_views(
        &self,
    ) -> Vec<crate::builtins::set::DynamicSetView> {
        let mut views = Vec::new();
        for name in ["GROUPS", "BASH_SOURCE", "BASH_LINENO"] {
            if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name)
                || self.dynamic_name_shadowed(name)
            {
                continue;
            }
            let values = if name == "GROUPS" {
                if self.shell_state.dynamic_cells.borrow().groups_materialized {
                    groups_words()
                } else {
                    Vec::new()
                }
            } else {
                self.dynamic_stack_array_values(name).unwrap_or_default()
            };
            views.push(crate::builtins::set::DynamicSetView {
                name: name.to_string(),
                storage: format_indexed_array_values(values),
                scalar: false,
            });
        }
        // rubash#3026: BASH_ARGV0's GNU cell is never att_invisible —
        // it is absent from print_var_list only while value_cell is
        // NULL (variables.c:1097-1100 print_assignment early-return),
        // and every by-name read binds dollar_vars[0] into it via
        // get_bash_argv0's set_string_value (variables.c:1520-1524).
        // The `values` entry is that stored cell; while it is absent
        // the cell is valueless and the listing shows no line, and the
        // INVISIBLE mark (the unset-cell stand-in, init.rs) must not
        // hide the materialized name from this supply either. A
        // shadowed or unset name is skipped on the same rule as the
        // names above.
        if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "BASH_ARGV0")
            && !self.dynamic_name_shadowed("BASH_ARGV0")
        {
            if let Some(value) = self
                .shell_state
                .dynamic_cells
                .borrow()
                .values
                .get("BASH_ARGV0")
            {
                views.push(crate::builtins::set::DynamicSetView {
                    name: "BASH_ARGV0".to_string(),
                    storage: value.clone(),
                    scalar: true,
                });
            }
        }
        // rubash#2770: FUNCNAME is invisible (and empty) at depth 0,
        // so the assignment form shows no line there — only a live,
        // non-empty stack renders, exactly when GNU's print_var_list
        // stops skipping the cell (make_funcname_visible,
        // variables.c:1812-1824). An empty storage would print a
        // phantom `FUNCNAME=()` the oracle never shows.
        if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "FUNCNAME")
            && !self.dynamic_name_shadowed("FUNCNAME")
        {
            let values = self
                .dynamic_stack_array_values("FUNCNAME")
                .unwrap_or_default();
            if !values.is_empty() {
                views.push(crate::builtins::set::DynamicSetView {
                    name: "FUNCNAME".to_string(),
                    storage: format_indexed_array_values(values),
                    scalar: false,
                });
            }
        }
        if matches!(
            self.shell_state.pipestatus_shape,
            crate::shell::state::PipestatusShape::LiveArray
        ) && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "PIPESTATUS")
        {
            let mut entries: Vec<(i64, i32)> = self.shell_state.pipestatus.clone();
            entries.sort_by_key(|(index, _)| *index);
            views.push(crate::builtins::set::DynamicSetView {
                name: "PIPESTATUS".to_string(),
                storage: format_indexed_array_values(
                    entries
                        .into_iter()
                        .map(|(_, status)| status.to_string())
                        .collect(),
                ),
                scalar: false,
            });
        }
        views
    }

    /// The function half of the assignment-form listing
    /// (print_all_shell_variables' print_func_list, builtins/set.def:
    /// 518-527): every function in the table, rendered with the
    /// listing form of the ast_print port (the name=NULL arm of
    /// named_function_string — no `function ` fallback — plus the
    /// definition metadata `declare -f` carries: body kind and
    /// definition redirects), for print_shell_variables to print after
    /// the variables when not in POSIX mode (rubash#3487).
    ///
    /// This render is O(total definition text) across the whole table,
    /// so it must only run when a bare listing actually prints: the
    /// declare/set funnels take it as a lazy
    /// [`crate::builtins::set::FunctionSetViewProvider`] and the
    /// executor call sites pass a closure over the two maps. Eagerly
    /// materializing the views on every declare-family dispatch taxed
    /// every `local` in a function-heavy shell (bats' library is ~150
    /// functions) and made bats' gather pathologically slow
    /// (rubash#3230).
    pub(in crate::executor) fn render_function_set_views(
        functions: &std::collections::HashMap<String, FunctionBody>,
        function_def_infos: &std::collections::HashMap<String, FunctionDefInfo>,
    ) -> Vec<crate::builtins::set::FunctionSetView> {
        functions
            .iter()
            .map(|(name, body)| {
                let info = function_def_infos.get(name);
                let text = crate::parser::ast_print::multiline_function_listing_text(
                    name,
                    &body.commands,
                    info.and_then(|info| info.body_kind),
                    info.map(|info| info.def_redirects.as_slice())
                        .unwrap_or(&[]),
                );
                crate::builtins::set::FunctionSetView {
                    name: name.clone(),
                    text,
                }
            })
            .collect()
    }

    /// The LISTING form of a dynamic variable's declaration view
    /// (rubash#2973): GNU enumeration renders the variable's CELL,
    /// and for the getter-backed dynamics the cell holds only what a
    /// by-name read (or an assignment) stored into it — enumeration
    /// never fires getters (variables.c print_var_list walks cells;
    /// dynamic_value is called from find_variable_internal only,
    /// variables.c:1175-1189). So the provider scalars render from
    /// `dynamic_cells`: the bare name when never materialized, the
    /// cached value otherwise, with att_integer only where the cell
    /// carries it (SECONDS earns it on its first getter fire,
    /// variables.c:1294-1295). GROUPS renders its elements only after
    /// a read regenerated the cell. The live-maintained faces (the
    /// stack arrays, PIPESTATUS) hold their current contents in their
    /// cells continuously, so they delegate to the live view.
    /// BASH_ARGV0 is a table cell and never reaches this path.
    pub(in crate::executor) fn dynamic_cell_view(
        &self,
        name: &str,
    ) -> Option<crate::builtins::declare::DynamicDeclarationView> {
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            return None;
        }
        if name != "PIPESTATUS" && self.dynamic_name_shadowed(name) {
            return None;
        }
        let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
            "r"
        } else {
            ""
        };
        let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
            "x"
        } else {
            ""
        };
        match name {
            // GNU's PIPESTATUS cell does not exist until the first
            // pipeline completes (the Absent shape): enumeration
            // shows nothing for it. The declared valueless shapes DO
            // render (their bare attribute form, rubash#1364), and a
            // live array renders its contents — both via the live
            // view.
            "PIPESTATUS"
                if matches!(
                    self.shell_state.pipestatus_shape,
                    crate::shell::state::PipestatusShape::Absent
                ) =>
            {
                return None;
            }
            "PIPESTATUS" | "BASH_SOURCE" | "BASH_LINENO" | "BASH_ARGC" | "BASH_ARGV"
            | "FUNCNAME" => {
                return self.dynamic_view(name);
            }
            "GROUPS" => {
                let elements = if self.shell_state.dynamic_cells.borrow().groups_materialized {
                    groups_words()
                        .iter()
                        .enumerate()
                        .map(|(index, group)| format!("[{index}]={}", sh_double_quote_text(group)))
                        .collect::<Vec<_>>()
                        .join(" ")
                } else {
                    String::new()
                };
                return Some(crate::builtins::declare::DynamicDeclarationView {
                    name: name.to_string(),
                    text: format!("declare -a{readonly}{exported} GROUPS=({elements})"),
                    integer: false,
                    array: true,
                });
            }
            // rubash#3026: the declaration listing enumerates
            // BASH_ARGV0's cell — never att_invisible in GNU, only
            // valueless until a find_variable read stores into it
            // (the `values` entry dynamic_parameter_value records).
            // Unmaterialized it renders nothing, like the Absent
            // PIPESTATUS arm above.
            "BASH_ARGV0" => {
                let cells = self.shell_state.dynamic_cells.borrow();
                let value = cells.values.get("BASH_ARGV0")?;
                let mut flags = String::new();
                flags.push_str(readonly);
                flags.push_str(exported);
                if flags.is_empty() {
                    flags.push('-');
                }
                return Some(crate::builtins::declare::DynamicDeclarationView {
                    name: name.to_string(),
                    text: format!(
                        "declare -{flags} BASH_ARGV0={}",
                        sh_double_quote_text(value)
                    ),
                    integer: false,
                    array: false,
                });
            }
            _ => {}
        }
        if !matches!(
            name,
            "SECONDS"
                | "EPOCHSECONDS"
                | "EPOCHREALTIME"
                | "BASH_MONOSECONDS"
                | "RANDOM"
                | "SRANDOM"
                | "BASHPID"
                | "BASH_SUBSHELL"
                | "HISTCMD"
                | "LINENO"
                | "BASH_COMMAND"
        ) {
            return None;
        }
        let cells = self.shell_state.dynamic_cells.borrow();
        // variables.c:1858-1875: the integer dynamics carry
        // att_integer from registration; SECONDS is the exception —
        // its cell shows -i only after a getter fire earned it.
        let integer = match name {
            "RANDOM" | "SRANDOM" | "BASHPID" | "HISTCMD" => true,
            "SECONDS" => cells.integer_earned.contains(name),
            _ => false,
        };
        let mut flags = String::new();
        if integer {
            flags.push('i');
        }
        flags.push_str(readonly);
        flags.push_str(exported);
        if flags.is_empty() {
            flags.push('-');
        }
        let text = match cells.values.get(name) {
            Some(value) => format!("declare -{flags} {name}={}", sh_double_quote_text(value)),
            None => format!("declare -{flags} {name}"),
        };
        Some(crate::builtins::declare::DynamicDeclarationView {
            name: name.to_string(),
            text,
            integer,
            array: false,
        })
    }

    /// A dynamic variable's declaration view in the builtin's carrier
    /// type: the rendered text plus its filter class (rubash#2700).
    pub(in crate::executor) fn dynamic_view(
        &self,
        name: &str,
    ) -> Option<crate::builtins::declare::DynamicDeclarationView> {
        let text = self.dynamic_declaration_view(name)?;
        let (integer, array) = Self::dynamic_declaration_class(name);
        Some(crate::builtins::declare::DynamicDeclarationView {
            name: name.to_string(),
            text,
            integer,
            array,
        })
    }
}

mod assoc_and_declare;
mod views_and_stack;

pub(in crate::executor) use assoc_and_declare::{dense_view_element, is_dynamic_array_name};
