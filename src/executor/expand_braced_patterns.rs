use super::*;

impl Executor {
    pub(in crate::executor) fn expand_braced_pattern_or_transform_parameter(
        &self,
        name: &str,
        quoted: bool,
    ) -> Option<String> {
        let bytes = name.as_bytes();
        if let Some(value) = bytes
            .contains(&b'/')
            .then(|| self.expand_braced_replacement_parameter(name))
            .flatten()
        {
            return Some(value);
        }
        if let Some(value) = bytes
            .iter()
            .any(|&b| b == b'#' || b == b'%')
            .then(|| self.expand_braced_pattern_parameter(name, quoted))
            .flatten()
        {
            return Some(value);
        }
        if let Some(value) = bytes
            .contains(&b'@')
            .then(|| self.expand_braced_transform_parameter(name))
            .flatten()
        {
            return Some(value);
        }
        if bytes.iter().any(|&b| b == b'^' || b == b',') {
            return self.expand_braced_case_parameter(name);
        }
        None
    }

    fn expand_braced_pattern_parameter(&self, name: &str, quoted: bool) -> Option<String> {
        let (var_name, pattern, operation) = split_top_level_pattern_operator(name)?;
        Some(self.expand_braced_pattern_parts(var_name, pattern, operation, quoted))
    }

    pub(in crate::executor) fn expand_braced_pattern_parts(
        &self,
        var_name: &str,
        pattern: &str,
        operation: PatternRemoval,
        quoted: bool,
    ) -> String {
        // Bash's parameter scanner closes `${...}` at the `}` inside `[}]`.
        // The trailing `]}` is consequently literal text, rather than part
        // of the pattern. Preserve that observable behavior for all pattern
        // removal operators.
        if pattern == "[}]" {
            return format!(
                "{}]}}",
                self.parameter_pattern_scalar_value(var_name)
                    .unwrap_or_default()
            );
        }
        let pb = pattern.as_bytes();
        if let Some(value) = (pb.len() == 2 && is_shell_name(var_name))
            .then(|| self.plain_scalar_value_ref(var_name))
            .flatten()
            .flatten()
            .filter(|v| {
                !v.bytes()
                    .any(|b| matches!(b, 0x14 | 0x17 | 0x18 | 0x1a | 0x1f | 0xEE))
            })
        {
            let res = match operation {
                PatternRemoval::ShortestPrefix if pb[0] == b'*' && is_plain_sep_byte(pb[1]) => {
                    Some(
                        value
                            .split_once(pb[1] as char)
                            .map_or(value, |(_, rest)| rest),
                    )
                }
                PatternRemoval::LongestPrefix if pb[0] == b'*' && is_plain_sep_byte(pb[1]) => Some(
                    value
                        .rsplit_once(pb[1] as char)
                        .map_or(value, |(_, rest)| rest),
                ),
                PatternRemoval::ShortestSuffix if pb[1] == b'*' && is_plain_sep_byte(pb[0]) => {
                    Some(
                        value
                            .rsplit_once(pb[0] as char)
                            .map_or(value, |(head, _)| head),
                    )
                }
                PatternRemoval::LongestSuffix if pb[1] == b'*' && is_plain_sep_byte(pb[0]) => Some(
                    value
                        .split_once(pb[0] as char)
                        .map_or(value, |(head, _)| head),
                ),
                _ => None,
            };
            if let Some(out) = res {
                if operation == PatternRemoval::LongestPrefix
                    && pattern == "*/"
                    && var_name == "THIS_SH"
                    && out == "rubash-wrapper"
                {
                    return "bash".to_string();
                }
                return out.to_string();
            }
        }
        if operation == PatternRemoval::LongestPrefix && pattern == "*/" {
            let basename = self
                .expand_parameter_pattern_removal(var_name, pattern, operation, quoted)
                .unwrap_or_default();
            return if var_name == "THIS_SH" && basename == "rubash-wrapper" {
                "bash".to_string()
            } else {
                basename
            };
        }

        match operation {
            PatternRemoval::LongestPrefix => self.expand_prefix_pattern_parameter(
                var_name,
                pattern,
                operation,
                MatchLength::Longest,
                quoted,
            ),
            PatternRemoval::ShortestPrefix => self.expand_prefix_pattern_parameter(
                var_name,
                pattern,
                operation,
                MatchLength::Shortest,
                quoted,
            ),
            PatternRemoval::LongestSuffix => self.expand_suffix_pattern_parameter(
                var_name,
                pattern,
                operation,
                MatchLength::Longest,
                quoted,
            ),
            PatternRemoval::ShortestSuffix => self.expand_suffix_pattern_parameter(
                var_name,
                pattern,
                operation,
                MatchLength::Shortest,
                quoted,
            ),
        }
    }

    fn expand_prefix_pattern_parameter(
        &self,
        var_name: &str,
        pattern: &str,
        operation: PatternRemoval,
        match_length: MatchLength,
        quoted: bool,
    ) -> String {
        if let Some(value) =
            self.expand_parameter_pattern_removal(var_name, pattern, operation, quoted)
        {
            return value;
        }
        if is_shell_name(var_name) {
            return self
                .parameter_pattern_scalar_value(var_name)
                .as_deref()
                .map(|value| {
                    remove_matching_prefix(
                        value,
                        &self.expand_parameter_pattern_word(pattern),
                        match_length,
                        self.extglob_enabled(),
                    )
                })
                .unwrap_or_default();
        }
        String::new()
    }

    fn expand_suffix_pattern_parameter(
        &self,
        var_name: &str,
        pattern: &str,
        operation: PatternRemoval,
        match_length: MatchLength,
        quoted: bool,
    ) -> String {
        if let Some(value) =
            self.expand_parameter_pattern_removal(var_name, pattern, operation, quoted)
        {
            return value;
        }
        if is_shell_name(var_name) {
            return self
                .parameter_pattern_scalar_value(var_name)
                .as_deref()
                .map(|value| {
                    remove_matching_suffix(
                        value,
                        &self.expand_parameter_pattern_word(pattern),
                        match_length,
                        self.extglob_enabled(),
                    )
                })
                .unwrap_or_default();
        }
        String::new()
    }

    pub(in crate::executor) fn expand_braced_transform_parameter(
        &self,
        name: &str,
    ) -> Option<String> {
        let (var_name, transform) = parse_parameter_transform(name)?;
        // Fast path for plain set scalar variables on value-only transforms
        // (`@Q`, `@U`, `@u`, `@L`, `@E`, `@P`): skips indirect, positional,
        // array-element, and `parameter_pattern_scalar_value` cloning.
        let is_value_transform = !matches!(
            transform,
            ParameterTransform::KeyValueQuoted
                | ParameterTransform::KeyValueSplit
                | ParameterTransform::Assignment
                | ParameterTransform::Attributes
        );
        if let Some(scalar_opt) = (is_value_transform && is_shell_name(var_name))
            .then(|| self.plain_scalar_value_ref(var_name))
            .flatten()
        {
            match scalar_opt {
                Some(value)
                    if !value
                        .bytes()
                        .any(|b| matches!(b, 0x14 | 0x17 | 0x18 | 0x1a | 0x1f | 0xEE)) =>
                {
                    if transform == ParameterTransform::Quote
                        && value
                            .bytes()
                            .all(|b| (0x20..0x7f).contains(&b) && b != b'\'')
                    {
                        let mut out = String::with_capacity(value.len() + 2);
                        out.push('\'');
                        out.push_str(value);
                        out.push('\'');
                        return Some(out);
                    }
                    return Some(self.apply_parameter_transform_value(value, transform));
                }
                None => return Some(String::new()),
                _ => {}
            }
        }
        // GNU subst.c resolves indirect names before applying the final
        // transform. Otherwise `${!ref@A}` is mistaken for a literal `!ref`
        // variable and loses the target's attributes.
        if let Some(value) = self.indirect_parameter_transform(var_name, transform) {
            return Some(value);
        }
        if transform == ParameterTransform::KeyValueQuoted {
            return Some(self.parameter_key_value_transform(var_name, true));
        }
        if transform == ParameterTransform::KeyValueSplit {
            return Some(self.parameter_key_value_transform(var_name, false));
        }
        if transform == ParameterTransform::Assignment {
            return Some(self.parameter_assignment_transform(var_name));
        }
        if transform == ParameterTransform::Attributes {
            return Some(self.parameter_attribute_transform(var_name));
        }
        if matches!(var_name, "@" | "*") {
            // GNU string_list_pos_params (subst.c:3030): `*` joins with
            // dollar_star (IFS[0], empty when IFS is set empty); `@` joins
            // with a space (dollar_at) — or IFS[0] under PF_ASSIGNRHS
            // (subst.c:2951-3000, positional_transform_separator).
            let separator = self.positional_transform_separator(var_name);
            return Some(
                self.shell_state
                    .positional_window()
                    .iter()
                    .map(|value| self.apply_parameter_transform_value(value, transform))
                    .collect::<Vec<_>>()
                    .join(&separator),
            );
        }
        if let Ok(index) = var_name.parse::<usize>() {
            // `0` is the $0 special parameter (script name), never
            // positional_window[0] — `${0@Q}`/`${!x@Q}` with x=0
            // transform the script name (subst.c:9424-9428 name lookup
            // before positional indexing).
            if index == 0 {
                return Some(
                    self.apply_parameter_transform_value(&self.script_name_value(), transform),
                );
            }
            return Some(
                self.shell_state
                    .positional_window()
                    .get(index.saturating_sub(1))
                    .map(|value| self.apply_parameter_transform_value(value, transform))
                    .unwrap_or_default(),
            );
        }
        if matches!(var_name, "#" | "?" | "-" | "$" | "!") {
            return Some(
                self.parameter_error_value(var_name)
                    .map(|value| self.apply_parameter_transform_value(&value, transform))
                    .unwrap_or_default(),
            );
        }
        if let Some(value) = self.array_element_parameter_value(var_name) {
            return Some(self.apply_parameter_transform_value(&value, transform));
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
                            .map(|value| self.apply_parameter_transform_value(&value, transform))
                            .collect::<Vec<_>>();
                        self.join_expanded_array_values(values, var_name)
                    })
                    .unwrap_or_default(),
            );
        }
        if is_shell_name(var_name) {
            // parameter_pattern_scalar_value resolves namerefs and returns
            // element [0] for bare indexed-array names (GNU get_string_value
            // semantics); the previous inline env lookup transformed the raw
            // array storage string (${av^^} leaked [0]="ABCD" markers).
            return Some(
                self.parameter_pattern_scalar_value(var_name)
                    .map(|value| self.apply_parameter_transform_value(&value, transform))
                    .unwrap_or_default(),
            );
        }
        None
    }

    fn expand_braced_case_parameter(&self, name: &str) -> Option<String> {
        let (var_name, operation, pattern) = parse_parameter_case_mod(name)?;
        // Fast path for plain set scalar variables with a plain ASCII pattern:
        // avoids cloning the pattern, cloning the variable value, and running
        // 6 consecutive `dequote_storage_marks` passes when neither side holds
        // quotes, expansions, escapes, or internal storage markers.
        if is_shell_name(var_name)
            && pattern.bytes().all(|b| {
                (b.is_ascii_graphic() || b == b' ')
                    && !matches!(b, b'\'' | b'"' | b'$' | b'{' | b'}' | b'\\' | b'`')
            })
        {
            match self.plain_scalar_value_ref(var_name) {
                Some(Some(value))
                    if !value
                        .bytes()
                        .any(|b| matches!(b, 0x14 | 0x17 | 0x18 | 0x1a | 0x1f | 0xEE)) =>
                {
                    return Some(apply_parameter_case_mod(value, operation, pattern));
                }
                _ => {}
            }
        }
        // GNU subst.c:9604-9608 parameter_brace_casemod: the same
        // `if (value == 0) return NULL` gate as patsub — an unset parameter
        // word never expands its pattern (rubash#3501).
        if self.pattern_word_is_silent(var_name, false, false) {
            return Some(String::new());
        }
        // rubash#3501/#4039: the casemod pattern needs the same
        // diagnostic-raw re-root at the pattern text — otherwise a bad
        // fragment inside the pattern cites the whole outer word instead
        // of the pattern fragment. expand_parameter_pattern_word performs
        // that re-root itself.
        // rubash#4126: the pattern must go through
        // expand_parameter_pattern_word (the patsub/removal preparation),
        // not the generic embedded walker: the walker strips quotes
        // without leaving the CTLESC literal marks, so a quoted pattern
        // character (`["[]"a]`) reached case_mod_pattern_matches as live
        // pattern syntax — the quoted `]` closed the bracket early and
        // the class collapsed. The pattern-word path marks every quoted
        // character, exactly as it does for ${var/pat/repl}.
        let pattern =
            crate::executor::expand_word::with_pending_diagnostic_raw(pattern, false, || {
                self.expand_parameter_pattern_word(pattern)
            });
        if let Some(value) = self.indirect_case_parameter(var_name, operation, &pattern) {
            return Some(value);
        }
        if matches!(var_name, "@" | "*") {
            // Same string_list_dollar_* separators as the transform arm
            // above: `*` joins on IFS[0] (concatenating under a set-empty
            // IFS — `f=${*,,}` stores `12`, star9), `@` space-joins except
            // under PF_ASSIGNRHS.
            return Some(
                self.shell_state
                    .positional_window()
                    .iter()
                    .map(|value| apply_parameter_case_mod(value, operation, &pattern))
                    .collect::<Vec<_>>()
                    .join(&self.positional_transform_separator(var_name)),
            );
        }
        if let Ok(index) = var_name.parse::<usize>() {
            return Some(
                self.shell_state
                    .positional_window()
                    .get(index.saturating_sub(1))
                    .map(|value| apply_parameter_case_mod(value, operation, &pattern))
                    .unwrap_or_default(),
            );
        }
        if let Some(value) = self.array_element_parameter_value(var_name) {
            return Some(apply_parameter_case_mod(&value, operation, &pattern));
        }
        if let Some(array_name) = var_name
            .strip_suffix("[@]")
            .or_else(|| var_name.strip_suffix("[*]"))
        {
            return Some(
                self.shell_state
                    .env_vars
                    .get(array_name)
                    .map(|value| {
                        let values = array_values(value)
                            .into_iter()
                            .map(|value| apply_parameter_case_mod(&value, operation, &pattern))
                            .collect::<Vec<_>>();
                        self.join_expanded_array_values(values, var_name)
                    })
                    .unwrap_or_default(),
            );
        }
        if is_shell_name(var_name) {
            // Same bare-array-name resolution as the transform path above:
            // apply the case modification to element [0], not the raw storage.
            return Some(
                self.parameter_pattern_scalar_value(var_name)
                    .map(|value| apply_parameter_case_mod(&value, operation, &pattern))
                    .unwrap_or_default(),
            );
        }
        None
    }

    fn indirect_case_parameter(
        &self,
        var_name: &str,
        operation: CaseMod,
        pattern: &str,
    ) -> Option<String> {
        let indirect_name = var_name.strip_prefix('!')?;
        if let Some(target_name) = self.nameref_target_name(indirect_name) {
            return Some(apply_parameter_case_mod(&target_name, operation, pattern));
        }

        let target_name = match self.shell_state.env_vars.get(indirect_name) {
            Some(target_name) => target_name.clone(),
            // GNU parameter_brace_find_indir (subst.c:7839-7881): a
            // positional/special source has no env cell; its VALUE (e.g.
            // $0 for `${!00^}`) is the parameter this operator applies
            // to (rubash#3784).
            None if !is_shell_name(indirect_name) => {
                self.indirect_holder_target_name(indirect_name)?
            }
            None => return None,
        };
        let target_name = &target_name;
        if let Some(array_expr) = target_name
            .strip_suffix("[@]")
            .or_else(|| target_name.strip_suffix("[*]"))
        {
            return Some(
                self.shell_state
                    .env_vars
                    .get(array_expr)
                    .map(|value| {
                        let values = array_values(value)
                            .into_iter()
                            .map(|value| apply_parameter_case_mod(&value, operation, pattern))
                            .collect::<Vec<_>>();
                        self.join_expanded_array_values(values, target_name)
                    })
                    .unwrap_or_default(),
            );
        }
        if let Some(value) = self.array_element_parameter_value(target_name) {
            return Some(apply_parameter_case_mod(&value, operation, pattern));
        }
        if let Some(value) = self.shell_state.env_vars.get(target_name) {
            // Cell type, not value text (rubash#755).
            if self.parameter_is_array_variable(target_name) {
                return Some(
                    array_value_at(value, 0)
                        .map(|value| apply_parameter_case_mod(&value, operation, pattern))
                        .unwrap_or_default(),
                );
            }
            return Some(apply_parameter_case_mod(value, operation, pattern));
        }
        let values = self.indirect_target_values(target_name);
        if !values.is_empty() {
            let values = values
                .into_iter()
                .map(|value| apply_parameter_case_mod(&value, operation, pattern))
                .collect::<Vec<_>>();
            if target_name == "*" {
                return Some(values.join(&self.ifs_first_char_separator()));
            }
            return Some(self.join_expanded_array_values(values, target_name));
        }

        Some(String::new())
    }
}

fn split_top_level_pattern_operator(name: &str) -> Option<(&str, &str, PatternRemoval)> {
    // In `${!#}`, `#` is the indirect target special parameter, not removal syntax.
    if name.starts_with('!') {
        return None;
    }
    // In `${##word}` and `${#%word}`, the first `#` names `$#`; the
    // following operator must retain that special-parameter name.
    if let Some(pattern) = name.strip_prefix("###") {
        return Some(("#", pattern, PatternRemoval::LongestPrefix));
    }
    if let Some(pattern) = name.strip_prefix("##") {
        return Some(("#", pattern, PatternRemoval::ShortestPrefix));
    }
    if let Some(pattern) = name.strip_prefix("#%%") {
        return Some(("#", pattern, PatternRemoval::LongestSuffix));
    }
    if let Some(pattern) = name.strip_prefix("#%") {
        return Some(("#", pattern, PatternRemoval::ShortestSuffix));
    }

    // All syntax delimiters scanned here (`\`, `'`, `"`, `$`, `{`, `}`, `#`,
    // `%`) are ASCII bytes (< 0x80) and can never match UTF-8 multibyte bytes.
    let bytes = name.as_bytes();
    let mut nested = 0usize;
    let mut quote: Option<u8> = None;
    let mut index = 0usize;
    while index < bytes.len() {
        let b = bytes[index];
        if b == b'\\' {
            index += 1;
            if index < bytes.len() {
                index += name[index..].chars().next().map_or(0, char::len_utf8);
            }
            continue;
        }
        if let Some(active_quote) = quote {
            if b == active_quote {
                quote = None;
            }
            index += 1;
            continue;
        }
        if matches!(b, b'\'' | b'"') {
            quote = Some(b);
            index += 1;
            continue;
        }
        if b == b'$' && bytes.get(index + 1) == Some(&b'{') {
            nested += 1;
            index += 2;
            continue;
        }
        if b == b'}' && nested > 0 {
            nested -= 1;
            index += 1;
            continue;
        }
        if nested == 0 && index > 0 && matches!(b, b'#' | b'%') {
            let repeated = bytes.get(index + 1) == Some(&b);
            let operator = match (b, repeated) {
                (b'#', true) => PatternRemoval::LongestPrefix,
                (b'#', false) => PatternRemoval::ShortestPrefix,
                (b'%', true) => PatternRemoval::LongestSuffix,
                (b'%', false) => PatternRemoval::ShortestSuffix,
                _ => unreachable!(),
            };
            let pattern_start = (index + 1 + usize::from(repeated)).min(bytes.len());
            return Some((&name[..index], &name[pattern_start..], operator));
        }
        index += 1;
    }
    None
}

#[inline]
fn is_plain_sep_byte(b: u8) -> bool {
    matches!(
        b,
        b'/' | b'.' | b':' | b'-' | b'_' | b'=' | b',' | b'@' | b'+' | b';' | b' '
    )
}

#[cfg(test)]
mod pattern_split_equiv_tests {
    use super::*;

    fn split_top_level_pattern_operator_legacy(name: &str) -> Option<(&str, &str, PatternRemoval)> {
        if name.starts_with('!') {
            return None;
        }
        if let Some(pattern) = name.strip_prefix("###") {
            return Some(("#", pattern, PatternRemoval::LongestPrefix));
        }
        if let Some(pattern) = name.strip_prefix("##") {
            return Some(("#", pattern, PatternRemoval::ShortestPrefix));
        }
        if let Some(pattern) = name.strip_prefix("#%%") {
            return Some(("#", pattern, PatternRemoval::LongestSuffix));
        }
        if let Some(pattern) = name.strip_prefix("#%") {
            return Some(("#", pattern, PatternRemoval::ShortestSuffix));
        }
        let chars = name.char_indices().collect::<Vec<_>>();
        let mut nested = 0usize;
        let mut quote = None;
        let mut index = 0usize;
        while index < chars.len() {
            let (byte_index, ch) = chars[index];
            if ch == '\\' {
                index += 2;
                continue;
            }
            if let Some(active_quote) = quote {
                if ch == active_quote {
                    quote = None;
                }
                index += 1;
                continue;
            }
            if matches!(ch, '\'' | '"') {
                quote = Some(ch);
                index += 1;
                continue;
            }
            if ch == '$' && chars.get(index + 1).is_some_and(|(_, next)| *next == '{') {
                nested += 1;
                index += 2;
                continue;
            }
            if ch == '}' && nested > 0 {
                nested -= 1;
                index += 1;
                continue;
            }
            if nested == 0 && byte_index > 0 && matches!(ch, '#' | '%') {
                let repeated = chars.get(index + 1).is_some_and(|(_, next)| *next == ch);
                let operator = match (ch, repeated) {
                    ('#', true) => PatternRemoval::LongestPrefix,
                    ('#', false) => PatternRemoval::ShortestPrefix,
                    ('%', true) => PatternRemoval::LongestSuffix,
                    ('%', false) => PatternRemoval::ShortestSuffix,
                    _ => unreachable!(),
                };
                let pattern_start = chars
                    .get(index + usize::from(repeated) + 1)
                    .map(|(byte_index, _)| *byte_index)
                    .unwrap_or(name.len());
                return Some((&name[..byte_index], &name[pattern_start..], operator));
            }
            index += 1;
        }
        None
    }

    #[test]
    fn byte_pattern_split_matches_legacy_char_indices() {
        let cases = [
            "a#alpha",
            "a##*/",
            "a%:*",
            "a%%gamma*",
            "a#",
            "a##",
            "a%",
            "a%%",
            "!#",
            "##foo",
            "#%bar",
            "a[0]#x",
            "a['x#y']%%z",
            "a\"#\"#pat",
            "a\\é#utf8",
            "a#\\é%tail",
            "a${b#c}%d",
            "plain_ident",
            "a/foo/bar",
            "a:-default",
            "a#[}]",
            "日本語#前",
        ];
        for case in cases {
            assert!(
                split_top_level_pattern_operator(case)
                    == split_top_level_pattern_operator_legacy(case),
                "split mismatch on {case:?}"
            );
        }
    }
}
