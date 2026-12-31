use super::*;

impl Executor {
    /// GNU subst.c:9978-10007 (`parameter_brace_expand` ->
    /// `all_variables_matching_prefix` -> `vapply` -> `sort_variables`):
    /// lists every visible shell variable whose name starts with `prefix` in
    /// byte (`strcmp`) order, including GNU's `initialize_dynamic_variables`
    /// cells (unless unbound via `UNSET_DYNAMIC_VARS`) and `PIPESTATUS` when
    /// its live cell is visible. Invalid-name environment entries live in
    /// GNU's invisible `invalid_env` table and never match (niubash#102).
    pub(in crate::executor) fn variable_names_matching_prefix(&self, prefix: &str) -> Vec<String> {
        let mut names: Vec<&str> = self
            .shell_state
            .env_vars
            .keys()
            .map(String::as_str)
            .filter(|name| is_shell_name(name) && name.starts_with(prefix))
            .collect();
        for name in [
            "BASHPID",
            "BASH_COMMAND",
            "BASH_MONOSECONDS",
            "BASH_SUBSHELL",
            "EPOCHREALTIME",
            "EPOCHSECONDS",
            "GROUPS",
            "HISTCMD",
            "LINENO",
            "RANDOM",
            "SECONDS",
            "SRANDOM",
        ] {
            if name.starts_with(prefix)
                && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name)
            {
                names.push(name);
            }
        }
        if "PIPESTATUS".starts_with(prefix)
            && matches!(
                self.shell_state.pipestatus_shape,
                crate::shell::state::PipestatusShape::LiveArray
                    | crate::shell::state::PipestatusShape::Scalar
            )
            && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "PIPESTATUS")
        {
            names.push("PIPESTATUS");
        }
        names.sort_unstable();
        names.dedup();
        names.into_iter().map(str::to_string).collect()
    }

    pub(in crate::executor) fn expand_braced_special_or_indirect_parameter(
        &self,
        name: &str,
        unquoted: bool,
    ) -> Option<String> {
        match name {
            "#" => return Some(self.shell_state.positional_window().len().to_string()),
            // GNU string_list_dollar_star: `*` joins with IFS[0] in scalar
            // contexts; `@` stays space-joined.
            "@" => return Some(self.shell_state.positional_window().join(" ")),
            "*" => {
                // Posix interp 888: an unquoted ${*} produced while IFS is
                // set-but-null dispatches to the dollar_at word list
                // (subst.c:10662-10668) — ' '-joined elements whose internal
                // spaces stay protected (quote_spaces, subst.c:4636), and
                // W_SPLITSPACE marks the assembled word to split on " "
                // regardless of a later mid-word IFS bind
                // (subst.c:11535 → 12103-12107). Quoted and assignment-RHS
                // contexts keep string_list_dollar_star's ifs_firstc join
                // (concat under a null IFS, subst.c:2902-2930).
                let assign_rhs = self.inside_assignment_rhs.get()
                    || super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
                if unquoted
                    && !assign_rhs
                    && !super::expand_braced_replacement::NO_SPLIT_DOLLAR_STAR.with(|f| f.get())
                    && self
                        .shell_state
                        .env_vars
                        .get("IFS")
                        .is_some_and(|ifs| ifs.is_empty())
                {
                    let joined = self
                        .shell_state
                        .positional_window()
                        .iter()
                        .map(|element| {
                            crate::executor::embedded_mutations::mark_alternate_whitespace(element)
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    return Some(format!(
                        "{}{joined}",
                        crate::executor::markers::SPLIT_ON_SPACES_SENTINEL
                    ));
                }
                return Some(self.positional_params_star_joined());
            }
            "?" => return Some(self.dollar_question_status().to_string()),
            "$" => return Some(self.shell_pid_value().to_string()),
            "!" => return Some(self.last_background_pid_value()),
            "-" => return Some(self.shell_option_flags()),
            "0" => return Some(self.script_name_value()),
            _ => {}
        }

        if let Ok(index) = name.parse::<usize>() {
            return Some(
                self.shell_state
                    .positional_window()
                    .get(index.saturating_sub(1))
                    .cloned()
                    .unwrap_or_default(),
            );
        }

        // Bash permits a parameter name to be another expansion, as in
        // `${$1}` and `${$(($2 + 2))}`. Resolve that name before the final
        // lookup; eval-heavy helpers such as bashdb's getopts_long depend on
        // preserving this positional indirection and its empty sentinel.
        if name.starts_with('$') {
            let target_name = self.expand_embedded_parameters(name);
            if target_name != name {
                return Some(self.expand_parameter_named_value(&target_name));
            }
        }

        let indirect_name = match self.indirect_parameter_body(name) {
            Some(body) => body,
            // posix mode: `!` before `?`/`#` is not indirect
            // (subst.c:122 VALID_INDIR_PARAM) — `${!?}`/`${!#}` expand the
            // `!` parameter itself; the error path reports it when unset.
            None if name.starts_with('!') => {
                return Some(self.parameter_operator_value("!").unwrap_or_default());
            }
            None => return None,
        };
        // GNU param_expand (subst.c): a `!` immediately followed by an
        // operator character is the `$!` parameter with that operator
        // applied (`${!-ok 27}` -> "ok 27", `${!:-posparams}`), not an
        // indirect expansion. Fall through to the operator family, which
        // resolves the base `!` through parameter_operator_value.
        if matches!(indirect_name.chars().next(), Some('-' | '=' | '+' | ':')) {
            return None;
        }
        // GNU subst.c:9844-9860: after `!` + a VALID_INDIR_PARAM
        // single-char source (`#`/`?`/`@`/`*`), string_extract scans the
        // operator tail with the class `#%:-=?+/@`, and the operator then
        // applies to the parameter the resolved t names
        // (parameter_brace_find_indir, subst.c:7839-7881): `${!#/a/Q}`
        // with $#=2 is `${2/a/Q}`. The operator parsers' name heads stop
        // at `!` (`!#` is two units to them), so the pattern/replacement/
        // transform/substring tails are dispatched here — `:-`-family
        // word operators keep the existing has_indirect_parameter_
        // word_operator route below (already verified against GNU).
        if let Some(head) = indirect_name
            .chars()
            .next()
            .filter(|c| matches!(c, '#' | '?' | '@' | '*'))
        {
            let tail = &indirect_name[head.len_utf8()..];
            let dispatched = match tail.chars().next() {
                Some('#' | '%' | '/' | '@') => true,
                // `:` is a word operator only in the `:-`/`:=`/`:?`/`:+`
                // forms; anything else is a substring operator.
                Some(':') => !matches!(tail.chars().nth(1), Some('-' | '=' | '?' | '+')),
                _ => false,
            };
            if dispatched {
                let Some(t) = self.parameter_error_value(&head.to_string()) else {
                    // NULL t (e.g. `${!@/...}` with no positional
                    // parameters): the operator adjudicates an unset
                    // parameter — an empty result for these families.
                    return Some(String::new());
                };
                if !Self::is_valid_indirect_target(&t) {
                    // `<t>: invalid variable name` is diagnosed by
                    // parameter_expansion_error_in_word_context.
                    return Some(String::new());
                }
                let inner = format!("{t}{tail}");
                let word = format!("${{{inner}}}");
                return Some(if unquoted {
                    self.expand_braced_parameter_word(&word, &inner)
                } else {
                    self.expand_quoted_parameter_word(&word)
                });
            }
        }
        // Fast path for plain `${!name}` and pure `${!base[sub]}` (excluding
        // `${!base[@]}` / `${!base[*]}` keys forms): neither shape carries any
        // operator tail, so skip the six operator parsers and avoid cloning
        // intermediate source/target strings on the common non-nameref path.
        if is_shell_name(indirect_name) {
            let src_attrs = self.shell_state.env_vars.attr_of(indirect_name);
            if src_attrs.nameref {
                if let Some(target_name) = self.nameref_target_name(indirect_name) {
                    return Some(target_name);
                }
            } else if !src_attrs.array && !src_attrs.assoc {
                if let Some(raw) = self.shell_state.env_vars.get(indirect_name) {
                    if !is_array_storage(raw) {
                        return Some(self.expand_indirect_target_value(raw));
                    }
                } else if indirect_name != "PIPESTATUS" {
                    return Some(String::new());
                }
            }
            let target_name = self
                .indirect_source_scalar_value(indirect_name)
                .unwrap_or_default();
            return Some(self.expand_indirect_target_value(&target_name));
        }

        if Self::is_valid_indirect_array_reference(indirect_name)
            && !indirect_name.ends_with("[@]")
            && !indirect_name.ends_with("[*]")
        {
            if let Some((base, sub)) = indirect_name
                .split_once('[')
                .and_then(|(base, rest)| rest.strip_suffix(']').map(|sub| (base, sub)))
            {
                let base_attrs = self.shell_state.env_vars.attr_of(base);
                let element = if base_attrs.nameref {
                    match self.resolved_variable_name(base) {
                        Some(resolved) => {
                            let base_is_array =
                                is_marked_var(&self.shell_state.env_vars, ARRAY_VARS, &resolved)
                                    || is_marked_var(
                                        &self.shell_state.env_vars,
                                        ASSOC_VARS,
                                        &resolved,
                                    )
                                    || self.parameter_array_storage(&resolved).is_some();
                            if base_is_array {
                                self.array_element_parameter_value(&format!("{resolved}[{sub}]"))
                            } else if sub == "0" {
                                self.shell_variable_value(&resolved)
                            } else {
                                None
                            }
                        }
                        None => None,
                    }
                } else {
                    let base_is_array = base_attrs.array
                        || base_attrs.assoc
                        || self.parameter_array_storage(base).is_some();
                    if base_is_array {
                        self.array_element_parameter_value(indirect_name)
                    } else if sub == "0" {
                        self.shell_variable_value(base)
                    } else {
                        None
                    }
                };
                let target_name = element.unwrap_or_default();
                return Some(self.expand_indirect_target_value(&target_name));
            }
        }

        if has_indirect_parameter_word_operator(name) {
            return None;
        }
        if self.parse_parameter_substring(name).is_some() {
            return None;
        }
        if parse_parameter_replacement(name).is_some() {
            return None;
        }
        if parse_parameter_case_mod(name).is_some() {
            return None;
        }
        if let Some((var_name, transform)) = parse_parameter_transform(name) {
            if let Some(value) = self.indirect_parameter_transform(var_name, transform) {
                return Some(value);
            }
        }
        if let Some(value) = self.indirect_pattern_removal(indirect_name) {
            return Some(value);
        }

        if let Some(array_name) = indirect_name
            .strip_suffix("[@]")
            .or_else(|| indirect_name.strip_suffix("[*]"))
        {
            let storage_name = self.resolved_variable_name(array_name);
            // GNU subst.c string_list_pos_params over the key list from
            // arrayfunc.c array_keys:
            //   *  -> string_list_dollar_star, IFS[0] join (empty IFS joins
            //         with the empty string) in EVERY context;
            //   @  -> dollar_star IFS[0] join for unquoted command words
            //         ("separated by the first character of $IFS for later
            //         splitting"), but dollar_at (elements quoted,
            //         space-joined, never split) inside double quotes /
            //         here-docs and on assignment RHS (PF_ASSIGNRHS).
            // The returned string then undergoes the caller's normal
            // split/glob pass, which reproduces the GNU observable result.
            let ifs_first = self.ifs_first_char_separator();
            let separator = if indirect_name.ends_with("[*]") {
                ifs_first
            } else if !unquoted || self.inside_assignment_rhs.get() || ifs_first.is_empty() {
                " ".to_string()
            } else {
                ifs_first
            };
            return Some(
                self.parameter_array_storage(array_name)
                    .map(|value| {
                        if let Some(resolved) = storage_name.as_deref().filter(|name| {
                            is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name)
                        }) {
                            assoc_keys(&value, assoc_nbuckets(&self.shell_state.env_vars, resolved))
                                .join(&separator)
                        } else if !self.parameter_is_array_variable(array_name) {
                            // rubash#755 / rubash#4689: a set scalar base has
                            // sole key `0` even when its text is `()` or `(a b)`.
                            "0".to_string()
                        } else {
                            array_indices(&value).join(&separator)
                        }
                    })
                    .unwrap_or_default(),
            );
        }

        // An EMPTY prefix is not the list form: a body of exactly `*`
        // or `@` is indirection over the special parameter itself
        // (subst.c:122 VALID_INDIR_PARAM), handled by the target
        // computation below (rubash#2649).
        if let Some(prefix) = indirect_name
            .strip_suffix('*')
            .or_else(|| indirect_name.strip_suffix('@'))
            .filter(|prefix| !prefix.is_empty())
        {
            // GNU param_expand lists shell_variables only (subst.c
            // parameter_brace_expand_indir); invalid-name environment
            // entries live in the separate invisible invalid_env table
            // (variables.c:3307) and never match (niubash issue #102).
            // GNU subst.c:9978-10007 parameter_brace_expand: the prefix list
            // comes from all_variables_matching_prefix, which vapply()s
            // sort_variables — strcmp order (variables.c:4250-4262). `@`
            // uses string_list_dollar_at and `*` string_list_dollar_star;
            // unquoted both join with IFS[0] (' ' when unset/empty) and the
            // caller's field split reproduces the per-name fields.
            let names = self.variable_names_matching_prefix(prefix);
            return Some(names.join(&self.ifs_first_char_separator()));
        }

        if indirect_name == "#" {
            // `${!#}` indirects through the $# VALUE, not through the
            // positional list itself: find_indir (subst.c:7917-7928)
            // resolves t = itos($#) and names the parameter t — with N
            // positionals that is the last one, with zero positionals
            // it is parameter `0`, the script/function name.
            let count = self.shell_state.positional_window().len().to_string();
            return Some(self.parameter_error_value(&count).unwrap_or_default());
        }

        // GNU subst.c parameter_brace_expand_indir: the target may itself be
        // a special parameter, so the bang-question form expands the exit
        // status first and indirects through the result (posixexp2: with
        // status 0 it resolves to the shell name).
        if indirect_name == "?" {
            let target = self.dollar_question_status().to_string();
            return Some(self.expand_parameter_named_value(&target));
        }

        if is_shell_name(indirect_name) {
            if let Some(target_name) = self.nameref_target_name(indirect_name) {
                return Some(target_name);
            }
        }

        let target_name = if indirect_name == "*" {
            // GNU subst.c:7847-7861 parameter_brace_find_indir with
            // var_is_special: the source expands under PF_ASSIGNRHS +
            // expand_no_split_dollar_star — `*` joins the positionals
            // with IFS[0] — and the joined text becomes the indirect
            // name (rubash#2649).
            self.positional_params_star_joined()
        } else if indirect_name == "@" {
            // Same find_indir path: dollar_at in a no-split context
            // joins the positionals with a space.
            self.shell_state.positional_window().join(" ")
        } else if let Ok(index) = indirect_name.parse::<usize>() {
            // GNU subst.c:7839-7881 parameter_brace_find_indir resolves a
            // positional source through the parameter itself, whose
            // get_dollar_var_value (subst.c:3707) reads `index == 0` as
            // the `$0` special parameter — the script/function name — and
            // 1.. as the positional window. `00`/`000` are numerically 0,
            // so they name `$0` too, never positional_window[0]
            // (rubash#3784). BASH_ARGV0 ranks above argv[0]
            // (variables.c:1547-1555), which script_name_value carries.
            self.numeric_parameter_value(index).unwrap_or_default()
        } else if let Some((base, sub)) = indirect_name
            .split_once('[')
            .and_then(|(base, rest)| rest.strip_suffix(']').map(|sub| (base, sub)))
            .filter(|(base, _)| is_shell_name(base))
        {
            // GNU subst.c:7883-7935 parameter_brace_expand_indir: for
            // `${!name[sub]}` the ELEMENT value becomes the indirect name
            // — the ksh93 nameref-cell shortcut above applies to a bare
            // name only. The base is resolved through namerefs
            // (find_variable in array_variable_part), so `declare -n m=a`
            // reads a[sub]; an unresolvable base was already reported as
            // "invalid indirect expansion" by the word error scan and
            // expands empty here.
            let element = match self.resolved_variable_name(base) {
                Some(resolved) => {
                    let base_is_array =
                        is_marked_var(&self.shell_state.env_vars, ARRAY_VARS, &resolved)
                            || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved)
                            || self.parameter_array_storage(&resolved).is_some();
                    if base_is_array {
                        self.array_element_parameter_value(&format!("{resolved}[{sub}]"))
                    } else if sub == "0" {
                        // A scalar is element [0] of an implicit array
                        // (array_value, arrayfunc.c).
                        self.shell_variable_value(&resolved)
                    } else {
                        None
                    }
                }
                None => None,
            };
            element.unwrap_or_default()
        } else {
            // GNU subst.c:7839 parameter_brace_find_indir: t is the
            // source's SCALAR-form value (array -> element 0), never its
            // raw storage text (rubash#1147).
            self.indirect_source_scalar_value(indirect_name)
                .unwrap_or_default()
        };
        Some(self.expand_indirect_target_value(&target_name))
    }

    fn expand_indirect_target_value(&self, target_name: &str) -> String {
        if target_name.is_empty() {
            return String::new();
        }
        // GNU subst.c:7955 parameter_brace_expand_indir re-expands the
        // indirect target through parameter_brace_expand_word, whose
        // find_variable follows namerefs: an indirect name landing on a
        // nameref cell expands the RESOLVED target (`indir=ref`,
        // `declare -n ref=arr` -> `${!indir}` reads arr[0]), not the
        // cell's stored text. The ksh93 name-of shortcut above applies
        // only when `name` itself is the nameref.
        let target_cow: std::borrow::Cow<'_, str> = if is_shell_name(target_name)
            && self.shell_state.env_vars.attr_of(target_name).nameref
        {
            match self.resolved_variable_name(target_name) {
                Some(resolved) => std::borrow::Cow::Owned(resolved),
                None => std::borrow::Cow::Borrowed(target_name),
            }
        } else {
            std::borrow::Cow::Borrowed(target_name)
        };
        let target_name = target_cow.as_ref();

        // Plain scalar target fast path: skip array/positional/Vec<String>
        // machinery when the resolved target is a non-array shell variable.
        if is_shell_name(target_name) {
            let tgt_attrs = self.shell_state.env_vars.attr_of(target_name);
            if !tgt_attrs.array && !tgt_attrs.assoc {
                if let Some(value) = self.shell_state.env_vars.get(target_name) {
                    if !is_array_storage(value) {
                        return value.clone();
                    }
                    return array_value_at(value, 0).unwrap_or_default();
                }
                return self
                    .parameter_pattern_scalar_value(target_name)
                    .unwrap_or_default();
            }
        }

        // GNU subst.c:7883-7935 parameter_brace_expand_indir: the indirect
        // target is itself expanded as a variable reference, so a
        // `name[@]`/`name[*]` target (`aref='assoc[@]'`) expands to ALL
        // element values — space-joined for `@`, IFS[0]-joined for `*`
        // (string_list_dollar_at / string_list_dollar_star).
        if let Some(base) = target_name
            .strip_suffix("[@]")
            .or_else(|| target_name.strip_suffix("[*]"))
        {
            if let Some(resolved) = self.resolved_variable_name(base) {
                if is_marked_var(&self.shell_state.env_vars, ARRAY_VARS, &resolved)
                    || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved)
                    || self.parameter_array_storage(&resolved).is_some()
                {
                    let separator = if target_name.ends_with("[*]") {
                        self.ifs_first_char_separator()
                    } else {
                        " ".to_string()
                    };
                    return self
                        .parameter_array_storage(&resolved)
                        .map(|value| {
                            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
                                // GNU assoc_reference order follows the
                                // hash table's bucket order, not
                                // insertion order (hashlib.c).
                                let nbuckets =
                                    assoc_nbuckets(&self.shell_state.env_vars, &resolved);
                                bash_assoc_order(&assoc_entries(&value), nbuckets)
                                    .into_iter()
                                    .map(|(_, (_, entry_value))| entry_value)
                                    .collect::<Vec<_>>()
                                    .join(&separator)
                            } else {
                                indexed_array_entries(&value)
                                    .into_values()
                                    .collect::<Vec<_>>()
                                    .join(&separator)
                            }
                        })
                        .unwrap_or_default();
                }
            }
        }
        if let Some(value) = self.array_element_parameter_value(target_name) {
            return value;
        }

        // GNU chk_atstar (subst.c:7922): a target value of `@` or `*`
        // re-expands as $@/$*; scalar context joins with a space for @ and
        // IFS[0] for * (string_list_dollar_at / string_list_dollar_star).
        match target_name {
            "@" => return self.shell_state.positional_window().join(" "),
            "*" => {
                return self
                    .shell_state
                    .positional_window()
                    .join(&self.ifs_first_char_separator());
            }
            _ => {}
        }

        // GNU parameter_brace_expand_word (subst.c:7955) re-expands the
        // indirect target as a full parameter reference: a target value that
        // is a number designates the positional parameter with that index
        // (`i=3; ${!i}` -> $3). bash-completion's _comp_get_words walks its
        // name operands through exactly this form (`case ${!OPTIND} ...`).
        if let Ok(index) = target_name.parse::<usize>() {
            // GNU parameter_brace_expand_word re-expands the target through
            // valid_number (general.c:248 -> strtoimax base 10) and then
            // get_dollar_var_value (subst.c:3707): "0", "00" and "000" all
            // name $0, and leading zeros are otherwise insignificant
            // (`x=010; ${!x}` is $10 — GNU 5.3.20 probe, rubash#3784).
            return self.numeric_parameter_value(index).unwrap_or_default();
        }

        // GNU parameter_brace_expand_word (subst.c:7955) re-expands the
        // target as a parameter: a value ending in `[@]`/`[*]` joins its
        // elements in scalar context (array_value AV_ALLOWALL branch,
        // arrayfunc.c:1513-1564), a bare array name reads element [0], and
        // a scalar reads its value cell (parameter_pattern_scalar_value).
        if (target_name.ends_with("[@]") || target_name.ends_with("[*]"))
            && Self::is_valid_indirect_array_reference(target_name)
        {
            let values = self.indirect_target_values(target_name);
            return values.join(&self.ifs_first_char_separator());
        }
        if target_name.is_empty() {
            return String::new();
        }
        // indirect_target_values decodes a bare array name to element [0]
        // even when the ARRAY_VARS marker is missing (implicit
        // `name=(...)` assignments store array text unmarked); special
        // parameters still fall through to the parameter resolution.
        let mut target_values = self.indirect_target_values(target_name);
        if target_values.len() == 1 {
            return target_values.remove(0);
        }
        if target_values.len() > 1 {
            return target_values.join(&self.ifs_first_char_separator());
        }
        self.parameter_pattern_scalar_value(target_name)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod indirect_fastpath_tests {
    use crate::executor::assignment_expansion::{classify_fast_plain_scalar_rhs, FastPlainRhs};
    use crate::executor::markers;
    use crate::executor::Executor;

    fn exec_script(script: &str) -> Executor {
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        let mut exec = Executor::new();
        exec.execute_ast(&ast).ok();
        exec
    }

    #[test]
    fn classify_fast_plain_indirect_forms() {
        assert!(matches!(
            classify_fast_plain_scalar_rhs("${!ref}", Some("${!ref}")),
            Some(FastPlainRhs::Indirect("ref"))
        ));
        let quoted_val = format!("{}${{!ref}}", markers::QUOTED_WORD_VALUE_PREFIX_STR);
        assert!(matches!(
            classify_fast_plain_scalar_rhs(&quoted_val, Some("\"${!ref}\"")),
            Some(FastPlainRhs::Indirect("ref"))
        ));
        assert!(matches!(
            classify_fast_plain_scalar_rhs("${!refs[0]}", Some("${!refs[0]}")),
            Some(FastPlainRhs::IndirectIndexed("refs", 0))
        ));
        let quoted_idx = format!("{}${{!refs[12]}}", markers::QUOTED_WORD_VALUE_PREFIX_STR);
        assert!(matches!(
            classify_fast_plain_scalar_rhs(&quoted_idx, Some("\"${!refs[12]}\"")),
            Some(FastPlainRhs::IndirectIndexed("refs", 12))
        ));
        // Reject octal subscripts, dynamic vars, keys forms, and operator tails.
        assert!(classify_fast_plain_scalar_rhs("${!refs[01]}", Some("${!refs[01]}")).is_none());
        assert!(classify_fast_plain_scalar_rhs("${!refs[@]}", Some("${!refs[@]}")).is_none());
        assert!(classify_fast_plain_scalar_rhs("${!refs[*]}", Some("${!refs[*]}")).is_none());
        assert!(classify_fast_plain_scalar_rhs("${!ref:-x}", Some("${!ref:-x}")).is_none());
        assert!(classify_fast_plain_scalar_rhs("${!PIPESTATUS}", Some("${!PIPESTATUS}")).is_none());
        assert!(classify_fast_plain_scalar_rhs("${!RANDOM}", Some("${!RANDOM}")).is_none());
    }

    #[test]
    fn indirect_fastpath_matches_gnu_semantics() {
        let exec = exec_script(
            r#"
a=(zero one two three)
ref="a[2]"
x=${!ref}
y="${!ref}"
declare -A m=([k1]=v1 [k2]="v 2")
mref="m[k2]"
z=${!mref}
t=hello
sref=t
w=${!sref}
refs=(t "a[3]")
r0=${!refs[0]}
r1="${!refs[1]}"
declare -n nr=t
nval=${!nr}
"#,
        );
        assert_eq!(exec.last_exit_code(), 0);
        assert_eq!(exec.get_env("x"), Some("two"));
        assert_eq!(exec.get_env("y"), Some("two"));
        assert_eq!(exec.get_env("z"), Some("v 2"));
        assert_eq!(exec.get_env("w"), Some("hello"));
        assert_eq!(exec.get_env("r0"), Some("hello"));
        assert_eq!(exec.get_env("r1"), Some("three"));
        assert_eq!(exec.get_env("nval"), Some("t"));
    }

    #[test]
    fn indirect_fastpath_falls_back_on_errors_and_attributes() {
        let exec = exec_script(
            r#"
unset nope
x=${!nope} 2>/dev/null
rc1=$?
bad="1bad"
x=${!bad} 2>/dev/null
rc2=$?
t="2+3"
r=t
declare -i iv
iv=${!r}
"#,
        );
        assert_eq!(exec.last_exit_code(), 0);
        assert_eq!(exec.get_env("rc1"), Some("1"));
        assert_eq!(exec.get_env("rc2"), Some("1"));
        assert_eq!(exec.get_env("iv"), Some("5"));
    }
}
