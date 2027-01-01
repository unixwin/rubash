//! Positional `@` and array-list word expansion helpers.

use super::*;

impl Executor {
    pub(in crate::executor) fn quoted_positional_at_word_values(
        &self,
        word: &str,
        kind: Option<&TokenKind>,
    ) -> Option<Vec<String>> {
        let quoted_positional_word =
            (word.starts_with('"') && word.ends_with('"')) || word.starts_with(STORAGE_WORD_PREFIX);
        let word = word
            .strip_prefix('"')
            .and_then(|word| word.strip_suffix('"'))
            .unwrap_or(word);
        let word = word.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(word);
        if word == "${@}" {
            return Some(self.shell_state.positional_window_cloned());
        }
        if word == "$@" && kind.is_none_or(|kind| *kind == TokenKind::Word) {
            return Some(self.shell_state.positional_window_cloned());
        }
        if let Some(name) = whole_word_braced_parameter_body(word) {
            // A quoted indirect reference whose target is @ or * expands with
            // the same word-boundary rules as "${@}" / "${*}" (GNU subst.c
            // parameter_brace_expand_indir re-expands the target name in the
            // caller's quote context): "${!foo}" with foo=@ yields one word
            // per positional parameter, foo=* one joined word. Unquoted
            // indirect references keep today's join-and-split path.
            if quoted_positional_word {
                if let Some(indirect) = name.strip_prefix('!') {
                    // GNU subst.c parameter_brace_expand_indir +
                    // parameter_brace_transform: `${!X@T}` / `${!X[@]@T}` /
                    // `${!X[*]@T}` resolve the indirection to a LIST when the
                    // target is `arr[@]`/`arr[*]` (or, for `${!arr[@]@T}` on
                    // an array, its keys — arrayfunc.c array_keys), then the
                    // @T transform applies to each element (list_transform).
                    if let Some((ref_name, transform)) = parse_parameter_transform(name) {
                        if let Some(ind) = ref_name.strip_prefix('!') {
                            let subscripted = ind
                                .strip_suffix("[@]")
                                .map(|base| (base, false))
                                .or_else(|| ind.strip_suffix("[*]").map(|base| (base, true)));
                            let resolved_list: Option<(Vec<String>, bool)> = (|| {
                                if let Some((base, starred)) = subscripted {
                                    let resolved = self.resolved_variable_name(base)?;
                                    let is_assoc = is_marked_var(
                                        &self.shell_state.env_vars,
                                        ASSOC_VARS,
                                        &resolved,
                                    );
                                    let is_array = is_assoc
                                        || is_marked_array_var(
                                            &self.shell_state.env_vars,
                                            &resolved,
                                        )
                                        || self
                                            .shell_state
                                            .env_vars
                                            .get(&resolved)
                                            .is_some_and(|value| is_array_storage(value));
                                    if is_array {
                                        let storage = self.shell_state.env_vars.get(&resolved)?;
                                        let keys = if is_assoc {
                                            assoc_keys(
                                                storage,
                                                assoc_nbuckets(
                                                    &self.shell_state.env_vars,
                                                    &resolved,
                                                ),
                                            )
                                        } else {
                                            array_indices(storage)
                                        };
                                        return Some((keys, starred));
                                    }
                                    // Scalar X with [@]/[*]: the subscript
                                    // collapses to X[0] (array_variable on a
                                    // non-array yields element 0), so the
                                    // indirection target is X's value.
                                    let target = self.shell_state.env_vars.get(&resolved)?;
                                    let arr =
                                        target.strip_suffix("[@]").map(|a| (a, false)).or_else(
                                            || target.strip_suffix("[*]").map(|a| (a, true)),
                                        )?;
                                    let resolved_arr = self.resolved_variable_name(arr.0)?;
                                    let storage = self.shell_state.env_vars.get(&resolved_arr)?;
                                    let values = if is_marked_var(
                                        &self.shell_state.env_vars,
                                        ASSOC_VARS,
                                        &resolved_arr,
                                    ) {
                                        assoc_hash_ordered_values(
                                            storage,
                                            assoc_nbuckets(
                                                &self.shell_state.env_vars,
                                                &resolved_arr,
                                            ),
                                        )
                                    } else {
                                        array_values(storage)
                                    };
                                    Some((values, arr.1))
                                } else {
                                    // `${!X@T}` — indirection target is X's
                                    // value; a `arr[@]`/`arr[*]` target
                                    // expands to the element list.
                                    let resolved = self.resolved_variable_name(ind)?;
                                    let target = self.shell_state.env_vars.get(&resolved)?;
                                    let arr =
                                        target.strip_suffix("[@]").map(|a| (a, false)).or_else(
                                            || target.strip_suffix("[*]").map(|a| (a, true)),
                                        )?;
                                    let resolved_arr = self.resolved_variable_name(arr.0)?;
                                    let storage = self.shell_state.env_vars.get(&resolved_arr)?;
                                    let values = if is_marked_var(
                                        &self.shell_state.env_vars,
                                        ASSOC_VARS,
                                        &resolved_arr,
                                    ) {
                                        assoc_hash_ordered_values(
                                            storage,
                                            assoc_nbuckets(
                                                &self.shell_state.env_vars,
                                                &resolved_arr,
                                            ),
                                        )
                                    } else {
                                        array_values(storage)
                                    };
                                    Some((values, arr.1))
                                }
                            })(
                            );
                            if let Some((elements, starred)) = resolved_list {
                                let transformed = elements
                                    .iter()
                                    .map(|value| {
                                        self.apply_parameter_transform_value(value, transform)
                                    })
                                    .collect::<Vec<_>>();
                                if starred {
                                    // Quoted `*` joins with IFS[0]
                                    // (string_list_pos_params dollar_star).
                                    return Some(vec![
                                        transformed.join(&self.ifs_first_char_separator())
                                    ]);
                                }
                                return Some(transformed);
                            }
                        }
                    }
                    if indirect == "@" {
                        return Some(self.shell_state.positional_window_cloned());
                    }
                    if indirect == "*" {
                        return Some(vec![self
                            .shell_state
                            .positional_window()
                            .join(&self.ifs_first_char_separator())]);
                    }
                    if is_shell_name(indirect) {
                        if let Some(target) =
                            self.shell_state.env_vars.get(indirect).map(String::as_str)
                        {
                            if target == "@" {
                                return Some(self.shell_state.positional_window_cloned());
                            }
                            if target == "*" {
                                return Some(vec![self
                                    .shell_state
                                    .positional_window()
                                    .join(&self.ifs_first_char_separator())]);
                            }
                        }
                    }
                }
            }
            // GNU subst.c param_expand: when the parameter itself is $@ or
            // $* and it is set, the `-`/`:-` operator just uses the
            // parameter's value (TEMP), which carries W_DOLLARAT for $@. In
            // double quotes that means one field per positional parameter
            // (like `"$@"`), and $* joins with IFS[0] (like `"$*"`). The
            // String-based operator path collapses these to a single joined
            // field, so intercept here and return the per-parameter fields.
            // This covers the `for` loop's word-list expansion path, which
            // does not go through expand_command_word.
            if quoted_positional_word {
                let (var_name, _alternate, use_when_set, require_non_empty) =
                    if let Some((var_name, alternate)) = name.split_once(":+") {
                        (var_name, alternate, true, true)
                    } else if let Some((var_name, alternate)) = name.split_once('+') {
                        (var_name, alternate, true, false)
                    } else if let Some((var_name, alternate)) = name.split_once(":-") {
                        (var_name, alternate, false, true)
                    } else if let Some((var_name, alternate)) = name.split_once('-') {
                        (var_name, alternate, false, false)
                    } else {
                        ("", "", false, false)
                    };
                if var_name == "@" || var_name == "*" {
                    let value = self.parameter_operator_value(var_name);
                    let word_used = if use_when_set {
                        value.is_some()
                            && (!require_non_empty || !value.unwrap_or_default().is_empty())
                    } else {
                        value.is_none()
                            || (require_non_empty && value.unwrap_or_default().is_empty())
                    };
                    if !word_used {
                        if var_name == "@" {
                            return Some(self.shell_state.positional_window_cloned());
                        }
                        return Some(vec![self
                            .shell_state
                            .positional_window()
                            .join(&self.ifs_first_char_separator())]);
                    }
                }
            }
            if let Some(values) =
                self.positional_transform_word_values(name, quoted_positional_word)
            {
                return Some(values);
            }
            if let Some(values) = self.positional_modified_word_values(name, quoted_positional_word)
            {
                return Some(values);
            }
            if let Some(((var_name, offset, length), writes)) =
                self.parse_parameter_substring_with_writes(name)
            {
                if var_name == "@" {
                    // rubash#3649: this parse's result is the expansion,
                    // so commit its offset/length arithmetic writes.
                    self.queue_pending_subscript_writes(writes);
                    return Some(positional_parameter_substring_with_zero(
                        self.shell_state.positional_window(),
                        &self.script_name_value(),
                        offset,
                        length,
                    ));
                }
                if var_name == "*" {
                    // rubash#3649: this parse's result is the expansion,
                    // so commit its offset/length arithmetic writes.
                    self.queue_pending_subscript_writes(writes);
                    let values = positional_parameter_substring_with_zero(
                        self.shell_state.positional_window(),
                        &self.script_name_value(),
                        offset,
                        length,
                    );
                    if quoted_positional_word {
                        return Some(vec![values.join(&self.ifs_first_char_separator())]);
                    }
                    return Some(values);
                }
            }
        }
        None
    }

    pub(in crate::executor) fn word_is_unquoted_positional_modified_list_expansion(
        &self,
        word: &str,
    ) -> bool {
        if word.starts_with('"') || word.starts_with('\'') || word.starts_with(STORAGE_WORD_PREFIX)
        {
            return false;
        }
        let Some(inner) = whole_word_braced_parameter_body(word) else {
            return false;
        };
        self.positional_modified_base_name(inner)
            .or_else(|| parse_parameter_transform(inner).map(|(name, _)| name))
            .or_else(|| {
                self.parse_parameter_substring(inner)
                    .map(|(name, _, _)| name)
            })
            .is_some_and(|name| matches!(name, "@" | "*"))
    }

    pub(in crate::executor) fn word_is_unquoted_positional_list_expansion(
        &self,
        word: &str,
    ) -> bool {
        if word.starts_with('"') || word.starts_with('\'') || word.starts_with(STORAGE_WORD_PREFIX)
        {
            return false;
        }
        let Some(inner) = whole_word_braced_parameter_body(word) else {
            return false;
        };
        matches!(inner, "@" | "*")
    }

    fn positional_transform_word_values(&self, name: &str, quoted: bool) -> Option<Vec<String>> {
        let (var_name, transform) = parse_parameter_transform(name)?;
        if !matches!(var_name, "@" | "*") {
            return None;
        }

        let values = if transform == ParameterTransform::Assignment {
            // GNU subst.c @A form: with zero positional parameters there
            // is no `set --` header at all — "${@@A}" expands to zero
            // words and "${*@A}" to a single empty word (rubash#1269).
            if self.shell_state.positional_window().is_empty() {
                if var_name == "*" && quoted {
                    return Some(vec![String::new()]);
                }
                return Some(vec![]);
            }
            let mut values = vec!["set".to_string(), "--".to_string()];
            values.extend(
                self.shell_state
                    .positional_window()
                    .iter()
                    .map(|value| shell_single_quote_assignment_value(value)),
            );
            values
        } else {
            self.shell_state
                .positional_window()
                .iter()
                .map(|value| self.apply_parameter_transform_value(value, transform))
                .collect::<Vec<_>>()
        };

        if var_name == "*" && transform != ParameterTransform::Assignment {
            // GNU string_list_pos_params (subst.c:3030-3057): an unquoted `*`
            // uses dollar_star (IFS[0]) except when IFS is set empty, where
            // Posix interp 888 falls back to dollar_at (space separator); the
            // joined word is then field-split like any unquoted expansion
            // (W_SPLITSPACE). The split runs over list_quote_escapes-protected
            // elements (subst.c:3014), so each element survives verbatim: one
            // word per positional (exp10.sub `${*@Q}` with `set -- ' A ' ' B '`).
            let ifs_set_empty = self
                .shell_state
                .env_vars
                .get("IFS")
                .is_some_and(|value| value.is_empty());
            if ifs_set_empty && !quoted {
                return Some(values);
            }
            // A quoted "${*@T}" joins with string_list_dollar_star too —
            // IFS[0] unconditionally, empty when IFS is set empty (the
            // Posix-888 dollar_at space fallback above applies only to the
            // unquoted path that already returned).
            return Some(vec![values.join(&self.ifs_first_char_separator())]);
        }
        if quoted && var_name == "*" {
            if transform == ParameterTransform::Assignment {
                let mut rendered = String::from("set -- ");
                rendered.push_str(&values[2..].to_vec().join(&self.ifs_first_char_separator()));
                return Some(vec![rendered]);
            }
            return Some(vec![values.join(&self.ifs_first_char_separator())]);
        }

        Some(values)
    }

    fn positional_modified_word_values(&self, name: &str, quoted: bool) -> Option<Vec<String>> {
        // positional_modified_values only handles `@`/`*` targets; validate
        // before expanding the pattern/replacement text — expanding first
        // runs expansion side effects (`${a[$((i++))],,}` evaluated the
        // subscript) on a probe that then returns None. GNU expands the
        // `${}` body exactly once.
        let positional_target = |var_name: &str| matches!(var_name, "@" | "*");

        if let Some((var_name, pattern, operation)) = parse_indirect_pattern_removal(name) {
            if !positional_target(var_name) {
                return None;
            }
            // GNU subst.c:10320-10327 (`case '#': case '%':`): removal
            // skips the pattern expansion when the parameter word is
            // absent or empty (rubash#3501). The gate reads the JOINED
            // word: one "" positional joins to "" and is silent only
            // unquoted — quoted, GNU diagnoses (follow-up #3581).
            if self.pattern_word_is_silent(var_name, true, quoted) {
                return Some(vec![]);
            }
            let pattern = self.expand_parameter_pattern_word(pattern);
            return self.positional_modified_values(var_name, quoted, |value| {
                remove_parameter_pattern(value, &pattern, operation, self.extglob_enabled())
            });
        }

        if let Some((var_name, pattern, replacement, global)) = parse_parameter_replacement(name) {
            if !positional_target(var_name) {
                return None;
            }
            // GNU subst.c:9362-9367 parameter_brace_patsub: absent value
            // returns NULL before getpattern (rubash#3501).
            if self.pattern_word_is_silent(var_name, false, false) {
                return Some(vec![]);
            }
            let pattern = self.expand_parameter_pattern_word(pattern);
            let replacement = self.expand_patsub_replacement_text(replacement);
            return self.positional_modified_values(var_name, quoted, |value| {
                self.replace_patsub_pattern(value, &pattern, &replacement, global)
            });
        }

        if let Some((var_name, operation, pattern)) = parse_parameter_case_mod(name) {
            if !positional_target(var_name) {
                return None;
            }
            // GNU subst.c:9604-9608 parameter_brace_casemod: same
            // absent-value gate as patsub (rubash#3501).
            if self.pattern_word_is_silent(var_name, false, false) {
                return Some(vec![]);
            }
            let pattern = self.expand_embedded_parameters(pattern);
            return self.positional_modified_values(var_name, quoted, |value| {
                apply_parameter_case_mod(value, operation, &pattern)
            });
        }

        None
    }

    fn positional_modified_base_name<'a>(&self, name: &'a str) -> Option<&'a str> {
        parse_indirect_pattern_removal(name)
            .map(|(name, _, _)| name)
            .or_else(|| parse_parameter_replacement(name).map(|(name, _, _, _)| name))
            .or_else(|| parse_parameter_case_mod(name).map(|(name, _, _)| name))
    }

    fn positional_modified_values<F>(
        &self,
        name: &str,
        quoted: bool,
        modify: F,
    ) -> Option<Vec<String>>
    where
        F: Fn(&str) -> String,
    {
        if !matches!(name, "@" | "*") {
            return None;
        }
        let values = self
            .shell_state
            .positional_window()
            .iter()
            .map(|value| modify(value))
            .collect::<Vec<_>>();
        if quoted && name == "*" {
            return Some(vec![values.join(&self.ifs_first_char_separator())]);
        }
        Some(values)
    }

    /// Resolve an `@`-slice segment inner body (`a[@]:off[:len]` or
    /// `@:off[:len]`) to the sliced element list (rubash#1011). Same helpers
    /// as the standalone paths — `array_subscript_range_values` (what
    /// `array_at_word_values` uses for `"${a[@]:1:2}"`) and
    /// `positional_parameter_substring_with_zero` (what
    /// `quoted_positional_at_word_values` uses for `"${@:2:2}"`) — so
    /// embedded and standalone slices share byte-identical slicing
    /// semantics (GNU subst.c:9050 parameter_brace_substring).
    pub(in crate::executor) fn at_slice_segment_values(&self, inner: &str) -> Vec<String> {
        let Some(((var_name, offset, length), writes)) =
            self.parse_parameter_substring_with_writes(inner)
        else {
            return Vec::new();
        };
        if let Some(indirect_name) = self
            .indirect_parameter_body(var_name)
            .filter(|body| !body.is_empty())
        {
            let is_bare_nameref =
                is_shell_name(indirect_name) && self.nameref_target_name(indirect_name).is_some();
            if !is_bare_nameref {
                if let Some(target_expr) = self
                    .indirect_holder_target_name(indirect_name)
                    .filter(|target| Self::is_valid_indirect_target(target))
                {
                    if target_expr == "@" {
                        self.queue_pending_subscript_writes(writes);
                        return positional_parameter_substring_with_zero(
                            self.shell_state.positional_window(),
                            &self.script_name_value(),
                            offset,
                            length,
                        );
                    }
                    if let Some(base) = target_expr.strip_suffix("[@]") {
                        if is_shell_name(base) {
                            self.queue_pending_subscript_writes(writes);
                            return self
                                .array_subscript_range_values(base, offset, length)
                                .unwrap_or_default();
                        }
                    }
                }
            }
            return Vec::new();
        }
        if var_name == "@" {
            // rubash#3649: this parse's result is the segment values, so
            // commit its offset/length arithmetic writes.
            self.queue_pending_subscript_writes(writes);
            return positional_parameter_substring_with_zero(
                self.shell_state.positional_window(),
                &self.script_name_value(),
                offset,
                length,
            );
        }
        if let Some(base) = var_name.strip_suffix("[@]") {
            if is_shell_name(base) {
                // rubash#3649: this parse's result is the segment values,
                // so commit its offset/length arithmetic writes.
                self.queue_pending_subscript_writes(writes);
                return self
                    .array_subscript_range_values(base, offset, length)
                    .unwrap_or_default();
            }
        }
        Vec::new()
    }

    /// Per-element values of an `AtModified` segment (rubash#1456): the
    /// segment body is `<target><op>` where the admission gate already
    /// proved the target is `@`, `*`, `name[@]` or `name[*]` (star forms
    /// rubash#3581) and the operator is one of the pattern/replacement/
    /// case forms. Resolution reuses the exact helpers the whole-word
    /// forms use — `positional_modified_word_values` for `@` and `*`
    /// (quoted `@`/` *` semantics: the operator applies per parameter,
    /// then the `*` results join with IFS[0]) and
    /// `array_pattern_word_values` for `name[@]` / `name[*]` — so the
    /// per-element results are identical to the standalone `"${...}"`
    /// expansion; only the enclosing word's affix attachment differs
    /// (handled by the segment expander).
    pub(in crate::executor) fn at_modified_segment_values(
        &self,
        inner: &str,
        quoted: bool,
    ) -> Vec<String> {
        // The segment carries its own quote state (AtModified's bool):
        // an unquoted `pre${a[@]#...}` segment must reach the list
        // helpers as unquoted, so the #3501 removal gate reads the
        // joined word as silent for a one-"" list — the previous
        // hardcoded `true` diagnosed it (rubash#3501). Quoted segments
        // keep `true` (a quoted one-"" list diagnoses, #3581).
        //
        // The admission gate proved the target is one of `@`, `*`,
        // `name[@]`, `name[*]`; a leading `*` can only be the positional
        // star target (array names never start with `*`, indirect `!`
        // targets are not admitted), so it routes to the positional
        // helper exactly like `@` (rubash#3581).
        let braced = format!("${{{inner}}}");
        if let Some(values) = self.array_transform_word_values(&braced, quoted, false) {
            return values;
        }
        if inner.starts_with('@') || inner.starts_with('*') {
            return self
                .positional_modified_word_values(inner, quoted)
                .unwrap_or_default();
        }
        self.array_pattern_word_values(&braced, quoted, false)
            .unwrap_or_default()
    }

    fn resolve_quoted_positional_at_segment(
        &self,
        segment: &QuotedPositionalAtSegment,
        alternate_fields: &[Vec<String>],
        alternate_slot: &std::cell::Cell<usize>,
    ) -> Vec<String> {
        match segment {
            QuotedPositionalAtSegment::PositionalAt(_) => {
                self.shell_state.positional_window_cloned()
            }
            QuotedPositionalAtSegment::ArrayAt(name, _) => self
                .array_subscript_range_values(name, 0, None)
                .unwrap_or_default(),
            QuotedPositionalAtSegment::ArrayAtSlice(inner, _)
            | QuotedPositionalAtSegment::PositionalAtSlice(inner, _) => {
                self.at_slice_segment_values(inner)
            }
            QuotedPositionalAtSegment::AtModified(inner, quoted) => {
                self.at_modified_segment_values(inner, *quoted)
            }
            // GNU string_list_dollar_star: `[*]` joins the
            // elements with IFS[0] into one word.
            QuotedPositionalAtSegment::ArrayStar(name, _) => vec![self
                .array_subscript_range_values(name, 0, None)
                .unwrap_or_default()
                .join(&self.ifs_first_char_separator())],
            // GNU string_list_dollar_star (subst.c:2902):
            // one word, joined with IFS[0].
            QuotedPositionalAtSegment::PositionalStar => {
                vec![self.positional_params_star_joined()]
            }
            QuotedPositionalAtSegment::BracedAlternate(..) => {
                let slot = alternate_slot.get();
                alternate_slot.set(slot + 1);
                alternate_fields.get(slot).cloned().unwrap_or_default()
            }
            QuotedPositionalAtSegment::Literal { .. }
            | QuotedPositionalAtSegment::LiteralInAtSpan { .. }
            | QuotedPositionalAtSegment::VerbatimQuoted(_) => Vec::new(),
        }
    }

    /// Read-only twin of [`Self::quoted_positional_at_word_values_with_raw`]
    /// for `&self` redirect-target expansion (`redir.c:298 redirection_expand`).
    /// Declines words carrying `BracedAlternate` (which require `&mut self`
    /// alternate evaluation) so those keep their existing expansion path.
    pub(in crate::executor) fn quoted_positional_at_word_values_readonly_with_raw(
        &self,
        raw: &str,
    ) -> Option<Vec<String>> {
        let segments = quoted_positional_at_segments(
            raw,
            &self.shell_state.env_vars,
            &|name| self.nameref_target_name(name),
            &|name| {
                if is_shell_name(name) && self.nameref_target_name(name).is_some() {
                    return None;
                }
                self.indirect_holder_target_name(name)
                    .filter(|target| Self::is_valid_indirect_target(target))
            },
        )?;
        if segments
            .iter()
            .any(|segment| matches!(segment, QuotedPositionalAtSegment::BracedAlternate(..)))
        {
            return None;
        }
        let alternate_slot = std::cell::Cell::new(0usize);
        let values = expand_quoted_positional_at_segments(
            &segments,
            self.shell_state.env_vars.get("IFS").map(String::as_str),
            |segment| self.resolve_quoted_positional_at_segment(segment, &[], &alternate_slot),
            |literal| self.expand_embedded_parameters(literal),
        );
        Some(values)
    }

    pub(in crate::executor) fn quoted_positional_at_word_values_with_raw(
        &mut self,
        word: &str,
        raw: Option<&str>,
        kind: Option<&TokenKind>,
    ) -> Option<Vec<String>> {
        // The raw-word scan is self-guarding: it returns None unless the raw
        // word has a top-level quoted "$@"/"${@}" segment, so whole-word
        // `${...}` forms (including `${@:off:len}`) fall through to the
        // cooked-word path below. Gating on `word.starts_with("${")` wrongly
        // skipped mixed words like `${foo}"$@"`, collapsing the positional
        // words into one field under a null IFS (array6.sub
        // `recho ${foo}"$@"` with IFS=).
        if let Some(segments) = raw.and_then(|raw| {
            quoted_positional_at_segments(
                raw,
                &self.shell_state.env_vars,
                &|name| self.nameref_target_name(name),
                &|name| {
                    if is_shell_name(name) && self.nameref_target_name(name).is_some() {
                        return None;
                    }
                    self.indirect_holder_target_name(name)
                        .filter(|target| Self::is_valid_indirect_target(target))
                },
            )
        }) {
            // Embedded `${name OP rhs}` alternates resolve to a word list
            // that splices into this word; the expansion needs `&mut self`,
            // so precompute the fields and let the shared-Fn resolve_list
            // closure hand them out in segment order.
            let mut alternate_fields: Vec<Vec<String>> = Vec::new();
            for segment in &segments {
                if let QuotedPositionalAtSegment::BracedAlternate(inner, _) = segment {
                    let inner = inner.clone();
                    let fields = match self.embedded_braced_alternate_fields(&inner) {
                        Some(fields) => fields,
                        // A body the parts-parser declines still expands as
                        // ordinary `${...}` text — never dropped.
                        None => vec![self.expand_embedded_parameters(&format!("${{{inner}}}"))],
                    };
                    alternate_fields.push(fields);
                }
            }
            let alternate_slot = std::cell::Cell::new(0usize);
            let values = expand_quoted_positional_at_segments(
                &segments,
                self.shell_state.env_vars.get("IFS").map(String::as_str),
                |segment| {
                    self.resolve_quoted_positional_at_segment(
                        segment,
                        &alternate_fields,
                        &alternate_slot,
                    )
                },
                |literal| self.expand_embedded_parameters(literal),
            );
            return Some(values);
        }

        // When the raw fragment is a whole double-quoted word, it carries
        // the quote state the cooked word here may not (synthetic callers
        // like quoted_braced_alternate_positional_at_values pass a plain
        // `${...}` alternate next to a synthesized `"..."` raw — GNU
        // param_expand passes `quoted` into the operator word,
        // subst.c:7840-7860). A real fully-quoted raw is a no-op: the
        // cooked word already carries STORAGE_WORD_PREFIX then.
        let word = raw
            .filter(|raw| {
                raw.len() >= 2
                    && raw.starts_with('"')
                    && raw.ends_with('"')
                    && !word.starts_with('"')
                    && !word.starts_with('\'')
                    && !word.starts_with(STORAGE_WORD_PREFIX)
            })
            .unwrap_or(word);
        self.quoted_positional_at_word_values(word, kind)
    }

    pub(in crate::executor) fn join_array_parameter_values(
        &self,
        value: &str,
        expression: &str,
    ) -> String {
        // GNU assoc.c / hashlib.c iterate `${name[@]}` over hash-slot order,
        // not insertion order. Every other array-expansion path already routes
        // declared associative variables through assoc_hash_ordered_values; this
        // shared join helper was the one still using raw insertion order
        // (assoc4.sub: `"at|${i[@]}"` gave `at|fooq  barq ` instead of
        // `at| barq  fooq`, while the standalone `"${i[@]}"` and unquoted
        // `${i[@]}` forms were already correct).
        //
        // `expression` is the already-stripped parameter name (`foo[@]`,
        // `foo[*]`, or a transform expression), so the `[@]`/`[*]` suffix is
        // present directly - there is no leading `${` to remove first.
        //
        // Perf: the indexed branch borrows the content-addressed memo
        // (`indexed_array_entries_cached`, same discipline as the assoc parse
        // memo) instead of re-scanning the storage string per join; the
        // storage decode already yields final element text, so the
        // `normalize_array_expanded_value` pass is the identity and is
        // skipped rather than cloned through a second `Vec`. The `[*]`
        // separator (`subst.c:2902 string_list_dollar_star` over
        // `subst.c:2864 ifs_firstchar`) is looked up once, outside any
        // per-element loop.
        let array_name = expression
            .strip_suffix("[@]")
            .or_else(|| expression.strip_suffix("[*]"))
            .unwrap_or_default();
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, array_name) {
            // Assoc: hash-slot order (assoc.c/hashlib.c hash_search buckets);
            // `assoc_hash_ordered_values` already borrows its parse memo, and
            // its elements are final text — no normalize clone.
            let ordered = assoc_hash_ordered_values(
                value,
                assoc_nbuckets(&self.shell_state.env_vars, array_name),
            );
            return self.join_expanded_array_values(ordered, expression);
        }
        // Indexed: memoised index-order entries (GNU array.c array_max_index
        // order); borrow the values, no intermediate `Vec<String>` clone.
        let entries = indexed_array_entries_cached(value);
        if expression.ends_with("[*]") {
            let separator = self.ifs_first_char_separator();
            let parts: Vec<&str> = entries.values().map(String::as_str).collect();
            parts.join(&separator)
        } else {
            let parts: Vec<&str> = entries.values().map(String::as_str).collect();
            parts.join(" ")
        }
    }

    pub(in crate::executor) fn join_expanded_array_values(
        &self,
        values: Vec<String>,
        expression: &str,
    ) -> String {
        if expression.ends_with("[*]") {
            // GNU dollar_star (subst.c:2902 string_list_dollar_star): IFS[0], the
            // empty string when IFS is set empty, a space when IFS is unset
            // (subst.c:2864 ifs_firstchar).
            return values.join(&self.ifs_first_char_separator());
        }
        values.join(" ")
    }
}
