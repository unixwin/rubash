use super::*;
use std::hash::BuildHasher;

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

    /// GNU variables.c initialize_dynamic_variables registers every dynamic
    /// parameter as a hash-table cell carrying a dynamic_value getter
    /// (INIT_DYNAMIC_VAR), so `declare -p NAME` renders the CURRENT dynamic
    /// value with the cell's attributes — `declare -i RANDOM="…"`,
    /// `declare -- LINENO="…"`, `declare -a GROUPS=([0]="0")` — re-evaluated
    /// at display time (rubash#541). None when the name is not a registered
    /// dynamic variable or was `unset` (variables.c:3839 unbind_variable
    /// removes the cell for the rest of the shell's lifetime).
    pub(in crate::executor) fn dynamic_declaration_view(&self, name: &str) -> Option<String> {
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            return None;
        }
        // rubash#2720: a shadowed name renders as its plain binding (the
        // declare storage path below answers) — GNU print_var_list
        // renders the cell find_variable returns, and the local/tempenv
        // cell is a plain one (`declare -- SECONDS="42"` inside the
        // function, not the provider's `declare -i`). PIPESTATUS is
        // exempt: its arms below dispatch on the shadow-aware shape.
        if name != "PIPESTATUS" && self.dynamic_name_shadowed(name) {
            return None;
        }
        // rubash#1394: BASH_ARGC/BASH_ARGV are dynamic stack arrays
        // whose scalar getter does not exist (dynamic_parameter_value
        // has no arm for them and returns None), so render them here
        // from the composed views BEFORE the scalar-value gate below —
        // the same views element reads use (variables.c get_bashargcv
        // materializes the bottom frame on a top-level read; inside a
        // function the arrays stay unmaterialized without extdebug and
        // render as ()).
        if matches!(name, "BASH_ARGC" | "BASH_ARGV") {
            let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
                "x"
            } else {
                ""
            };
            let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
                "r"
            } else {
                ""
            };
            let values = if name == "BASH_ARGC" {
                self.bash_argc_view()
            } else {
                self.bash_argv_view()
            };
            let elements = values
                .iter()
                .enumerate()
                .map(|(index, value)| format!("[{index}]={}", sh_double_quote_text(value)))
                .collect::<Vec<_>>()
                .join(" ");
            return Some(format!(
                "declare -a{readonly}{exported} {name}=({elements})"
            ));
        }
        // rubash#1872: BASH_SOURCE/BASH_LINENO are the same class —
        // dynamic stack arrays (variables.c push_source / execute_
        // function array_push) whose env mirror cells only refresh at
        // source-frame push/pop, so a declare after any function call
        // printed the frozen cell (a returned function's frame on top,
        // the pushed call line missing). Render from the composed
        // views element reads use, before the scalar gate below.
        if matches!(name, "BASH_SOURCE" | "BASH_LINENO") {
            let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
                "x"
            } else {
                ""
            };
            let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
                "r"
            } else {
                ""
            };
            let values = if name == "BASH_SOURCE" {
                self.dynamic_stack_array_values("BASH_SOURCE")
                    .unwrap_or_default()
            } else {
                self.bash_lineno_view()
            };
            let elements = values
                .iter()
                .enumerate()
                .map(|(index, value)| format!("[{index}]={}", sh_double_quote_text(value)))
                .collect::<Vec<_>>()
                .join(" ");
            return Some(format!(
                "declare -a{readonly}{exported} {name}=({elements})"
            ));
        }
        // rubash#2770: FUNCNAME is the same class — a dynamic stack
        // array (variables.c:1835-1839 init_funcname_var:
        // INIT_DYNAMIC_ARRAY_VAR with att_invisible|att_noassign);
        // make_funcname_visible (variables.c:1812-1824) clears
        // att_invisible at function entry. GNU show_var_attributes
        // (builtins/setattr.def:510-511) prints an invisible array
        // as its bare name (`declare -a FUNCNAME` at depth 0), and
        // with elements once visible. Render from the composed view
        // element reads use, before the scalar gate below — the
        // scalar getter is element 0, so the declaration match would
        // otherwise fall through (the named-print seed covered only
        // the named form; listings never saw the live stack).
        if name == "FUNCNAME" {
            let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
                "x"
            } else {
                ""
            };
            let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
                "r"
            } else {
                ""
            };
            let values = self
                .dynamic_stack_array_values("FUNCNAME")
                .unwrap_or_default();
            if values.is_empty() {
                return Some(format!("declare -a{readonly}{exported} FUNCNAME"));
            }
            let elements = values
                .iter()
                .enumerate()
                .map(|(index, value)| format!("[{index}]={}", sh_double_quote_text(value)))
                .collect::<Vec<_>>()
                .join(" ");
            return Some(format!(
                "declare -a{readonly}{exported} FUNCNAME=({elements})"
            ));
        }
        let value = match self.dynamic_parameter_value(name) {
            Some(value) => value,
            // PIPESTATUS renders from the cell shape in the match
            // below, not from this scalar getter: the getter returns
            // None for an absent or valueless cell (the $PIPESTATUS
            // read view, variables.c:6291), which must not gate the
            // declaration view off — a valueless cell still renders
            // (`declare -r PIPESTATUS` after a bare `readonly
            // PIPESTATUS`), and the env-table fallback would bake the
            // static ARRAY mark into its flags (rubash#1364).
            None if name == "PIPESTATUS" => String::new(),
            None => return None,
        };
        let quoted = sh_double_quote_text(&value);
        // mk_env_string/declare -p read the getter's CURRENT value through
        // the cell's attributes: an exported dynamic variable renders
        // `declare -ix …` (GNU: `export RANDOM=42; declare -p RANDOM` shows
        // the next draw with -ix, rubash#541).
        let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
            "x"
        } else {
            ""
        };
        // rubash#1366: readonly flag must also be displayed (GNU shows
        // `declare -ar GROUPS` and `declare -r LINENO` after `readonly`).
        let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
            "r"
        } else {
            ""
        };
        match name {
            // GNU variables.c:1858-1875 initialize_dynamic_variables:
            // RANDOM/SRANDOM/BASHPID each get VSETATTR(att_integer), and
            // HISTCMD's INIT_DYNAMIC_VAR (variables.c:1873) is likewise
            // followed by VSETATTR(v, att_integer) — `declare -p HISTCMD`
            // is `declare -i HISTCMD="..."`, not `declare --`
            // (rubash#1492).
            "RANDOM" | "SECONDS" | "SRANDOM" | "BASHPID" | "HISTCMD" => {
                Some(format!("declare -i{readonly}{exported} {name}={quoted}"))
            }
            "GROUPS" => {
                let elements = groups_words()
                    .iter()
                    .enumerate()
                    .map(|(index, group)| format!("[{index}]={}", sh_double_quote_text(group)))
                    .collect::<Vec<_>>()
                    .join(" ");
                Some(format!(
                    "declare -a{readonly}{exported} {name}=({elements})"
                ))
            }
            // GNU: `declare -p PIPESTATUS` renders the live array as
            // `declare -a PIPESTATUS=([0]="1" [1]="0")` (rubash#1363),
            // a scalar cell as `declare -- PIPESTATUS="99"`, and a
            // valueless cell as its attribute string (`declare -r
            // PIPESTATUS` for a readonly declaration, `declare -a
            // PIPESTATUS` when created with -a). An absent cell is
            // not found. Every non-absent shape renders here: the
            // print fallback consults the table's static array mark
            // and would emit `-a` for all of them (rubash#1364).
            "PIPESTATUS" => {
                // Attribute flags in declaration_scalar_attrs order
                // (builtins/declare/output.rs): the static ARRAY mark
                // init sets names PIPESTATUS's nominal type, so the
                // table fallback would render `-a` for every shape —
                // only a live array (or the att_array valueless cell)
                // carries it in GNU (rubash#1363/#1364).
                let flag = |key: &str, letter: &'static str| -> &'static str {
                    if is_marked_var(&self.shell_state.env_vars, key, "PIPESTATUS") {
                        letter
                    } else {
                        ""
                    }
                };
                let iflag = flag(INTEGER_VARS, "i");
                let nflag = flag(NAMEREF_VARS, "n");
                let rflag = flag(READONLY_VARS, "r");
                let tflag = flag(TRACE_VARS, "t");
                let lflag = flag(LOWERCASE_VARS, "l");
                let uflag = flag(UPPERCASE_VARS, "u");
                let cflag = flag(CAPCASE_VARS, "c");
                match self.shell_state.pipestatus_shape {
                    crate::shell::state::PipestatusShape::LiveArray => {
                        // Real indices (rubash#1364 R3): a sparse
                        // cell declares as ([2]="0"), never renumbered.
                        let elements = self
                            .pipestatus_entries()
                            .iter()
                            .map(|(index, status)| {
                                format!("[{index}]={}", sh_double_quote_text(status))
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                        Some(format!(
                            "declare -a{rflag}{exported} PIPESTATUS=({elements})"
                        ))
                    }
                    crate::shell::state::PipestatusShape::Scalar => {
                        let flags =
                            format!("{iflag}{nflag}{rflag}{tflag}{exported}{lflag}{uflag}{cflag}");
                        let flags = if flags.is_empty() {
                            "--".to_string()
                        } else {
                            format!("-{flags}")
                        };
                        let value = self
                            .shell_state
                            .env_vars
                            .get("PIPESTATUS")
                            .cloned()
                            .unwrap_or_default();
                        Some(format!(
                            "declare {flags} PIPESTATUS={}",
                            sh_double_quote_text(&value)
                        ))
                    }
                    crate::shell::state::PipestatusShape::Valueless
                    | crate::shell::state::PipestatusShape::ValuelessArray => {
                        let aflag = if self.shell_state.pipestatus_shape
                            == crate::shell::state::PipestatusShape::ValuelessArray
                        {
                            "a"
                        } else {
                            ""
                        };
                        let flags = format!(
                            "{aflag}{iflag}{nflag}{rflag}{tflag}{exported}{lflag}{uflag}{cflag}"
                        );
                        let flags = if flags.is_empty() {
                            "--".to_string()
                        } else {
                            format!("-{flags}")
                        };
                        Some(format!("declare {flags} PIPESTATUS"))
                    }
                    crate::shell::state::PipestatusShape::Absent => None,
                }
            }
            "EPOCHSECONDS" | "EPOCHREALTIME" | "BASH_MONOSECONDS" | "LINENO" | "BASH_SUBSHELL"
            | "BASH_ARGV0" | "BASH_COMMAND" => {
                let flags = format!("{readonly}{exported}");
                let flags = if flags.is_empty() {
                    "--".to_string()
                } else {
                    format!("-{flags}")
                };
                Some(format!("declare {flags} {name}={quoted}"))
            }
            _ => None,
        }
    }

    /// GNU bashhist.c histcmd: the history number of the most recent
    /// entry (history_base + history_length - 1); 0 when nothing has
    /// been recorded or no session list is attached (rubash#1071).
    pub(in crate::executor) fn histcmd_value(&self) -> usize {
        // GNU variables.c histcmd stays 0 while history is disabled: the
        // dynamic value tracks the readline-maintained list position, and
        // with `set +o history` the list (even when `history -s` appended
        // to it) never advances the variable (verified GNU 5.3 script:
        // -s a / -s b / -c / -s z all leave $HISTCMD at 0).
        if self
            .shell_state
            .env_vars
            .get("__RUBASH_SETOPT_history")
            .map(String::as_str)
            != Some("1")
        {
            return 0;
        }
        match self.shell_state.session_history.as_ref() {
            Some(session) => {
                let session = session.borrow();
                (session.base + session.entries.len()).saturating_sub(1)
            }
            None => 0,
        }
    }

    pub(in crate::executor) fn dynamic_parameter_is_set(&self, name: &str) -> bool {
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            return false;
        }
        // rubash#2720: a shadowed name's set-ness is its plain binding's
        // (a valued local reads set, a valueless local reads unset) —
        // GNU var_isset answers for the cell find_variable returns.
        // PIPESTATUS is exempt: its shape pair already encodes this.
        if name != "PIPESTATUS" && self.dynamic_name_shadowed(name) {
            return self.shell_state.env_vars.contains_key(name);
        }
        if name == "PIPESTATUS" {
            // A PIPESTATUS cell counts as set only once it holds a
            // value: a live array or a scalar (variables.c var_isset —
            // an att_invisible valueless cell is not set).
            return matches!(
                self.shell_state.pipestatus_shape,
                crate::shell::state::PipestatusShape::LiveArray
                    | crate::shell::state::PipestatusShape::Scalar
            );
        }
        matches!(
            name,
            "EPOCHSECONDS"
                | "EPOCHREALTIME"
                | "BASH_MONOSECONDS"
                | "SECONDS"
                | "RANDOM"
                | "SRANDOM"
                | "BASHPID"
                | "BASH_SUBSHELL"
                | "BASH_ARGV0"
                | "FUNCNAME"
                | "GROUPS"
                | "LINENO"
                | "BASH_COMMAND"
                | "SHELLOPTS"
                | "BASHOPTS"
                | "PIPESTATUS"
                | "HISTCMD"
                // The owner-table views: an unsevered BASH_ALIASES /
                // BASH_CMDS is set (GNU materializes even the empty
                // assoc); `unset` then severs it via UNSET_DYNAMIC_VARS
                // like every other dynamic name (rubash#3573).
                | "BASH_ALIASES"
                | "BASH_CMDS"
        )
    }

    /// Snapshot the dynamic parameters arithmetic evaluation cannot reach
    /// on its own. GNU expr.c:1150 expr_streval resolves operand names
    /// through find_variable, which sees dynamic variables exactly like
    /// `$name` expansion; rubash's evaluator only carries `env_vars`, so
    /// the Executor injects this map at each evaluation entry point.
    /// RANDOM/SRANDOM are excluded (reading them must advance the RNG
    /// state held inside the evaluator), as are the env-derived names
    /// (SECONDS/EPOCH*) and LINENO that value.rs resolves directly.
    /// GNU variables.c:1844 `initialize_dynamic_variables` installs the
    /// dynamic parameter set as ordinary hash-table entries carrying a
    /// `dynamic_value` getter (INIT_DYNAMIC_VAR, variables.c:1202) that
    /// find_variable materializes AT READ TIME — expr.c:1150 expr_streval
    /// resolves an operand name through find_variable, so GNU builds no
    /// snapshot per arithmetic evaluation and pays nothing for dynamic
    /// names an expression never references. This context is that model:
    /// the Executor captures the Copy-valued dynamic state once per
    /// evaluation (nothing mutates it mid-parse — no user code runs
    /// during evaluation; command substitutions expand before the parser
    /// starts), and the evaluator resolves the nine injected names
    /// against it lazily, name by name, only when an operand actually
    /// spells one. The two Option strings cost nothing at the top level
    /// (FUNCNAME is unset outside functions, the DEBUG-trap command is
    /// absent outside trap execution) and clone only in the contexts
    /// where the eager 9-entry HashMap snapshot cloned them anyway.
    pub(crate) fn arith_dynamic_context(&self) -> ArithDynamicContext {
        ArithDynamicContext {
            bashpid: self.bashpid_value(),
            subshell_depth: self.shell_state.subshell_depth.get(),
            histcmd: self.histcmd_value(),
            funcname_top: (self.shell_state.function_depth > 0).then(|| {
                self.shell_state
                    .function_name_stack
                    .first()
                    .cloned()
                    .unwrap_or_default()
            }),
            debug_trap_command: self.shell_state.debug_trap_command.borrow().clone(),
            // Arithmetic $PIPESTATUS is element 0 BY INDEX
            // (rubash#1364 R3), 0 when that element is unset.
            pipestatus_first: self
                .shell_state
                .pipestatus
                .iter()
                .find(|(index, _)| *index == 0)
                .map(|(_, status)| *status)
                .unwrap_or(0),
            pipestatus_entries: if self.shell_state.pipestatus_shape
                == crate::shell::state::PipestatusShape::LiveArray
            {
                self.shell_state.pipestatus.clone()
            } else {
                Vec::new()
            },
            pipestatus_scalar: if self.shell_state.pipestatus_shape
                == crate::shell::state::PipestatusShape::Scalar
            {
                Some(
                    self.shell_state
                        .env_vars
                        .get("PIPESTATUS")
                        .cloned()
                        .unwrap_or_default(),
                )
            } else {
                None
            },
            // rubash#2720: snapshot the dynamic names a plain binding
            // owns, over exactly the class the evaluator can resolve
            // dynamically (its own RANDOM/SRANDOM/LINENO/env-derived
            // arms plus the resolve() arms above).
            shadowed_names: [
                "SECONDS",
                "EPOCHSECONDS",
                "EPOCHREALTIME",
                "BASH_MONOSECONDS",
                "RANDOM",
                "SRANDOM",
                "LINENO",
                "BASHPID",
                "BASH_SUBSHELL",
                "HISTCMD",
                "BASH_ARGV0",
                "FUNCNAME",
                "GROUPS",
                "BASH_COMMAND",
            ]
            .into_iter()
            .filter(|name| self.dynamic_name_shadowed(name))
            .map(str::to_string)
            .collect(),
        }
    }

    /// GNU shell.c:1635-1650 (shell_execscript): the synthetic bottom
    /// frames — FUNCNAME "main", the script's BASH_SOURCE entry, and
    /// BASH_LINENO "0" — are pushed ONLY when the shell reads a SCRIPT
    /// FILE. `bash -c` (error.c get_name_for_error reports dollar_vars[0])
    /// and stdin-script mode (`bash -s`, `bash < file`; shell.c:780-786
    /// read_from_stdin) never enter shell_execscript, so they have no main
    /// frame: probe 2026-09-27 — `bash -c 't2; ...'` → FUNCNAME=(t2),
    /// BASH_SOURCE=(bash), BASH_LINENO=(2), all empty at top level;
    /// `printf 'f\n' | bash -s` → FUNCNAME=(f), BASH_SOURCE=().
    pub(in crate::executor) fn has_script_main_frame(&self) -> bool {
        !self.shell_state.script_name_from_argv0
            && self
                .shell_state
                .env_vars
                .contains_key("__RUBASH_SCRIPT_NAME")
            && !self.shell_state.env_vars.contains_key("__RUBASH_IS_C")
            && !self
                .shell_state
                .env_vars
                .contains_key(crate::script_driver::READ_STDIN_MARKER)
    }

    /// rubash#3125: the bottom entry of a BASH_SOURCE stack is the
    /// `$0` seed only when it equals the seed value recorded at
    /// seeding time (`set_env(__RUBASH_SCRIPT_NAME)`). Seeding
    /// replaces the whole stack with one element and real frames only
    /// ever enter at index 0, so the seed — when one was installed —
    /// is always the bottom entry (`stack.last()`); a stack whose
    /// bottom differs from the recorded seed, or any stack in a
    /// session that never seeded (`bash_source_seed` is None, e.g.
    /// interactive), holds only real frames there.
    pub(in crate::executor) fn bash_source_bottom_is_seed(&self, stack: &[String]) -> bool {
        self.shell_state
            .bash_source_seed
            .as_ref()
            .is_some_and(|seed| stack.last().is_some_and(|bottom| bottom == seed))
    }

    /// GNU keeps a bottom BASH_LINENO frame of "0" for the main script frame
    /// in script-file mode only: dbg-support.tests reports
    /// BASH_LINENO=("0") at the top level and BASH_LINENO[3]=0 inside nested
    /// calls ("main called from ... at line 0"), while `bash -c` has no main
    /// frame and reports BASH_LINENO with no trailing "0" (probe
    /// 2026-09-27: "inner outer|bash bash|1 1"). The main script frame
    /// exists exactly when has_script_main_frame() is true.
    /// Effective BASH_ARGV contents: the extdebug call frames plus the
    /// bottom frame (the shell's own positional parameters, reversed)
    /// that GNU's init_bash_argv installs when the arrays materialize
    /// (variables.c get_bashargcv / execute_cmd.c:5337). The bottom
    /// frame's content depends on how the arrays materialized:
    /// startup / extdebug enable / a top-level read capture the
    /// then-current positional parameters, while a compat <= 44
    /// function entry installs an empty frame (see function entry).
    /// A top-level read before any materialization synthesizes the
    /// frame from the current positional window, mirroring GNU's
    /// read-time initialization at variable_context 0
    /// (variables.c get_bashargcv): GNU shows the bottom frame at
    /// the top level regardless of extdebug (oracle: script and -c,
    /// args X Y -> BASH_ARGC=(2), BASH_ARGV=(Y X)), while inside a
    /// function the arrays stay unmaterialized until a
    /// materializing call (rubash#1051, rubash#1110 item 4).
    pub(in crate::executor) fn bash_argv_view(&self) -> Vec<String> {
        let mut view = self.shell_state.bash_argv_stack.clone();
        // rubash#2058: fork-inherited frames sit beneath this shell's
        // own, exactly where GNU's fork left the parent's frames.
        if let Some(inherited) = &self.shell_state.inherited_fork_frames {
            view.extend(inherited.argv_frames.iter().cloned());
        }
        if let Some(bottom) = self.bash_arg_bottom_frame() {
            view.extend(bottom.iter().cloned());
        }
        view
    }

    /// Effective BASH_ARGC contents — one count per BASH_ARGV frame,
    /// the bottom frame's count last (see [`Self::bash_argv_view`]).
    pub(in crate::executor) fn bash_argc_view(&self) -> Vec<String> {
        let mut view = self.shell_state.bash_argc_stack.clone();
        if let Some(inherited) = &self.shell_state.inherited_fork_frames {
            view.extend(inherited.argc_frames.iter().cloned());
        }
        if let Some(bottom) = self.bash_arg_bottom_frame() {
            view.push(bottom.len().to_string());
        }
        view
    }

    /// GNU `init_bash_argv` (variables.c:5640-5650) for the `shopt -s
    /// extdebug` trigger (builtins/shopt.def:618-626
    /// `shopt_set_debug_mode`): enabling extdebug latches the
    /// BASH_ARGV/BASH_ARGC bottom frame from the positional parameters
    /// current at enable time (`save_bash_argv`/`push_args`,
    /// variables.c:5652-5690), and the latch
    /// (`bash_argv_initialized`) is never cleared by `shopt -u
    /// extdebug`, so the frame stays visible inside later function
    /// calls even with the option off again (rubash#2634). Unlike the
    /// read-time materialization in `bash_arg_bottom_frame`, this runs
    /// at any function depth — GNU's enable path has no
    /// `variable_context == 0` guard (that guard lives only in the
    /// `get_bashargcv` getter, variables.c:1656-1670), so an enable
    /// inside a function latches that call's arguments and the frame
    /// survives the return (oracle: `f(){ shopt -s extdebug; }; f a b`
    /// leaves a top-level `BASH_ARGC=([0]="2")`).
    pub(in crate::executor) fn init_bash_argv(&self) {
        // rubash#3909: GNU init_bash_argv (variables.c:5640-5650) is a
        // no-op once bash_argv_initialized is set — the flag, not the
        // frame, is the initialization record. Without this guard a
        // runtime `shopt -s extdebug` after startup arming would latch
        // an empty frame and the shell would show ([0]="0") where GNU
        // shows () (oracle: `-O extdebug -c 'shopt -u extdebug; shopt
        // -s extdebug; f(){ declare -p BASH_ARGC; }; f a'` -> ([0]="1")
        // with no bottom frame). The flag is set here whenever the init
        // actually runs, even when the frame is already installed.
        if self.shell_state.bash_argv_initialized.get() {
            return;
        }
        self.shell_state.bash_argv_initialized.set(true);
        if self.shell_state.bash_arg_bottom.borrow().is_none() {
            *self.shell_state.bash_arg_bottom.borrow_mut() = Some(
                self.shell_state
                    .positional_window()
                    .iter()
                    .rev()
                    .cloned()
                    .collect(),
            );
        }
    }

    /// rubash#3909: the startup arming marker for `bash_argv_initialized`
    /// (variables.c:5640-5650). Called by the startup extdebug arming
    /// sites — `-O extdebug` / `--debug` in main.rs, the shopt_flags and
    /// `--debug` arms in invocation.rs, `Session::set` in api/views.rs —
    /// which all run before any positional binding, mirroring GNU's
    /// run_shopt_alist (shell.c:576): at that point the arrays do not
    /// exist yet, so GNU's init sets the flag without pushing a frame.
    /// It deliberately does NOT live in `set_shopt_option`: that funnel
    /// also serves the runtime `shopt -s extdebug` builtin, whose hook
    /// (option_builtins.rs, rubash#3427) calls `init_bash_argv` right
    /// after — a flag set inside the setter would make that init a
    /// no-op and the runtime enable would never latch its frame
    /// (rubash#2634 `seed_on_off_in_function` would go () instead of
    /// ([0]="0")). The flag is never cleared.
    pub fn mark_bash_argv_initialized(&self) {
        self.shell_state.bash_argv_initialized.set(true);
    }

    /// rubash#3909: GNU `bind_args` (shell.c:1504-1529), the startup
    /// latch. Called immediately after each startup positional binding
    /// (main.rs `-c` / `-s` / script-file arms, invocation.rs respawn
    /// arm): when extdebug is currently on and the bound window is
    /// non-empty, install the window (reversed) as the BASH_ARGV
    /// bottom frame and set `bash_argv_initialized`, exactly as
    /// bind_args does (`if (args) { remember_args (...); if
    /// (debugging_mode) { push_args (...); bash_argv_initialized = 1;
    /// } }`). The empty-window early return is the `if (args)` gate:
    /// with no args there is nothing to push and the flag alone (set
    /// by the arming site) records the initialization, so a later
    /// top-level read shows () instead of synthesizing ([0]="0").
    /// Must NOT be called from the shared `set_positional_params`
    /// (its other callers — the `set` builtin, function calls,
    /// `source` args — rebind mid-flight) and must NOT be called
    /// before the binding (the window would be unbound).
    pub fn latch_bash_argv_after_startup_bind(&self) {
        if self.shell_state.bash_arg_bottom.borrow().is_some() {
            return;
        }
        if !crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extdebug") {
            return;
        }
        if self.shell_state.positional_window().is_empty() {
            return;
        }
        *self.shell_state.bash_arg_bottom.borrow_mut() = Some(
            self.shell_state
                .positional_window()
                .iter()
                .rev()
                .cloned()
                .collect(),
        );
        self.shell_state.bash_argv_initialized.set(true);
    }

    /// The installed BASH_ARGV bottom frame, or None while the arg
    /// arrays have never materialized. A read at the top level
    /// materializes the frame on the spot, exactly like variables.c
    /// get_bashargcv (variable_context == 0 && debugging_mode == 0 ->
    /// init_bash_argv): the frame captures the positional parameters
    /// current at that first read and persists for the shell's
    /// lifetime, so a later function entry (even a compat <= 44 one,
    /// whose own init is then a no-op) observes the same frame.
    /// Inside a function an unmaterialized array stays unmaterialized.
    fn bash_arg_bottom_frame(&self) -> Option<Vec<String>> {
        if let Some(bottom) = self.shell_state.bash_arg_bottom.borrow().as_ref() {
            return Some(bottom.clone());
        }
        // rubash#3909: the third state. When bash_argv_initialized is
        // set but no frame was installed (startup extdebug with no
        // args, or a runtime re-enable after startup arming), the
        // arrays are initialized-but-empty: GNU's get_bashargcv
        // (variables.c:1656-1670) initializes only when the flag is
        // clear, so a top-level read shows () and must NOT synthesize
        // a ([0]="0") frame from the live window. The flag is never
        // cleared, so this guard also blocks synthesis after a later
        // `set --` rebind (oracle: `-O extdebug -c 'shopt -u extdebug;
        // set -- p q; declare -p BASH_ARGC'` -> ()).
        if self.shell_state.bash_argv_initialized.get() {
            return None;
        }
        if self.shell_state.function_depth > 0 {
            return None;
        }
        // rubash#2058: a respawn child born inside the parent's
        // function context inherits the unmaterialized state too —
        // variables.c:1656 get_bashargcv initializes only at
        // variable_context == 0, and the fork preserved the context
        // even though this child's own depth reads 0.
        if self
            .shell_state
            .inherited_fork_frames
            .as_ref()
            .is_some_and(|frames| frames.in_function)
        {
            return None;
        }
        let frame: Vec<String> = self
            .shell_state
            .positional_window()
            .iter()
            .rev()
            .cloned()
            .collect();
        *self.shell_state.bash_arg_bottom.borrow_mut() = Some(frame.clone());
        Some(frame)
    }

    pub(in crate::executor) fn bash_lineno_view(&self) -> Vec<String> {
        let mut stack = self.shell_state.bash_lineno_stack.clone();
        if self.has_script_main_frame() && stack.last().map(String::as_str) != Some("0") {
            stack.push("0".to_string());
        }
        // rubash#2058: fork-inherited call lines beneath this shell's
        // own (the inherited view already carries its trailing "0").
        if let Some(inherited) = &self.shell_state.inherited_fork_frames {
            stack.extend(inherited.linenos.iter().cloned());
        }
        stack
    }

    /// Direct element-list view of the six dynamic stack arrays, mirroring
    /// exactly what the matching `parameter_array_storage` arms render —
    /// WITHOUT the storage-string round trip. GNU maintains BASH_LINENO,
    /// BASH_SOURCE, FUNCNAME, BASH_ARGV and BASH_ARGC as real ARRAY objects
    /// (variables.c INIT_DYNAMIC_VAR / push_call_frame), so an element read
    /// `${BASH_LINENO[$i]}` is an O(1) `array_reference` (array.c) — GNU
    /// never re-renders the whole array per subscript. rubash's scalar
    /// table stores these arrays only as rendered storage strings, so every
    /// indexed read, length read or set-ness test rebuilt and re-parsed the
    /// full `[0]=v [1]=v ...` text — measured at ~50µs per read under a
    /// DEBUG trap (bats' `bats_capture_stack_trace` reads three of these
    /// arrays per stack frame per firing; rubash#375). This view feeds the
    /// read-only fast paths; every writer still goes through the storage
    /// form, so the two representations cannot diverge (the view is rebuilt
    /// from the same live stacks on every call — content parity is by
    /// construction, not by cache).
    ///
    /// Returns None for names that are NOT one of the six dynamic stack
    /// arrays (or when nameref resolution fails, mirroring
    /// `parameter_array_storage`'s `resolved_variable_name` gate).
    pub(in crate::executor) fn dynamic_stack_array_values(
        &self,
        name: &str,
    ) -> Option<Vec<String>> {
        let name = self.resolved_variable_name(name)?;
        // rubash#3534: a stack name severed by UNSET_DYNAMIC_VARS -
        // a lifetime `unset` (variables.c:3839), or an imported cell
        // preserved as an ordinary scalar at init (variables.c:
        // 1255-1277) - is no longer a dynamic stack array: every
        // consumer of this view must fall through to the plain cell
        // (or its absence), exactly as for any ordinary name. The
        // FUNCNAME joins the gate as well: its in-view arm renders
        // the marked state as an empty array for frame composition,
        // but a severed name with a surviving scalar cell (the
        // imported case) must read as that scalar here too - and for
        // a genuinely unbound name None and an empty view are
        // indistinguishable to every caller audited for this gate.
        if matches!(
            name.as_str(),
            "BASH_ARGC" | "BASH_ARGV" | "BASH_LINENO" | "BASH_SOURCE" | "FUNCNAME"
        ) && is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, &name)
        {
            return None;
        }
        let values = match name.as_str() {
            "PIPESTATUS" => self.pipestatus_values(),
            "FUNCNAME" => {
                // Same att_invisibility as the storage arm
                // (variables.c:1812 make_funcname_visible): outside any
                // function the whole array reads as unset. `unset FUNCNAME`
                // unbinds the cell and function entry never re-creates it
                // (rubash#541).
                // rubash#2058: a respawn child born inside the parent's
                // function context reads as inside those frames too —
                // the fork preserved them even though this child's own
                // depth is 0.
                let inherited = self.shell_state.inherited_fork_frames.as_ref();
                let inherited_names: &[String] = inherited
                    .map(|frames| frames.function_names.as_slice())
                    .unwrap_or(&[]);
                // rubash#2482: a fatal ExitCode unwind leaks its frames
                // onto the stack (see shell/state.rs) — GNU's
                // make_funcname_visible clear (execute_cmd.c:5167)
                // sits on the epilogue path the longjmp skips, so the
                // array stays visible at depth 0 while leaked frames
                // remain (the EXIT trap reads them).
                if (self.shell_state.function_depth == 0
                    && inherited_names.is_empty()
                    && self.shell_state.exit_unwind_leaked_frames.get() == 0)
                    || is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "FUNCNAME")
                {
                    Vec::new()
                } else {
                    let mut stack = self.shell_state.function_name_stack.clone();
                    stack.extend(inherited_names.iter().cloned());
                    let has_main = self.has_script_main_frame()
                        || inherited.is_some_and(|frames| frames.has_main_frame);
                    if has_main
                        && !stack.is_empty()
                        && stack.last().map(String::as_str) != Some("main")
                    {
                        stack.push("main".to_string());
                    }
                    stack
                }
            }
            // rubash#1110 item 4 + rubash#1051: execute_cmd.c's
            // push_args runs only in debugging_mode, so without
            // extdebug no call frame is ever pushed; the view still
            // shows the bottom frame once the arrays materialize
            // (a compat <= 44 call materializes it — see function
            // entry), which is why BASH_ARGV reads empty in an
            // arg-less shell at compat <= 44 without extdebug while
            // BASH_ARGC reads (0).
            "BASH_ARGV" => self.bash_argv_view(),
            "BASH_ARGC" => self.bash_argc_view(),
            "BASH_LINENO" => self.bash_lineno_view(),
            "BASH_SOURCE" => {
                let mut stack = self.shell_state.bash_source_stack.clone();
                // Without a main frame (`bash -c`, stdin scripts) the
                // script-name bottom entry installed with $0 is not a
                // BASH_SOURCE frame (see the storage arm's probe note).
                // rubash#2058: a respawn child of a script parent holds
                // only real frames in its raw stack (no $0 entry is
                // installed on the respawn birth path), so the pop must
                // not eat one; the inherited view — already rendered
                // by the parent — goes beneath the child's own frames.
                // rubash#3125: pop the bottom entry only when it
                // really is the recorded seed — an interactive session
                // never seeds, so its bottom entry is a real
                // sourced-file frame and must survive.
                let inherited = self.shell_state.inherited_fork_frames.as_ref();
                let inherited_main = inherited.is_some_and(|frames| frames.has_main_frame);
                if !self.has_script_main_frame()
                    && !inherited_main
                    && self.bash_source_bottom_is_seed(&stack)
                {
                    stack.pop();
                }
                if let Some(inherited) = inherited {
                    stack.extend(inherited.sources.iter().cloned());
                }
                stack
            }
            _ => return None,
        };
        Some(values)
    }

    /// Element 0 of the composed BASH_SOURCE view - the only element
    /// the per-command error-file stamp (current_error_file_name)
    /// reads. The general view (dynamic_stack_array_values) clones
    /// the whole source stack plus the fork-inherited sources on
    /// every call, and the stamp runs on EVERY command dispatch
    /// (rubash#4324 C2). Real frames only ever enter at index 0 and
    /// the seed pop only ever removes the LAST entry, so element 0
    /// is decided by the first one or two slots alone:
    /// - two or more own frames: element 0 is the innermost frame;
    /// - exactly one own frame: it is element 0 unless the seed pop
    ///   removes it, in which case the innermost inherited source is;
    /// - no own frames: the innermost inherited source, if any.
    ///   The nameref and UNSET_DYNAMIC_VARS gates are the same ones
    ///   the general view applies; a name that resolves AWAY from
    ///   BASH_SOURCE keeps the general path, which stays the single
    ///   implementation for every other shape.
    ///
    /// Returns the name borrowed when it is a stored string (the own-frame and
    /// inherited shapes) so the per-command file stamp can compare it without
    /// cloning (rubash#3232 R2); the nameref-away shape builds the general
    /// view and owns its answer.
    pub(in crate::executor) fn bash_source_first_value(&self) -> Option<std::borrow::Cow<'_, str>> {
        use std::borrow::Cow;
        match self.nameref_resolution("BASH_SOURCE") {
            NamerefResolution::Target(target) => {
                if target != "BASH_SOURCE" {
                    return self
                        .dynamic_stack_array_values("BASH_SOURCE")
                        .and_then(|view| view.into_iter().next())
                        .map(Cow::Owned);
                }
            }
            NamerefResolution::Circular | NamerefResolution::MaxDepth => return None,
            NamerefResolution::Unresolved | NamerefResolution::NotNameref => {}
        }
        if is_marked_var(
            &self.shell_state.env_vars,
            UNSET_DYNAMIC_VARS,
            "BASH_SOURCE",
        ) {
            return None;
        }
        let stack = &self.shell_state.bash_source_stack;
        let inherited = self.shell_state.inherited_fork_frames.as_ref();
        match stack.len() {
            2.. => stack.first().map(String::as_str).map(Cow::Borrowed),
            1 => {
                let inherited_main = inherited.is_some_and(|frames| frames.has_main_frame);
                if !self.has_script_main_frame()
                    && !inherited_main
                    && self.bash_source_bottom_is_seed(stack)
                {
                    inherited.and_then(|frames| {
                        frames
                            .sources
                            .first()
                            .map(String::as_str)
                            .map(Cow::Borrowed)
                    })
                } else {
                    stack.first().map(String::as_str).map(Cow::Borrowed)
                }
            }
            _ => inherited.and_then(|frames| {
                frames
                    .sources
                    .first()
                    .map(String::as_str)
                    .map(Cow::Borrowed)
            }),
        }
    }

    /// The scalar an operator test fetches for a bare dynamic stack
    /// array name: element 0 of the composed view, or None when the
    /// view has no element 0. GNU subst.c:10131 (parameter_brace_expand)
    /// sets var_is_set = (temp != NULL) where temp is the
    /// get_string_value fetch — element 0 of the ARRAY object
    /// (variables.c:1892 init_dynamic_array_var) — so an empty array
    /// (all five stack arrays under `bash -c` before any function call)
    /// is UNSET for `-`/`+`/`?`, never set-but-empty (rubash#2334).
    /// This is the same bound-ness `nounset_variable_bound` already
    /// applies for the nounset scan. PIPESTATUS is excluded: its sparse
    /// cell keeps its own element-0-by-index fetch (rubash#1364).
    /// A name severed by UNSET_DYNAMIC_VARS (either a lifetime `unset`
    /// per variables.c:3839 unbind_variable, or an imported scalar cell
    /// preserved at init per variables.c:1255-1277) is no longer a
    /// dynamic stack array and returns None so the caller falls through
    /// to the plain cell or its absence (rubash#4062). The outer Option
    /// is the applicability verdict: None means the name is not one of
    /// the live five stack arrays (the caller falls through to the
    /// generic fetches); Some(fetch) means the stack-array fetch DECIDES
    /// the value — fetch itself is None when element 0 is absent.
    pub(in crate::executor) fn dynamic_stack_array_scalar(
        &self,
        name: &str,
    ) -> Option<Option<String>> {
        let resolved = self.resolved_variable_name(name)?;
        if !matches!(
            resolved.as_str(),
            "BASH_SOURCE" | "BASH_LINENO" | "FUNCNAME" | "BASH_ARGV" | "BASH_ARGC"
        ) {
            return None;
        }
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, &resolved) {
            return None;
        }
        Some(
            self.dynamic_stack_array_values(&resolved)
                .and_then(|values| values.into_iter().next()),
        )
    }

    /// `${name[@]}` / `${name[*]}` joined read of a dynamic stack array —
    /// the fast twin of `parameter_array_storage` + `join_array_parameter_
    /// values` for the six dynamic names: normalize each element (the
    /// storage round trip's unquote/normalize pass is identity on the raw
    /// view values) and join with the same `[@]`-space / `[*]`-IFS[0]
    /// rule (`join_expanded_array_values`). `expression` carries the
    /// `[@]`/`[*]` suffix, like every existing join call site. Returns
    /// None when the base name is not one of the six dynamic arrays.
    pub(in crate::executor) fn dynamic_array_joined(&self, expression: &str) -> Option<String> {
        let array_name = expression
            .strip_suffix("[@]")
            .or_else(|| expression.strip_suffix("[*]"))?;
        let values = self.dynamic_stack_array_values(array_name)?;
        let values = values
            .into_iter()
            .map(normalize_array_expanded_value)
            .collect::<Vec<_>>();
        Some(self.join_expanded_array_values(values, expression))
    }

    /// Whether `name` is one of the frame-stack array carriers whose
    /// storage dynamic_stack_array_values composes live (rubash#2710).
    pub(in crate::executor) fn is_frame_array_carrier(name: &str) -> bool {
        matches!(
            name,
            "FUNCNAME" | "BASH_SOURCE" | "BASH_LINENO" | "BASH_ARGC" | "BASH_ARGV"
        )
    }

    /// An env map overlaid with the composed frame-array storage for
    /// the given `-v` operand bases, for consumers whose lookup
    /// contract is env-only (builtins::test::variable_is_set): GNU
    /// test.c:650-677 `-v` runs find_variable over the LIVE array
    /// cells, but the carriers' env cells are refreshed only at frame
    /// push/pop (and FUNCNAME's is not materialized at all), so the
    /// bare map answers stale or blind (rubash#2710). The overlay
    /// inserts the composed storage in the same serialized form the
    /// cells themselves carry, so every branch of the env-only lookup
    /// (whole-name, [n], [@]) adjudicates it identically. None when no
    /// base is a carrier — the caller keeps borrowing the live map, so
    /// ordinary `-v` operands pay nothing.
    pub(in crate::executor) fn env_with_frame_arrays(
        &self,
        bases: &[&str],
    ) -> Option<crate::shell::var_table::VarTable> {
        let mut overlaid: Option<crate::shell::var_table::VarTable> = None;
        for base in bases {
            if !Self::is_frame_array_carrier(base) {
                continue;
            }
            let Some(values) = self.dynamic_stack_array_values(base) else {
                continue;
            };
            let map = overlaid.get_or_insert_with(|| self.shell_state.env_vars.clone());
            map.insert((*base).to_string(), format_indexed_array_values(values));
        }
        overlaid
    }

    pub(in crate::executor) fn parameter_array_storage(&self, name: &str) -> Option<String> {
        let name = self.resolved_variable_name(name)?;
        let name = name.as_str();
        match name {
            // Real indices in the storage render (rubash#1364 R3):
            // every storage-mediated read — ${!PIPESTATUS[@]}, slices
            // via array_parameter_slice, mirror subscripts — then
            // sees the sparse cell as GNU's ARRAY object.
            "PIPESTATUS" => {
                let entries = self
                    .pipestatus_entries()
                    .into_iter()
                    .map(|(index, value)| (index as usize, value))
                    .collect();
                return Some(format_indexed_array_storage(entries));
            }
            "FUNCNAME" => {
                // Same att_invisibility as the scalar read above
                // (variables.c:1812 make_funcname_visible): outside any
                // function the whole array reads as unset, including the
                // evalfile.c:257 "source" frame at the top level. `unset
                // FUNCNAME` unbinds the cell permanently (rubash#541).
                // rubash#3534: an import-severed FUNCNAME still holds its
                // imported scalar cell - fall through to the plain
                // variable read at the bottom so element reads see that
                // scalar, exactly like the guarded BASH_SOURCE arm below.
                // A genuine `unset FUNCNAME` unbinds the cell entirely,
                // so the #541 empty result stands whenever no scalar
                // cell exists.
                let funcname_imported_scalar =
                    is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "FUNCNAME")
                        && matches!(
                            self.shell_state
                                .variables
                                .get("FUNCNAME")
                                .map(|variable| &variable.value),
                            Some(crate::shell::ShellValue::Scalar(_))
                        );
                if !funcname_imported_scalar {
                    if self.shell_state.function_depth == 0
                        || is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "FUNCNAME")
                    {
                        return Some(String::new());
                    }
                    let mut stack = self.shell_state.function_name_stack.clone();
                    // The "main" bottom frame exists only in script-file mode
                    // (shell.c:1647 array_push(funcname_a, "main") inside
                    // shell_execscript); `bash -c` and stdin scripts have only
                    // real function frames.
                    if self.has_script_main_frame()
                        && !stack.is_empty()
                        && stack.last().map(String::as_str) != Some("main")
                    {
                        stack.push("main".to_string());
                    }
                    return Some(format_indexed_array_values(stack));
                }
            }
            // rubash#3534: the four stack arms below are guarded by
            // UNSET_DYNAMIC_VARS - a severed name (lifetime `unset`,
            // variables.c:3839, or an imported cell preserved as an
            // ordinary scalar at init, variables.c:1255-1277) skips
            // the live-stack render and falls through to the plain
            // variable read at the bottom, exactly like the
            // BASH_ALIASES/BASH_CMDS arm further down.
            "BASH_ARGC"
                if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "BASH_ARGC") =>
            {
                return Some(format_indexed_array_values(self.bash_argc_view()))
            }
            "BASH_ARGV"
                if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "BASH_ARGV") =>
            {
                // rubash#1110 item 4: same composed view as the direct
                // arm in dynamic_stack_array_values (no call frames
                // without extdebug; bottom frame once materialized).
                return Some(format_indexed_array_values(self.bash_argv_view()));
            }
            "BASH_LINENO"
                if !is_marked_var(
                    &self.shell_state.env_vars,
                    UNSET_DYNAMIC_VARS,
                    "BASH_LINENO",
                ) =>
            {
                return Some(format_indexed_array_values(self.bash_lineno_view()))
            }
            "BASH_SOURCE"
                if !is_marked_var(
                    &self.shell_state.env_vars,
                    UNSET_DYNAMIC_VARS,
                    "BASH_SOURCE",
                ) =>
            {
                let mut stack = self.shell_state.bash_source_stack.clone();
                // Without a main frame (`bash -c`, stdin scripts) the
                // script-name bottom entry installed with $0 is not a
                // BASH_SOURCE frame — GNU reports only real call frames
                // (probe: `bash -c 't2; ...'` → BASH_SOURCE=(bash), top
                // level ()). The bottom sits at the end because function
                // calls insert at index 0.
                // rubash#3125: pop the bottom entry only when it
                // really is the recorded seed (same rule as the
                // direct arm above); a never-seeded session — e.g.
                // interactive, or a respawn child — holds only real
                // frames at the bottom.
                if !self.has_script_main_frame() && self.bash_source_bottom_is_seed(&stack) {
                    stack.pop();
                }
                return Some(format_indexed_array_values(stack));
            }
            _ => {}
        }
        if name == "GROUPS" && !self.groups_shadowed() {
            return Some(format_indexed_array_storage(
                self.groups_words().into_iter().enumerate().collect(),
            ));
        }
        if name == "DIRSTACK" && !self.dirstack_shadowed() {
            return Some(self.dirstack_storage());
        }
        if matches!(name, "BASH_ALIASES" | "BASH_CMDS")
            && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name)
        {
            // Unsevered only: once `unset` (or a direct whole-name bind,
            // rubash#3573) cut the dynamic link the owner-table view is
            // gone for good (variables.c:3839) — fall through to the
            // plain variable read below, which reports the bound value
            // or unbound exactly like any ordinary name.
            return Some(if name == "BASH_ALIASES" {
                self.bash_aliases_storage()
            } else {
                self.bash_cmds_storage()
            });
        }
        self.shell_state.env_vars.get(name).cloned()
    }

    pub(in crate::executor) fn is_assoc_parameter_array(&self, name: &str) -> bool {
        self.resolved_variable_name(name)
            .as_deref()
            .is_some_and(|name| {
                // A severed dynamic name keeps its stale ASSOC_VARS mark
                // until rebind; for the unbound variable GNU would see,
                // the mark does not exist — whole compound assignment to
                // it builds an INDEXED array (do_compound_assignment
                // subst.c:3441; rubash#3573). A live typed assoc cell
                // (e.g. redeclared `declare -A` after the unset) still
                // counts, exactly like any other bound variable.
                (is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name)
                    && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name))
                    || self
                        .shell_state
                        .variables
                        .get(name)
                        .is_some_and(|variable| {
                            matches!(
                                variable.value,
                                crate::shell::ShellValue::AssociativeArray(_)
                            )
                        })
            })
    }

    pub(in crate::executor) fn dirstack_storage(&self) -> String {
        format_indexed_array_storage(
            crate::builtins::pushd::load_stack(&self.shell_state.env_vars, &self.shell_state.cwd)
                .into_iter()
                .enumerate()
                .collect(),
        )
    }

    /// The whole-variable assignment door for DIRSTACK (rubash#2408).
    ///
    /// GNU variables.c:1612 assign_dirstack is DIRSTACK's only write
    /// path: bind_variable routes scalar binds, element binds and
    /// compound lists alike to it, and each element lands through
    /// set_dirstack_element (builtins/pushd.def), which ignores
    /// element 0 and any index outside the current stack — the list
    /// is never cleared and never grown. Without this door the
    /// generic machinery below wrote a parallel typed array cell for
    /// `DIRSTACK=(...)` / `DIRSTACK=value`: dirs kept showing the
    /// carrier while ${DIRSTACK[1]} read the phantom cell, and
    /// `declare -p DIRSTACK` panicked on the mirror disagreement.
    ///
    /// The compound scan is the generic one (same token walk,
    /// subscript arithmetic and bad-subscript reporting as any
    /// indexed array); only the store differs. For `=` the scan's
    /// working array starts empty — running indices from 0, negative
    /// subscripts resolving against the elements written so far, so
    /// `DIRSTACK=([-1]=x)` is a bad subscript exactly like a fresh
    /// array. For `+=` the working array is the live stack, so
    /// subscripts resolve against it and positional elements land
    /// past its end, where the setter drops them.
    pub(in crate::executor) fn apply_dirstack_assignment(
        &mut self,
        value: &str,
        append: bool,
        integer: bool,
    ) -> bool {
        let Some(compound) = value.strip_prefix(COMPOUND_ASSIGNMENT_MARKER) else {
            // A scalar bind (or scalar +=) is an element-0 bind,
            // which set_dirstack_element ignores: the stack is
            // untouched and the assignment succeeds.
            return true;
        };
        if !(compound.starts_with('(') && compound.ends_with(')')) {
            return true;
        }
        let current = if append {
            self.dirstack_storage()
        } else {
            "()".to_string()
        };
        // GNU make_variable_value: the integer attribute evaluates
        // each element as it is bound. The attribute reaches the door
        // either from the caller's own verdict (declare's -i in this
        // call) or from the variable's standing mark (a plain bind to
        // a DIRSTACK declared -i earlier); the compound scanner also
        // applies the standing case marks itself.
        let integer =
            integer || is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, "DIRSTACK");
        let outcome = match super::arrays::append_array_value(
            &current,
            None,
            compound,
            "DIRSTACK",
            integer,
            self.shell_state.env_vars.get("IFS").map(String::as_str),
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
        ) {
            Ok(outcome) => outcome,
            Err(pattern) => {
                // Failglob: the generic path's discard class, minus
                // its fresh-target storage materialization — DIRSTACK
                // is never a fresh target.
                self.report_failglob(&pattern);
                self.raise_evalerror_abort();
                self.evalerror_failglob_pending.set(true);
                return false;
            }
        };
        let writes: std::collections::BTreeMap<usize, String> = match &outcome.entries {
            Some(entries) => entries.clone(),
            None => {
                let mut entries = super::arrays::indexed_array_entries(&current);
                entries.extend(outcome.appended.iter().cloned());
                entries
            }
        };
        for (index, element) in writes {
            if index == 0 {
                continue;
            }
            crate::builtins::pushd::set_stack_value(
                &mut self.shell_state.env_vars,
                &self.shell_state.cwd,
                index,
                element,
            );
        }
        if let Some(word) = &outcome.bad_subscript {
            // arrayfunc.c:804-809 err_badarraysub, mirrored from the
            // generic compound tail: the elements written before the
            // bad one stay stored, the diagnostic names the element
            // word, and the assignment fails with status 1.
            let line = format!("{}{}: bad array subscript\n", self.error_prefix(), word);
            self.emit_assignment_diag(line);
            self.exit_code = 1;
            self.evalerror_subscript_pending.set(true);
            self.raise_evalerror_abort();
            return false;
        }
        true
    }

    /// The whole-variable assignment door for the two dynamic
    /// associative variables, BASH_ALIASES and BASH_CMDS (rubash#3211).
    /// GNU registers both with element assign hooks — assign_aliasvar
    /// (variables.c:1785: valid_alias_name check, then add_alias) and
    /// assign_hashcmd (variables.c:1715: phash_insert(key, value, 0,
    /// 0)) — and every whole-variable bind reaches those hooks element
    /// by element: compound lists through assign_compound_array_list
    /// (arrayfunc.c:700) via bind_assoc_var_internal, scalar binds
    /// through bind_variable_internal's assign_func arm with key "0"
    /// (variables.c:3140). The owner table is never flushed by a bind:
    /// entries the list does not name keep their owner state (phash
    /// hit counts included — phash_insert runs only for listed keys),
    /// and an invalid alias name reports and skips while the remaining
    /// elements still land with the statement's status unchanged.
    ///
    /// Without this door the generic machinery wrote the value into
    /// the mirror + typed cell only; the command-boundary
    /// reconciliation (sync_dynamic_assoc_cells) then rebuilt both
    /// from the untouched owner table and the assignment vanished —
    /// the split brain #3107's residual recorded. Mirrors the DIRSTACK
    /// door above: the caller stands the door down for unset dynamic
    /// names and plain-cell (local/tempenv shadow) binds.
    pub(in crate::executor) fn apply_dynamic_assoc_assignment(
        &mut self,
        name: &str,
        value: &str,
        append: bool,
    ) -> bool {
        let owner_storage = if name == "BASH_ALIASES" {
            self.bash_aliases_storage()
        } else {
            self.bash_cmds_storage()
        };
        if let Some(compound) = value.strip_prefix(COMPOUND_ASSIGNMENT_MARKER) {
            if !(compound.starts_with('(') && compound.ends_with(')')) {
                return true;
            }
            // Same subscript rewrite + compound scan as the generic
            // path, so list semantics (subscript arithmetic, kvpair
            // form, intra-list [k]+= appends, integer attribute
            // conversion) match a plain associative variable exactly.
            let rewritten =
                match self.rewrite_compound_element_subscripts(name, compound, true, true) {
                    Ok(rewritten) => rewritten,
                    Err(partial) => {
                        // Mirror the generic path: the successfully
                        // rewritten prefix still binds, the statement
                        // fails.
                        let entries =
                            self.scan_dynamic_assoc_entries(name, &partial, &owner_storage, append);
                        self.route_dynamic_assoc_entries(name, entries);
                        self.exit_code = 1;
                        return false;
                    }
                };
            let entries = self.scan_dynamic_assoc_entries(name, &rewritten, &owner_storage, append);
            self.route_dynamic_assoc_entries(name, entries);
            return true;
        }
        // Scalar bind = element bind under key "0"
        // (bind_variable_internal, variables.c:3140); the append form
        // concatenates onto the owner's current element 0 first
        // (make_variable_value ASS_APPEND, variables.c:3328).
        let scalar = if append {
            let current = assoc_entries(&owner_storage)
                .into_iter()
                .find(|(key, _)| key == "0")
                .map(|(_, existing)| existing)
                .unwrap_or_default();
            format!("{current}{value}")
        } else {
            value.to_string()
        };
        self.route_dynamic_assoc_entries(name, vec![("0".to_string(), scalar)]);
        true
    }

    /// Scan one rewritten compound list for the dynamic-assoc door and
    /// return the (key, value) pairs the bind must route into the
    /// owner table. A replacement bind scans against an empty table,
    /// so intra-list `[k]+=v` appends compose within the list (GNU
    /// builds the new cell projection from nothing and fires the hook
    /// per element in order). An append bind scans against the
    /// owner's live table for the final values but routes only the
    /// keys the list names — unlisted owner entries keep their exact
    /// owner state (hash hit counts included).
    fn scan_dynamic_assoc_entries(
        &mut self,
        name: &str,
        compound: &str,
        owner_storage: &str,
        append: bool,
    ) -> Vec<(String, String)> {
        let integer = is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, name);
        if !append {
            let merged =
                append_assoc_value("()", compound, integer, &self.shell_state.env_vars, name);
            return assoc_entries(&merged);
        }
        let merged = append_assoc_value(
            owner_storage,
            compound,
            integer,
            &self.shell_state.env_vars,
            name,
        );
        let merged_entries = assoc_entries(&merged);
        let listed = append_assoc_value("()", compound, integer, &self.shell_state.env_vars, name);
        assoc_entries(&listed)
            .into_iter()
            .map(|(key, _)| {
                let value = merged_entries
                    .iter()
                    .find(|(merged_key, _)| *merged_key == key)
                    .map(|(_, merged_value)| merged_value.clone())
                    .unwrap_or_default();
                (key, value)
            })
            .collect()
    }

    /// Route scanned entries into the variable's owner structure,
    /// mirroring the GNU assign hooks, then republish the mirror +
    /// typed cell from the owner (sync_dynamic_assoc_vars).
    fn route_dynamic_assoc_entries(&mut self, name: &str, entries: Vec<(String, String)>) {
        if name == "BASH_ALIASES" {
            for (key, entry_value) in entries {
                // assign_aliasvar (variables.c:1785): an invalid name
                // reports and skips — the element is dropped, the
                // remaining elements still land, and the statement
                // keeps its status.
                if !valid_alias_assignment_name(&key) {
                    let line = format!("{}`{key}': invalid alias name\n", self.diagnostic_prefix());
                    self.emit_assignment_diag(line);
                    continue;
                }
                self.shell_state
                    .aliases
                    .insert(key, crate::builtins::alias::Alias::new(&entry_value));
            }
            self.shell_state.bump_alias_generation();
        } else {
            for (key, entry_value) in entries {
                // assign_hashcmd (variables.c:1715): phash_insert with
                // found = 0 — a routed entry's hit count resets,
                // unrouted entries are untouched.
                crate::builtins::hash::set_hashed_path(
                    &mut self.shell_state.env_vars,
                    &key,
                    &entry_value,
                );
            }
        }
        self.sync_dynamic_assoc_vars();
    }

    /// The $BASHPID of the layer above this one — the pid a
    /// fork-suppressed child of this layer reports as its $PPID
    /// (the child occupies this layer's fork slot, so its parent is
    /// the layer that created this one). Saturates to the bare pid
    /// at the spawn-realized level: that level's parent lives in
    /// another process and answers through getppid instead
    /// (rubash#4446).
    /// The fabricated BASHPID of the layer at `depth` in this process.
    pub(in crate::executor) fn bashpid_at_depth(&self, depth: usize) -> u32 {
        std::process::id().saturating_add(
            u32::try_from(depth.saturating_sub(self.bashpid_origin_depth)).unwrap_or(u32::MAX),
        )
    }

    /// rubash#4446: the BASHPID of the layer directly above the
    /// current one, skipping
    /// layers GNU never forked (ShellState::nofork_transparent_
    /// depths): a `( ( cmd ) )` chain collapses to the nearest real
    /// ancestor layer, whose BASHPID the suppressed spawn reports.
    pub(in crate::executor) fn nofork_effective_parent_layer_pid(&self) -> u32 {
        let depths = self.shell_state.nofork_transparent_depths.borrow();
        let mut m = self.shell_state.subshell_depth.get();
        while m >= 1 && depths.contains(&(m as u32)) {
            m -= 1;
        }
        if m == 0 {
            // Every layer above is transparent: the spawn takes this
            // process's own image, so its parent is this shell's $PPID.
            if let Some(ppid) = self
                .shell_state
                .env_vars
                .get("PPID")
                .and_then(|value| value.parse::<u32>().ok())
            {
                return ppid;
            }
            return super::support_names::ppid_value()
                .parse()
                .unwrap_or_else(|_| self.bashpid_at_depth(0));
        }
        self.bashpid_at_depth(m - 1)
    }

    pub(in crate::executor) fn bashpid_value(&self) -> u32 {
        let pid = std::process::id();
        let depth = self.shell_state.subshell_depth.get();
        // rubash#1095: `origin` is the subshell level realized by this
        // process's own spawn (0 for ordinary shells): deeper in-process
        // levels fake fork-distinctness with pid + offset, while the
        // spawn-realized level and below report the bare pid — GNU
        // variables.c:1511 get_bashpid is getpid(), and the async wrapper
        // spawn already is the fork whose pid is the parent's $!.
        pid.saturating_add(
            u32::try_from(depth.saturating_sub(self.bashpid_origin_depth)).unwrap_or(u32::MAX),
        )
    }

    pub(in crate::executor) fn bash_aliases_storage(&self) -> String {
        let mut entries: Vec<_> = self
            .shell_state
            .aliases
            .iter()
            .map(|(name, alias)| (name.clone(), alias.value.clone()))
            .collect();
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        format_assoc_storage(entries)
    }

    pub(in crate::executor) fn bash_cmds_storage(&self) -> String {
        format_assoc_storage(crate::builtins::hash::hashed_entries(
            &self.shell_state.env_vars,
        ))
    }

    /// Proof that `sync_dynamic_assoc_vars` would change nothing: no typed
    /// cell named BASH_ALIASES / BASH_CMDS has ever existed (so the
    /// publish's cell refresh is unreachable and the mirror write marks
    /// no tracked name), both owner tables render the empty `()`, and
    /// each mirror already holds exactly `()` with the associative mark
    /// set (or the name is lifetime-unset, where the publish returns
    /// early). Every one of those is a read, so the skip is exact.
    fn dynamic_assoc_mirrors_current(&self) -> bool {
        if !self.shell_state.variables.dynamic_assoc_cells_untouched()
            || !self.shell_state.aliases.is_empty()
            || !crate::builtins::hash::hashed_entries(&self.shell_state.env_vars).is_empty()
        {
            return false;
        }
        ["BASH_ALIASES", "BASH_CMDS"].iter().all(|name| {
            is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name)
                || (self.shell_state.env_vars.get(*name).map(String::as_str) == Some("()")
                    && is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name))
        })
    }

    pub(in crate::executor) fn sync_dynamic_assoc_vars(&mut self) {
        if self.dynamic_assoc_mirrors_current() {
            return;
        }
        // DIRSTACK is deliberately NOT synced here. GNU materializes the
        // DIRSTACK array cell only when the variable is directly named:
        // variables.c get_dirstack (1618-1630) rebuilds the array from
        // get_directory_stack on each named access, while a bare list-all
        // `declare -a` prints the last materialized cell -- which stays
        // empty in a shell that never named DIRSTACK (array.tests
        // `declare -a | ignore_builtin_arrays` lines). See
        // sync_dirstack_cell for the named-access materialization.
        let storage = self.bash_aliases_storage();
        self.publish_dynamic_assoc_var("BASH_ALIASES", &storage);
        let storage = self.bash_cmds_storage();
        self.publish_dynamic_assoc_var("BASH_CMDS", &storage);
    }

    /// Publish one dynamic associative variable's owner-table render as
    /// its mirror, refreshing a live typed cell from the same render.
    ///
    /// GNU has ONE object here: `get_aliasvar` / `get_hashcmd`
    /// (variables.c:1745 / :1675) rebuild the assoc cell from the alias
    /// table / `hashed_filenames` on every access, so the cell can never
    /// disagree with its owner. Rubash splits the object into the
    /// env mirror plus a typed `AssociativeArray` cell; republishing
    /// the mirror under a live cell without refreshing the cell leaves
    /// the pair incoherent — the next command boundary's verifier
    /// panics, and element reads trust the stale cell (rubash#3107:
    /// `declare -p BASH_ALIASES; alias ll='ls -l'; declare -p
    /// BASH_ALIASES`). An absent cell stays absent, exactly like
    /// `sync_dirstack_cell` (rubash#2424): the cell materializes only
    /// on named access.
    fn publish_dynamic_assoc_var(&mut self, name: &str, storage: &str) {
        // GNU variables.c:3839 unbind_variable: an unset dynamic variable
        // stays unbound for the shell's lifetime — the owner-table render
        // must neither resurrect it after `unset` (declare -p then
        // reports not found) nor overwrite a user's own whole-name
        // binding (rubash#3573). Mirrors the UNSET_DYNAMIC_VARS skip in
        // sync_dynamic_assoc_cells.
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            return;
        }
        self.shell_state
            .env_vars
            .insert(name.to_string(), storage.to_string());
        mark_env_name(&mut self.shell_state.env_vars, ASSOC_VARS, name);
        if matches!(
            self.shell_state
                .variables
                .get(name)
                .map(|variable| &variable.value),
            Some(crate::shell::ShellValue::AssociativeArray(_))
        ) {
            super::arrays::sync_typed_assoc_storage(&mut self.shell_state.variables, name, storage);
            self.note_typed_cell_synced(name);
        }
    }

    /// Command-boundary reconciliation for the two dynamic associative
    /// variables (rubash#3107). Their owner tables mutate WITHOUT a
    /// mirror write — `alias` / `unalias` rewrite `shell_state.aliases`
    /// (alias.c add_alias / remove_alias), and `hash -p` / `hash -d` /
    /// `hash -r` plus ordinary command lookups rewrite
    /// `hashed_filenames` (hashcmd.c phash_insert / phash_remove /
    /// phash_flush) — so a typed cell materialized by an earlier named
    /// access goes stale in place, with neither half of the pair
    /// recording the write. GNU's getters rebuild the cell from the
    /// owner on every access (variables.c:1745 build_aliasvar,
    /// variables.c:1675 build_hashcmd); the boundary is rubash's
    /// rebuild point. Only a name with a live typed cell pays the
    /// render, and only when the render actually moved: an unmaterialized
    /// name keeps the mirror-only state every read already renders live.
    pub(in crate::executor) fn sync_dynamic_assoc_cells(&mut self) {
        for name in ["BASH_ALIASES", "BASH_CMDS"] {
            if !matches!(
                self.shell_state
                    .variables
                    .get(name)
                    .map(|variable| &variable.value),
                Some(crate::shell::ShellValue::AssociativeArray(_))
            ) {
                continue;
            }
            if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
                continue;
            }
            let storage = if name == "BASH_ALIASES" {
                self.bash_aliases_storage()
            } else {
                self.bash_cmds_storage()
            };
            if self.shell_state.env_vars.get(name) == Some(&storage)
                && self.shell_state.env_vars.cell_is_fresh(name)
            {
                continue;
            }
            self.publish_dynamic_assoc_var(name, &storage);
        }
    }

    /// True while the dynamic DIRSTACK variable does NOT own its name,
    /// so every dynamic face -- the stack setter routing, the
    /// get_dirstack materialization, the carrier-derived read views --
    /// must defer to the plain binding (or to no binding). Two states
    /// displace the dynamic variable:
    ///
    /// - A plain binding shadows it: a frame local created by
    ///   `local`/`declare` (GNU make_local_variable builds a brand-new
    ///   SHELL_VAR with no get/assign funcs, so the local is an ordinary
    ///   variable) or a temporary-environment tempvar (GNU assign_in_env
    ///   likewise creates a fresh scalar in temporary_env and never
    ///   reaches assign_dirstack) — exactly as find_variable finding the
    ///   shadowing variable first defers in GNU (rubash#2424).
    /// - `unset DIRSTACK` unbound it: variables.c:3839 unbind_variable
    ///   removes the dynamic SHELL_VAR itself, and variables.c:1197-1198
    ///   warns that a special variable so unset "loses its special
    ///   meaning, even if you subsequently set it" — the unbind is
    ///   permanent for the shell's lifetime (recorded in
    ///   UNSET_DYNAMIC_VARS by the unset paths), pushd/popd keep
    ///   maintaining the real stack for `dirs`, and later binds create
    ///   an ordinary variable (rubash#2434).
    pub(in crate::executor) fn dirstack_shadowed(&self) -> bool {
        self.tempenv_names.iter().any(|name| name == "DIRSTACK")
            || self
                .shell_state
                .local_var_scopes
                .iter()
                .any(|scope| scope.contains_key("DIRSTACK"))
            || is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "DIRSTACK")
    }

    /// Whether `GROUPS` is currently severed (imported as a scalar or
    /// lifetime-unset via `UNSET_DYNAMIC_VARS`, GNU `variables.c:1255` /
    /// `3839`) or shadowed by a local/tempenv binding.
    pub(in crate::executor) fn groups_shadowed(&self) -> bool {
        self.dynamic_name_shadowed("GROUPS")
            || is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "GROUPS")
    }

    /// Materializes the DIRSTACK array cell from the live directory stack.
    /// GNU runs this getter only when DIRSTACK itself is named by a command
    /// (named `declare -p DIRSTACK`, `declare -a DIRSTACK`, subscript
    /// access, assignment) -- pushd/popd/dirs and unrelated declares leave
    /// the stored cell untouched (variables.c:1618 get_dirstack,
    /// builtins/pushd.def:669 get_directory_stack). The one caller
    /// (execute_declare) gates the call on the shadow state: a plain
    /// local or tempenv shadow suppresses the materialization, because
    /// the shadowing binding is what named accesses see (rubash#2424).
    pub(in crate::executor) fn sync_dirstack_cell(&mut self) {
        // An unset-unbound DIRSTACK (rubash#2434) has no dynamic
        // variable left to materialize: callers that sync through a
        // force-global door must not resurrect the cell from the
        // carrier either (variables.c:1197-1198 — the special meaning
        // is lost for the shell's lifetime).
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "DIRSTACK") {
            return;
        }
        let storage = self.dirstack_storage();
        self.shell_state
            .env_vars
            .insert("DIRSTACK".to_string(), storage.clone());
        mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, "DIRSTACK");
        // The materialization is ONE object in GNU (get_dirstack
        // rebuilds the array cell); rubash splits it into the mirror
        // above and a typed cell. Rewriting the mirror under a live
        // typed cell without refreshing the cell leaves the pair
        // incoherent and the boundary verifier panics on the next
        // command (rubash#2424: `declare -p DIRSTACK; pushd /x;
        // declare -p DIRSTACK` — the first print materialized the
        // cell, pushd moved the carrier, the second print re-synced
        // only the mirror). Refresh an existing cell from the new
        // storage; an absent cell stays absent (the bare-listing
        // rule: the cell materializes only on named access).
        if self.shell_state.variables.get("DIRSTACK").is_some() {
            let entries = super::arrays::indexed_array_entries(&storage)
                .into_iter()
                .map(|(index, value)| (i64::try_from(index).unwrap_or(i64::MAX), value));
            if self
                .shell_state
                .variables
                .replace_indexed_array_entries("DIRSTACK", entries)
                .is_err()
            {
                crate::executor::drop_typed_indexed_array(
                    &mut self.shell_state.variables,
                    "DIRSTACK",
                );
            }
        }
    }

    pub(in crate::executor) fn funcname_stack(&self) -> Vec<String> {
        self.shell_state.function_name_stack.clone()
    }

    pub(in crate::executor) fn current_bash_source(&self) -> String {
        self.shell_state
            .bash_source_stack
            .first()
            .cloned()
            .or_else(|| {
                self.shell_state
                    .env_vars
                    .get("__RUBASH_SCRIPT_NAME")
                    .cloned()
            })
            .unwrap_or_default()
    }

    pub(in crate::executor) fn next_random_value(&self) -> u32 {
        next_random_from_state(&self.shell_state.random_state, &self.shell_state.env_vars)
    }

    pub(in crate::executor) fn next_srandom_value(&self) -> u32 {
        next_srandom_from_state(&self.shell_state.random_state)
    }

    pub(in crate::executor) fn script_name_value(&self) -> String {
        script_name_value_from_env(&self.shell_state.env_vars)
    }

    pub(in crate::executor) fn groups_words(&self) -> Vec<String> {
        // Every read-path access to the GROUPS cell regenerates it in
        // GNU (variables.c get_groups / regen_pgroups on any
        // find_variable), so listings stop showing the fresh empty
        // cell from the first read on (rubash#2973).
        self.shell_state
            .dynamic_cells
            .borrow_mut()
            .groups_materialized = true;
        groups_words()
    }

    pub(in crate::executor) fn group_value_at(&self, index: usize) -> Option<String> {
        self.groups_words().get(index).cloned()
    }

    pub(in crate::executor) fn expand_declare_assignment_args(
        &mut self,
        args: &[String],
    ) -> Vec<String> {
        // TODO(builtins/declare.def/subst.c): `declare` and `typeset` perform
        // assignment-word RHS expansion before the builtin applies attributes.
        // General word expansion has already handled parameters and unquoted
        // tilde prefixes, so this bridge only removes Rubash's temporary quote
        // marker before declare.rs mirrors declare.def's bookkeeping. It must
        // not re-expand the RHS: by the time the builtin runs, the value is
        // fully expanded and a quoted literal `~` (from `PPATH="$XPATH:~/bin"`)
        // would wrongly undergo tilde expansion on the second pass.
        let mut expanded_args = Vec::new();
        for arg in args {
            // W_ARRAYREF (in-band ARRAYREF_FLAG) is a no-op for declare —
            // GNU marks the operand (execute_cmd.c:4366) but declare.def
            // never consults builtin_arrayref_flags, so the byte is
            // stripped here rather than used.
            let (_, arg) = crate::builtins::arrayref::take_arrayref_flag(arg);
            let Some((name, value)) = split_assignment_word(arg) else {
                expanded_args.push(arg.to_string());
                continue;
            };
            let value = crate::expand::tilde::tilde::strip_assignment_quote_marker(value);
            expanded_args.push(format!("{name}={value}"));
        }
        expanded_args
    }

    /// GNU variables.c:2920-2937 make_variable_value → 2938-2944: when the
    /// RHS arithmetic evaluation fails (evalexp sets expok=0 and there is no
    /// ASS_NOLONGJMP), the builtin prints the evalerror with its own
    /// command name, the failing operand and every operand after it are
    /// discarded, and jump_to_top_level(DISCARD) aborts the rest of the
    /// command list. Returns the rewritten args (with the failing word and
    /// its successors removed, so the builtin still binds the earlier words
    /// — `declare -i a=1 b=8+2x c=3` binds a, skips c, rc=1) plus the
    /// rendered evalerror diagnostic for the caller to emit.
    pub(in crate::executor) fn integer_assignment_eval_failure(
        &self,
        value: &str,
    ) -> Option<String> {
        // A canonical decimal literal reads no variable and cannot fail:
        // skip the scratch-table seeding (rubash#3232).
        if crate::builtins::test::fast_decimal(value).is_some() {
            return None;
        }
        if eval_conditional_arith_value(value, &self.shell_state.env_vars).is_some() {
            return None;
        }
        let message = crate::executor::arithmetic::take_arith_eval_error()
            .map(|record| record.render())
            .or_else(|| {
                crate::executor::arithmetic::arithmetic_error_message(
                    value,
                    false,
                    &self.shell_state.env_vars,
                )
            });
        // The abort is armed by the caller through raise_evalerror_abort
        // (this helper is &self and shared with non-aborting re-use).
        Some(message.unwrap_or_default())
    }

    pub(in crate::executor) fn evaluate_declare_integer_assignment_args(
        &self,
        args: &[String],
    ) -> (Vec<String>, Option<String>) {
        let mut failure: Option<String> = None;
        let mut evaluated: Vec<String> = Vec::with_capacity(args.len());
        for arg in args {
            if failure.is_some() {
                // GNU's evalerror longjmp discards the failing operand and
                // every remaining word of the command.
                break;
            }
            let Some((name, value)) = split_assignment_word(arg) else {
                evaluated.push(arg.clone());
                continue;
            };
            if value.starts_with(COMPOUND_ASSIGNMENT_MARKER)
                || value.starts_with('(') && value.ends_with(')')
            {
                evaluated.push(arg.clone());
                continue;
            }
            // GNU variables.c bind_variable_internal: the nameref cell
            // check runs on the RAW operand text before
            // bind_variable_value applies the integer evaluation, so
            // `declare -i foo=7*6` on a valueless nameref reports
            // `` `7*6': not a valid identifier `` — not `` `42' ``
            // (nameref12.sub:58). Only a chain that resolves keeps the
            // early evaluation; an unusable cell (Unresolved/MaxDepth)
            // must reach declare.rs's valid_nameref_value check raw.
            let base = name
                .strip_suffix('+')
                .unwrap_or(name)
                .split('[')
                .next()
                .unwrap_or(name);
            if matches!(
                self.nameref_resolution(base),
                NamerefResolution::Unresolved | NamerefResolution::MaxDepth
            ) {
                evaluated.push(arg.clone());
                continue;
            }
            if let Some(message) = self.integer_assignment_eval_failure(value) {
                // GNU's word loop applied the attributes (and created the
                // variable) before bind_variable_value's evalexp jumped:
                // the failing name survives as a valueless declare operand
                // (`declare -p nx` later prints `declare -i nx`).
                evaluated.push(name.strip_suffix('+').unwrap_or(name).to_string());
                failure = Some(message);
                continue;
            }
            evaluated.push(format!(
                "{name}={}",
                self.eval_integer_assignment_value(value)
            ));
        }
        (evaluated, failure)
    }

    /// GNU variables.c:3320-3345 bind_variable_value → make_variable_value
    /// (variables.c:2920-2937): an assignment operand whose target carries
    /// the integer attribute evaluates the RHS with evalexp. readonly and
    /// export share declare.def's operand handling (setattr.def), so
    /// `readonly i=100+42` on an int-attributed local binds 142
    /// (varenv25.sub init_vars2). An evaluation failure follows
    /// variables.c:2938-2944: evalerror + jump_to_top_level(DISCARD) —
    /// the failing word and its successors are removed and the rendered
    /// diagnostic returned for the caller to emit.
    pub(in crate::executor) fn evaluate_integer_attribute_assignment_args(
        &self,
        args: &[String],
    ) -> (Vec<String>, Option<String>) {
        let mut failure: Option<String> = None;
        let mut evaluated: Vec<String> = Vec::with_capacity(args.len());
        for arg in args {
            if failure.is_some() {
                break;
            }
            let Some((name, value)) = split_assignment_word(arg) else {
                evaluated.push(arg.clone());
                continue;
            };
            if value.starts_with(COMPOUND_ASSIGNMENT_MARKER)
                || value.starts_with('(') && value.ends_with(')')
            {
                evaluated.push(arg.clone());
                continue;
            }
            let base = name
                .strip_suffix('+')
                .unwrap_or(name)
                .split('[')
                .next()
                .unwrap_or(name);
            let target_is_integer = match self.nameref_resolution(base) {
                NamerefResolution::Target(ref target) => {
                    is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, target)
                }
                _ => is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base),
            };
            if !target_is_integer {
                evaluated.push(arg.clone());
                continue;
            }
            if let Some(message) = self.integer_assignment_eval_failure(value) {
                // Same variables.c word-loop rule as the declare path: the
                // attributes were applied before the evalexp jump, so the
                // failing name survives as a valueless operand.
                evaluated.push(name.strip_suffix('+').unwrap_or(name).to_string());
                failure = Some(message);
                continue;
            }
            evaluated.push(format!(
                "{name}={}",
                self.eval_integer_assignment_value(value)
            ));
        }
        (evaluated, failure)
    }
}

/// The names GNU keeps as INIT_DYNAMIC_VAR arrays
/// (variables.c:1844/1202): rendered by [`Executor::parameter_array_storage`]
/// or [`Executor::dynamic_stack_array_values`] but not necessarily carrying
/// an ARRAY/ASSOC mark, so the type-aware
/// [`Executor::parameter_is_array_variable`] must name them explicitly
/// rather than parse their rendered storage text (rubash#755).
pub(in crate::executor) fn is_dynamic_array_name(name: &str) -> bool {
    matches!(
        name,
        "PIPESTATUS"
            | "FUNCNAME"
            | "BASH_ARGC"
            | "BASH_ARGV"
            | "BASH_LINENO"
            | "BASH_SOURCE"
            | "GROUPS"
            | "DIRSTACK"
            | "BASH_ALIASES"
            | "BASH_CMDS"
    )
}

/// Element fetch over a dense dynamic-stack view with the storage path's
/// subscript semantics (`resolve_indexed_array_subscript` +
/// `array_value_at` over a contiguous 0..n render): non-negative indices
/// pass through, negative indices count back from the end
/// (max_index+1+index == len+index), an unresolvable negative index and an
/// out-of-range index both read as None. Callers own the diagnostic
/// posture, mirroring their storage counterparts.
pub(in crate::executor) fn dense_view_element(values: &[String], index: i128) -> Option<String> {
    let resolved = if index >= 0 {
        usize::try_from(index).ok()?
    } else {
        i128::try_from(values.len())
            .ok()?
            .checked_add(index)
            .and_then(|resolved| usize::try_from(resolved).ok())?
    };
    values
        .get(resolved)
        .map(|value| normalize_array_expanded_value(value.clone()))
}

#[cfg(test)]
mod integer_literal_fast_path_tests {
    use super::*;

    #[test]
    fn canonical_decimal_literals_skip_scratch_eval_and_agree_with_it() {
        let executor = Executor::new();
        let env = &executor.shell_state.env_vars;
        for text in ["0", "5", "42", "-7", "-0", "999999999999999999", "-12"] {
            assert!(
                crate::builtins::test::fast_decimal(text).is_some(),
                "{text}"
            );
            assert_eq!(
                Some(i128::from(
                    crate::builtins::test::fast_decimal(text).unwrap()
                )),
                eval_conditional_arith_value(text, env),
                "{text}"
            );
            assert_eq!(
                executor.eval_integer_assignment_value(text),
                eval_conditional_arith_value(text, env).unwrap()
            );
            assert!(executor.integer_assignment_eval_failure(text).is_none());
        }
        // Anything that is not a canonical decimal keeps the evaluator:
        // octal-looking, signed-plus, padded, hex, empty, overlong, names.
        for text in [
            "08",
            "010",
            "+5",
            " 5",
            "5 ",
            "0x10",
            "",
            "-",
            "1000000000000000000",
            "x",
            "1+1",
            "5#12",
        ] {
            assert!(
                crate::builtins::test::fast_decimal(text).is_none(),
                "{text}"
            );
        }
        assert_eq!(executor.eval_integer_assignment_value("010"), 8);
        assert!(executor.integer_assignment_eval_failure("08").is_some());
    }
}

#[cfg(test)]
mod dynamic_assoc_mirror_skip_tests {
    use super::*;

    #[test]
    fn mirror_proof_holds_only_when_a_sync_would_be_a_no_op() {
        let mut executor = Executor::new();
        executor.sync_dynamic_assoc_vars();
        assert!(executor.dynamic_assoc_mirrors_current());
        for name in ["BASH_ALIASES", "BASH_CMDS"] {
            assert_eq!(
                executor.shell_state.env_vars.get(name).map(String::as_str),
                Some("()")
            );
        }
        // An owner table that moved without a mirror write: the proof
        // must fail until the publish runs, then fail while non-empty.
        executor
            .shell_state
            .aliases
            .insert("a".to_string(), crate::builtins::alias::Alias::new("b"));
        assert!(!executor.dynamic_assoc_mirrors_current());
        executor.sync_dynamic_assoc_vars();
        assert!(!executor.dynamic_assoc_mirrors_current());
        assert_eq!(
            executor
                .shell_state
                .env_vars
                .get("BASH_ALIASES")
                .map(String::as_str),
            Some("([a]=b)")
        );
        // Back to empty owner: the stale mirror is not current, the
        // publish restores it, and the proof holds again.
        executor.shell_state.aliases.clear();
        assert!(!executor.dynamic_assoc_mirrors_current());
        executor.sync_dynamic_assoc_vars();
        assert!(executor.dynamic_assoc_mirrors_current());
        assert_eq!(
            executor
                .shell_state
                .env_vars
                .get("BASH_ALIASES")
                .map(String::as_str),
            Some("()")
        );
        // A lost associative mark or a typed cell defeats the proof.
        executor
            .shell_state
            .env_vars
            .unmark_name(ASSOC_VARS, "BASH_CMDS");
        assert!(!executor.dynamic_assoc_mirrors_current());
        executor.sync_dynamic_assoc_vars();
        assert!(executor.dynamic_assoc_mirrors_current());
        assert!(is_marked_var(
            &executor.shell_state.env_vars,
            ASSOC_VARS,
            "BASH_CMDS"
        ));
    }

    #[test]
    fn operand_carrying_declare_gets_an_empty_listing_supply() {
        let executor = Executor::new();
        let args = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert!(executor
            .dynamic_set_views_for_core(&args(&["x=1"]))
            .is_empty());
        assert!(executor
            .dynamic_set_views_for_core(&args(&["-i", "n=3"]))
            .is_empty());
        assert!(executor
            .dynamic_set_views_for_core(&args(&["--", "-x"]))
            .is_empty());
        assert!(executor
            .dynamic_set_views_for_core(&args(&["-"]))
            .is_empty());
        let listing = executor.dynamic_set_views_for_core(&args(&["-x"]));
        assert_eq!(listing.len(), executor.dynamic_set_views().len());
        assert!(!listing.is_empty());
        assert_eq!(
            executor.dynamic_set_views_for_core(&args(&[])).len(),
            listing.len()
        );
    }
}
