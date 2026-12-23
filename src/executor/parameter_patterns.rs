use super::*;
use crate::executor::markers::{DATA_DOLLAR, STORAGE_WORD_PREFIX};

/// subst.c::dequote_string (4807-4841): strip quote-protection marks and
/// return the plain value. The pattern-matching code cannot interpret
/// CTLESC, so `get_var_and_type` hands pat_subst a dequoted value
/// (subst.c:8598 `*valp = value ? dequote_string (value) : NULL`), and the
/// C source says so directly at parameter_brace_patsub:9468-9473:
/// "The pattern matching code doesn't understand CTLESC quoting CTLESC and
/// CTLNUL so we use the dequoted variable values passed in (VT_VARIABLE)".
///
/// Rubash carries the same information in the walker's C0 marks, so the
/// equivalent is restoring them to the characters they stand for. Without
/// this, `t="a'b"` keeps U+0017 in the value handed to the matcher, the
/// pattern `'` (a real U+0027) never matches, and `${t//"'"</* replacement */>}`
/// silently does nothing -- the quote1.sub failure where `'weferfds'\''dsfsdf'`
/// came out as `'weferfds'dsfsdf'`.
fn dequote_storage_marks(value: &str) -> String {
    if crate::executor::parameter_ops::is_unmarked_text(value) {
        return value.to_string();
    }
    // The ANSI-C markers are registry-zone sentinels: a typed
    // `$'\uE010'`/`$'\uE011'` arrives as the escaped member of an E400
    // pair and is user data — only BARE carriers restore (rubash#840).
    crate::executor::markers::restore_bare_sentinels(
        &value
            .replace(DATA_DOLLAR, "$")
            .replace(crate::executor::markers::DATA_BACKTICK, "`")
            .replace(crate::executor::markers::DATA_SQUOTE, "'")
            .replace(crate::executor::markers::DATA_DQUOTE, "\"")
            .replace(crate::executor::markers::DATA_BACKSLASH, "\\"),
        &[
            (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
            (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
        ],
    )
}

impl Executor {
    /// GNU subst.c:7839-7881 parameter_brace_find_indir: the indirect
    /// holder is itself expanded as a parameter reference, so EVERY legal
    /// parameter kind can hold the target name — subst.c:7907-7910: "An
    /// indirect reference to a positional parameter or a special
    /// parameter is ok." get_var_and_type (subst.c:8540) re-resolves the
    /// indir through this same function to name the variable a transform
    /// applies to, and parameter_brace_transform (subst.c:8923) then
    /// applies the transform to that resolved variable.
    ///
    /// This is the holder resolution the plain `${!...}` path performs
    /// inline in expand_braced_special.rs — `#` reads the last positional
    /// value, `?` the exit-status text, a bare nameref yields its target
    /// name (the ksh93 name-of shortcut), a numeric holder reads the
    /// positional window, a `name[sub]` holder reads the element value,
    /// and any other name reads the variable's scalar form via
    /// indirect_source_scalar_value — factored out for the transform
    /// entry (rubash#2608: this entry consulted env_vars only, so a
    /// positional holder never resolved and `${!1@a}` silently expanded
    /// to nothing). `None` means the holder itself does not resolve
    /// (unset positional, unset element, absent variable): the caller
    /// falls through and the plain path / word error scan produce GNU's
    /// outcome for that shape.
    pub(in crate::executor) fn indirect_holder_target_name(
        &self,
        indirect_name: &str,
    ) -> Option<String> {
        // GNU parameter_brace_find_indir (subst.c:7839-7881): t is the
        // scalar VALUE of the source parameter — for `#` the positional
        // count, not the last positional — and the operator applies to
        // the parameter t names: `${!#@Q}` with $#=2 is `${2@Q}`.
        if indirect_name == "#" {
            return Some(self.shell_state.positional_window().len().to_string());
        }
        if indirect_name == "?" {
            return Some(self.dollar_question_status().to_string());
        }
        if matches!(indirect_name, "@" | "*") {
            return self.parameter_error_value(indirect_name);
        }
        if is_shell_name(indirect_name) {
            if let Some(target_name) = self.nameref_target_name(indirect_name) {
                return Some(target_name);
            }
        }
        if let Ok(index) = indirect_name.parse::<usize>() {
            // `0` is the $0 special parameter (script name), never
            // positional_window[0] — `${!0}` names the script name.
            if index == 0 {
                return Some(self.script_name_value());
            }
            return self
                .shell_state
                .positional_window()
                .get(index.saturating_sub(1))
                .cloned();
        }
        if let Some((base, sub)) = indirect_name
            .split_once('[')
            .and_then(|(base, rest)| rest.strip_suffix(']').map(|sub| (base, sub)))
            .filter(|(base, _)| is_shell_name(base))
        {
            // rubash#4633: `${!y[@]:off:len}` / `${!y[*]:off:len}` resolve the
            // indirect holder through `${y[@]}` / `${y[*]}` (GNU
            // parameter_brace_find_indir, subst.c:7839-7885): a scalar or
            // single-element array holding a valid target name (e.g. `arr[@]`
            // or `str`) yields that target; multi-element arrays yield their
            // joined text (rejected by `is_valid_indirect_target`); unset or
            // empty arrays yield `None`.
            if matches!(sub, "@" | "*") {
                return self.parameter_operator_value(indirect_name);
            }
            let resolved = self.resolved_variable_name(base)?;
            let base_is_array = is_marked_var(&self.shell_state.env_vars, ARRAY_VARS, &resolved)
                || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved)
                || self.parameter_array_storage(&resolved).is_some();
            if base_is_array {
                return self.array_element_parameter_value(&format!("{resolved}[{sub}]"));
            }
            if sub == "0" {
                return self.shell_variable_value(&resolved);
            }
            return None;
        }
        self.indirect_source_scalar_value(indirect_name)
    }

    pub(in crate::executor) fn indirect_parameter_transform(
        &self,
        name: &str,
        transform: ParameterTransform,
    ) -> Option<String> {
        let indirect_name = name.strip_prefix('!')?;
        // VALID_INDIR_PARAM specials and positional digits
        // (subst.c:7839-7881 parameter_brace_find_indir): resolve t to
        // the parameter the source VALUE names, then apply the transform
        // to that parameter — `${!#@Q}` with $#=2 is `${2@Q}`. A
        // name-head read of `!#` sees no `#` variable, so the generic
        // path below would render an unset cell as `''`.
        if indirect_name.chars().all(|c| c.is_ascii_digit()) && !indirect_name.is_empty()
            || indirect_name.len() == 1 && matches!(indirect_name, "#" | "?" | "@" | "*")
        {
            let Some(t) = self.indirect_holder_target_name(indirect_name) else {
                return Some(String::new());
            };
            if !Self::is_valid_indirect_target(&t) {
                // `<t>: invalid variable name` is diagnosed by the
                // parameter-expansion error pre-scan.
                return Some(String::new());
            }
            let op = match transform {
                ParameterTransform::Quote => "Q",
                ParameterTransform::Escape => "E",
                ParameterTransform::Assignment => "A",
                ParameterTransform::Attributes => "a",
                ParameterTransform::KeyValueQuoted => "K",
                ParameterTransform::KeyValueSplit => "k",
                ParameterTransform::Prompt => "P",
                ParameterTransform::Upper => "U",
                ParameterTransform::UpperFirst => "u",
                ParameterTransform::Lower => "L",
            };
            return self.expand_braced_transform_parameter(&format!("{t}@{op}"));
        }
        let ref_name = indirect_name
            .strip_suffix("[@]")
            .or_else(|| indirect_name.strip_suffix("[*]"));
        if ref_name.is_none() {
            let target_name = self.indirect_holder_target_name(indirect_name)?;
            let target_name = &target_name;
            // GNU subst.c: parameter_brace_transform (8923) receives
            // the expansion's computed word as its value input, and
            // get_var_and_type (8529) independently resolves the
            // variable identity — for a nameref holder,
            // parameter_brace_expand_indir's ksh93 shortcut
            // (subst.c:7896-7903) makes that word the nameref cell's
            // stored string, i.e. the target NAME, so `${!nr@A}`
            // renders `tgt='tgt'`, not `tgt='hello'` (rubash#2712,
            // owner decision D2: replicate the GNU quirk). Every
            // other holder's word is the target's value, which the
            // paths below already read from the cell. Array/assoc
            // targets render from their cells (VT_ARRAYVAR /
            // VT_ARRAYMEMBER ignore the word), so the cell-string
            // value input applies only to scalar targets.
            let nameref_word = if is_shell_name(indirect_name) {
                self.nameref_target_name(indirect_name)
            } else {
                None
            };
            let scalar_target = !self.parameter_is_array_variable(target_name)
                && !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, target_name);
            if let (Some(word), true) = (nameref_word.as_deref(), scalar_target) {
                match transform {
                    ParameterTransform::Assignment => {
                        return Some(
                            self.scalar_assignment_transform_with_value(target_name, word),
                        );
                    }
                    ParameterTransform::KeyValueQuoted | ParameterTransform::KeyValueSplit => {
                        return Some(shell_reusable_quote(word));
                    }
                    ParameterTransform::Attributes => {}
                    _ => {
                        return Some(self.apply_parameter_transform_value(word, transform));
                    }
                }
            }
            if transform == ParameterTransform::Assignment {
                return Some(self.parameter_assignment_transform(target_name));
            }
            if transform == ParameterTransform::Attributes {
                return Some(self.parameter_attribute_transform(target_name));
            }
            if transform == ParameterTransform::KeyValueQuoted {
                return Some(self.parameter_key_value_transform(target_name, true));
            }
            if transform == ParameterTransform::KeyValueSplit {
                return Some(self.parameter_key_value_transform(target_name, false));
            }
            if matches!(target_name.as_str(), "@" | "*") {
                // rubash#4880: GNU parameter_brace_transform serializes indirect
                // positional `@`/`*` transforms with a literal space separator
                // regardless of IFS (including in assignment-RHS context).
                return Some(
                    self.shell_state
                        .positional_window()
                        .iter()
                        .map(|value| self.apply_parameter_transform_value(value, transform))
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            if matches!(target_name.as_str(), "#" | "?" | "-" | "$" | "!")
                || target_name.parse::<usize>().is_ok()
            {
                return Some(
                    self.parameter_error_value(target_name)
                        .map(|value| self.apply_parameter_transform_value(&value, transform))
                        .unwrap_or_default(),
                );
            }
            if let Some(array_name) = target_name
                .strip_suffix("[@]")
                .or_else(|| target_name.strip_suffix("[*]"))
            {
                // rubash#4880: indirect `arr[@]`/`arr[*]` transforms in scalar/RHS
                // expansion mirror direct braced array transforms.
                return Some(
                    self.parameter_array_storage(array_name)
                        .map(|value| {
                            let values = array_values(&value)
                                .into_iter()
                                .map(|value| {
                                    self.apply_parameter_transform_value(&value, transform)
                                })
                                .collect::<Vec<_>>();
                            if self.inside_assignment_rhs.get() {
                                values.join(&self.ifs_first_char_separator())
                            } else {
                                self.join_expanded_array_values(values, target_name)
                            }
                        })
                        .unwrap_or_default(),
                );
            }
            let value = self.array_element_parameter_value(target_name).or_else(|| {
                self.shell_state
                    .env_vars
                    .get(target_name)
                    .and_then(|value| {
                        // Cell type, not value text (rubash#755).
                        if self.parameter_is_array_variable(target_name) {
                            array_value_at(value, 0)
                        } else {
                            Some(value.clone())
                        }
                    })
            });
            // GNU parameter_brace_transform (subst.c:8927): an unset
            // parameter's word is NULL and the transform renders
            // nothing — `${!x@Q}` with an unset target is empty, not
            // the quoted-empty `''` a set-empty cell earns.
            return Some(match value {
                Some(value) => self.apply_parameter_transform_value(&value, transform),
                None => String::new(),
            });
        }
        let ref_name = ref_name?;
        // The source's own value: an env variable contributes its raw
        // storage text (the element computation below decodes it); any
        // other holder kind resolves through the shared holder
        // resolution (indirect_holder_target_name) — a positional,
        // special, or `name[sub]` source is a scalar, and a scalar's
        // value is its own raw form (rubash#2608).
        let raw_value_owned;
        let raw_value = match self.shell_state.env_vars.get(ref_name) {
            Some(value) => value,
            None => {
                raw_value_owned = self.indirect_holder_target_name(ref_name)?;
                &raw_value_owned
            }
        };
        // GNU subst.c:7883-7945 parameter_brace_expand_indir: t is the
        // dollar_at join of the source's ELEMENT VALUES (a scalar base
        // contributes its value as the sole element), and the transform
        // applies to the parameter t names. This arm previously used the
        // source's raw storage text AS the target name, so any real
        // array transformed the value of a variable named by storage
        // bytes — usually nothing (`${!a[@]@Q}` gave `''` for a=(x),
        // x="hi there"; GNU gives 'hi there') — rubash#1147. A source
        // with no elements yields no t: the indirect parameter is unset
        // and a value transform of it is empty (not `''`).
        let element_values = if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, ref_name) {
            self.parameter_array_storage(ref_name).map(|storage| {
                assoc_hash_ordered_values(
                    &storage,
                    assoc_nbuckets(&self.shell_state.env_vars, ref_name),
                )
            })
        } else if is_array_storage(raw_value) {
            Some(array_values(raw_value))
        } else {
            None
        };
        let target_name = match element_values {
            Some(values) if !values.is_empty() => values.join(" "),
            Some(_) => return Some(String::new()),
            None => raw_value.clone(),
        };
        let value = if let Some(array_expr) = target_name
            .strip_suffix("[@]")
            .or_else(|| target_name.strip_suffix("[*]"))
        {
            self.shell_state
                .env_vars
                .get(array_expr)
                .and_then(|value| array_value_at(value, 0))
                .unwrap_or_default()
        } else {
            self.shell_state
                .env_vars
                .get(&target_name)
                .and_then(|value| {
                    // Cell type, not value text (rubash#755).
                    if self.parameter_is_array_variable(&target_name) {
                        array_value_at(value, 0)
                    } else {
                        Some(value.clone())
                    }
                })
                .unwrap_or_default()
        };
        Some(self.apply_parameter_transform_value(&value, transform))
    }

    /// GNU pattern-word gate (rubash#3501): whether the pattern word of a
    /// `${...}` pattern operator must NOT be expanded, because the parameter
    /// word it would operate on is absent — and, for `#`/`%`, empty.
    ///
    /// Anchors (bash 5.3, subst.c):
    /// - `parameter_brace_patsub` (9362-9367) and `parameter_brace_casemod`
    ///   (9604-9608) both start with `if (value == 0) return NULL`: the
    ///   `getpattern` call — and with it any diagnostic from expanding the
    ///   pattern — never runs for an unset parameter. A set-but-empty value
    ///   still expands its pattern.
    /// - `parameter_brace_expand`'s `case '#': case '%':` (10320-10327)
    ///   breaks out before `parameter_brace_remove_pattern` when
    ///   `value == 0 || *value == '\0'`: removal additionally skips an
    ///   empty value.
    /// - The "value" is the parameter's expanded word. For `/` and
    ///   `^`/`,`/`~` the test is only `value == 0`, so a one-element list
    ///   holding "" is present (a quoted null) and DOES diagnose. For
    ///   `#`/`%` the test is `value == 0 || *value == '\0'` on the
    ///   JOINED word: one "" element joins to "" and is silent, while
    ///   two "" elements join to " " and diagnose (oracle-verified;
    ///   the first lane's "single '' still diagnoses" claim was wrong
    ///   for removal). List-shaped subjects are therefore gated on
    ///   the joined word for `#`/`%` and on list emptiness otherwise;
    ///   scalar-shaped ones on the string.
    ///
    /// `empty_is_silent` selects the gate: true for `#`/`%` (absent or
    /// empty), false for `/` and `^`/`,`/`~` (absent only). Callers return
    /// the empty expansion when this is true — every arm's skip-case
    /// result is "" — and expand the pattern otherwise.
    /// `quoted` is true when the `${}` expansion appears inside double
    /// quotes: GNU then marks a quoted-null LIST element QUOTED_NULL
    /// (subst.c:10133-10140 `temp` construction), so the removal gate's
    /// `*value == '\0'` test (subst.c:10320-10327) sees a non-empty word
    /// and expands the pattern — `"${a[*]#${-y}}"` with a=("") diagnoses
    /// where unquoted is silent (rubash#3581). Quoting only defeats the
    /// EMPTY half of the gate for list subjects (`@`, `*`, `name[@]`,
    /// `name[*]`); a scalar or element "" stays silent quoted or not
    /// (no QUOTED_NULL is produced), and an absent list stays silent
    /// either way.
    pub(in crate::executor) fn pattern_word_is_silent(
        &self,
        var_name: &str,
        empty_is_silent: bool,
        quoted: bool,
    ) -> bool {
        let list_empty_is_silent = empty_is_silent && !quoted;
        // Indirect (`!name`): the value word is the target's value word
        // (subst.c:7883 parameter_brace_expand_indir). A nameref holder's
        // value is the target NAME itself, never absent. A holder with no
        // entry at all is left to the existing flow — GNU reports
        // "invalid indirect expansion" there, not silence.
        if let Some(indirect_name) = var_name.strip_prefix('!') {
            if self.nameref_target_name(indirect_name).is_some() {
                return false;
            }
            // Resolve the holder to its target expression through the one
            // find_indir owner (GNU subst.c:7839 parameter_brace_find_indir):
            // a numeric holder reads $N with 0 meaning $0 (subst.c:3707
            // get_dollar_var_value), a special holder its own value, an
            // element holder the element's value, anything else the
            // variable of that name (rubash#3784: `${!00^}` adjudicated a
            // literal `!00` cell instead of the parameter $0 names).
            let target_owned;
            let target_expr: &str = match self.indirect_holder_target_name(indirect_name) {
                Some(value) => {
                    target_owned = value;
                    &target_owned
                }
                None => return false,
            };
            if let Some(array_name) = target_expr
                .strip_suffix("[@]")
                .or_else(|| target_expr.strip_suffix("[*]"))
            {
                return self.pattern_subject_array_word_is_empty(array_name, list_empty_is_silent);
            }
            let values = self.indirect_target_values(target_expr);
            if values.is_empty() {
                return true;
            }
            return empty_is_silent && values.iter().all(|value| value.is_empty());
        }
        // `@` / `*`: the value word is the positional list. An empty list
        // is absent for every operator. For `#`/`%` the gate reads the
        // JOINED word (subst.c:10320): one "" element joins to "" and is
        // silent, two "" elements join to " " and diagnose. For `/` and
        // casemod the value is present whenever the list is non-empty.
        if matches!(var_name, "@" | "*") {
            let window = self.shell_state.positional_window();
            return window.is_empty()
                || (list_empty_is_silent && window.len() == 1 && window[0].is_empty());
        }
        // Single-char specials. "0" is special AND numeric, so this must
        // precede the numeric arm (subst.c:9837 VALID_SPECIAL_LENGTH_PARAM).
        // Only `$!` with no async pid has a NULL word in GNU; the rest
        // always have one, so the patsub/casemod gate skips only `!`.
        if is_special_parameter_name(var_name) {
            let value = self.expand_parameter_named_value(var_name);
            return if empty_is_silent {
                value.is_empty()
            } else {
                var_name == "!" && value.is_empty()
            };
        }
        // Single positional parameter.
        if let Ok(index) = var_name.parse::<usize>() {
            return match self
                .shell_state
                .positional_window()
                .get(index.saturating_sub(1))
            {
                None => true,
                Some(value) => empty_is_silent && value.is_empty(),
            };
        }
        // Array element (`name[sub]`): `@`/`*` subscripts never resolve
        // here (array_element_parameter_value_uncached returns None for
        // them), so a Some value is a real element.
        if let Some(value) = self.array_element_parameter_value(var_name) {
            return empty_is_silent && value.is_empty();
        }
        // Whole array (`name[@]` / `name[*]`): gate on the parameter
        // WORD — the joined value word GNU's removal gate reads. A
        // scalar base is a one-element list, so `${x[@]...}` with x=""
        // joins to "" and is silent for `#`/`%`, while it still
        // expands its pattern for `/` and casemod (value is present).
        if let Some(array_name) = var_name
            .strip_suffix("[@]")
            .or_else(|| var_name.strip_suffix("[*]"))
        {
            return self.pattern_subject_array_word_is_empty(array_name, list_empty_is_silent);
        }
        // A subscripted reference the element fetch could not resolve is
        // an absent value word.
        if parse_array_subscript(var_name).is_some() {
            return true;
        }
        // Plain scalar (namerefs included: parameter_pattern_scalar_value
        // resolves them, and a bare array name reads element [0]).
        if is_shell_name(var_name) {
            return match self.parameter_pattern_scalar_value(var_name) {
                None => true,
                Some(value) => empty_is_silent && value.is_empty(),
            };
        }
        // Anything else keeps the existing flow (exotic names the arms do
        // not resolve reach their own diagnostics elsewhere).
        false
    }

    /// The element list of `array_name` (a `[@]`/`[*]` subject): None
    /// when there is no storage at all (absent word); otherwise the
    /// elements in order. Mirrors `array_base_element_values`
    /// (arrays/executor.rs) — a scalar base contributes its whole
    /// string as one element. The storage string itself IS the scalar
    /// value (arrays store "(...)" / prefixed forms, handled above),
    /// so it is used directly: `array_values("")` would collapse a
    /// scalar "" to `[]`, losing the present-but-empty word.
    fn pattern_subject_array_values(&self, array_name: &str) -> Option<Vec<String>> {
        let storage = self.parameter_array_storage(array_name)?;
        let resolved = self
            .resolved_variable_name(array_name)
            .unwrap_or_else(|| array_name.to_string());
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
            Some(assoc_hash_ordered_values(
                &storage,
                assoc_nbuckets(&self.shell_state.env_vars, &resolved),
            ))
        } else if self.parameter_is_array_variable(array_name) {
            Some(array_values(&storage))
        } else {
            Some(vec![storage])
        }
    }

    /// Whether the parameter WORD of a `[@]`/`[*]` subject is absent —
    /// or, for `#`/`%` (`empty_is_silent`), empty. GNU's removal gate
    /// reads the JOINED value word (subst.c:10320-10327): a one-element
    /// list holding "" joins to "" and is silent, while two "" elements
    /// join to " " and diagnose (oracle-verified). patsub/casemod only
    /// test `value == 0`, so they need just the absent case.
    fn pattern_subject_array_word_is_empty(&self, array_name: &str, empty_is_silent: bool) -> bool {
        match self.pattern_subject_array_values(array_name) {
            None => true,
            Some(values) => {
                values.is_empty() || (empty_is_silent && values.len() == 1 && values[0].is_empty())
            }
        }
    }

    pub(in crate::executor) fn expand_parameter_pattern_removal(
        &self,
        var_name: &str,
        pattern: &str,
        operation: PatternRemoval,
        quoted: bool,
    ) -> Option<String> {
        // GNU get_var_and_type (subst.c:8529-8545): for a `!` varname the
        // removal subject resolves through parameter_brace_find_indir, so
        // the `%`/`#` operator applies to the parameter the SOURCE VALUE
        // names — `${!#%*}` with $#=3 is `${3%*}` — and the subst.c:10320
        // absent/empty gate reads THAT parameter's value, not the holder
        // name (rubash#3784). Guarded to the special/positional source
        // family the sibling indirect entries already own; a plain
        // `!name` source keeps the indirect_pattern_removal route.
        if let Some(indirect_name) = var_name.strip_prefix('!') {
            let special_or_numeric = indirect_name.len() == 1
                && matches!(indirect_name, "#" | "?" | "@" | "*")
                || !indirect_name.is_empty() && indirect_name.chars().all(|c| c.is_ascii_digit());
            if special_or_numeric {
                let Some(t) = self.indirect_holder_target_name(indirect_name) else {
                    return Some(String::new());
                };
                if !Self::is_valid_indirect_target(&t) {
                    // `<t>: invalid variable name` is diagnosed by the
                    // parameter-expansion error pre-scan.
                    return Some(String::new());
                }
                return self.expand_parameter_pattern_removal(&t, pattern, operation, quoted);
            }
        }
        // Plain scalar fast path: fetch the scalar value ONCE (combining the
        // absent/empty silence check and the value lookup), borrow plain ASCII
        // patterns without cloning, and skip the `extglob` shopt lookup when
        // the expanded pattern contains no `(`.
        if is_shell_name(var_name) {
            let Some(value) = self.parameter_pattern_scalar_value(var_name) else {
                return Some(String::new());
            };
            if value.is_empty() {
                return Some(String::new());
            }
            let pattern: std::borrow::Cow<'_, str> = if pattern.bytes().all(|b| {
                (b.is_ascii_graphic() || b == b' ')
                    && !matches!(b, b'\'' | b'"' | b'$' | b'{' | b'}' | b'\\' | b'`' | b'~')
            }) {
                std::borrow::Cow::Borrowed(pattern)
            } else {
                std::borrow::Cow::Owned(self.expand_parameter_pattern_word(pattern))
            };
            let extglob = pattern.as_bytes().contains(&b'(') && self.extglob_enabled();
            return Some(remove_parameter_pattern(
                &value, &pattern, operation, extglob,
            ));
        }

        // GNU subst.c:10320-10327 (`case '#': case '%':`): removal skips
        // the pattern expansion entirely when the parameter word is absent
        // or empty (rubash#3501). Quoted, a list subject's QUOTED_NULL
        // element keeps the word non-empty (rubash#3581).
        let silent = self.pattern_word_is_silent(var_name, true, quoted);
        if silent {
            return Some(String::new());
        }
        let pattern = self.expand_parameter_pattern_word(pattern);
        if matches!(var_name, "@" | "*") {
            // GNU string_list_dollar_star / string_list_dollar_at
            // (subst.c:2902-3000): `*` joins on IFS[0] — a set-empty IFS
            // concatenates (`d=${*#}` under IFS= stores `12`, star9),
            // while `@` space-joins except under PF_ASSIGNRHS, where it
            // joins on IFS[0] too (subst.c:2975-3000).
            let result = self
                .shell_state
                .positional_window()
                .iter()
                .map(|value| {
                    remove_parameter_pattern(value, &pattern, operation, self.extglob_enabled())
                })
                .collect::<Vec<_>>()
                .join(&self.positional_transform_separator(var_name));
            return Some(result);
        }

        if is_special_parameter_name(var_name) {
            return Some(remove_parameter_pattern(
                &self.expand_parameter_named_value(var_name),
                &pattern,
                operation,
                self.extglob_enabled(),
            ));
        }

        if let Ok(index) = var_name.parse::<usize>() {
            return Some(
                self.shell_state
                    .positional_window()
                    .get(index.saturating_sub(1))
                    .map(|value| {
                        remove_parameter_pattern(value, &pattern, operation, self.extglob_enabled())
                    })
                    .unwrap_or_default(),
            );
        }

        if let Some(value) = self.array_element_parameter_value(var_name) {
            return Some(remove_parameter_pattern(
                &value,
                &pattern,
                operation,
                self.extglob_enabled(),
            ));
        }

        if let Some(array_name) = var_name
            .strip_suffix("[@]")
            .or_else(|| var_name.strip_suffix("[*]"))
        {
            return Some(
                self.parameter_array_storage(array_name)
                    .map(|value| {
                        let values = array_values(&value)
                            .into_iter()
                            .map(|value| {
                                remove_parameter_pattern(
                                    &value,
                                    &pattern,
                                    operation,
                                    self.extglob_enabled(),
                                )
                            })
                            .collect::<Vec<_>>();
                        self.join_expanded_array_values(values, var_name)
                    })
                    .unwrap_or_default(),
            );
        }

        if is_shell_name(var_name) {
            let value = self
                .parameter_pattern_scalar_value(var_name)
                .unwrap_or_default();
            return Some(remove_parameter_pattern(
                &value,
                &pattern,
                operation,
                self.extglob_enabled(),
            ));
        }

        None
    }

    /// nocasematch shopt state for pattern substitution (GNU subst.c applies
    /// FNMATCH_IGNCASE in match_upattern when nocasematch is set).
    pub(in crate::executor) fn nocasematch_enabled(&self) -> bool {
        crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "nocasematch")
    }

    /// extglob shopt state for pattern removal (GNU subst.c match_upattern
    /// passes FNM_EXTMATCH when the extglob option is on).
    pub(in crate::executor) fn extglob_enabled(&self) -> bool {
        crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extglob")
    }

    pub(in crate::executor) fn parameter_pattern_scalar_value(&self, name: &str) -> Option<String> {
        if is_special_parameter_name(name) {
            return Some(dequote_storage_marks(
                &self.expand_parameter_named_value(name),
            ));
        }

        if let Some(value) = self.dynamic_parameter_value(name) {
            return Some(dequote_storage_marks(&value));
        }

        let resolved = self.resolved_variable_name(name)?;
        // GNU subst.c: a nameref cell that is an array reference names the
        // element, not a variable literally called "arr[i]" — resolve it
        // through the array element path (nameref9.sub ${f/x/X} with
        // f -> arr[1]).
        if parse_array_subscript(&resolved).is_some() {
            return self
                .array_element_parameter_value(&resolved)
                .map(|value| dequote_storage_marks(&value));
        }
        let value = self.shell_state.env_vars.get(&resolved)?;
        // GNU subst.c resolves a bare array name to one element, not the whole
        // array (get_var_and_type -> VT_ARRAYVAR): associative arrays read key
        // "0" (assoc_cell), indexed arrays read element [0] (array_cell). Expanding
        // the raw storage marker here leaks ([FOO]=BAR) where GNU prints the
        // element value or empty when key "0" is absent.
        // A missing element is NOT an empty element: GNU get_string_value
        // yields no value for an array whose [0] (assoc: key "0") does not
        // exist, so the expansion behaves like an unset parameter —
        // `${a@Q}` with a=() produces zero words, while a=("") produces
        // the quoted empty string `''` (rubash#1112). Returning None here
        // preserves that distinction; every caller maps None to "" for
        // the value-only operations (pattern removal, case mods), where
        // absent and empty are indistinguishable in GNU too.
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
            return assoc_value_at(value, "0").map(|value| dequote_storage_marks(&value));
        }

        if is_marked_var(&self.shell_state.env_vars, ARRAY_VARS, &resolved) {
            return array_value_at(value, 0)
                .or_else(|| assoc_value_at(value, "0"))
                .map(|value| dequote_storage_marks(&value));
        }

        Some(dequote_storage_marks(value))
    }

    pub(in crate::executor) fn expand_parameter_pattern_word(&self, pattern: &str) -> String {
        // rubash#281 (rubash#117 whitelist): a pattern whose every byte is
        // printable ASCII and outside `'"${}\`` carries no quote, expansion,
        // escape or sentinel syntax — every step below (the unclosed-quote
        // gate, quote masking, `${}` slotting, anchor marking, quote
        // decoding, the embedded-parameter walk and the marker replaces) is
        // the identity on such input, so the result is the pattern verbatim.
        // One clone replaces ~8 String builds plus a full walker pass, which
        // the pattern removals pay once per `${a#pat}` fragment.
        if pattern.bytes().all(|b| {
            (b.is_ascii_graphic() || b == b' ')
                && !matches!(b, b'\'' | b'"' | b'$' | b'{' | b'}' | b'\\' | b'`' | b'~')
        }) {
            return pattern.to_string();
        }
        // rubash#3501/#4039: a pattern word is an operator-word family and
        // must re-root the pending diagnostic raw at its own text, like the
        // operator-word entries in parameter_words.rs do. Without this the
        // embedded walker's fragment arm rebuilds the citation from slot 0
        // of the still-live OUTER word record and cites the whole outer
        // word for a bad fragment nested in the pattern.
        crate::executor::expand_word::with_pending_diagnostic_raw(pattern, false, || {
            // GNU parse.y parse_matched_pair: an unclosed quote inside the
            // ${...} word is an EOF syntax error, so expansion aborts the
            // command (`${c%' z'}` is fine; `${c%\' z'}` leaves an unclosed '
            // after the escaped quote and the whole command fails).
            if let Some(quote) = unclosed_pattern_quote(pattern) {
                eprintln!(
                    "{}unexpected EOF while looking for matching `{}'",
                    self.diagnostic_prefix(),
                    quote
                );
                self.shell_state.arithmetic_fatal_error.set(true);
                self.shell_state.arithmetic_expansion_error.set(true);
                return String::new();
            }
            // Decode quotes before embedded expansion so quoted glob
            // metacharacters stay marked, but mask nested braced parameters
            // first so the decoder does not tag glob chars inside an inner
            // expansion (keeps ? a glob in the inner removal).
            let mut masked = String::with_capacity(pattern.len());
            let mut slots: Vec<String> = Vec::new();
            // GNU subst.c: a double-quoted span in a pattern word expands its
            // substitutions with quoting live, so the OUTPUT chars carry CTLESC
            // (`"${x//"$p"/!}"` with p='*' matches a literal `*`, and `p='\'`
            // matches a literal `\` — an unquoted `$p` instead feeds a live
            // escape to the matcher). The shared embedded expander strips the
            // marker context, so expand the span here and emit every output
            // char literal-marked through the slot mechanism below.
            // GNU subst.c:5681 getpattern -> expand_string_for_pat: an unquoted
            // leading tilde in a pattern word undergoes tilde expansion, and the
            // expanded prefix is quoted as literal characters for glob matching
            // (`HOME=/tmp; x=/tmp/a; ${x/~/Y}` -> `Y/a`, `${x#~/}` -> `a`).
            let effective_pattern = if pattern.starts_with('~') {
                if let Some((prefix, rest)) = crate::expand::tilde::tilde::tilde_prefix_split(
                    pattern,
                    &self.shell_state.env_vars,
                ) {
                    let mut marked = String::new();
                    crate::executor::parameter_decode::push_literal_pattern_str(
                        &mut marked,
                        &prefix,
                    );
                    slots.push(marked);
                    masked.push(crate::executor::markers::IFS_GLUE);
                    masked.push_str(&(slots.len() - 1).to_string());
                    rest
                } else {
                    pattern
                }
            } else {
                pattern
            };
            let pre_masked = mask_quoted_pattern_spans(effective_pattern, self, &mut slots);
            // rubash#4653: mask unquoted `${...}`, `$(...)`, and `` `...` ``
            // units into `slots` before `decode_parameter_pattern_quotes` runs
            // so quotes/backslashes inside an inner command substitution are
            // not decoded as the pattern's own quotes, while single-quoted
            // (`'...'` / `$'...'`) and backslash-escaped spans pass through
            // untouched so `'${x}'` stays literal.
            let pre_chars: Vec<char> = pre_masked.chars().collect();
            let mut idx = 0usize;
            while idx < pre_chars.len() {
                let ch = pre_chars[idx];
                if ch == '$' && pre_chars.get(idx + 1) == Some(&'\'') {
                    masked.push(ch);
                    masked.push('\'');
                    idx += 2;
                    while idx < pre_chars.len() {
                        let sc = pre_chars[idx];
                        masked.push(sc);
                        idx += 1;
                        if sc == '\\' && idx < pre_chars.len() {
                            masked.push(pre_chars[idx]);
                            idx += 1;
                            continue;
                        }
                        if sc == '\'' {
                            break;
                        }
                    }
                    continue;
                }
                if ch == '\'' {
                    masked.push(ch);
                    idx += 1;
                    while idx < pre_chars.len() {
                        let sc = pre_chars[idx];
                        masked.push(sc);
                        idx += 1;
                        if sc == '\'' {
                            break;
                        }
                    }
                    continue;
                }
                if ch == '\\' && idx + 1 < pre_chars.len() {
                    masked.push(ch);
                    masked.push(pre_chars[idx + 1]);
                    idx += 2;
                    continue;
                }
                if ch == '$' && pre_chars.get(idx + 1) == Some(&'(') {
                    if let Some(end) =
                        crate::lexer::skip_parenthesized_unit_corrected(&pre_chars, idx + 1)
                    {
                        slots.push(pre_chars[idx..end].iter().collect());
                        masked.push(crate::executor::markers::IFS_GLUE);
                        masked.push_str(&(slots.len() - 1).to_string());
                        idx = end;
                        continue;
                    }
                }
                if ch == '$' && pre_chars.get(idx + 1) == Some(&'{') {
                    let after: String = pre_chars[idx + 2..].iter().collect();
                    if let Some(end_chars) = matching_parameter_brace(&after)
                        .and_then(|end| after.get(..end))
                        .map(|prefix| prefix.chars().count())
                    {
                        slots.push(pre_chars[idx..idx + 2 + end_chars + 1].iter().collect());
                        masked.push(crate::executor::markers::IFS_GLUE);
                        masked.push_str(&(slots.len() - 1).to_string());
                        idx += 2 + end_chars + 1;
                        continue;
                    }
                }
                if ch == '`' {
                    let start = idx;
                    idx += 1;
                    let mut closed = false;
                    while idx < pre_chars.len() {
                        let bt = pre_chars[idx];
                        idx += 1;
                        if bt == '\\' && idx < pre_chars.len() {
                            idx += 1;
                            continue;
                        }
                        if bt == '`' {
                            closed = true;
                            break;
                        }
                    }
                    if closed {
                        slots.push(pre_chars[start..idx].iter().collect());
                        masked.push(crate::executor::markers::IFS_GLUE);
                        masked.push_str(&(slots.len() - 1).to_string());
                    } else {
                        masked.extend(pre_chars[start..idx].iter());
                    }
                    continue;
                }
                masked.push(ch);
                idx += 1;
            }

            // GNU subst.c: an escaped anchor char `\%` or `\#` in a pattern
            // substitution pattern is a literal character, not a suffix/prefix
            // anchor. `decode_parameter_pattern_quotes` strips the backslash and
            // leaves a bare `%`/`#` which `replace_parameter_pattern` would
            // misinterpret as an anchor (subst.c parameter_brace_patsub:9451-
            // 9465). Mark the escaped anchor with \x11 so the backslash survives
            // as a glob escape (`\%`) after the final `.replace(crate::executor::markers::CTLESC, "\\")`,
            // routing through the glob matcher for a literal match instead of
            // the anchor fast path. Only mark backslashes that are not
            // themselves escaped (`\\%` keeps `\\` for the decoder).
            let masked = mark_escaped_pattern_anchors(&masked);

            let decoded = decode_parameter_pattern_quotes(&masked)
                .replace(crate::executor::markers::QUOTED_WORD_PREFIX, "");

            let mut restored = String::with_capacity(decoded.len());
            let mut rest = decoded.as_str();
            while let Some(pos) = rest.find(crate::executor::markers::IFS_GLUE) {
                restored.push_str(&rest[..pos]);
                let digits: String = rest[pos + 1..]
                    .chars()
                    .take_while(|ch| ch.is_ascii_digit())
                    .collect();
                if digits.is_empty() {
                    restored.push(crate::executor::markers::IFS_GLUE);
                    rest = &rest[pos + 1..];
                    continue;
                }
                let index: usize = digits.parse().unwrap_or(0);
                if let Some(slot) = slots.get(index) {
                    restored.push_str(slot);
                }
                rest = &rest[pos + 1 + digits.len()..];
            }
            restored.push_str(rest);

            // \x18 is the literal-backslash marker from decode_parameter_pattern_quotes,
            // but expand_embedded_parameters_preserving_escaped_single_quotes treats \x18
            // as a double-quote marker and converts it to `"`.  Protect it by mapping
            // to \x14 (which the expander preserves as a literal backslash) and restore
            // after expansion so the pattern matcher sees the correct marker.
            let protected = restored.replace(
                crate::executor::markers::PATTERN_LITERAL_BACKSLASH,
                crate::executor::markers::DATA_BACKSLASH_STR,
            );
            let expanded =
                crate::executor::expand_braced_replacement::with_no_split_dollar_star(|| {
                    // GNU expand_string_for_pat (subst.c:4518): a pattern word
                    // expands with expand_no_split_dollar_star set — an unquoted
                    // `$*` inside the pattern takes string_list_dollar_star
                    // (null-IFS concatenation, subst.c:3048), not the dollar_at
                    // ' '-join + W_SPLITSPACE treatment of a split context.
                    self.expand_embedded_parameters_preserving_escaped_single_quotes(&protected)
                });

            // Quoted glob metacharacters remain pattern literals. Preserve the
            // escape for the parameter matcher instead of exposing a raw marker.
            // rubash#4421: the walk carries an unquoted source `\`` as the
            // DATA_BACKTICK carrier (embedded_parameters.rs, the `\` arm that
            // suppresses the old-style command substitution). Every other
            // boundary decodes that carrier; the pattern tail must too — GNU's
            // getpattern (subst.c:5681 -> expand_string_for_pat subst.c:4507 ->
            // quote_string_for_globbing pathexp.c:212) drops the CTLESC on a
            // non-glob-special escaped char, so the matcher sees a bare ` and
            // `${v#\`}` / `${v//\`/rep}` match it.
            expanded
                .replace(crate::executor::markers::CTLESC, "\\")
                .replace(crate::executor::markers::DATA_BACKTICK, "`")
                .replace(crate::executor::markers::DATA_DOLLAR, "$")
                .replace(
                    crate::executor::markers::DATA_BACKSLASH,
                    crate::executor::markers::PATTERN_LITERAL_BACKSLASH_STR,
                )
        })
    }

    /// The key of an associative-array subscript, expanded through the one
    /// shared `expand_subscript_string` pass (`subscript_expansion.rs`) that
    /// the arithmetic path also uses, so `${A[key]=v}`, `A[key]=v` and
    /// `(( A[key] ))` always agree.
    pub(in crate::executor) fn assoc_subscript_key(&self, key: &str) -> String {
        // A `\x1d` marker is the lexer's wholly-double-quoted word bookkeeping
        // and never part of the key text.
        // rubash#2595: the error pre-scan already resolved this subscript
        // (its evaluating fetch) — reuse the resolved text instead of
        // re-executing it; the real expansion reads the element live.
        // Out of scope (pre-scan) a resolution is PEEKED, not consumed:
        // identical fragments share the scan's single evaluation, and
        // the entry stays for the real expansion. In scope (real
        // expansion) it is CONSUMED: each fragment's fetch takes
        // exactly one entry, so a later identical fragment re-expands
        // — GNU evaluates the substitution once per fragment.
        let in_word_scope = crate::executor::expand_braced_indices::word_ctx_active();
        let carried = if in_word_scope {
            crate::executor::expand_braced_indices::scan_carry_take(key)
        } else {
            crate::executor::expand_braced_indices::scan_carry_peek(key)
        };
        let expanded = match carried {
            Some(expanded) => expanded,
            None => {
                let writes_before =
                    crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
                        .with(|w| w.borrow().len());
                let expanded = self.expand_subscript_string(key);
                // Only carry a pre-scan resolution the real expansion
                // may replay: no deferred writes were queued during the
                // resolution (a `$((i++))` inside the subscript must be
                // re-evaluated, not replayed from stale text), and the
                // raw text is carryable (no `$?`, no reference to a
                // simulated bind). A real-expansion fetch never stores:
                // its re-expansion belongs to this fragment alone.
                if !in_word_scope
                    && crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
                        .with(|w| w.borrow().len())
                        == writes_before
                    && crate::executor::expand_braced_indices::scan_carry_may_store(key)
                {
                    crate::executor::expand_braced_indices::scan_carry_store(key, expanded.clone());
                }
                expanded
            }
        };
        expanded.trim_matches(STORAGE_WORD_PREFIX).to_string()
    }

    pub(in crate::executor) fn apply_array_element_parameter_assignment(
        &mut self,
        expression: &str,
        value: String,
    ) -> bool {
        let Some((array_name, key)) = parse_array_subscript(expression) else {
            return false;
        };
        let Some(array_name) = self.resolved_variable_name(array_name) else {
            return false;
        };
        let array_name = array_name.as_str();
        if !is_shell_name(array_name)
            || is_marked_var(&self.shell_state.env_vars, READONLY_VARS, array_name)
            || is_live_noassign_bash_array(&self.shell_state.env_vars, array_name)
        {
            return false;
        }

        // Integer/uppercase/lowercase attributes transform the stored value
        // exactly like the declare assignment path does (arrayfunc.c). This
        // applies to both indexed and associative arrays.
        let value = if is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, array_name) {
            match self.eval_arithmetic_expansion_value(&value) {
                Some(evaluated) => evaluated.to_string(),
                None => value,
            }
        } else {
            value
        };
        let value = if is_marked_var(&self.shell_state.env_vars, UPPERCASE_VARS, array_name) {
            crate::locale::simple_uppercase(&value)
        } else if is_marked_var(&self.shell_state.env_vars, LOWERCASE_VARS, array_name) {
            crate::locale::simple_lowercase(&value)
        } else {
            value
        };

        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, array_name) {
            let key = self.assoc_subscript_key(key);
            let current = self
                .shell_state
                .env_vars
                .get(array_name)
                .cloned()
                .unwrap_or_default();
            let mut entries = assoc_entries(&current);
            if let Some((_, entry_value)) = entries
                .iter_mut()
                .rev()
                .find(|(entry_key, _)| entry_key == &key)
            {
                *entry_value = value;
            } else {
                entries.push((key, value));
            }
            // Typed-cell sync (rubash#616 follow-up): `entries` is the exact
            // key list the render folds, so the structured assoc cell is
            // synced from the same list before the render consumes it. GNU
            // subst.c:7966 parameter_brace_expand_rhs runs the `${A[k]=v}`
            // assignment through subst.c:8145 assign_array_element ->
            // arrayfunc.c:262 bind_array_variable -> assoc.c:68 assoc_insert,
            // one assoc table, so the O(1) `${A[k]}` / `${#A[@]}` cell
            // (assoc.c:120 assoc_reference) can never stay stale behind the
            // mirror.
            sync_typed_assoc_array(&mut self.shell_state.variables, array_name, &entries);
            self.shell_state
                .env_vars
                .insert(array_name.to_string(), format_assoc_storage(entries));
            return true;
        }

        // GNU evaluates indexed-array subscripts arithmetically at assignment
        // time (subst.c/eval_arith_subscript): ${a[$(echo 42)]=x} lands at
        // index 42 instead of being dropped as an unparseable literal key.
        // The @ and * subscripts are expansion operators, not arithmetic
        // operands, and keep their existing handling. The subscript here is
        // the raw ${} inner text, so it receives its single
        // expand_subscript_string pass (Raw) and the product is evaluated
        // under no-expand rules — a surviving $name/$(...) is "operand
        // expected" (expr.c evalerror), not a silent drop.
        let resolved = self.resolve_array_subscript(SubscriptSource::Raw(key));
        if matches!(resolved.as_str(), "@" | "*") || resolved.trim().is_empty() {
            return false;
        }
        let index = match self.eval_indexed_subscript_expression(&resolved, false) {
            Some(index) => index,
            None => {
                self.report_indexed_subscript_error_unless_nounset(&resolved);
                // A nounset trap already set the fatal status and raised the
                // abort — skip the generic fatal flags below (rubash#639).
                if self.raise_nounset_subscript_abort() {
                    return false;
                }
                // Runs during word expansion of a pending command: the
                // evalerror DISCARDs the command itself
                // (eval_indexed_subscript_deferred documents the model).
                self.shell_state.arithmetic_expansion_error.set(true);
                self.shell_state.arithmetic_fatal_error.set(true);
                return false;
            }
        };
        let Ok(index) = usize::try_from(index) else {
            return false;
        };

        let current = self
            .shell_state
            .env_vars
            .get(array_name)
            .cloned()
            .unwrap_or_default();
        let mut entries = indexed_array_entries(&current);
        entries.insert(index, value);
        // Typed-cell sync (rubash#616 follow-up), symmetric with the assoc
        // leg above: GNU subst.c:7966 parameter_brace_expand_rhs runs the
        // `${a[i]=v}` assignment through subst.c:8145 assign_array_element ->
        // arrayfunc.c:334 assign_array_element -> arrayfunc.c:262
        // bind_array_variable -> array.c array_insert, so the ARRAY object
        // the O(1) `${#a[@]}` / `${a[i]}` fast paths read (subst.c:7533
        // array_num_elements, array.h:121 num_elements) is the same one this
        // mirror render projects. Without the sync the structured cell kept
        // the pre-assignment length and `${#a[@]}` reported the old count.
        sync_typed_indexed_array(&mut self.shell_state.variables, array_name, &entries);
        self.shell_state.env_vars.insert(
            array_name.to_string(),
            format_indexed_array_storage(entries),
        );
        mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, array_name);
        true
    }
}

/// Replace `\%` with `\x11%` and `\#` with `\x11#` for backslashes that are
/// not themselves escaped, so the escape survives `decode_parameter_pattern_quotes`
/// and the final `\x11 → \\` restoration produces `\%`/`\#` (a glob literal)
/// instead of a bare `%`/`#` (which `replace_parameter_pattern` would treat
/// as a suffix/prefix anchor).
fn mark_escaped_pattern_anchors(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut output = String::with_capacity(pattern.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                '\\' => {
                    output.push('\\');
                    output.push('\\');
                    i += 2;
                }
                '%' | '#' => {
                    output.push(crate::executor::markers::CTLESC);
                    output.push(chars[i + 1]);
                    i += 2;
                }
                _ => {
                    output.push(chars[i]);
                    i += 1;
                }
            }
        } else {
            output.push(chars[i]);
            i += 1;
        }
    }
    output
}

/// Scan a pattern word for a single/double quote that never closes.
/// Mirrors the quote tracking GNU's parse_matched_pair performs while
/// finding the `}` of `${...}` (parse.y:3877-3912): a backslash escapes its
/// successor only OUTSIDE quotes; inside a double-quoted span it escapes
/// only the dquote escapables `$ ` " \ newline` (parse.y:3992 LEX_PASSNEXT
/// via the dquote recursion — any other `\x` pair is two literal bytes);
/// inside a single-quoted span a backslash is LITERAL data and only the
/// closing `'` ends the span. The escape-anywhere rule read the closing
/// quote of `${_word%'\'}` as escaped (scop/bash-completion:277,
/// `_comp_dequote_incomplete`), reported an unclosed `'`, and aborted every
/// sourcing of the library (wt56-bash-completion-syntax; release run
/// 38404767765 J6/P3-S4/P4-S1/P8-S4).
fn unclosed_pattern_quote(pattern: &str) -> Option<char> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let chars: Vec<char> = pattern.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        index += 1;
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            // Single-quote span: literal context — nothing is escapable.
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
            }
            // Double-quote span: only the dquote escapables are escaped.
            Some('"') => {
                if ch == '\\' {
                    if matches!(chars.get(index), Some('$' | '`' | '"' | '\\' | '\n')) {
                        escaped = true;
                    }
                } else if ch == '"' {
                    quote = None;
                }
            }
            // Unquoted: a backslash quotes the next byte.
            None => match ch {
                '\\' => escaped = true,
                '\'' => quote = Some('\''),
                '"' => quote = Some('"'),
                // `$'...'` ANSI-C word (parse.y:3992 LEX_PASSNEXT via
                // P_ALLOWESC): backslash escapes live inside it and the
                // closing `'` ends the unit. scop/bash-completion's nquote
                // shapes (`${v/$'\''/$'\''}`, bash tests nquote2.sub:20-23)
                // are complete units here, not an unterminated `'` span
                // (GNU bash 5.3.0 prints `'  |  '` for every row; WSL probe
                // 2026-10-13).
                '$' if chars.get(index) == Some(&'\'') => {
                    index += 1;
                    while index < chars.len() {
                        let unit_ch = chars[index];
                        index += 1;
                        if unit_ch == '\\' {
                            index += 1;
                        } else if unit_ch == '\'' {
                            break;
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    quote
}

#[cfg(test)]
mod pattern_tilde_expansion_tests {
    use crate::executor::Executor;

    #[test]
    fn leading_unquoted_tilde_expands_literally_in_pattern_words() {
        let mut exec = Executor::new();
        exec.shell_state
            .env_vars
            .insert("HOME".to_string(), "/tmp".to_string());
        exec.shell_state
            .env_vars
            .insert("x".to_string(), "/tmp/ab".to_string());

        // Plain patsub and prefix/suffix removal expand leading unquoted `~`.
        assert_eq!(
            exec.expand_braced_replacement_parameter("x/~/Y").as_deref(),
            Some("Y/ab")
        );
        assert_eq!(exec.expand_parameter_pattern_word("~/"), r"\/\t\m\p/");
        // Anchored `#~` / `%~` and quoted/escaped tilde do not expand.
        assert_eq!(
            exec.expand_braced_replacement_parameter("x/#~/Y")
                .as_deref(),
            Some("/tmp/ab")
        );
        assert_eq!(
            exec.expand_braced_replacement_parameter(r#"x/"~"/Y"#)
                .as_deref(),
            Some("/tmp/ab")
        );
        assert_eq!(
            exec.expand_braced_replacement_parameter("x/'~'/Y")
                .as_deref(),
            Some("/tmp/ab")
        );
        assert_eq!(
            exec.expand_braced_replacement_parameter(r"x/\~/Y")
                .as_deref(),
            Some("/tmp/ab")
        );

        // Glob metacharacters in HOME are literal-marked, not wildcards.
        exec.shell_state
            .env_vars
            .insert("HOME".to_string(), "/a*b".to_string());
        exec.shell_state
            .env_vars
            .insert("z".to_string(), "/a*b/c".to_string());
        exec.shell_state
            .env_vars
            .insert("z2".to_string(), "/axb/c".to_string());
        assert_eq!(
            exec.expand_braced_replacement_parameter("z/~/Y").as_deref(),
            Some("Y/c")
        );
        assert_eq!(
            exec.expand_braced_replacement_parameter("z2/~/Y")
                .as_deref(),
            Some("/axb/c")
        );
    }
}
