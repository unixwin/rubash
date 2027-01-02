use super::*;

impl Executor {
    /// Bind the whole command here when every operand is provably plain.
    /// `false` means nothing was touched.
    pub(in crate::executor::declare_local) fn try_plain_bind(
        &mut self,
        cmd: &CommandNode,
        is_local: bool,
    ) -> bool {
        let words = &cmd.words[1..];
        let Some((flags, first_operand)) = BindFlags::parse(words) else {
            return false;
        };
        let operands = &words[first_operand..];
        let in_function = self.shell_state.function_depth > 0;
        let context = BindContext {
            flags,
            is_local,
            in_function,
            frame: in_function && !flags.global,
            single: operands.len() == 1,
        };
        if (flags.nameref && operands.len() != 1)
            || (is_local && !context.frame)
            // A redirect must open its target, and a live temporary
            // environment changes which binding a name reaches.
            || !cmd.assignments.is_empty()
            || !self.tempenv_names.is_empty()
            || !command_has_no_redirects(cmd)
            || !self.plain_bind_state(context.frame)
        {
            return false;
        }
        // Like the general path, an operand command republishes the
        // BASH_ALIASES/BASH_CMDS mirrors only for a nameref operand.
        let republish = !is_local
            && operands.iter().any(|word| {
                let name = word.split('=').next().unwrap_or(word);
                is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name)
            });
        // Every operand is proven before the first one binds.
        if let [word] = operands {
            let Some(operand) = self.plain_operand(word, context) else {
                return false;
            };
            self.bind_plain_operand(operand, context);
        } else {
            let Some(plan) = operands
                .iter()
                .map(|word| self.plain_operand(word, context))
                .collect::<Option<Vec<_>>>()
            else {
                return false;
            };
            // Each proof reads the state before the command, which a second
            // operand of the same name no longer sees.
            let mut seen = rustc_hash::FxHashSet::default();
            if !plan.iter().all(|operand| seen.insert(operand.name)) {
                return false;
            }
            for operand in plan {
                self.bind_plain_operand(operand, context);
            }
        }
        if republish {
            self.refresh_dynamic_assoc_mirrors();
        }
        self.last_builtin_write_failed.set(false);
        true
    }

    /// Shell-wide modes that change what a bind does.
    fn plain_bind_state(&self, frame: bool) -> bool {
        let state = &self.shell_state;
        !state.env_vars.shell_option_enabled("allexport")
            && !state.env_vars.contains_key(CAPCASE_VARS)
            && (!frame
                || (!state.local_var_scopes.is_empty()
                    && state.local_attr_scopes.len() == state.local_var_scopes.len()
                    && state.local_typed_scopes.len() == state.local_var_scopes.len()
                    && !crate::builtins::shopt::option_enabled(
                        &state.env_vars,
                        "localvar_inherit",
                    )))
    }

    /// The bind this operand reduces to, or `None` when
    /// `bind_plain_operand` is not provably equal to the general path.
    fn plain_operand<'a>(&self, word: &'a str, context: BindContext) -> Option<PlainOperand<'a>> {
        let BindContext { flags, .. } = context;
        let (name, raw) = match word.split_once('=') {
            Some((name, raw)) => (name, Some(raw)),
            None => (word, None),
        };
        if !is_ordinary_name(name) {
            return None;
        }
        let state = &self.shell_state;
        let live = state.env_vars.attr_of(name);
        let cell = state.variables.get(name);
        // A readonly target reports.
        if live.readonly || cell.is_some_and(|variable| variable.readonly) {
            return None;
        }
        // `-g` reaches under a local of any live frame.
        if context.in_function && !context.frame && self.visible_local_scope_index(name).is_some() {
            return None;
        }
        let refers_to_ordinary_name = || {
            state
                .env_vars
                .get(name)
                .is_some_and(|target| is_ordinary_name(target))
        };
        let fresh_local = context.frame
            && !state
                .local_var_scopes
                .last()
                .is_some_and(|locals| locals.contains_key(name));
        // A fresh local starts bare, but three outer states still matter: an
        // exported value is stashed for children, a nameref chain may end at
        // a special array that refuses the local, and the general path can
        // still see a shadowed associative value.
        let (attrs, cell, has_value) = if fresh_local {
            if live.exported || live.nameref || live.assoc {
                return None;
            }
            (VarAttrs::default(), None, false)
        } else {
            (live, cell, state.env_vars.contains_key(name))
        };
        let shapes_value = attrs.integer || attrs.lowercase || attrs.uppercase;
        let scalar_target = !attrs.array
            && !attrs.assoc
            && cell.is_none_or(|variable| matches!(variable.value, ShellValue::Scalar(_)))
            // Storage-shaped text reads back as an array whatever the marks.
            && !(has_value
                && state
                    .env_vars
                    .get(name)
                    .is_some_and(|value| value.starts_with(STORAGE_WORD_PREFIX)));

        let Some(raw) = raw else {
            // -x and -r on a valueless name consult the inherited
            // environment; -n validates the current value.
            let provable = !flags.nameref
                && !attrs.nameref
                && (has_value || !(flags.export || flags.readonly))
                && if flags.array || flags.assoc {
                    // A scalar would convert; an array declared again is
                    // left to the general path.
                    !has_value && cell.is_none() && attrs == VarAttrs::default()
                } else {
                    scalar_target
                };
            return provable.then_some(PlainOperand {
                name,
                value: PlainValue::Bare,
            });
        };
        if let Some(list) = raw.strip_prefix(COMPOUND_ASSIGNMENT_MARKER) {
            if flags.integer
                || flags.lower
                || flags.upper
                || flags.nameref
                || shapes_value
                || attrs.nameref
            {
                return None;
            }
            // Converting between the two array kinds reports, and a
            // flagless list on an associative target keeps its kind.
            let value = if flags.assoc {
                if attrs.array {
                    return None;
                }
                PlainValue::Assoc(assoc_elements(list)?)
            } else {
                if attrs.assoc {
                    return None;
                }
                PlainValue::Indexed(indexed_elements(list)?)
            };
            return Some(PlainOperand { name, value });
        }
        let text = crate::expand::tilde::tilde::strip_assignment_quote_marker(raw);
        // Array-shaped text on a scalar has rules of its own downstream.
        if flags.array
            || flags.assoc
            || !scalar_target
            || text.starts_with(['(', STORAGE_WORD_PREFIX])
            || text.starts_with(COMPOUND_ASSIGNMENT_MARKER)
        {
            return None;
        }
        let text = if flags.nameref {
            // A self, special or malformed target reports, and an array
            // target re-syncs its typed cell. Rebinding a nameref needs a
            // usable old cell. The general path still shapes the target
            // name through an old -l/-u/-i attribute.
            let target = state.env_vars.attr_of(text);
            if text == name
                || shapes_value
                || !is_ordinary_name(text)
                || target.array
                || target.assoc
                || target.nameref
                || (attrs.nameref && !refers_to_ordinary_name())
                || (context.is_local && !fresh_local)
            {
                return None;
            }
            Cow::Borrowed(text)
        } else if attrs.nameref {
            return None;
        } else if (attrs.lowercase && flags.upper) || (attrs.uppercase && flags.lower) {
            // The general path folds through the old case attribute first.
            return None;
        } else if flags.integer || attrs.integer {
            let value = pure_arithmetic(text, false, |read| {
                // A fresh local hides its own name before the value is read.
                if !context.single || (fresh_local && read == name) {
                    return None;
                }
                live_number(&state.env_vars, read)
            });
            Cow::Owned(value?.to_string())
        } else if flags.upper || attrs.uppercase {
            Cow::Owned(crate::locale::simple_uppercase(text))
        } else if flags.lower || attrs.lowercase {
            Cow::Owned(crate::locale::simple_lowercase(text))
        } else {
            Cow::Borrowed(text)
        };
        Some(PlainOperand {
            name,
            value: PlainValue::Text(text),
        })
    }

    fn bind_plain_operand(&mut self, operand: PlainOperand<'_>, context: BindContext) {
        let BindContext {
            flags, is_local, ..
        } = context;
        let PlainOperand { name, value } = operand;
        if context.frame {
            self.open_plain_local(name);
        }
        let vars = &mut self.shell_state.env_vars;
        let mut attrs = vars.attr_of(name);
        let bound = vars.contains_key(name);
        let existed = bound || attrs.declared_unset;
        let was_assoc = attrs.assoc;
        flags.apply(&mut attrs);
        match &value {
            PlainValue::Bare => attrs.declared_unset |= !bound,
            PlainValue::Text(_) => attrs.declared_unset = false,
            PlainValue::Indexed(_) => {
                attrs.declared_unset = false;
                attrs.array = true;
            }
            PlainValue::Assoc(_) => attrs.declared_unset = false,
        }
        // The bucket count decides iteration order: a global name that
        // already existed converts into the small table.
        if attrs.assoc && !was_assoc {
            if existed && !context.frame {
                vars.mark_name(ASSOC_128_VARS, name);
            } else {
                vars.unmark_name(ASSOC_128_VARS, name);
            }
        } else if flags.array {
            vars.unmark_name(ASSOC_128_VARS, name);
        }
        let store_text = |slot: &mut String| {
            slot.clear();
            match &value {
                PlainValue::Bare => {}
                PlainValue::Text(text) => slot.push_str(text),
                PlainValue::Indexed(elements) => push_indexed_storage(slot, elements),
                PlainValue::Assoc(elements) => push_assoc_storage(slot, elements),
            }
        };
        let bare = matches!(value, PlainValue::Bare);
        // A valueless array still gets its empty mirror entry.
        if !bare || flags.array || flags.assoc {
            if let Some(slot) = bound.then(|| vars.get_mut(name)).flatten() {
                store_text(slot);
            } else {
                let mut slot = String::new();
                store_text(&mut slot);
                vars.insert(name.to_string(), slot);
            }
        }
        vars.set_attrs(name, attrs);

        // `local` mirrors a value only; declare also mirrors attributes and
        // gives a valueless name its cell.
        if is_local && (bare || flags.nameref) {
            return;
        }
        let nameref = match &value {
            PlainValue::Text(text) if flags.nameref => Some(text.to_string()),
            _ => None,
        };
        let (vars, store) = (&self.shell_state.env_vars, &mut self.shell_state.variables);
        let mirror = |variable: &mut Variable| {
            if !is_local {
                variable.exported = attrs.exported;
                variable.readonly = attrs.readonly;
                variable.integer = attrs.integer;
                variable.uppercase = attrs.uppercase;
                variable.lowercase = attrs.lowercase;
                variable.nameref = nameref;
            }
        };
        let typed = match value {
            PlainValue::Bare if flags.array => ShellValue::IndexedArray(BTreeMap::new()),
            PlainValue::Bare if flags.assoc => ShellValue::AssociativeArray(HashMap::new()),
            PlainValue::Bare => {
                if let Some(variable) = store.get_mut(name) {
                    // A case option re-reads the scalar cell from the table.
                    if flags.lower || flags.upper {
                        if let Some(value) = vars.get(name) {
                            variable.value = ShellValue::Scalar(value.clone());
                        }
                    }
                    mirror(variable);
                    return;
                }
                ShellValue::Scalar(vars.get(name).cloned().unwrap_or_default())
            }
            PlainValue::Text(text) => ShellValue::Scalar(text.into_owned()),
            PlainValue::Indexed(elements) => ShellValue::IndexedArray(
                elements
                    .into_iter()
                    .map(|(index, text)| (index, text.to_string()))
                    .collect(),
            ),
            PlainValue::Assoc(elements) => ShellValue::AssociativeArray(
                elements
                    .into_iter()
                    .map(|(key, text)| (key.to_string(), text.to_string()))
                    .collect(),
            ),
        };
        if let Some(variable) = store.get_mut(name) {
            variable.value = typed;
            mirror(variable);
            return;
        }
        let mut variable = Variable {
            value: typed,
            ..Variable::scalar("")
        };
        mirror(&mut variable);
        let _ = store.set(name, variable);
    }

    /// make_local_variable for a name the frame does not hold yet: the
    /// outer binding moves whole into the frame's snapshot, leaving the
    /// name bare. A name already local to the frame keeps its binding.
    fn open_plain_local(&mut self, name: &str) {
        let state = &mut self.shell_state;
        let (Some(values), Some(attrs), Some(cells)) = (
            state.local_var_scopes.last_mut(),
            state.local_attr_scopes.last_mut(),
            state.local_typed_scopes.last_mut(),
        ) else {
            return;
        };
        if values.contains_key(name) {
            return;
        }
        values.insert(name.to_string(), state.env_vars.remove(name));
        attrs.insert(name.to_string(), state.env_vars.attr_of(name));
        state.env_vars.set_attrs(name, VarAttrs::default());
        cells.insert(name.to_string(), state.variables.remove(name));
        // An inherited copy would answer for the name while the local has
        // no value.
        unset_session_env(name);
    }

    /// Republish the BASH_ALIASES and BASH_CMDS mirrors, which subscript
    /// readers outside this module take from the variable table. Rendering
    /// both owners is linear in their size, so it is skipped while neither
    /// the owners nor the mirrors moved since the last publish.
    pub(in crate::executor::declare_local) fn refresh_dynamic_assoc_mirrors(&mut self) {
        #[cfg(unix)]
        {
            let state = &self.shell_state;
            let current = PUBLISHED
                .try_with(|published| {
                    published
                        .borrow()
                        .as_ref()
                        .is_some_and(|published| published.is_current(state))
                })
                .unwrap_or(false);
            if current {
                return;
            }
        }
        self.sync_dynamic_assoc_vars();
        #[cfg(unix)]
        {
            let published = PublishedMirrors::capture(&self.shell_state);
            let _ = PUBLISHED.try_with(|slot| *slot.borrow_mut() = Some(published));
        }
    }
}
