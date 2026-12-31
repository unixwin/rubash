use super::*;

impl Executor {
    /// GNU bind_variable with a nameref cell naming an array element: the
    /// value (and its integer evaluation when either the nameref or the
    /// referenced array carries the integer attribute) is written to that
    /// element of the referenced array (nameref23.sub: declare -in b="a[0]";
    /// b+=1 increments a[0]).
    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    pub(in crate::executor) fn apply_nameref_array_element_assignment(
        &mut self,
        elem_base: &str,
        subscript: &str,
        value: &str,
        append: bool,
        integer: bool,
        subscript_from_operand: bool,
        operand_is_funcenv_nameref: bool,
    ) -> bool {
        // GNU arrayfunc.c:268-275 bind_array_variable ->
        // variables.c:2182 find_variable_nameref_for_create: an element
        // assignment whose OPERAND base is a nameref (`ref[0]=v`) creates
        // the array at the cell's name -- the cell must be a bare
        // identifier (valid_identifier, so `x[i]` cells are rejected too).
        // An empty or invalid cell fails sh_invalidid and leaves the
        // nameref untouched (nameref12.sub: `typeset -n ref; ref[0]=foo`
        // reports `': not a valid identifier` and keeps `declare -n ref`).
        if subscript_from_operand
            && is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, elem_base)
        {
            let cell = self
                .shell_state
                .env_vars
                .get(elem_base)
                .cloned()
                .unwrap_or_default();
            if !is_shell_name(&cell) {
                let line = format!(
                    "{}`{cell}': not a valid identifier
",
                    self.assignment_diagnostic_prefix()
                );
                self.emit_assignment_diag(line);
                self.exit_code = 1;
                return false;
            }
            return self.apply_nameref_array_element_assignment(
                &cell, subscript, value, append, integer, false, false,
            );
        }
        // GNU variables.c:3241-3280 bind_variable walks function contexts
        // first: a cell array-reference reached through a funcenv nameref
        // goes straight to assign_array_element, whose bind_array_variable
        // -> find_variable_nameref_for_create (variables.c:2182) requires
        // the last nameref's cell to be a bare identifier. `a[0]` is not,
        // so `f() { local -n a=a[0]; a=X; }` fails sh_invalidid and keeps
        // the local nameref (nameref15.sub:14). Only the global-table path
        // (bind_variable_internal, variables.c:3085) removes the attribute.
        if !subscript_from_operand
            && operand_is_funcenv_nameref
            && is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, elem_base)
        {
            let line = format!(
                "{}`{elem_base}[{subscript}]': not a valid identifier\n",
                self.assignment_diagnostic_prefix()
            );
            self.emit_assignment_diag(line);
            self.exit_code = 1;
            return false;
        }
        // GNU arrayfunc.c:464-475 find_or_make_array_variable: when the
        // variable being array-ified is itself a nameref, the attribute is
        // removed with a warning and the cell text is dropped -- it never
        // becomes element 0 (nameref15.sub: `typeset -n a=b b; b=a[1];
        // a=foo` leaves `declare -a a=([1]="foo")`, not a nameref or an
        // array holding "b").
        let current = if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, elem_base) {
            let line = format!(
                "{}warning: {elem_base}: removing nameref attribute
",
                self.assignment_error_prefix()
            );
            self.emit_assignment_diag(line);
            unmark_env_name(&mut self.shell_state.env_vars, NAMEREF_VARS, elem_base);
            String::new()
        } else {
            self.shell_state
                .env_vars
                .get(elem_base)
                .cloned()
                .unwrap_or_default()
        };
        // GNU SET_VFLAGS provenance (builtins/common.h:277-289): a subscript
        // arriving inside the builtin operand (`read a[$x]`) is ExpandedOnce
        // data — verbatim with array_expand_once, one deferred
        // expand_subscript_string pass without it. A subscript arriving via a
        // nameref CELL (`declare -n r='a[$x]'; r=v`) is raw stored text that
        // GNU expands at bind time (variables.c bind_variable ->
        // assign_array_element -> expand_array_index), so it stays Raw.
        let subscript_source = if subscript_from_operand {
            SubscriptSource::ExpandedOnce(subscript)
        } else {
            SubscriptSource::Raw(subscript)
        };
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, elem_base) {
            // Same \x1d bookkeeping trim assoc_subscript_key applies.
            let key = self
                .resolve_array_subscript(subscript_source)
                .trim_matches(STORAGE_WORD_PREFIX)
                .to_string();
            let mut entries = assoc_entries(&current);
            let existing = entries
                .iter()
                .rev()
                .find_map(|(entry_key, entry_value)| {
                    (entry_key == &key).then_some(entry_value.clone())
                })
                .unwrap_or_default();
            let element = if append {
                if integer {
                    // Real evaluator: resolves shell variables like GNU's
                    // expr.c evaluation (flix=9 -> 9, not the storage-shape 0).
                    // evalerror here DISCARDs like any make_variable_value
                    // failure (variables.c:2920-2952).
                    let Some(existing) = self.eval_integer_assignment_checked(&existing) else {
                        return false;
                    };
                    let Some(value) = self.eval_integer_assignment_checked(value) else {
                        return false;
                    };
                    (existing + value).to_string()
                } else {
                    append_scalar_value(&existing, value)
                }
            } else if integer {
                match self.eval_integer_assignment_checked(value) {
                    Some(result) => result.to_string(),
                    None => return false,
                }
            } else {
                value.to_string()
            };
            if let Some((_, entry_value)) = entries
                .iter_mut()
                .rev()
                .find(|(entry_key, _)| entry_key == &key)
            {
                *entry_value = element;
            } else {
                entries.push((key, element));
            }
            // Typed-cell sync (assoc fast path), symmetric with the indexed
            // leg below: `entries` is the post-write key list this render
            // folds, so the structured assoc cell is synced from the same
            // list. GNU keeps ONE assoc table — variables.c:3266-3267
            // bind_variable (nameref cell -> assign_array_element) ->
            // arrayfunc.c:262 bind_array_variable -> assoc.c:68 assoc_insert
            // overwrites the key in place — so the cell can never hold a
            // stale element. The complete-or-absent invariant is what lets
            // the typed-cell read fast path (executor/arrays/executor.rs:194,
            // GNU assoc.c:120 assoc_reference) trust the cell; without this
            // sync a stale typed cell shadows the mirror (rubash#961).
            crate::executor::arrays::sync_typed_assoc_array(
                &mut self.shell_state.variables,
                elem_base,
                &entries,
            );
            let new_value = format!(
                "({})",
                entries
                    .into_iter()
                    .map(|(key, value)| {
                        format!(
                            "[{}]={}",
                            quote_assoc_key(&key),
                            quote_assoc_storage_value(&value)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            );
            self.shell_state
                .env_vars
                .insert(elem_base.to_string(), new_value);
            self.shell_state.env_vars.clear_array_cells_dirty();
            self.exit_code = 0;
            // rubash#3097: an element bind is a completed bind — GNU's
            // assignment driver runs stupidly_hack_special_variables
            // after assign_array_element just as after bind_variable
            // (subst.c:8169), and sv_locale (variables.c:6272) reads the
            // NEW scalar projection (get_string_value, variables.c:2495:
            // element 0 / the "0" key). This arm returns before the
            // generic store tail, so the funnel note lives here, at the
            // store — one bind, one note, recorded nowhere else.
            self.note_locale_assignment(elem_base);
            return true;
        }
        // arrayfunc.c array_expand_index -> evalexp under no_expand rules:
        // a surviving $name/$(...) in an ExpandedOnce operand fails
        // "operand expected" (diagnostic already printed) instead of
        // executing a second time.
        let index = match self.eval_indexed_subscript(subscript_source) {
            IndexedSubscript::Index(index) => {
                match resolve_indexed_array_subscript(&current, index) {
                    Some(index) => index,
                    // GNU assign_array_element_internal: an out-of-range
                    // negative index is a bad subscript (arrayfunc.c).
                    None => {
                        self.report_bad_array_subscript(&format!("{elem_base}[{index}]"));
                        self.exit_code = 1;
                        return false;
                    }
                }
            }
            IndexedSubscript::Empty => {
                self.report_bad_array_subscript(&format!("{elem_base}[]"));
                self.exit_code = 1;
                return false;
            }
            IndexedSubscript::Error => {
                // A nounset trap already set the fatal status and raised the
                // abort — skip the plain exit-1 so it survives (rubash#639).
                if self.raise_nounset_subscript_abort() {
                    return false;
                }
                self.exit_code = 1;
                return false;
            }
        };
        let mut entries = indexed_array_entries(&current);
        let current_element = entries.get(&index).cloned().unwrap_or_default();
        let element = if append {
            if integer {
                let Some(current_element) = self.eval_integer_assignment_checked(&current_element)
                else {
                    return false;
                };
                let Some(value) = self.eval_integer_assignment_checked(value) else {
                    return false;
                };
                (current_element + value).to_string()
            } else {
                append_scalar_value(&current_element, value)
            }
        } else if integer {
            match self.eval_integer_assignment_checked(value) {
                Some(result) => result.to_string(),
                None => return false,
            }
        } else {
            value.to_string()
        };
        entries.insert(index, element);
        crate::executor::arrays::sync_typed_indexed_array(
            &mut self.shell_state.variables,
            elem_base,
            &entries,
        );
        self.shell_state
            .env_vars
            .insert(elem_base.to_string(), format_indexed_array_storage(entries));
        self.shell_state.env_vars.clear_array_cells_dirty();
        self.exit_code = 0;
        // rubash#3097: same funnel note as the assoc arm above — the
        // element bind completed here, before the generic store tail
        // could ever see it (subst.c:8169 -> variables.c:6272).
        self.note_locale_assignment(elem_base);
        true
    }

    /// GNU variables.c:2920-2952 make_variable_value: an integer-attribute
    /// assignment evaluates the word through evalexp — for `name+=value` the
    /// CURRENT cell is evaluated first (ksh93 semantics), then the rhs. A
    /// failure runs evalerror and, without ASS_NOLONGJMP (only internal
    /// rebinds set it), jump_to_top_level(DISCARD): the variable keeps its
    /// old value and the rest of the command list is discarded
    /// (`declare -i x; x=4+; x+=7; echo after` prints the diagnostic, leaves
    /// x alone, and never reaches `echo after`). Returns None on failure
    /// after reporting and arming the evalerror abort.
    pub(in crate::executor) fn eval_integer_assignment_checked(
        &mut self,
        value: &str,
    ) -> Option<i128> {
        let (result, category) = self.eval_integer_bind(value);
        if let Some(result) = result {
            return Some(result);
        }
        // GNU variables.c:2905 make_variable_value: the att_integer RHS
        // goes through the real evalexp, whose expr_streval read points
        // own the nounset verdict — an unbound read is err_unboundvar +
        // jump_to_top_level(FORCE_EOF) (expr.c:1190-1216), NOT an
        // evalerror. The value-only evaluation discarded the category,
        // so `declare -i di; di=undef+1` fell into the synthesized
        // "operand expected" text below (rubash#3563). Report the trap
        // and arm the nounset FORCE_EOF rails instead of the DISCARD.
        if category == Some(crate::executor::arithmetic::ArithmeticErrorCategory::UnboundVariable) {
            if let Some(name) = crate::executor::arithmetic::take_arith_unbound_name() {
                let line = format!(
                    "{}{}: unbound variable\n",
                    self.assignment_error_prefix(),
                    name
                );
                self.emit_assignment_diag(line);
            }
            self.shell_state.arithmetic_nounset_error.set(true);
            self.raise_nounset_subscript_abort();
            return None;
        }
        let message =
            crate::executor::arithmetic::take_arith_eval_error().map(|record| record.render());
        let message = message.or_else(|| {
            crate::executor::arithmetic::arithmetic_error_message(
                value,
                false,
                &self.shell_state.env_vars,
            )
        });
        if let Some(message) = message {
            let line = format!("{}{}\n", self.assignment_error_prefix(), message);
            self.emit_assignment_diag(line);
        }
        // Do NOT set arithmetic_expansion_error here: every caller maps the
        // None return to `false`, so the flag has no promotion consumer and
        // would survive into the NEXT command's expand_assignment_value_result
        // (assignment_expansion.rs:295), silently aborting it as if its own
        // expansion had failed (`declare -i i; i=0#4\ni=3+` lost the `3+`
        // diagnostic). The DISCARD abort is already armed by
        // raise_evalerror_abort (GNU expr.c evalerror -> jump_to_top_level).
        self.raise_evalerror_abort();
        None
    }

    /// GNU builtins call bind_variable while `this_command_name` is the
    /// builtin's name, so assignment diagnostics carry the `name:` segment
    /// (`getopts: `?': not a valid identifier`, `declare: x: readonly
    /// variable`). Bare `name=value` commands have no command segment.
    pub(in crate::executor) fn apply_shell_assignment_command(
        &mut self,
        command: &str,
        name: &str,
        value: String,
        diag: Option<&mut Diag>,
    ) -> bool {
        let previous = self.assignment_command_name.replace(command.to_string());
        let result = self.apply_shell_assignment(name, value, diag);
        self.assignment_command_name = previous;
        result
    }

    /// emit_assignment_diag routes through the builtin's buffered stderr when
    /// a caller opted in (GNU builtin_error ordering/redirection), otherwise
    /// writes process stderr directly like eprintln!.
    pub(in crate::executor) fn emit_assignment_diag(&mut self, line: String) {
        if !self.fd_table.is_closed(2) && self.fd_table.output_endpoint(2).is_none() {
            // No fd-2 binding in the table: the process stderr is the
            // destination, as with the raw write this replaces.
            let _ = std::io::stderr().write_all(line.as_bytes());
        } else {
            // GNU error.c report_error family: assignment diagnostics go
            // to fd 2 AS BOUND by enclosing redirections — `( UID=5 )
            // 2>err` must land in err and `{ UID=5; } 2>/dev/null` must
            // stay silent. The raw process-stderr write bypassed every
            // compound binding (rubash#1317; same class as rubash#167).
            self.write_diagnostic_fd2(line.as_bytes());
        }
    }

    /// The Diag-threaded twin of [`emit_assignment_diag`] (Stage-2 ④
    /// Phase 4, A3-R1): when a caller supplies a Diag, the prebuilt line
    /// goes straight to its sink — the command's own stderr, already bound
    /// to its redirections — instead of the fd-table/process-stderr
    /// fallback. Callers that pass `None` keep the legacy routing.
    pub(in crate::executor) fn emit_assignment_diag_for(
        &mut self,
        diag: Option<&mut Diag>,
        line: String,
    ) {
        if let Some(diag) = diag {
            diag.sink().write_str(&line);
        } else {
            self.emit_assignment_diag(line);
        }
    }

    pub(in crate::executor) fn assignment_diagnostic_prefix(&self) -> String {
        match &self.assignment_command_name {
            Some(command) => format!("{}{command}: ", self.diagnostic_prefix()),
            None => self.diagnostic_prefix(),
        }
    }

    /// GNU error.c:453 err_readonly (report_error family) twin of
    /// assignment_diagnostic_prefix: a bare bind-layer `name: readonly
    /// variable` honors gnu_errfmt (rubash#1038); a builtin-command
    /// context (`declare: name: ...`) is sh_readonly (builtin_error, no
    /// gate) and keeps the ungated shape.
    pub(super) fn assignment_readonly_prefix(&self) -> String {
        match &self.assignment_command_name {
            Some(command) => format!("{}{command}: ", self.diagnostic_prefix()),
            None => self.error_prefix(),
        }
    }

    /// error_prolog-family twin of assignment_diagnostic_prefix (evalerror,
    /// err_badarraysub, internal_warning): the line segment honors
    /// gnu_errfmt in both arms — an evalerror under a builtin still gates
    /// (`declare: 1/0: ...`, rubash#1038).
    pub(super) fn assignment_error_prefix(&self) -> String {
        match &self.assignment_command_name {
            Some(command) => format!("{}{command}: ", self.error_prefix()),
            None => self.error_prefix(),
        }
    }

    /// GNU variables.h:243 ASSIGN_DISALLOWED, the noassign half: the
    /// bind target of `name` — nameref-resolved, subscript stripped —
    /// carries att_noassign (variables.c:1839 FUNCNAME, 1886 GROUPS,
    /// 1889 BASH_ARGC, 1890 BASH_ARGV, 1892 BASH_SOURCE, 1893
    /// BASH_LINENO). The plain-statement funnel swallows such binds
    /// silently (bind_variable_internal, variables.c:3130/3152), so
    /// callers whose GNU counterpart inspects the bind result consult
    /// this instead: read (read.def:1156 bind_read_variable), for /
    /// select (execute_cmd.c:3082/3585), mapfile (mapfile.def:205),
    /// printf -v (printf.def:114), make_local_variable
    /// (variables.c:2654), assign_in_env (variables.c:3589) and the
    /// parameter-brace `=`/`:=` rhs (subst.c:8153) all fail the
    /// operation when the target is disallowed (rubash#2369).
    pub(in crate::executor) fn assignment_target_is_noassign(&self, name: &str) -> bool {
        let base = name.split('[').next().unwrap_or(name);
        let resolved = self
            .nameref_target_name(base)
            .unwrap_or_else(|| base.to_string());
        let resolved_base = resolved.split('[').next().unwrap_or(resolved.as_str());
        is_live_noassign_bash_array(&self.shell_state.env_vars, resolved_base)
    }

    pub(in crate::executor) fn apply_shell_assignment(
        &mut self,
        name: &str,
        value: String,
        mut diag: Option<&mut Diag>,
    ) -> bool {
        // GNU variables.c:3128-3144 bind_variable_internal: a scalar
        // whole-name bind on a LIVE dynamic assoc dispatches to the
        // variable's assign_func with key "0" — assign_aliasvar /
        // assign_hashcmd (variables.c:1785 / :1715) write the value into
        // the OWNER table as element [0], so `BASH_ALIASES=hello` adds
        // alias `0='hello'` and `declare -p` renders `([r]="echo r"
        // [0]="hello")` with the dynamic link intact (5.3.20 oracle:
        // a later `alias s=…` still merges in). Only `unset` severs the
        // name (variables.c:3839) — a severed name has no assign_func
        // and falls through to the plain store below. A compound
        // `NAME=(...)` on the live name is a separate merge mechanism
        // owned by the assoc write-through path, so the scalar arm
        // excludes `(`-led values.
        {
            let (base, append) = assignment_name_and_append(name);
            if matches!(base, "BASH_ALIASES" | "BASH_CMDS")
                && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, base)
                // A compound value reaches this door still wearing its
                // COMPOUND_ASSIGNMENT_MARKER (the inner door strips it
                // before routing), so a `(`-led test alone lets the
                // marker-led compound slip into this scalar arm and bind
                // the raw marked text as element [0] (rubash#3211).
                && !value.starts_with(crate::executor::markers::COMPOUND_ASSIGNMENT_MARKER)
                && !value.trim_start().starts_with('(')
            {
                // ASS_APPEND rebuilds the bound string from the old
                // value first (variables.c:3137 make_variable_value):
                // `NAME+=x` appends to element [0]'s current text.
                let bound = if append {
                    let prev = if base == "BASH_ALIASES" {
                        self.shell_state
                            .aliases
                            .get("0")
                            .map(|alias| alias.value.clone())
                    } else {
                        crate::builtins::hash::hashed_path(&self.shell_state.env_vars, "0")
                    };
                    prev.map_or(value.clone(), |prev| prev + &value)
                } else {
                    value.clone()
                };
                if base == "BASH_ALIASES" {
                    self.shell_state
                        .aliases
                        .insert("0".to_string(), Alias::new(&bound));
                    self.shell_state.bump_alias_generation();
                } else {
                    crate::builtins::hash::set_hashed_path(
                        &mut self.shell_state.env_vars,
                        "0",
                        &bound,
                    );
                }
                self.sync_dynamic_assoc_vars();
                return true;
            }
        }
        let result = self.apply_shell_assignment_inner(name, value, diag.as_deref_mut());
        // GNU variables.c:5761 { "BASH_XTRACEFD", sv_xtracefd }: assigning
        // the variable retargets xtrace (or reports an invalid fd) through
        // the bind hook, independent of which builtin stored the value.
        let base = assignment_name_and_append(name).0;
        if result && base == "BASH_XTRACEFD" {
            self.apply_xtracefd_assignment();
        }
        // GNU variables.c:1528-1545 assign_bash_argv0: assigning BASH_ARGV0
        // rebinds dollar_vars[0] itself, so `unset BASH_ARGV0` afterwards
        // leaves $0 at the last assigned value (the dynamic var dies, the
        // dollar_vars slot does not). Snapshot into a dedicated slot that
        // only the post-unset fallback reads — deliberately NOT
        // __RUBASH_TOP_LEVEL_NAME, which also gates the bashdb source-path
        // bridges in public_accessors.rs (bashdb-generated rebinds
        // BASH_ARGV0 to the debugged script, a legitimate assign).
        // assign_in_env (variables.c:3536) creates a separate plain
        // cell. Like a local or post-unset cell it has no assign hook.
        if result
            && base == "BASH_ARGV0"
            && !self.dynamic_bind_targets_plain_cell(base)
            && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, base)
        {
            if let Some(value) = self.shell_state.env_vars.get("BASH_ARGV0").cloned() {
                self.set_env("__RUBASH_ARGV0_AFTER_UNSET", &value);
            }
        }
        // GNU variables.c:5778 { "GLOBIGNORE", sv_globignore } ->
        // pathexp.c:507 setup_glob_ignore: assigning a NON-NULL GLOBIGNORE
        // turns dotfile matching ON and assigning NULL leaves it unchanged;
        // the effect shares the dotglob cell with the shopt, so the write
        // lands in the same option storage. Unsetting GLOBIGNORE turns the
        // cell OFF (handled in the unset builtin). A set-but-null value
        // must NOT enable dotglob by itself (rubash#313: bash-completion's
        // `local GLOBIGNORE=""` made `*` match `.gitignore`).
        if result
            && base == "GLOBIGNORE"
            && self
                .shell_state
                .env_vars
                .get("GLOBIGNORE")
                .is_some_and(|value| !value.is_empty())
        {
            let _ =
                crate::builtins::shopt::set_option(&mut self.shell_state.env_vars, "dotglob", true);
        }
        // GNU variables.c:5817 { "OPTIND", sv_optind }: a bind of
        // OPTIND resets the getopt scan state from the variable's
        // current value — POSIX's `OPTIND=1` restart, a reseek for
        // values > 1. The hook fires for ANY bind attempt, including
        // one refused as readonly (the value is unchanged, so the scan
        // restarts from the frozen value). Rubash carries the live scan
        // position in shadow keys while OPTIND is readonly
        // (rubash#1268); dropping them makes the next getopts call
        // re-derive its start from the variable itself, and dropping
        // the char offset mirrors getopts_reset clearing nextchar
        // (rubash#1270).
        if base == "OPTIND" {
            self.shell_state.env_vars.remove("__RUBASH_GETOPTS_OPTIND");
            self.shell_state.env_vars.remove("__RUBASH_GETOPTS_OFFSET");
        }
        // GNU variables.c bind_variable / arrayfunc.c
        // assign_array_var_from_string: a successful PIPESTATUS bind
        // fixes the cell shape — compound makes a live array, scalar
        // makes (or keeps) the shape note_pipestatus_assignment derives
        // from the stored result (rubash#1363/#1364).
        if result && base == "PIPESTATUS" {
            self.note_pipestatus_assignment();
        }
        // GNU variables.c:5760 { "BASH_COMPAT", sv_shcompat }: assigning
        // BASH_COMPAT re-syncs the compatNN shopt flags (and resets the
        // level to default on an unparseable/out-of-range value, keeping
        // the raw string). The diagnostic goes through the assignment
        // prologue like any bind-hook error; the assignment itself still
        // succeeds (verified oracle: `BASH_COMPAT=99` is status 0).
        if result && base == "BASH_COMPAT" {
            if let Err(diagnostic) = crate::builtins::shopt::sync_compat_flags_from_bash_compat(
                &mut self.shell_state.env_vars,
            ) {
                // GNU sv_shcompat errors never carry a command segment
                // (internal_error, verified oracle: even `read BASH_COMPAT`
                // reports bare `BASH_COMPAT: ...`), so the plain
                // diagnostic_prefix is used, not the assignment one.
                let line = format!("{}{diagnostic}\n", self.diagnostic_prefix());
                self.emit_assignment_diag_for(diag, line);
            }
        }
        // GNU variables.c:5819 { "PATH", sv_path } -> variables.c:5919
        // sv_path -> hashcmd.c:57 phash_flush: every successful PATH
        // bind empties the command hash table (rubash#1551). This
        // funnel carries plain and `+=` assignments, temp-prefix binds,
        // and the read/for/select/getopts binds that route through
        // apply_shell_assignment; the restore side of a temp bind is a
        // re-bind handled in the tempenv restore path.
        if result && base == "PATH" {
            crate::builtins::hash::flush_command_hash_table(&mut self.shell_state.env_vars);
        }
        // GNU variables.c:5820 { "POSIXLY_CORRECT", sv_strict_posix }
        // -> variables.c:6257-6266: every successful bind of the name
        // (scalar, append, element or compound — this funnel carries
        // them all, plus the read/for/select/getopts binds) re-derives
        // posixly_correct from the variable's isset-ness and runs
        // posix_initialize + set_shellopts (rubash#3661).
        if result && base == "POSIXLY_CORRECT" {
            self.sync_posix_mode_from_variable();
        }
        result
    }
}
