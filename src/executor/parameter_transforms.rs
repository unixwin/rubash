use super::*;

mod attrs_and_values;

impl Executor {
    pub(in crate::executor) fn parameter_assignment_transform(&self, name: &str) -> String {
        if matches!(name, "@" | "*") {
            // GNU subst.c:8724 pos_params_assignment (the VT_POSPARAMS
            // case of parameter_brace_transform, subst.c:8930): the @A
            // transform of the positional parameters renders `set -- `
            // followed by the list_transform('Q') rendering of the list
            // — each parameter shell-quoted, the copies joined per the
            // positional_transform_separator rule. An empty list renders
            // empty, not a bare `set -- `.
            let params = self.shell_state.positional_window();
            if params.is_empty() {
                return String::new();
            }
            let rendered = params
                .iter()
                .map(|value| shell_reusable_quote(value))
                .collect::<Vec<_>>()
                .join(&self.positional_transform_separator(name));
            return format!("set -- {rendered}");
        }
        if let Some(array_name) = name
            .strip_suffix("[*]")
            .or_else(|| name.strip_suffix("[@]"))
        {
            // GNU get_var_and_type routes [@]/[*] through VT_ARRAYVAR only
            // when the variable actually is an array; a scalar variable falls
            // through to the string path, so ${VAR1[@]@A} renders the scalar
            // form (new-exp.tests new-exp15: `declare -rl VAR1`).
            let resolved = self.resolved_variable_name(array_name);
            if let Some(resolved_name) = resolved.as_deref() {
                // Cell type, not value text: a scalar `x='(a b c)'` must take
                // the string path (rubash#755).
                if self.parameter_is_array_variable(resolved_name) {
                    return self.array_assignment_transform(resolved_name);
                }
            }
            return self.scalar_assignment_transform(array_name);
        }

        if let Some((array_name, subscript)) = parse_array_subscript(name) {
            let Some(array_name) = self.resolved_variable_name(array_name) else {
                return String::new();
            };
            // GNU string_var_assignment (subst.c:8645) renders the CELL,
            // not the subscript: the flags are the variable's own
            // var_attribute_string set — an `a`/`A` letter appears only
            // when the cell really is an array — and the body is the
            // addressed element's value. A scalar cell addressed at [0]
            // renders its scalar form (rubash#1599: pure scalars rendered
            // `declare -a v='...'` here, an unset scalar rendered
            // `declare  v`, and an attributed array's element render
            // dropped the cell's other attributes). A missing element on
            // an attributed variable renders `declare -<flags> name`
            // with no `=` body; with no attributes the expansion is
            // empty.
            let assoc = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &array_name);
            let array_typed = assoc || self.parameter_is_array_variable(&array_name);
            let stored = self.shell_state.env_vars.get(&array_name);
            let element = if assoc {
                let key = self.assoc_subscript_key(subscript);
                stored.and_then(|value| assoc_value_at(value, &key))
            } else {
                // GNU evaluates the subscript like any array reference
                // (arrayfunc.c array_expand_index): `a[1+1]`, `a[i]` and
                // negative counts back from the last element all resolve
                // before the render.
                // GNU arrayfunc.c:1373-1377 array_expand_index clears
                // this_command_name around evalexp (rubash#3295).
                let subscript_index = {
                    let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
                    eval_conditional_arith_value(subscript, &self.shell_state.env_vars)
                };
                match (array_typed, subscript_index) {
                    (true, Some(raw)) if raw >= 0 => usize::try_from(raw)
                        .ok()
                        .and_then(|index| stored.and_then(|value| array_value_at(value, index))),
                    (true, Some(raw)) => stored.and_then(|value| {
                        resolve_indexed_array_subscript(value, raw)
                            .and_then(|index| array_value_at(value, index))
                    }),
                    (false, Some(0)) => stored.cloned(),
                    _ => None,
                }
            };
            let flags = self.variable_assignment_flags(&array_name, array_typed);
            return match element {
                Some(value) if flags.is_empty() => {
                    format!("{array_name}={}", shell_reusable_quote(&value))
                }
                Some(value) => format!(
                    "declare -{flags} {array_name}={}",
                    shell_reusable_quote(&value)
                ),
                None if flags.is_empty() => String::new(),
                None => format!("declare -{flags} {array_name}"),
            };
        }

        self.scalar_assignment_transform(name)
    }

    /// GNU string_var_assignment (subst.c:8645) for a scalar variable: the
    /// flags come from the variable cell in var_attribute_string order
    /// (builtins/setattr.def:415 — a/A, f, i, n, r, t, x, c, l, u; the i, r,
    /// t, x, c, l, u subset applies here — rubash#1599: t and c were
    /// dropped), the value part is sh_quote_reusable, and
    /// a declared-unset variable keeps its attributes but loses the `=value`
    /// body. A variable with no attributes at all renders `name=value`.
    fn scalar_assignment_transform(&self, raw_name: &str) -> String {
        let Some(name) = self.resolved_variable_name(raw_name) else {
            return String::new();
        };
        let name = name.as_str();
        if !is_shell_name(name) {
            return String::new();
        }

        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name) {
            // GNU string_var_assignment on an assoc cell emits the full
            // var_attribute_string flag set (subst.c:8712), not just -A.
            let flags = self.variable_assignment_flags(name, true);
            if let Some(value) = self
                .shell_state
                .env_vars
                .get(name)
                .and_then(|value| assoc_value_at(value, "0"))
            {
                return format!("declare -{flags} {name}={}", shell_reusable_quote(&value));
            }
            return format!("declare -{flags} {name}");
        }

        // Cell type, not value text: a scalar `x='(a b c)'` is the string
        // path, so `${x@A}` renders the scalar assignment (rubash#755).
        if self.parameter_is_array_variable(name) {
            let flags = self.variable_assignment_flags(name, true);
            return self
                .shell_state
                .env_vars
                .get(name)
                .and_then(|value| array_value_at(value, 0))
                .map(|value| format!("declare -{flags} {name}={}", shell_reusable_quote(&value)))
                .unwrap_or_else(|| format!("declare -{flags} {name}"));
        }

        self.scalar_assignment_render(
            name,
            self.shell_state.env_vars.get(name).map(String::as_str),
        )
    }

    /// The @A assignment rendering for a scalar variable whose value
    /// input is supplied by the caller instead of read from the cell:
    /// GNU parameter_brace_transform (subst.c:8923) receives the
    /// expansion's computed word as `value` and get_var_and_type
    /// (subst.c:8529) pairs it with the RESOLVED variable's cell for
    /// the name and flags — the two inputs are independent. The
    /// indirect-nameref path (indirect_parameter_transform) is the
    /// caller: its word is the nameref cell's stored string
    /// (rubash#2712).
    pub(in crate::executor) fn scalar_assignment_transform_with_value(
        &self,
        raw_name: &str,
        value: &str,
    ) -> String {
        let Some(name) = self.resolved_variable_name(raw_name) else {
            return String::new();
        };
        if !is_shell_name(&name) {
            return String::new();
        }
        // GNU string_var_assignment (subst.c:8652): the value body is
        // quoted from the supplied word only when the variable is
        // SET; a declared-but-unset target renders its attributes
        // with no `=value` body, and a nonexistent target renders
        // nothing at all (string_transform's 'A' case returns NULL
        // for a missing cell) — the render core's None arm covers
        // both once the flags are known to be the target's own.
        let effective = self
            .shell_state
            .env_vars
            .contains_key(&name)
            .then_some(value);
        self.scalar_assignment_render(&name, effective)
    }

    /// string_var_assignment's rendering core for a scalar cell: the
    /// flags come from the named variable's marks, the `=value` body
    /// from `value` (None = declared-unset: attributes survive, the
    /// body does not — subst.c:8652 val == NULL; with no attributes
    /// the whole expansion disappears).
    fn scalar_assignment_render(&self, name: &str, value: Option<&str>) -> String {
        let readonly = is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name);
        let exported = is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name);
        let integer = is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, name);
        let trace = is_marked_var(&self.shell_state.env_vars, TRACE_VARS, name);
        let capcase = is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, name);
        let uppercase = is_marked_var(&self.shell_state.env_vars, UPPERCASE_VARS, name);
        let lowercase = is_marked_var(&self.shell_state.env_vars, LOWERCASE_VARS, name);

        let mut flags = String::new();
        if integer {
            flags.push('i');
        }
        if readonly {
            flags.push('r');
        }
        if trace {
            flags.push('t');
        }
        if exported {
            flags.push('x');
        }
        if capcase {
            flags.push('c');
        }
        if lowercase {
            flags.push('l');
        }
        if uppercase {
            flags.push('u');
        }

        match value {
            Some(value) => {
                let rendered = shell_reusable_quote(value);
                if flags.is_empty() {
                    format!("{name}={rendered}")
                } else {
                    format!("declare -{flags} {name}={rendered}")
                }
            }
            None => {
                if flags.is_empty() {
                    String::new()
                } else {
                    format!("declare -{flags} {name}")
                }
            }
        }
    }

    /// var_attribute_string attribute letters for a variable: the array
    /// attribute comes first when the cell is array-typed (a indexed, A
    /// associative), then i, r, t, x, c, l, u in GNU's setattr.def order
    /// (rubash#1599: t and c were dropped).
    pub(in crate::executor) fn variable_assignment_flags(
        &self,
        name: &str,
        array_typed: bool,
    ) -> String {
        let mut flags = String::new();
        if array_typed {
            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name) {
                flags.push('A');
            } else {
                flags.push('a');
            }
        }
        if is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, name) {
            flags.push('i');
        }
        if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
            flags.push('r');
        }
        if is_marked_var(&self.shell_state.env_vars, TRACE_VARS, name) {
            flags.push('t');
        }
        if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
            flags.push('x');
        }
        if is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, name) {
            flags.push('c');
        }
        if is_marked_var(&self.shell_state.env_vars, LOWERCASE_VARS, name) {
            flags.push('l');
        }
        if is_marked_var(&self.shell_state.env_vars, UPPERCASE_VARS, name) {
            flags.push('u');
        }
        flags
    }
}
