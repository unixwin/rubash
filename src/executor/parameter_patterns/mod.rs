mod pattern_word;

use super::*;
use crate::executor::markers::DATA_DOLLAR;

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
#[inline]
fn has_storage_marks(value: &str) -> bool {
    value
        .bytes()
        .any(|b| matches!(b, 0x14 | 0x17 | 0x18 | 0x1A | 0x1F | 0xEE))
}

fn dequote_storage_marks_slow(value: &str) -> String {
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

pub(super) fn dequote_storage_marks_cow(value: &str) -> std::borrow::Cow<'_, str> {
    if !has_storage_marks(value) {
        return std::borrow::Cow::Borrowed(value);
    }
    std::borrow::Cow::Owned(dequote_storage_marks_slow(value))
}

fn dequote_storage_marks(value: &str) -> String {
    if !has_storage_marks(value) {
        return value.to_string();
    }
    dequote_storage_marks_slow(value)
}

#[inline]
fn is_plain_ascii_text(text: &str) -> bool {
    text.bytes()
        .all(|b| b < 0x80 && (b >= 0x20 || b == b'\t' || b == b'\n'))
}

/// Zero-allocation O(N) fast path for `#`, `##`, `%`, `%%` when both `value`
/// and `pattern` are plain ASCII (no C0/PUA markers or non-ASCII locale-byte
/// units), extglob is inactive, and `pattern` has no `\`, `[`, or `?` and at
/// most one `*`.
pub(super) fn fast_remove_simple_pattern<'a>(
    value: &'a str,
    pattern: &str,
    operation: PatternRemoval,
) -> Option<&'a str> {
    if !is_plain_ascii_text(value) {
        return None;
    }
    let mut star_pos: Option<usize> = None;
    for (idx, &b) in pattern.as_bytes().iter().enumerate() {
        if b >= 0x80 || (b < 0x20 && b != b'\t' && b != b'\n') || matches!(b, b'\\' | b'[' | b'?') {
            return None;
        }
        if b == b'*' {
            if star_pos.is_some() {
                return None;
            }
            star_pos = Some(idx);
        }
    }
    match star_pos {
        None => match operation {
            PatternRemoval::ShortestPrefix | PatternRemoval::LongestPrefix => {
                Some(value.strip_prefix(pattern).unwrap_or(value))
            }
            PatternRemoval::ShortestSuffix | PatternRemoval::LongestSuffix => {
                Some(value.strip_suffix(pattern).unwrap_or(value))
            }
        },
        Some(pos) => {
            let pre = &pattern[..pos];
            let suf = &pattern[pos + 1..];
            match operation {
                PatternRemoval::ShortestPrefix => {
                    if !value.starts_with(pre) {
                        return Some(value);
                    }
                    match value[pre.len()..].find(suf) {
                        Some(rel) => Some(&value[pre.len() + rel + suf.len()..]),
                        None => Some(value),
                    }
                }
                PatternRemoval::LongestPrefix => {
                    if !value.starts_with(pre) {
                        return Some(value);
                    }
                    match value[pre.len()..].rfind(suf) {
                        Some(rel) => Some(&value[pre.len() + rel + suf.len()..]),
                        None => Some(value),
                    }
                }
                PatternRemoval::ShortestSuffix => {
                    if !value.ends_with(suf) {
                        return Some(value);
                    }
                    let limit = value.len() - suf.len();
                    match value[..limit].rfind(pre) {
                        Some(found) => Some(&value[..found]),
                        None => Some(value),
                    }
                }
                PatternRemoval::LongestSuffix => {
                    if !value.ends_with(suf) {
                        return Some(value);
                    }
                    let limit = value.len() - suf.len();
                    match value[..limit].find(pre) {
                        Some(found) => Some(&value[..found]),
                        None => Some(value),
                    }
                }
            }
        }
    }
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
            return match self.parameter_pattern_scalar_value_cow(var_name) {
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
            let Some(value) = self.parameter_pattern_scalar_value_cow(var_name) else {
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
        let extglob = pattern.as_bytes().contains(&b'(') && self.extglob_enabled();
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
                .map(|value| remove_parameter_pattern(value, &pattern, operation, extglob))
                .collect::<Vec<_>>()
                .join(&self.positional_transform_separator(var_name));
            return Some(result);
        }

        if is_special_parameter_name(var_name) {
            return Some(remove_parameter_pattern(
                &self.expand_parameter_named_value(var_name),
                &pattern,
                operation,
                extglob,
            ));
        }

        if let Ok(index) = var_name.parse::<usize>() {
            return Some(
                self.shell_state
                    .positional_window()
                    .get(index.saturating_sub(1))
                    .map(|value| remove_parameter_pattern(value, &pattern, operation, extglob))
                    .unwrap_or_default(),
            );
        }

        if let Some(value) = self.array_element_parameter_value(var_name) {
            return Some(remove_parameter_pattern(
                &value, &pattern, operation, extglob,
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
                                remove_parameter_pattern(&value, &pattern, operation, extglob)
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

#[cfg(test)]
mod fast_pattern_removal_tests {
    use super::*;
    use std::borrow::Cow;

    #[test]
    fn dequote_storage_marks_cow_borrows_plain_text_and_restores_marks() {
        assert!(matches!(
            dequote_storage_marks_cow("/usr/local/bin/rubash"),
            Cow::Borrowed("/usr/local/bin/rubash")
        ));
        let marked = format!(
            "a{}b{}c",
            crate::executor::markers::DATA_SQUOTE,
            crate::executor::markers::ANSI_C_DQUOTE_MARKER
        );
        assert_eq!(dequote_storage_marks_cow(&marked).as_ref(), "a'b\"c");
    }

    #[test]
    fn shared_removal_matches_the_general_boundary_walk() {
        use PatternRemoval::*;
        for value in ["", "a", "aaa", "ababa", "prefix_x_mid_end", "/a/b/c"] {
            for pattern in ["", "*", "a", "a*a", "ab*ba", "prefix_*_mid_", "*/", "/*"] {
                for op in [ShortestPrefix, LongestPrefix, ShortestSuffix, LongestSuffix] {
                    // Extglob forces the full walk and none of these patterns
                    // contain extended operators.
                    assert_eq!(
                        remove_parameter_pattern(value, pattern, op, false),
                        remove_parameter_pattern(value, pattern, op, true),
                        "value={value:?} pattern={pattern:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn fast_remove_simple_pattern_matches_all_operations() {
        use PatternRemoval::*;
        assert_eq!(
            fast_remove_simple_pattern("/a/b/c", "*/", ShortestPrefix),
            Some("a/b/c")
        );
        assert_eq!(
            fast_remove_simple_pattern("/a/b/c", "*/", LongestPrefix),
            Some("c")
        );
        assert_eq!(
            fast_remove_simple_pattern("/a/b/c", "/*", ShortestSuffix),
            Some("/a/b")
        );
        assert_eq!(
            fast_remove_simple_pattern("/a/b/c", "/*", LongestSuffix),
            Some("")
        );
        assert_eq!(
            fast_remove_simple_pattern("axbyb", "a*b", ShortestPrefix),
            Some("yb")
        );
        assert_eq!(
            fast_remove_simple_pattern("axbyb", "a*b", LongestPrefix),
            Some("")
        );
        assert_eq!(
            fast_remove_simple_pattern("axayb", "a*b", ShortestSuffix),
            Some("ax")
        );
        assert_eq!(
            fast_remove_simple_pattern("axayb", "a*b", LongestSuffix),
            Some("")
        );
        assert_eq!(
            fast_remove_simple_pattern("abc", "*", ShortestPrefix),
            Some("abc")
        );
        assert_eq!(
            fast_remove_simple_pattern("abc", "*", LongestPrefix),
            Some("")
        );
        assert_eq!(
            fast_remove_simple_pattern("abc", "*", ShortestSuffix),
            Some("abc")
        );
        assert_eq!(
            fast_remove_simple_pattern("abc", "*", LongestSuffix),
            Some("")
        );
        assert_eq!(
            fast_remove_simple_pattern("foobar", "foo", ShortestPrefix),
            Some("bar")
        );
        assert_eq!(
            fast_remove_simple_pattern("foobar", "bar", ShortestSuffix),
            Some("foo")
        );
        // Metacharacters, multiple stars, and non-ASCII defer to the general matcher.
        assert_eq!(
            fast_remove_simple_pattern("abc", "a?c", ShortestPrefix),
            None
        );
        assert_eq!(
            fast_remove_simple_pattern("abc", "a*b*c", ShortestPrefix),
            None
        );
        assert_eq!(fast_remove_simple_pattern("α/β", "*/", LongestPrefix), None);
    }
}
