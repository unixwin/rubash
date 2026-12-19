use super::*;

impl Executor {
    pub(super) fn apply_shell_assignment_inner(
        &mut self,
        name: &str,
        value: String,
        mut diag: Option<&mut Diag>,
    ) -> bool {
        // TODO(variables.c/arrayfunc.c): Bash stores append assignment state
        // separately on WORD_DESC/ASSIGNMENT_WORD. This narrow path handles
        // scalar `name+=value` until SHELL_VAR attributes and arrays own it.
        let (base_name, append) = assignment_name_and_append(name);
        if !append {
            if let Some(done) = self.bind_marks_free_scalar(base_name, &value) {
                return done;
            }
        }
        // A subscript inside the operand itself (`read a[$x]`, `a[$x]=v`
        // reaching this path) is ExpandedOnce argv data; a subscript that
        // arrives via a nameref cell is raw stored text GNU expands at bind
        // time.
        let (target_name, subscript_from_operand) = match self.nameref_resolution(base_name) {
            NamerefResolution::Target(target) => (target, false),
            NamerefResolution::Circular => {
                // GNU bind_variable -> find_variable_nameref_context: the
                // within-context chain walk loops until NAMEREF_MAX, so the
                // WRITE diagnostic is "maximum nameref depth" — distinct
                // from the read path's "circular name reference"
                // (variables.c:3274, find_nameref_at_context maxloop). The
                // write then lands on bind_global_variable: the global
                // namesake of the loop-closing name, leaving the local
                // nameref cell intact (nameref15.sub: `r2+=X` with local
                // `r2 -> r2` writes global r2).
                if self.nameref_circular_fallback_name(base_name).is_some() {
                    let line = format!(
                        "{}warning: {}: maximum nameref depth (8) exceeded\n",
                        self.assignment_error_prefix(),
                        base_name
                    );
                    self.emit_assignment_diag_for(diag.as_deref_mut(), line);
                    self.assign_circular_fallback(base_name, value.clone(), append);
                    return true;
                }
                // At global scope find_variable_nameref's circular branch
                // has no context fallback (variables.c:2039), so the read
                // warning fires and the assignment fails.
                let line = format!(
                    "{}warning: {}: circular name reference\n",
                    self.assignment_error_prefix(),
                    base_name
                );
                self.emit_assignment_diag_for(diag.as_deref_mut(), line);
                return false;
            }
            NamerefResolution::MaxDepth => {
                // GNU variables.c:2220 find_variable_nameref_for_assignment:
                // depth overflow returns INVALID_NAMEREF_VALUE after the
                // internal_warning, so the assignment fails with status 1.
                let line = format!(
                    "{}warning: {}: maximum nameref depth (8) exceeded\n",
                    self.assignment_error_prefix(),
                    base_name
                );
                self.emit_assignment_diag_for(diag.as_deref_mut(), line);
                return false;
            }
            // Unresolved cell: resolve to the nameref itself; the
            // empty-cell binding block below assigns the new target. Like
            // NotNameref, any subscript here came from the operand.
            NamerefResolution::Unresolved | NamerefResolution::NotNameref => {
                (base_name.to_string(), true)
            }
        };
        // GNU arrayfunc.c:454 find_or_make_array_variable ->
        // variables.c:2182 find_variable_nameref_for_create requires a bare
        // identifier (valid_identifier, not valid_nameref_value(...,1)):
        // a compound `ref=(...)`/`ref+=(...)` whose nameref cell is an array
        // reference like `XXX[0]` fails sh_invalidid, while scalar `ref=v`
        // forwards to the element (assign_array_element, variables.c:3267).
        if value.starts_with(COMPOUND_ASSIGNMENT_MARKER)
            && parse_array_subscript(&target_name).is_some()
        {
            let line = format!(
                "{}`{target_name}': not a valid identifier
",
                self.assignment_diagnostic_prefix()
            );
            self.emit_assignment_diag_for(diag.as_deref_mut(), line);
            self.exit_code = 1;
            return false;
        }
        // GNU variables.c bind_variable_internal: when a nameref has an
        // empty cell (valueless, created by `declare -n name` without a
        // value), an assignment with a valid shell name or array subscript
        // sets the nameref target; an invalid value is rejected with
        // sh_invalidid.  A nameref whose cell is already invalid (not
        // empty, not a valid name) is left unchanged on any assignment
        // (nameref12.sub: r=^ against an invalid cell).
        if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, base_name) {
            let cell = self
                .shell_state
                .env_vars
                .get(base_name)
                .cloned()
                .unwrap_or_default();
            let cell_valid = is_shell_name(&cell) || parse_array_subscript(&cell).is_some();
            if !append && !cell_valid {
                // Distinguish valueless (empty) from already-invalid cells.
                let value_valid = is_shell_name(value.as_str())
                    || parse_array_subscript(value.as_str()).is_some();
                if cell.is_empty() && value_valid {
                    // Valueless nameref: set the target to the new value.
                    self.shell_state
                        .env_vars
                        .insert(base_name.to_string(), value.clone());
                    // rubash#616 (1a): a scalar bind over a name that still
                    // carries a structured cell drops it — the mirror is
                    // authoritative for this shape.
                    sync_typed_indexed_storage(&mut self.shell_state.variables, base_name, &value);
                    if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base_name) {
                        sync_typed_assoc_storage(
                            &mut self.shell_state.variables,
                            base_name,
                            &value,
                        );
                    } else {
                        drop_typed_assoc_array(&mut self.shell_state.variables, base_name);
                    }
                    // Sync-or-drop just ran over the landed mirror value
                    // (rubash#1510).
                    self.note_typed_cell_synced(base_name);
                    self.exit_code = 0;
                    return true;
                }
                let offender = if cell.is_empty() {
                    value.as_str()
                } else {
                    cell.as_str()
                };
                let line = format!(
                    "{}`{offender}': not a valid identifier\n",
                    self.assignment_diagnostic_prefix()
                );
                self.emit_assignment_diag_for(diag.as_deref_mut(), line);
                self.exit_code = 1;
                return false;
            }
        }
        // GNU variables.c:3241 bind_variable: a SCALAR operand whose name
        // is a nameref in a live function context resolves through
        // find_variable_nameref_context, whose array-reference cell then
        // goes straight to assign_array_element (no attribute strip --
        // unlike the global bind_variable_internal path).
        let operand_is_funcenv_nameref =
            is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, base_name)
                && self
                    .shell_state
                    .local_var_scopes
                    .iter()
                    .any(|scope| scope.contains_key(base_name));
        let base_name = target_name.as_str();
        // GNU arrayfunc.c/variables.c: a nameref whose cell is an array
        // element (declare -in b="a[0]"; b+=1) binds through to that element
        // of the referenced array instead of creating a variable literally
        // named a[0] (nameref23.sub).
        // element (declare -in b="a[0]"; b+=1) binds through to that element
        // of the referenced array instead of creating a variable literally
        // named a[0] (nameref23.sub).
        if let Some((elem_base, subscript)) = base_name.split_once('[') {
            if let Some(subscript) = subscript.strip_suffix(']') {
                // GNU builtins/common.c:949 builtin_bind_variable: any valid
                // array reference (name[subscript]) goes through
                // assign_array_element -> find_or_make_array_variable,
                // which creates the array on demand. This applies to `read
                // x[1]` (read.def:1151 bind_read_variable) and direct
                // `x[1]=value` assignments alike, even when the variable is
                // not previously declared as an array (array.tests:80).
                if is_marked_var(&self.shell_state.env_vars, ARRAY_VARS, elem_base)
                    || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, elem_base)
                {
                    if is_marked_var(
                        &self.shell_state.env_vars,
                        "__RUBASH_READONLY_VARS",
                        elem_base,
                    ) {
                        let line =
                            format!("{}{}: readonly variable\n", self.error_prefix(), elem_base);
                        self.emit_assignment_diag_for(diag.as_deref_mut(), line);
                        self.exit_code = 1;
                        return false;
                    }
                    let integer =
                        is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base_name)
                            || is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, elem_base);
                    return self.apply_nameref_array_element_assignment(
                        elem_base,
                        subscript,
                        &value,
                        append,
                        integer,
                        subscript_from_operand,
                        operand_is_funcenv_nameref,
                    );
                }
                // GNU arrayfunc.c:334-360 assign_array_element: the element
                // reference must be name[subscript] with a non-empty,
                // non-@/* subscript and a valid base -- otherwise
                // err_badarraysub (`var[@]': bad array subscript for a
                // nameref cell like `var[@]`, nameref15.sub:78) or
                // sh_invalidid on the cell text (`a-b[0]').
                if !is_shell_name(elem_base) {
                    let line = format!(
                        "{}`{}': not a valid identifier
",
                        self.assignment_diagnostic_prefix(),
                        base_name
                    );
                    self.emit_assignment_diag_for(diag.as_deref_mut(), line);
                    self.exit_code = 1;
                    return false;
                }
                if subscript.is_empty() || subscript == "@" || subscript == "*" {
                    // GNU arrayfunc err_badarraysub (report_error family):
                    // honors gnu_errfmt (rubash#1038).
                    let line = format!(
                        "{}{}: bad array subscript
",
                        self.assignment_error_prefix(),
                        base_name
                    );
                    self.emit_assignment_diag_for(diag.as_deref_mut(), line);
                    self.exit_code = 1;
                    return false;
                }
                {
                    if is_marked_var(
                        &self.shell_state.env_vars,
                        "__RUBASH_READONLY_VARS",
                        elem_base,
                    ) {
                        // GNU error.c:453 err_readonly -> report_error: the
                        // bind-layer diagnostic is `name: readonly variable`
                        // with no builtin-name segment (read.def:1155
                        // bind_read_variable -> variables.c bind_variable).
                        let line =
                            format!("{}{}: readonly variable\n", self.error_prefix(), elem_base);
                        self.emit_assignment_diag_for(diag.as_deref_mut(), line);
                        self.exit_code = 1;
                        return false;
                    }
                    let integer =
                        is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base_name)
                            || is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, elem_base);
                    return self.apply_nameref_array_element_assignment(
                        elem_base,
                        subscript,
                        &value,
                        append,
                        integer,
                        subscript_from_operand,
                        operand_is_funcenv_nameref,
                    );
                }
            }
        }
        if is_marked_var(
            &self.shell_state.env_vars,
            "__RUBASH_READONLY_VARS",
            base_name,
        ) {
            let line = format!("{}{}: readonly variable\n", self.error_prefix(), base_name);
            self.emit_assignment_diag_for(diag.as_deref_mut(), line);
            self.exit_code = 1;
            return false;
        }
        if base_name == "OPTIND" && !append {
            self.shell_state.env_vars.remove("__RUBASH_GETOPTS_OFFSET");
        }
        // GNU variables.c:6205-6217 sv_ignoreeof (the IGNOREEOF/ignoreeof
        // special-variable hook): assigning the variable turns the
        // ignoreeof option on — the option is "the variable is set", so
        // even `IGNOREEOF=` enables it.
        if matches!(base_name, "IGNOREEOF" | "ignoreeof") && !append {
            crate::builtins::set::sync_shell_option_flag(
                &mut self.shell_state.env_vars,
                "ignoreeof",
                true,
            );
        }
        // GNU variables.c:3839 unbind_variable: `unset` removes a dynamic
        // variable's cell entirely, so a later assignment binds an
        // ORDINARY variable (static value, `declare -- SECONDS="7"`)
        // instead of re-arming the dynamic getter (rubash#1050). When
        // the name carries the unbound mark, every dynamic assignment
        // arm below must stand down and let the plain bind happen.
        let dynamic_unbound =
            is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, base_name);
        // rubash#2720: every dynamic arm below lives on the global
        // dynamic cell; when the bind targets a plain cell instead (a
        // visible local/tempenv shadow, or a tempenv bind in flight)
        // the arms stand down and the generic store owns the bind.
        let dynamic_plain = self.dynamic_bind_targets_plain_cell(base_name);
        if base_name == "SECONDS" && !append && !dynamic_unbound && !dynamic_plain {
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
            set_session_env(base_name, assigned.to_string());
            // The assignment stores the literal into the dynamic
            // cell (variables.c bind_variable): a listing before the
            // next read renders it — WITHOUT the integer attribute,
            // which only a getter fire earns (rubash#2973).
            self.shell_state
                .dynamic_cells
                .borrow_mut()
                .values
                .insert(base_name.to_string(), value.to_string());
            return true;
        }
        if base_name == "RANDOM" && !append && !dynamic_plain {
            // GNU variables.c:1393-1424 assign_random -> get_random_number
            // seeding: after `unset RANDOM` the cell is unbound
            // (variables.c:3839 unbind_variable) and the name is a plain
            // variable — `unset RANDOM; RANDOM=42` stores 42 verbatim and
            // reads it back (rubash#1082).
            if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "RANDOM") {
                self.shell_state
                    .env_vars
                    .insert(base_name.to_string(), value.to_string());
                set_session_env(base_name, value);
                return true;
            }
            // GNU assign_random evaluates the value with evalexp
            // (variables.c assign_random -> legal_number/evalexp path):
            // a plain integer seeds directly; any other expression
            // (`abc` -> 0 via the unset variable, `010` -> octal 8,
            // `0x10` -> 16) seeds with its arithmetic value; an evalexp
            // failure (`42x`, `3.5`) prints the evalexp diagnostic and
            // leaves the generator unseeded (rubash#1082).
            if let Some(seed) = Self::canonical_decimal_seed(&value) {
                self.shell_state.random_state.rseed.set(seed as u32);
                self.shell_state.random_state.last_value.set(0);
            } else if let Some(seed) = crate::executor::arithmetic::eval_conditional_arith_value(
                &value,
                &self.shell_state.env_vars,
            ) {
                self.shell_state.random_state.rseed.set(seed as u32);
                self.shell_state.random_state.last_value.set(0);
            } else if let Some(record) = crate::executor::arithmetic::take_arith_eval_error() {
                let line = format!("{}{}\n", self.diagnostic_prefix(), record.render());
                self.emit_assignment_diag_for(diag.as_deref_mut(), line);
            } else {
                // No value and no error (empty string): seed 0.
                self.shell_state.random_state.rseed.set(0);
                self.shell_state.random_state.last_value.set(0);
            }
            // assign_random leaves the assigned literal in the cell
            // until the next read draws (rubash#2973).
            self.shell_state
                .dynamic_cells
                .borrow_mut()
                .values
                .insert(base_name.to_string(), value.clone());
            set_session_env(base_name, value);
            return true;
        }
        if base_name == "SRANDOM" && !append && !dynamic_unbound && !dynamic_plain {
            return true;
        }
        if base_name == "BASHPID" && !append && !dynamic_unbound && !dynamic_plain {
            return true;
        }
        if base_name == "BASH_SUBSHELL" && !append && !dynamic_unbound && !dynamic_plain {
            return true;
        }
        if base_name == "FUNCNAME" && !append && !dynamic_unbound && !dynamic_plain {
            return true;
        }
        if base_name == "LINENO" && !append && !dynamic_unbound && !dynamic_plain {
            return true;
        }
        if base_name == "BASH_COMMAND" && !append && !dynamic_unbound && !dynamic_plain {
            return true;
        }
        if base_name == "DIRSTACK"
            && !dynamic_unbound
            && !dynamic_plain
            && !self.dirstack_shadowed()
        {
            // GNU variables.c:1612 assign_dirstack: every whole-
            // variable bind of DIRSTACK — scalar, compound, append —
            // routes through the dirstack setter, never through array
            // storage (rubash#2408). A plain local or tempenv shadow
            // owns the name instead: the bind lands on the shadowing
            // binding like any ordinary variable (rubash#2424).
            return self.apply_dirstack_assignment(&value, append, false);
        }
        // GNU bind_variable_internal (variables.c:3130/3152): a plain
        // bind to an att_noassign variable is a silent no-op — the
        // entry is returned unchanged and no diagnostic prints (only
        // readonly prints err_readonly). The carriers (FUNCNAME,
        // GROUPS, BASH_ARGC, BASH_ARGV, BASH_SOURCE, BASH_LINENO) keep
        // the swallow: their storage is the frame stack / dynamic
        // getters. PIPESTATUS is not a carrier (variables.c:6299-6301
        // make_new_array_variable carries no att_noassign), so it
        // takes the generic store below and the caller's
        // note_pipestatus_assignment derives the shape from the
        // stored form (rubash#1364, rubash#2369).
        // rubash#3211: the dynamic associative pair routes whole-variable
        // binds through the owner-table door, mirroring the DIRSTACK arm
        // above — GNU's assign_aliasvar / assign_hashcmd hooks fire for
        // every bind form (compound list, scalar, append; variables.c:1785
        // / 1715). Without the door the generic machinery wrote the mirror
        // + typed cell only and the command-boundary reconciliation
        // rebuilt both from the untouched owner table, discarding the
        // assignment. Unset names and plain-cell shadows (local/tempenv)
        // stand the door down exactly as for DIRSTACK.
        if matches!(base_name, "BASH_ALIASES" | "BASH_CMDS") && !dynamic_unbound && !dynamic_plain {
            return self.apply_dynamic_assoc_assignment(base_name, &value, append);
        }
        if is_live_noassign_bash_array(&self.shell_state.env_vars, base_name) && !append {
            return true;
        }
        let compound_assignment = value.starts_with(COMPOUND_ASSIGNMENT_MARKER);
        let value = value
            .strip_prefix(COMPOUND_ASSIGNMENT_MARKER)
            .unwrap_or(&value)
            .to_string();
        // GNU assign_array_var_from_string (arrayfunc.c:910-924): each
        // `[sub]=` element inside the stored compound text resolves under
        // the ExpandedOnce rules — the element words already went through
        // expand_words_no_vars during word expansion, and ASS_NOEXPAND (set
        // when array_expand_once) makes array_expand_index consume the
        // result verbatim; assoc keys take their expand_subscript_string
        // pass at arrayfunc.c:817 on the already-expanded word text.
        let value = if compound_assignment && value.starts_with('(') && value.ends_with(')') {
            match self.rewrite_compound_element_subscripts(
                base_name,
                &value,
                is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base_name),
                true,
            ) {
                Ok(rewritten) => rewritten,
                Err(partial) => {
                    // GNU assign_compound_array_list breaks on the failing
                    // element but keeps every element processed before it
                    // and materializes the array — store the partial list
                    // rather than abandoning the assignment. GNU
                    // arrayfunc.c assign_array_var_from_string converts the
                    // target to an array BEFORE the element loop runs, so a
                    // failed element on a new target still leaves it bound
                    // as `()` (array32.sub `b=( [$bad]=hi )`), while an
                    // existing or declared-but-unset target keeps its prior
                    // state.
                    if !self.shell_state.env_vars.contains_key(base_name)
                        && !is_marked_var(
                            &self.shell_state.env_vars,
                            DECLARED_UNSET_VARS,
                            base_name,
                        )
                    {
                        self.shell_state.env_vars.insert(
                            base_name.to_string(),
                            format_indexed_array_storage(BTreeMap::new()),
                        );
                        // rubash#616 (1a): the partial failure still
                        // materializes an empty array — keep the structured
                        // cell in lockstep with the `()` render.
                        sync_typed_indexed_array(
                            &mut self.shell_state.variables,
                            base_name,
                            &BTreeMap::new(),
                        );
                        mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, base_name);
                    }
                    let current = self
                        .shell_state
                        .env_vars
                        .get(base_name)
                        .cloned()
                        .unwrap_or_default();
                    let integer =
                        is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base_name);
                    let stored = if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base_name)
                    {
                        append_assoc_value(
                            &current,
                            &partial,
                            integer,
                            &self.shell_state.env_vars,
                            base_name,
                        )
                    } else {
                        match append_array_value(
                            &current,
                            None,
                            &partial,
                            base_name,
                            integer,
                            self.shell_state.env_vars.get("IFS").map(String::as_str),
                            &self.shell_state.env_vars,
                            &self.shell_state.cwd,
                        ) {
                            Ok(outcome) => render_indexed_outcome(&current, outcome),
                            Err(_) => current,
                        }
                    };
                    self.shell_state
                        .env_vars
                        .insert(base_name.to_string(), stored.clone());
                    // rubash#616 (1a): mirror written — refresh/drop the
                    // structured cell (indexed render syncs, other shapes
                    // invalidate).
                    sync_typed_indexed_storage(&mut self.shell_state.variables, base_name, &stored);

                    self.exit_code = 1;
                    return false;
                }
            }
        } else {
            value
        };
        // rubash#616 (plan Phase 1c): set when the append branch applied the
        // compound write straight to the canonical mirror + structured cell,
        // so the shared tail below must not re-render and re-sync it.
        let mut mirror_written_in_place = false;
        // rubash#631: the first element header whose negative subscript
        // resolved before the array start (GNU arrayfunc.c:804-809). The
        // partial element writes still land (see the tail), then the
        // assignment fails like the plain `a[-2]=q` path does.
        let mut bad_subscript: Option<String> = None;
        // rubash#1618: set when the value chain produced an array storage
        // render whose element values were already case-converted by the
        // producing walker (append_array_value / append_assoc_value). The
        // shared case pass below converts a SCALAR value text; running it
        // over a storage render instead would case-fold assoc keys (the
        // appended value was then unreachable under its written key), so
        // those renders skip it.
        let mut element_values_converted = false;
        let value = if append {
            // Borrowed, not cloned: the old code cloned the whole mirror
            // here on EVERY append, but the clone is read only by the
            // render fallback below — the in-place append path (the
            // fill-loop shape, where the mirror grows to Θ(n) bytes)
            // never reads it, so the clone was a Θ(mirror) memcpy per
            // append for nothing. The arms below consume the borrow
            // through &str parameters only; the fallback re-fetches.
            let current = self
                .shell_state
                .env_vars
                .get(base_name)
                .map(String::as_str)
                .unwrap_or_default();
            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base_name) {
                if value.starts_with('(') && value.ends_with(')') {
                    element_values_converted = true;
                    append_assoc_value(
                        current,
                        &value,
                        is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base_name),
                        &self.shell_state.env_vars,
                        base_name,
                    )
                } else {
                    element_values_converted = true;
                    append_assoc_scalar_append_value(
                        current,
                        &value,
                        is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base_name),
                        &self.shell_state.env_vars,
                        base_name,
                    )
                }
            } else if is_array_storage(current)
                || is_marked_var(&self.shell_state.env_vars, ARRAY_VARS, base_name)
                || (value.starts_with('(') && value.ends_with(')'))
            {
                // GNU subst.c:3611-3620 do_assignment_internal: a compound
                // `name+=(list)` word has assign_list set, so it ALWAYS goes
                // through do_compound_assignment (subst.c:3441) — never the
                // scalar bind at the bottom. For a target that is not yet an
                // array, find_or_make_array_variable (arrayfunc.c:454) makes
                // one: unset binds a fresh array (make_new_array_variable,
                // arrayfunc.c:478), an existing scalar converts with its
                // value as element 0 (convert_var_to_array, arrayfunc.c:498
                // — `s=abc; s+=("x y")` yields ([0]="abc" [1]="x y")), and
                // an integer scalar converts too, keeping the attribute and
                // evaluating each element (`declare -i i; i+=(1+2)` yields
                // declare -ai i=([0]="3"); assign_compound_array_list starts
                // at last_ind = array_max_index+1 = 0 for the fresh array,
                // arrayfunc.c:743). array_values("") is empty, so an unset
                // current seeds no phantom element 0. The store tail below
                // marks ARRAY_VARS from the STORAGE_WORD_PREFIX render
                // append_array_value returns, exactly like the non-append
                // compound branch (rubash#214: v+=("word") on an unset
                // variable used to fall through to append_scalar_value and
                // store the serialized `("word")` literal as a scalar).
                match append_array_value(
                    current,
                    self.shell_state.variables.indexed_array_cell(base_name),
                    &value,
                    base_name,
                    is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base_name),
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                ) {
                    Ok(outcome) => {
                        element_values_converted = true;
                        // rubash#631: the scan stopped on an out-of-range
                        // negative subscript; the renders below still carry
                        // every element written before it.
                        bad_subscript = outcome.bad_subscript.clone();
                        // rubash#616 (plan Phase 1c): an append-only compound
                        // write onto a canonical mirror with a structured cell
                        // is applied in place — the decode is seeded from the
                        // cell, so no O(n) element map is built, no render is
                        // produced and the mirror is never re-parsed. Every
                        // other shape (a subscript that overwrites, an integer
                        // array, no cell, a non-canonical mirror) renders
                        // exactly as before.
                        if outcome.appended_only
                            && self.apply_compound_append_in_place(base_name, &outcome)
                        {
                            // No ARRAY_VARS mark here: the render path this
                            // replaces does not set one either, and array-ness
                            // is recognised by `is_array_storage` on the mirror
                            // (see the arm condition above). The in-place write
                            // must leave the same observable state as the
                            // render + tail it short-circuits.
                            mirror_written_in_place = true;
                            String::new()
                        } else {
                            // Render fallback: re-fetch the mirror text
                            // (the pre-append borrow ended before the
                            // in-place attempt). When the attempt was
                            // refused nothing was written, so this is the
                            // pre-append text exactly as before; when
                            // the mirror was extended but the cell
                            // refused, this is the extended text, whose
                            // parse folds to the same entries as the
                            // pre-append text plus the outcome (the
                            // segment writer appends exactly the
                            // outcome's segments), so the render — and
                            // the cell re-sync in the tail — lands on
                            // the same state either way.
                            let current = self
                                .shell_state
                                .env_vars
                                .get(base_name)
                                .cloned()
                                .unwrap_or_default();
                            render_indexed_outcome(&current, outcome)
                        }
                    }
                    Err(pattern) => {
                        return self.fail_compound_array_assignment(base_name, &pattern);
                    }
                }
            } else if is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base_name) {
                // GNU variables.c:2922-2935: `x+=v` on an integer variable
                // evaluates the current value first — its evalerror is just
                // as fatal as the rhs one, and neither bind happens.
                // (Materialize the small scalar text: the checked eval
                // takes &mut self, so the borrowed mirror cannot be held
                // across it. This arm is scalar-only by construction.)
                // The sum itself is intmax_t (variables.c:2936-2946
                // `rval += lval; retval = itos (rval)`), so it wraps at
                // INT64_MAX instead of storing the out-of-range i128
                // decimal (rubash#3782).
                let current = current.to_string();
                let Some(current) = self.eval_integer_assignment_checked(&current) else {
                    return false;
                };
                let Some(value) = self.eval_integer_assignment_checked(&value) else {
                    return false;
                };
                crate::executor::arithmetic::intmax_append_sum(current, value).to_string()
            } else {
                append_scalar_value(current, &value)
            }
        } else if compound_assignment
            && value.starts_with('(')
            && value.ends_with(')')
            && is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base_name)
        {
            let bare_elements = assoc_bare_elements(&value);
            let empty_keys = assoc_empty_key_words(&value);
            // GNU assign_compound_array_list (arrayfunc.c:838-843): a bare
            // element in an assoc compound assignment reports an error and
            // breaks the loop, but elements already processed ARE stored.
            // Store the valid elements first, then report the error.
            let stored = append_assoc_value(
                "()",
                &value,
                is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base_name),
                &self.shell_state.env_vars,
                base_name,
            );
            // Partial store before the error report — keep the structured
            // cell in lockstep from the same render.
            sync_typed_assoc_storage(&mut self.shell_state.variables, base_name, &stored);
            self.shell_state
                .env_vars
                .insert(base_name.to_string(), stored.clone());
            for bare in &bare_elements {
                let line = format!(
                    "{}{}: {}: must use subscript when assigning associative array
",
                    self.assignment_diagnostic_prefix(),
                    base_name,
                    bare
                );
                self.emit_assignment_diag_for(diag.as_deref_mut(), line);
            }
            // GNU assign_assoc_from_kvlist (arrayfunc.c:644-650): a kvpair
            // word whose expanded key is empty reports `<word>: bad array
            // subscript` but does NOT set any_failed — the pair is skipped
            // and the assignment still succeeds.
            for word in &empty_keys {
                // GNU arrayfunc.c:644-650 err_badarraysub (report_error
                // family): honors gnu_errfmt (rubash#1038).
                let line = format!(
                    "{}{}: bad array subscript
",
                    self.assignment_error_prefix(),
                    word
                );
                self.emit_assignment_diag_for(diag.as_deref_mut(), line);
            }
            if !bare_elements.is_empty() {
                self.exit_code = 1;
            }
            element_values_converted = true;
            stored
        } else if compound_assignment
            && value.starts_with('(')
            && value.ends_with(')')
            && !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base_name)
        {
            // GNU arrayfunc.c:454-500 find_or_make_array_variable: a compound
            // `name=(...)` assignment on a non-array variable CONVERTS it to
            // an indexed array (convert_var_to_array, arrayfunc.c:498)
            // unconditionally — there is no "single arithmetic expression
            // stays scalar" carve-out in 5.2 or 5.3 (rubash#246: both
            // /usr/local/bin/bash 5.3.0 and /usr/bin/bash 5.2.21 print
            // `declare -ai t=([0]="6")` for `declare -i t; t=(2*3)`), and
            // the integer attribute still evaluates each element
            // (arrayfunc.c:526-552 assign_array_var_from_word_list ->
            // bind_array_var_internal -> make_variable_value, so
            // `x=([0]=7+11)` gives x[0]=18).
            match append_array_value(
                "()",
                None,
                &value,
                base_name,
                is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base_name),
                self.shell_state.env_vars.get("IFS").map(String::as_str),
                &self.shell_state.env_vars,
                &self.shell_state.cwd,
            ) {
                Ok(outcome) => {
                    element_values_converted = true;
                    bad_subscript = outcome.bad_subscript.clone();
                    render_indexed_outcome("()", outcome)
                }
                Err(pattern) => {
                    return self.fail_compound_array_assignment(base_name, &pattern);
                }
            }
        } else if is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, base_name) {
            // GNU variables.c:2937-2946 make_variable_value: evalexp failure
            // reports through evalerror and jump_to_top_level(DISCARD)s — the
            // variable keeps its previous value, it is not stored as empty.
            match self.eval_integer_assignment_checked(&value) {
                Some(result) => result.to_string(),
                None => return false,
            }
        } else {
            value
        };
        let value = if element_values_converted {
            value
        } else {
            self.apply_case_assignment_attributes(base_name, value)
        };
        let protocol_scalar = self.pending_scalar_assignment;
        self.pending_scalar_assignment = false;
        if value.starts_with(STORAGE_WORD_PREFIX)
            && !protocol_scalar
            && !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base_name)
        {
            mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, base_name);
        }
        unmark_env_name(
            &mut self.shell_state.env_vars,
            DECLARED_UNSET_VARS,
            base_name,
        );
        // GNU variables.c:6291 set_pipestatus_array gates the status
        // writer on the CELL's array_p, and PIPESTATUS has no standing
        // cell: a scalar bind creates a scalar cell unless the current
        // cell already holds an array object (LiveArray) or was
        // declared one (`declare -a`, ValuelessArray — bind_variable
        // then writes element 0 and the writer takes the cell over).
        // The static ARRAY_VARS mark init sets names the nominal type
        // for the expansion views; on its own it must not turn
        // `PIPESTATUS=99` into an element-0 write (rubash#1364).
        let pipestatus_cell_is_array = base_name == "PIPESTATUS"
            && matches!(
                self.shell_state.pipestatus_shape,
                crate::shell::state::PipestatusShape::LiveArray
                    | crate::shell::state::PipestatusShape::ValuelessArray
            );
        let is_array = compound_assignment
            || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base_name)
            || (is_marked_var(&self.shell_state.env_vars, ARRAY_VARS, base_name)
                && (base_name != "PIPESTATUS" || pipestatus_cell_is_array));
        // GNU variables.c:3128-3142 bind_variable_internal: when the
        // variable is already an array, a scalar assignment sets array[0]
        // without clearing other elements (array.tests:171-174:
        // x[4]=bbb; x=abde keeps x[4]=bbb). Only compound `x=(...)` or
        // append `x+=...` should replace/extend the whole array.
        if !compound_assignment
            && !append
            && is_array
            && !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base_name)
            && !value.starts_with(STORAGE_WORD_PREFIX)
        {
            let current = self
                .shell_state
                .env_vars
                .get(base_name)
                .cloned()
                .unwrap_or_default();
            let mut entries = indexed_array_entries(&current);
            entries.insert(0, value.clone());
            // rubash#616 (1a): the scalar-over-array bind rewrites element 0
            // (GNU variables.c:3128-3142 bind_variable_internal keeps the
            // array) — refresh the structured cell from the same entries the
            // render uses.
            sync_typed_indexed_array(&mut self.shell_state.variables, base_name, &entries);
            let storage = format_indexed_array_storage(entries);
            self.shell_state
                .env_vars
                .insert(base_name.to_string(), storage);
            // Cell refreshed from the same entries the render used
            // (rubash#1510).
            self.note_typed_cell_synced(base_name);
            mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, base_name);
            // GNU variables.c:3211-3212 (the tail of the same
            // bind_variable_internal array arm): a scalar bind over an
            // existing array is still a scalar bind for marking
            // purposes, so mark_modified_vars sets att_exported — the
            // assoc arm below does exactly this. The value itself never
            // crosses the env boundary (an exported array contributes
            // no string to a child's environment), so projecting the
            // storage render into the process env was never the right
            // shape here (rubash#2963).
            if self.shell_state.env_vars.shell_option_enabled("allexport") {
                self.mark_exported(base_name);
            }
            self.exit_code = 0;
            // rubash#3097: this arm is a completed bind too — GNU's
            // bind lands in element 0 (variables.c:3128-3142) and the
            // driver hack reads it back (subst.c:8169; for the for-loop
            // caller, execute_cmd.c:3093/3097-3100). The arm returns
            // before the generic tail, so the funnel note lives here:
            // one bind, one note, at the store (the #3060 discipline —
            // the for caller must not note a second time).
            self.note_locale_assignment(base_name);
            return true;
        }
        if !is_array {
            if let Some(variable) = self.shell_state.variables.get_mut(base_name) {
                if let crate::shell::ShellValue::Scalar(current) = &mut variable.value {
                    current.clone_from(&value);
                }
            } else {
                let _ = self
                    .shell_state
                    .variables
                    .set_scalar(base_name, value.clone());
            }
            // rubash#616 (1a): a scalar bind is mirror-authoritative — a
            // lingering structured cell (marker/typed divergence) must not
            // shadow it.
            drop_typed_indexed_array(&mut self.shell_state.variables, base_name);
            drop_typed_assoc_array(&mut self.shell_state.variables, base_name);
        }
        // GNU variables.c:3139-3140: for an assoc array, a scalar assignment
        // stores the value at key "0" via assign_func. Without this, a value
        // like `([a]=1)` is stored raw and later misinterpreted as assoc
        // storage format (assoc.tests:191 T='([a]=1)' -> ${T[@]} is `([a]=1)`,
        // not `1`). The bind MERGES into the existing entries like the
        // indexed-array arm above (bind_variable_internal keeps the other
        // elements): building a fresh `(["0"]=v)` storage here silently
        // dropped every pre-existing key (rubash#1347).
        if !compound_assignment
            && !append
            && is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base_name)
            && !value.starts_with(STORAGE_WORD_PREFIX)
        {
            let current = self
                .shell_state
                .env_vars
                .get(base_name)
                .cloned()
                .unwrap_or_default();
            let storage = append_assoc_scalar_value(&current, &value);
            // Assoc scalar bind stores at key "0" — keep the structured cell
            // in lockstep from the same render.
            sync_typed_assoc_storage(&mut self.shell_state.variables, base_name, &storage);
            self.shell_state
                .env_vars
                .insert(base_name.to_string(), storage);
            // Cell synced from the same render (rubash#1510).
            self.note_typed_cell_synced(base_name);
            if self.shell_state.env_vars.shell_option_enabled("allexport") {
                self.mark_exported(base_name);
            }
            self.exit_code = 0;
            // rubash#3097: the assoc twin of the scalar-over-array arm
            // above — the bind landed on the "0" key (variables.c:
            // 3139-3140) and the funnel reads that projection; note it
            // here, once, at the store.
            self.note_locale_assignment(base_name);
            return true;
        }
        // rubash#616 (1a): final mirror write — a compound `a=(...)` render
        // syncs the structured cell, any other shape invalidates it (the
        // !is_array scalar bind above already handled the plain case).
        // Phase 1c: the append branch may already have written the mirror and
        // cell in place, in which case that write is skipped and only the
        // process-env projection (exported / special names) still runs.
        if !mirror_written_in_place {
            sync_typed_indexed_storage(&mut self.shell_state.variables, base_name, &value);
            // Assoc leg of the same discipline: a compound `A=(...)` render
            // syncs the structured assoc cell, any other shape drops it so
            // `${A[k]}` falls back to the mirror projection.
            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base_name) {
                sync_typed_assoc_storage(&mut self.shell_state.variables, base_name, &value);
            } else {
                drop_typed_assoc_array(&mut self.shell_state.variables, base_name);
            }
            if let Some(current) = self.shell_state.env_vars.get_mut(base_name) {
                current.clone_from(&value);
            } else {
                self.shell_state
                    .env_vars
                    .insert(base_name.to_string(), value.clone());
            }
        }
        // The block above (or the in-place append it defers to) synced
        // the structured cell from the same render it wrote to the
        // mirror — or dropped the cell, in which case this no-ops:
        // register the pair as synced for the boundary verifier
        // (rubash#1510).
        self.note_typed_cell_synced(base_name);
        // GNU's mark_modified_vars (flags.c:47,167) is applied only by the
        // scalar bind primitives (variables.c:3211-3212 bind_variable tail).
        // A compound bind never passes through them — do_compound_assignment
        // (subst.c:3441) -> assign_array_from_string (arrayfunc.c:507) sets
        // no export bit — so a compound assignment under set -a must NOT be
        // marked (rubash#2945); scalar binds reaching this tail still are.
        if !compound_assignment && self.shell_state.env_vars.shell_option_enabled("allexport") {
            self.mark_exported(base_name);
        }
        // The in-place append already wrote the mirror, so the process-env
        // projection reads it back; every other path projects the render it
        // just produced.
        let projected = if mirror_written_in_place {
            self.shell_state
                .env_vars
                .get(base_name)
                .map(String::as_str)
                .unwrap_or_default()
        } else {
            value.as_str()
        };
        sync_shell_assignment_session_env(&self.shell_state.env_vars, base_name, projected);
        // rubash#1692: the store above is a bind — GNU's sv_locale
        // watcher fires on it (variables.c:6272).
        self.note_locale_assignment(base_name);
        if let Some(word) = bad_subscript {
            // GNU assign_compound_array_list (arrayfunc.c:804-809): when a
            // negative subscript still lands before the array start,
            // err_badarraysub (error.c:440) names the whole element word
            // (arrayfunc.c:63 bash_badsub_errmsg). It goes through
            // report_error, so — unlike `declare: x: readonly variable` —
            // the message carries no `command:` segment, which is why this
            // uses diagnostic_prefix() and not assignment_diagnostic_prefix().
            // `any_failed` is counted and the list stops — the elements written before it stay stored (the
            // writes just above), exactly as arrayfunc.c:768-772 inserts as it
            // scans. assign_array_var_from_string (arrayfunc.c:913-932) then
            // returns NULL, so the assignment fails with status 1.
            // `raise_evalerror_abort` is the same DISCARD jump the plain
            // `a[-2]=q` path makes: function frames unwind, a subshell ends
            // just itself, and a top-level list ends the noninteractive run.
            // GNU arrayfunc err_badarraysub (report_error family): honors
            // gnu_errfmt (rubash#1038).
            let line = format!("{}{}: bad array subscript\n", self.error_prefix(), word);
            self.emit_assignment_diag_for(diag, line);
            self.exit_code = 1;
            // Bad-subscript class for the eval boundary (rubash#637), armed
            // alongside the abort the top-level list needs.
            self.evalerror_subscript_pending.set(true);
            self.raise_evalerror_abort();
            return false;
        }
        true
    }

    /// #609 slice 2: marks-free plain scalar bind. GNU subst.c:3524
    /// do_assignment_internal -> variables.c:3225 bind_variable (->:3054)
    /// is one hash insert with the value moved once; rubash pays two
    /// stores plus ten attribute probes. One attr_of probe (variables.h
    /// att_* word) whitelists the shape; identical values skip both
    /// stores, otherwise both are written together so the #616/#618
    /// mirror-must-never-go-stale rule holds. None = fall through.
    ///
    /// F7 widening: admission is by attribute SHAPE plus a closed
    /// registry of names whose bind semantics live INSIDE
    /// apply_shell_assignment_inner itself.
    /// - Attributes: only att_exported may be set, plus ONE further
    ///   shape — att_integer alone (with or without att_exported) when
    ///   the RHS is a pure numeric literal, whose evalexp result the
    ///   lane computes in closed form (eval_integer_literal, after
    ///   expr.c strlong()); every non-literal integer RHS still falls
    ///   through to the real evalexp. Every other bit makes the
    ///   generic tail perform work this lane must not skip
    ///   (att_integer with an expression RHS -> variables.c:2937
    ///   make_variable_value evalexp; att_uppercase / att_lowercase /
    ///   capcase -> the case conversion in the same function;
    ///   att_nameref -> find_variable_nameref resolution; att_array /
    ///   att_assoc -> arrayfunc.c storage machinery; att_readonly ->
    ///   the readonly refusal; att_declared_unset -> the tail's
    ///   DECLARED_UNSET unmark). An exported-only variable's generic
    ///   tail is exactly this lane's dual store: children are served
    ///   from the spawn env built off the EXPORTED mark (#916), and
    ///   set_session_env is gated to the process-env name set, which
    ///   is excluded separately below.
    /// - The name registry below holds only names with an INNER bind
    ///   arm in apply_shell_assignment_inner: dynamic write-back
    ///   (SECONDS / RANDOM / SRANDOM), swallow dynamics and noassign
    ///   arrays (BASHPID, BASH_SUBSHELL, FUNCNAME, LINENO, BASH_COMMAND,
    ///   BASH_ARGC / BASH_ARGV, BASH_LINENO, BASH_SOURCE, PIPESTATUS),
    ///   and the sv_ignoreeof option sync (IGNOREEOF / ignoreeof,
    ///   variables.c:6205). GLOBIGNORE is the one funnel-side name in
    ///   the registry: its sv_globignore dotglob sync (variables.c:5778)
    ///   runs in apply_shell_assignment AFTER the inner call, so a bind
    ///   performed here would still see the hook on the inner path —
    ///   but this lane's other caller (command_prepare's
    ///   bare-assignment fast path) never runs the funnel, so the name
    ///   is refused here to keep every bind of it on a hook-running
    ///   path. OPTIND is deliberately NOT in it: GNU
    ///   creates OPTIND with att_integer (`declare -i OPTIND="1"`),
    ///   so it reaches this lane through the integer-literal shape
    ///   above, not as a plain name — its only inner act beyond the
    ///   integer evaluation is dropping the __RUBASH_GETOPTS_OFFSET
    ///   shadow, and the sv_optind hook (variables.c:5817) is carried
    ///   by apply_shell_assignment's funnel, which drops BOTH getopts
    ///   shadows after every bind attempt on every path — so the dual
    ///   store of the evaluated value here is the whole observable
    ///   effect of an OPTIND bind.
    ///   (The tempenv shadow gate keeps its own copy of the wider list
    ///   for a different decision — whether a tempvar may shadow at
    ///   all — and is not synced with this registry.)
    /// - allexport no longer excludes: the generic tail's only extra
    ///   act for this shape is applying att_exported after the store
    ///   (GNU bind_variable_internal does the same under
    ///   mark_modified_vars, variables.c:3170), which the lane performs
    ///   on its success exits below.
    pub(in crate::executor) fn bind_marks_free_scalar(
        &mut self,
        base: &str,
        value: &str,
    ) -> Option<bool> {
        // Attribute shape: no att_* bit other than att_exported — plus
        // one shape more: att_integer ALONE (with or without exported)
        // whose RHS is a pure numeric literal. A GNU integer bind runs
        // evalexp (variables.c:2937-2946); for a literal-only RHS that
        // evaluation is a closed-form digit accumulation, reproduced
        // exactly by eval_integer_literal below (checked i64: overflow
        // or any non-literal shape falls through to the generic evalexp
        // path, so expression shapes, name references and every
        // error/DISCARD shape keep the generic behaviour bit-for-bit).
        // This is also OPTIND's lane: GNU creates OPTIND with
        // att_integer (`declare -i OPTIND="1"`), so `OPTIND=1` is an
        // integer-literal bind, not a plain one.
        let mut non_export_attrs = self.shell_state.env_vars.attr_of(base);
        non_export_attrs.exported = false;
        let integer_literal = if non_export_attrs.integer {
            let mut only_integer = non_export_attrs;
            only_integer.integer = false;
            if only_integer == VarAttrs::default() {
                Self::eval_integer_literal(value)
            } else {
                None
            }
        } else {
            None
        };
        if base.contains('[')
            || value.starts_with(COMPOUND_ASSIGNMENT_MARKER)
            || value.starts_with(STORAGE_WORD_PREFIX)
            || matches!(
                base,
                "IGNOREEOF"
                    | "ignoreeof"
                    | "SECONDS"
                    | "RANDOM"
                    | "SRANDOM"
                    | "BASHPID"
                    | "BASH_SUBSHELL"
                    | "FUNCNAME"
                    | "LINENO"
                    | "BASH_COMMAND"
                    | "BASH_ARGC"
                    | "BASH_ARGV"
                    | "BASH_LINENO"
                    | "BASH_SOURCE"
                    | "PIPESTATUS"
                    | "GLOBIGNORE"
            )
            || shell_assignment_needs_session_env(base)
            || (non_export_attrs != VarAttrs::default() && integer_literal.is_none())
            || is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, base)
        {
            return None;
        }
        let allexport = self.shell_state.env_vars.shell_option_enabled("allexport");
        self.pending_scalar_assignment = false;
        // For an integer-literal bind the stored form is the evaluated
        // canonical decimal, exactly what the generic tail stores; the
        // skip/store logic below then runs on that value unchanged.
        let canonical_value;
        let value = match integer_literal {
            Some(evaluated) => {
                canonical_value = evaluated.to_string();
                canonical_value.as_str()
            }
            None => value,
        };
        // Single lookup per store: check readonly, update in place only when
        // the existing string differs (skipping allocations and writes on
        // identical rebinds without doing separate `get` probes first).
        match self.shell_state.variables.get_mut(base) {
            Some(v) => {
                // The in-place write below skips VariableStore::set, so
                // enforce its readonly refusal here (the word above should
                // already have excluded it).
                if v.readonly {
                    return None;
                }
                match &mut v.value {
                    crate::shell::ShellValue::Scalar(cur) => {
                        if cur != value {
                            cur.clear();
                            cur.push_str(value);
                        }
                    }
                    _ => return None,
                }
            }
            None => {
                if self
                    .shell_state
                    .variables
                    .set(base.to_string(), crate::shell::Variable::scalar(value))
                    .is_err()
                {
                    return None;
                }
            }
        }
        if let Some(cur) = self.shell_state.env_vars.get_mut(base) {
            if cur != value {
                cur.clear();
                cur.push_str(value);
            }
        } else {
            self.shell_state
                .env_vars
                .insert(base.to_string(), value.to_string());
        }
        if allexport {
            self.mark_exported(base);
        }
        Some(true)
    }

    /// Closed-form evalexp for a PURE numeric literal RHS — the only
    /// integer-bind shape the scalar lane evaluates itself. The grammar
    /// is GNU expr.c `strlong()`'s single-literal token: optional
    /// surrounding whitespace, one optional sign, then decimal /
    /// 0-octal / 0x-hex / base#digits with strlong's digit values
    /// (bases <= 36 read letters case-insensitively; above that
    /// a-z = 10..35, A-Z = 36..61, @ = 62, _ = 63) and its base range
    /// (2..=64, written in plain decimal). Accumulation is CHECKED
    /// i64: overflow, an invalid digit for the base, an out-of-range
    /// or leading-zero base, or ANY other shape (names, operators,
    /// internal whitespace, empty) returns None, and the generic
    /// evalexp path then reproduces the true result or error — so
    /// this can only ever skip work, never change an outcome.
    fn eval_integer_literal(value: &str) -> Option<i64> {
        fn digit_value(c: char, base: i64) -> Option<i64> {
            let v = match c {
                '0'..='9' => i64::from(c as u32 - '0' as u32),
                'a'..='z' => 10 + i64::from(c as u32 - 'a' as u32),
                'A'..='Z' => {
                    if base <= 36 {
                        10 + i64::from(c as u32 - 'A' as u32)
                    } else {
                        36 + i64::from(c as u32 - 'A' as u32)
                    }
                }
                '@' => 62,
                '_' => 63,
                _ => return None,
            };
            (v < base).then_some(v)
        }
        fn accumulate(digits: &str, base: i64) -> Option<i64> {
            let mut acc: i64 = 0;
            for c in digits.chars() {
                acc = acc.checked_mul(base)?.checked_add(digit_value(c, base)?)?;
            }
            Some(acc)
        }
        let text = value.trim_matches(|c: char| c.is_ascii_whitespace());
        let (negative, rest) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix('+').unwrap_or(text)),
        };
        if rest.is_empty() {
            return None;
        }
        let magnitude = if let Some((base_text, digits)) = rest.split_once('#') {
            if digits.is_empty()
                || base_text.is_empty()
                || !base_text.bytes().all(|b| b.is_ascii_digit())
                || (base_text.len() > 1 && base_text.starts_with('0'))
            {
                return None;
            }
            let base: i64 = base_text.parse().ok()?;
            if !(2..=64).contains(&base) {
                return None;
            }
            accumulate(digits, base)?
        } else if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
            if hex.is_empty() {
                return None;
            }
            accumulate(hex, 16)?
        } else if rest.len() > 1 && rest.starts_with('0') {
            accumulate(rest, 8)?
        } else {
            accumulate(rest, 10)?
        };
        if negative {
            magnitude.checked_neg()
        } else {
            Some(magnitude)
        }
    }

    /// rubash#616 (plan Phase 1c): apply an append-only compound write
    /// (`a+=(...)`) straight to the canonical mirror and the structured cell.
    /// The decode was seeded from that same cell (`indexed_array_cell`), so
    /// `outcome.appended` is exactly the tail GNU's assign_compound_array_list
    /// (arrayfunc.c:700) inserted past `array_max_index` (arrayfunc.c:743);
    /// the mirror therefore grows by those segments alone.
    ///
    /// Returns `false` — leaving the mirror and the cell untouched — when the
    /// cell is absent or readonly, or when the mirror is not the canonical
    /// `STORAGE_WORD_PREFIX(...)` render the in-place segment patch requires,
    /// so every other shape falls back to `render_indexed_outcome`. The mirror
    /// is extended BEFORE the cell: if the cell write is then refused, the
    /// caller's fallback re-renders and re-syncs from the mirror, landing on
    /// the correct value rather than a stale one.
    fn apply_compound_append_in_place(
        &mut self,
        name: &str,
        outcome: &super::arrays::IndexedAppendOutcome,
    ) -> bool {
        if outcome.appended.is_empty() {
            return false;
        }
        let Some((len, _)) = self.shell_state.variables.indexed_array_shape(name) else {
            return false;
        };
        if self
            .shell_state
            .variables
            .get(name)
            .is_some_and(|variable| variable.readonly)
        {
            return false;
        }
        if !append_indexed_mirror_segments(
            &mut self.shell_state.env_vars,
            name,
            outcome
                .appended
                .iter()
                .map(|(index, value)| (*index, value.as_str())),
        ) {
            return false;
        }
        for (offset, (index, value)) in outcome.appended.iter().enumerate() {
            let typed_index = i64::try_from(*index).unwrap_or(i64::MAX);
            if !self.shell_state.variables.extend_indexed_element(
                name,
                typed_index,
                value,
                len + offset + 1,
            ) {
                return false;
            }
        }
        true
    }
}

/// rubash#616 (plan Phase 1c): the render for an `append_array_value` outcome
/// that was NOT applied in place. A pure append carries no full element map
/// (see `IndexedAppendOutcome::entries`), so the map is rebuilt from the
/// mirror `current` and the appended tail is folded back in — byte-identical
/// to what the scan would have rendered itself.
fn render_indexed_outcome(current: &str, outcome: super::arrays::IndexedAppendOutcome) -> String {
    match outcome.entries {
        Some(entries) => format_indexed_array_storage(entries),
        None => {
            let mut entries = indexed_array_entries(current);
            entries.extend(outcome.appended);
            format_indexed_array_storage(entries)
        }
    }
}
