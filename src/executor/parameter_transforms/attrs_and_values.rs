use super::super::*;

impl Executor {
    /// Join rule for the string form of a positional-parameter list
    /// transform (GNU subst.c string_list_pos_params, subst.c:3030, as
    /// consumed by parameter_brace_transform's VT_POSPARAMS case): `$*`
    /// joins with the first character of IFS in every string context;
    /// `$@` joins with a space in quoted string contexts but with IFS[0]
    /// in assignment values, where GNU stringifies the whole list with
    /// the dollar-star rule (verified against GNU 5.3.20: `x=${@@K}`
    /// with IFS=: renders `'a b':'c'`, while the same expansion inside
    /// double quotes renders `'a b' 'c'`).
    /// Returns a fresh structured indexed array cell only when no key was
    /// clamped to `i64::MAX` (subscripts `> i64::MAX` clamp in the structured
    /// cell, so fall back to the string mirror to preserve exact indices).
    pub(super) fn plain_unclamped_indexed_cell(
        &self,
        name: &str,
    ) -> Option<&std::collections::BTreeMap<i64, String>> {
        match self.plain_array_cell(name) {
            Some(crate::shell::ShellValue::IndexedArray(entries))
                if entries.keys().next_back() != Some(&i64::MAX) =>
            {
                Some(entries)
            }
            _ => None,
        }
    }

    pub(in crate::executor) fn positional_transform_separator(&self, name: &str) -> String {
        if name == "*" || self.inside_assignment_rhs.get() {
            self.ifs_first_char_separator()
        } else {
            " ".to_string()
        }
    }

    pub(in crate::executor) fn parameter_attribute_transform(&self, name: &str) -> String {
        if matches!(name, "@" | "*") {
            // GNU subst.c parameter_brace_transform VT_POSPARAMS with
            // 'a': list_transform maps the attribute string over the
            // positional list; positional parameters carry no
            // attributes, so the string form is N empty copies joined
            // per positional_transform_separator (N=2, IFS=: renders
            // ":" for $* and for $@ in an assignment value, " " for $@
            // inside double quotes).
            let count = self.shell_state.positional_window().len();
            if count == 0 {
                return String::new();
            }
            return vec![String::new(); count].join(&self.positional_transform_separator(name));
        }
        // GNU array_transform -> list_transform (subst.c:8856+): `arr[@]@a`
        // maps the attribute string over the ELEMENT list — an allocated
        // array with N elements yields N copies (dollar_at space-joins
        // inside quotes, dollar_star joins with IFS[0]), so an
        // allocated-but-empty array (`foo=()`) yields nothing at all. A
        // declared-but-never-assigned array (array_cell == NULL) takes the
        // special case and reports the attributes once. The allocated cell
        // is distinguished by an env value without the DECLARED_UNSET
        // marker.
        let star_suffix = name
            .strip_suffix("[@]")
            .map(|base| (base, false))
            .or_else(|| name.strip_suffix("[*]").map(|base| (base, true)));
        if let Some((base, starred)) = star_suffix {
            let count_fast = self.plain_array_cell(base).and_then(|cell| match cell {
                crate::shell::ShellValue::IndexedArray(entries)
                    if entries.keys().next_back() != Some(&i64::MAX) =>
                {
                    Some(entries.len())
                }
                crate::shell::ShellValue::IndexedArray(_) => None,
                crate::shell::ShellValue::AssociativeArray(entries) => Some(entries.len()),
                _ => Some(1),
            });
            if let Some(count) = count_fast {
                let attrs = self.parameter_attribute_transform(base);
                if count == 0 || attrs.is_empty() {
                    return String::new();
                }
                let sep = if starred {
                    self.ifs_first_char_separator()
                } else {
                    " ".to_string()
                };
                return vec![attrs; count].join(&sep);
            }
            let resolved = self
                .resolved_variable_name(base)
                .unwrap_or_else(|| base.to_string());
            let va_res = self.shell_state.env_vars.attr_of(&resolved);
            let allocated =
                self.shell_state.env_vars.contains_key(&resolved) && !va_res.declared_unset;
            if allocated {
                let storage = self.parameter_array_storage(&resolved);
                let count = storage
                    .as_ref()
                    .map(|storage| {
                        if va_res.assoc {
                            assoc_hash_ordered_values(
                                storage,
                                assoc_nbuckets(&self.shell_state.env_vars, &resolved),
                            )
                            .len()
                        } else if va_res.array || self.parameter_is_array_variable(&resolved) {
                            array_values(storage).len()
                        } else {
                            // Scalar base: one element (rubash#755).
                            1
                        }
                    })
                    .unwrap_or(0);
                let attrs = self.parameter_attribute_transform(&resolved);
                if count == 0 || attrs.is_empty() {
                    return String::new();
                }
                let sep = if starred {
                    self.ifs_first_char_separator()
                } else {
                    " ".to_string()
                };
                return vec![attrs; count].join(&sep);
            }
        }
        let raw_base = parse_array_subscript(name)
            .map(|(array_name, _)| array_name)
            .unwrap_or(name);
        let pre_attrs = self.shell_state.env_vars.attr_of(raw_base);
        let owned_base;
        let (base_name, va) = if pre_attrs.nameref {
            let Some(resolved) = self.resolved_variable_name(raw_base) else {
                return String::new();
            };
            owned_base = resolved;
            let attrs = self.shell_state.env_vars.attr_of(owned_base.as_str());
            (owned_base.as_str(), attrs)
        } else {
            (raw_base, pre_attrs)
        };
        if !is_shell_name(base_name) {
            return String::new();
        }
        // GNU string_transform('a', v, 0) reports the attributes of any
        // variable cell that exists, including a declared-unset one
        // (var_attribute_string); a name with no variable cell at all yields
        // no output (string_transform returns NULL when v == 0).
        let has_cell = self.shell_state.env_vars.contains_key(base_name)
            || va.declared_unset
            || va.readonly
            || va.exported
            || va.integer
            || va.uppercase
            || va.lowercase
            || va.assoc
            || va.array;
        if !has_cell {
            return String::new();
        }

        // GNU var_attribute_string (builtins/setattr.def:421-457) emits the
        // flags in this fixed order: a A f i n r t x c l u.
        let mut attrs = String::new();
        if va.assoc {
            attrs.push('A');
        } else if va.array || self.parameter_is_array_variable(base_name) {
            attrs.push('a');
        }
        if self.shell_state.functions.contains_key(base_name) {
            attrs.push('f');
        }
        if va.integer {
            attrs.push('i');
        }
        if va.nameref {
            attrs.push('n');
        }
        if va.readonly {
            attrs.push('r');
        }
        if va.trace {
            attrs.push('t');
        }
        if va.exported {
            attrs.push('x');
        }
        if is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, base_name) {
            attrs.push('c');
        }
        if va.lowercase {
            attrs.push('l');
        }
        if va.uppercase {
            attrs.push('u');
        }
        attrs
    }

    pub(in crate::executor) fn parameter_key_value_transform(
        &self,
        name: &str,
        quoted: bool,
    ) -> String {
        if matches!(name, "@" | "*") {
            // GNU subst.c parameter_brace_transform VT_POSPARAMS with
            // 'K'/'k': list_transform applies sh_quote_reusable to EACH
            // positional parameter separately; the string form joins
            // the copies per positional_transform_separator. (The
            // fall-through below resolves "@" as a variable name and
            // quotes the JOINED positional string once — 'a b c'
            // instead of 'a b' 'c'.)
            return self
                .shell_state
                .positional_window()
                .iter()
                .map(|value| shell_reusable_quote(value))
                .collect::<Vec<_>>()
                .join(&self.positional_transform_separator(name));
        }
        let array_name = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"));

        if let Some(array_name) = array_name {
            // Fast path for plain indexed arrays with a fresh structured cell:
            // writes directly into one buffer without `indexed_array_entries`
            // mirror reparsing or intermediate `Vec<String>` allocations.
            if let Some(entries) = self.plain_unclamped_indexed_cell(array_name) {
                if entries.is_empty() {
                    return String::new();
                }
                use std::fmt::Write as _;
                let mut out = String::with_capacity(entries.len() * 12);
                for (i, (index, val)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(' ');
                    }
                    let _ = write!(out, "{index} ");
                    if quoted {
                        if super::is_plain_double_quotable_ascii(val) {
                            out.push('"');
                            out.push_str(val);
                            out.push('"');
                        } else {
                            out.push_str(&quote_array_value(val));
                        }
                    } else {
                        out.push_str(val);
                    }
                }
                return out;
            }
            let Some(array_name) = self.resolved_variable_name(array_name) else {
                return String::new();
            };
            let Some(value) = self.shell_state.env_vars.get(&array_name) else {
                return String::new();
            };
            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &array_name) {
                // GNU assoc_to_kvpair (assoc.c:346) appends a space after
                // every `key "value"` element — including the last — while
                // the indexed array_to_kvpair (array.c:896) only separates,
                // and @k's string_list_pos_params path has no trailing pad.
                let joined = assoc_hash_ordered_entries(
                    value,
                    assoc_nbuckets(&self.shell_state.env_vars, &array_name),
                )
                .into_iter()
                .map(|(key, value)| format_key_value_transform_part(&key, &value, quoted))
                .collect::<Vec<_>>()
                .join(" ");
                return if quoted && !joined.is_empty() {
                    format!("{joined} ")
                } else {
                    joined
                };
            }

            return indexed_array_entries(value)
                .into_iter()
                .map(|(index, value)| {
                    format_key_value_transform_part(&index.to_string(), &value, quoted)
                })
                .collect::<Vec<_>>()
                .join(" ");
        }

        if let Some((array_name, key)) = parse_array_subscript(name) {
            let Some(array_name) = self.resolved_variable_name(array_name) else {
                return String::new();
            };
            let Some(value) = self.shell_state.env_vars.get(&array_name) else {
                return String::new();
            };
            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &array_name) {
                let key = self.assoc_subscript_key(key);
                return assoc_value_at(value, &key)
                    .map(|value| shell_reusable_quote(&value))
                    .unwrap_or_default();
            }
            if let Ok(index) = key.parse::<usize>() {
                return array_value_at(value, index)
                    .map(|value| shell_reusable_quote(&value))
                    .unwrap_or_default();
            }
            return String::new();
        }

        let Some(name) = self.resolved_variable_name(name) else {
            return String::new();
        };
        if let Some(value) = self.shell_state.env_vars.get(&name) {
            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &name) {
                return assoc_value_at(value, "0")
                    .map(|value| shell_reusable_quote(&value))
                    .unwrap_or_default();
            }
            if self.parameter_is_array_variable(&name) {
                return array_value_at(value, 0)
                    .map(|value| shell_reusable_quote(&value))
                    .unwrap_or_default();
            }
        }

        self.parameter_error_value(&name)
            .map(|value| shell_reusable_quote(&value))
            .unwrap_or_default()
    }

    pub(in crate::executor) fn apply_parameter_transform_value(
        &self,
        value: &str,
        transform: ParameterTransform,
    ) -> String {
        if transform == ParameterTransform::Prompt {
            // GNU subst.c string_transform 'P' is decode_prompt_string and
            // nothing else: the marker bytes a `\[`/`\]` decode to are
            // dropped inline when no line editor is active
            // (decode_prompt_string's no_line_editing branch), and bytes
            // that were IN the value literally pass through verbatim —
            // GNU 5.3.0 byte-evidence: upstream bash-tests exp8.sub:26
            // `recho ${var@P}` for var=$'x\001y\177z' is recorded in
            // exp.right:253 as `argv[1] = <x^Ay^?z>` (the \x01 survives;
            // WSL GNU 5.3.0 and Git 5.2.37 %q probes agree: literal
            // \x01/\x02 survive ${var@P}). The #480 strip over-reached
            // here and ate the literal byte (`xy^?z`), which is exactly
            // the semantic shift the exp suite snapshot pinned. The render
            // channels (expand_prompt_string{,_mut}, the piped -i driver)
            // keep their strip — a terminal-bound prompt must not carry
            // the width-accounting bytes; a script-visible transform
            // result must carry everything decode_prompt_string produced.
            // The second pass is parse.y:6683-6704: when `promptvars` (or
            // posix mode) enables it, the decoded string expands as a
            // double-quoted word (expand_prompt_string, parse.y:6689) — bare
            // special parameters like `$?` included; with `shopt -u
            // promptvars` there is NO expansion pass (dequote_string only),
            // so `$var`/backtick text stays literal (issue #757).
            let decoded = self.decode_prompt_string(strip_matching_quotes(value));
            if self.prompt_expansion_enabled() {
                // Captain graft (rubash#4029 × rubash#3543): the prompt
                // pass expands runtime text (a variable's value), never a
                // parser word — an outer parser word's raw record must
                // not name citations inside it. Records installed by this
                // pass's own sub-expansions are unaffected.
                return crate::executor::expand_word::without_pending_diagnostic_raw(|| {
                    self.expand_embedded_parameters_double_quoted(&decoded)
                });
            }
            return decoded;
        }
        apply_parameter_transform(value, transform)
    }
}
