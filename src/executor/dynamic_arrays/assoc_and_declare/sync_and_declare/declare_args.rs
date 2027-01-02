use super::super::*;

impl Executor {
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
    /// GNU variables.c:2920-2944 make_variable_value: ONE evalexp per
    /// integer bind, yielding either the value or the evalerror text.
    /// The callers used to evaluate twice (a failure probe, then
    /// eval_integer_assignment_value for the value), doubling the cost
    /// of every `declare -i n=expr`.
    pub(in crate::executor) fn integer_assignment_eval(
        &mut self,
        value: &str,
    ) -> Result<i128, String> {
        if let Some(number) = self.eval_integer_bind(value).0 {
            return Ok(number);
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
        // (this helper is shared with non-aborting re-use).
        Err(message.unwrap_or_default())
    }

    pub(in crate::executor) fn evaluate_declare_integer_assignment_args(
        &mut self,
        args: &[String],
        written_hints: &mut crate::builtins::declare::WrittenOperandHints,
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
            // GNU variables.c:3339-3358 bind_variable_value validates the
            // result of make_variable_value. For an unset nameref we also
            // need the original RHS for declare.def:1033 sh_invalidid.
            let base = name.strip_suffix('+').unwrap_or(name);
            match self.nameref_resolution(base) {
                NamerefResolution::Unresolved
                    if is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, base)
                        && !is_marked_var(&self.shell_state.env_vars, READONLY_VARS, base) =>
                {
                    written_hints
                        .entry(base.to_owned())
                        .or_default()
                        .push_back(value.to_owned());
                    // declare.def:848-853 rejects invalid local targets
                    // before arithmetic. A newly created global instead
                    // goes through bind_variable_value even for `7*6`.
                    if self.shell_state.function_depth > 0
                        && !declare_args_force_global(args)
                        && !crate::builtins::declare::valid_nameref_value(value)
                    {
                        evaluated.push(arg.clone());
                        continue;
                    }
                }
                NamerefResolution::Unresolved | NamerefResolution::MaxDepth => {
                    evaluated.push(arg.clone());
                    continue;
                }
                _ => {}
            }
            match self.integer_assignment_eval(value) {
                Ok(number) => evaluated.push(format!("{name}={number}")),
                Err(message) => {
                    // GNU's word loop applied the attributes (and created the
                    // variable) before bind_variable_value's evalexp jumped:
                    // the failing name survives as a valueless declare operand
                    // (`declare -p nx` later prints `declare -i nx`).
                    evaluated.push(name.strip_suffix('+').unwrap_or(name).to_string());
                    failure = Some(message);
                }
            }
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
        &mut self,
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
            match self.integer_assignment_eval(value) {
                Ok(number) => evaluated.push(format!("{name}={number}")),
                Err(message) => {
                    // Same variables.c word-loop rule as the declare path: the
                    // attributes were applied before the evalexp jump, so the
                    // failing name survives as a valueless operand.
                    evaluated.push(name.strip_suffix('+').unwrap_or(name).to_string());
                    failure = Some(message);
                }
            }
        }
        (evaluated, failure)
    }
}
