mod binding;
mod braced;

use super::*;

impl Executor {
    /// Byte length of the balanced `open`/`close` group whose opener sits at
    /// `text[0]` (quote-aware), opener excluded from the count; `None` when
    /// the group never closes.
    pub(super) fn balanced_group_span(text: &str, open: char, close: char) -> Option<usize> {
        let mut depth = 1usize;
        let mut single = false;
        let mut double = false;
        let mut escaped = false;
        for (offset, ch) in text.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if single {
                if ch == '\'' {
                    single = false;
                }
                continue;
            }
            if double {
                if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    double = false;
                }
                continue;
            }
            match ch {
                '\\' => escaped = true,
                '\'' => single = true,
                '"' => double = true,
                c if c == open => depth += 1,
                c if c == close => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(offset + 1);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Leading P_ARITH unit span (`$((...))` / `$[...]`), quote-aware with
    /// balanced delimiters. `None` when the word does not start with an
    /// arithmetic unit; `Some(len)` covers the whole unit, and an
    /// unterminated unit covers the rest of the word.
    pub(super) fn arithmetic_unit_prefix_span(word: &str) -> Option<usize> {
        let (open, close, body) = if word.starts_with("$((") {
            ('(', ')', 3)
        } else if word.starts_with("$[") {
            ('[', ']', 2)
        } else {
            let stripped = word.strip_prefix("((")?;
            // A command-position `((` word is parse_dparen's arithmetic
            // command when the inner group closes directly before `)` (GNU
            // accepts the arithmetic reading only then) or when the group
            // never closes at all (the arith reading is still pending at
            // EOF); the nested-subshell reinterpretation keeps `${` live.
            if let Some(span) = Self::balanced_group_span(stripped, '(', ')') {
                if word[2 + span..].starts_with(')') {
                    return Some(2 + span + 1);
                }
                return None;
            }
            return Some(word.len());
        };
        let mut depth = 1usize;
        let mut single = false;
        let mut double = false;
        let mut escaped = false;
        for (offset, ch) in word[body..].char_indices() {
            let index = body + offset;
            if escaped {
                escaped = false;
                continue;
            }
            if single {
                if ch == '\'' {
                    single = false;
                }
                continue;
            }
            if double {
                if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    double = false;
                }
                continue;
            }
            match ch {
                '\\' => escaped = true,
                '\'' => single = true,
                '"' => double = true,
                c if c == open => depth += 1,
                c if c == close => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(index + ch.len_utf8());
                    }
                }
                _ => {}
            }
        }
        Some(word.len())
    }

    /// rubash#319 companion to `nounset_unbound_parameter`: the same
    /// left-to-right walk, but the command-substitution bodies passed on
    /// the way (and backtick bodies) are returned alongside the unbound
    /// hit, so the caller can execute them before reporting the fatal —
    /// GNU's expand_word_internal (subst.c:11229) forks each comsub as the
    /// walk reaches it, so a child's stderr output precedes a later
    /// `unbound variable` diagnostic.
    pub(in crate::executor) fn nounset_unbound_parameter_with_comsubs(
        &self,
        word: &str,
    ) -> (Option<String>, Vec<String>) {
        let (hit, bodies) = self.scan_command_nounset(word);
        (hit.map(|(name, _)| name), bodies)
    }

    /// Distinguish the direct $name read in param_expand (B25) from
    /// parameter_brace_expand, positional and arithmetic errors. The
    /// diagnostic alone cannot identify which expansion failed.
    pub(super) fn scan_command_nounset(&self, word: &str) -> (Option<(String, i32)>, Vec<String>) {
        let fatal = |name| Some((name, Self::FATAL_PARAMETER_EXPANSION_STATUS));
        let chars: Vec<char> = word.chars().collect();
        let mut comsubs = Vec::new();
        let mut index = 0usize;
        while index < chars.len() {
            let ch = chars[index];
            index += 1;
            if ch == DATA_DOLLAR {
                continue;
            }
            if ch == '`' {
                // Backtick command substitution: same forked-child nounset
                // boundary as `$( ... )` (GNU subst.c:7143 handles both
                // spellings). Collect the body for ordered execution and
                // never look inside (rubash#307).
                let mut body = String::new();
                while index < chars.len() {
                    let body_ch = chars[index];
                    index += 1;
                    if body_ch == '\\' {
                        if index < chars.len() {
                            body.push(chars[index]);
                            index += 1;
                        }
                        continue;
                    }
                    if body_ch == '`' {
                        break;
                    }
                    body.push(body_ch);
                }
                comsubs.push(body);
                continue;
            }
            if ch != '$' {
                continue;
            }

            match chars.get(index).copied() {
                Some('{') => {
                    index += 1;
                    let mut name = String::new();
                    while index < chars.len() {
                        let name_ch = chars[index];
                        index += 1;
                        if name_ch == '}' {
                            break;
                        }
                        // rubash#3540: a comsub inside the braced text (an
                        // array subscript, an operator word) is still
                        // forked by expand_word_internal's walk before the
                        // nounset fatal reports — collect its body in
                        // order so the caller runs it for side effects.
                        if name_ch == '`' {
                            name.push(name_ch);
                            let mut body = String::new();
                            while index < chars.len() {
                                let body_ch = chars[index];
                                index += 1;
                                name.push(body_ch);
                                if body_ch == '\\' {
                                    if index < chars.len() {
                                        name.push(chars[index]);
                                        index += 1;
                                    }
                                    continue;
                                }
                                if body_ch == '`' {
                                    break;
                                }
                                body.push(body_ch);
                            }
                            comsubs.push(body);
                            continue;
                        }
                        if name_ch == '$' && chars.get(index).copied() == Some('(') {
                            name.push(name_ch);
                            name.push('(');
                            index += 1;
                            let mut depth = 1usize;
                            let mut body = String::new();
                            while index < chars.len() {
                                let body_ch = chars[index];
                                index += 1;
                                name.push(body_ch);
                                if body_ch == '\\' {
                                    if index < chars.len() {
                                        name.push(chars[index]);
                                        index += 1;
                                    }
                                    continue;
                                }
                                if body_ch == '(' {
                                    depth += 1;
                                } else if body_ch == ')' {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                }
                                body.push(body_ch);
                            }
                            comsubs.push(body);
                            continue;
                        }
                        name.push(name_ch);
                    }
                    if let Some(reported) = self.nounset_braced_parameter_is_unbound(&name) {
                        return (fatal(reported), comsubs);
                    }
                    // niubash#993 §1: a `:=`/`=` fragment the walk just
                    // passed binds before the walk reaches the next
                    // fragment (subst.c:7966 parameter_brace_expand_rhs)
                    // — record it like the `${...}` error walk does at
                    // `scan_record_assignment`, so a later `$name` is
                    // adjudicated against the evolved state.
                    self.scan_record_assignment(&name);
                }
                Some(first) if first.is_ascii_digit() => {
                    index += 1;
                    let digit = first.to_digit(10).unwrap_or(0) as usize;
                    if digit > 0
                        && self
                            .shell_state
                            .positional_window()
                            .get(digit - 1)
                            .is_none()
                    {
                        return (fatal(format!("${first}")), comsubs);
                    }
                }
                Some(first) if is_shell_name_start(first) => {
                    let mut name = String::new();
                    while index < chars.len() && is_shell_name_char(chars[index]) {
                        name.push(chars[index]);
                        index += 1;
                    }
                    if let Some(reported) = self.nounset_braced_parameter_is_unbound(&name) {
                        return (Some((reported, Self::FATAL_NOUNSET_STATUS)), comsubs);
                    }
                }
                Some('?') | Some('$') | Some('@') | Some('*') | Some('#') | Some('-') => {
                    index += 1;
                }
                Some('!') => {
                    index += 1;
                    if self.shell_state.last_background_pid.is_none() {
                        return (fatal(String::from("$!")), comsubs);
                    }
                }
                Some('(') => {
                    index += 1;
                    if chars.get(index).copied() == Some('(') {
                        // `$(( ... ))` arithmetic is evaluated in the PARENT
                        // (no fork), at this walk position: its expansion
                        // phase's `$` reads, then its evalexp reads
                        // (rubash#3498, see nounset_arith_expansion_verdict).
                        if let Some((body, end)) = arith_expansion_body_at(&chars, index - 1) {
                            let (unbound, bodies) = self.nounset_arith_expansion_verdict(&body);
                            comsubs.extend(bodies);
                            if let Some(name) = unbound {
                                return (fatal(name), comsubs);
                            }
                            index = end;
                        }
                        continue;
                    }
                    // `$( ... )` command substitution: collect the balanced
                    // body for ordered execution; the child's own nounset
                    // check never leaks to this word (rubash#307).
                    let mut depth = 1usize;
                    let mut single = false;
                    let mut double = false;
                    let mut body = String::new();
                    while index < chars.len() {
                        let body_ch = chars[index];
                        index += 1;
                        if !single && body_ch == '\\' {
                            if index < chars.len() {
                                body.push(chars[index]);
                                index += 1;
                            }
                            continue;
                        }
                        if !double && body_ch == '\'' {
                            single = !single;
                        } else if !single && body_ch == '"' {
                            double = !double;
                        } else if !single && !double && body_ch == '(' {
                            depth += 1;
                        } else if !single && !double && body_ch == ')' {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        body.push(body_ch);
                    }
                    comsubs.push(body);
                }
                _ => {}
            }
        }
        (None, comsubs)
    }

    /// The variable state an arithmetic verdict must judge against at
    /// this point of the scan walk: the live table, the scan's
    /// deferred subscript writes, and the simulated bindings the walk
    /// has recorded so far, applied in that order. GNU performs ONE
    /// left-to-right walk (subst.c:13219 expand_word_list_internal ->
    /// subst.c:11229 expand_word_internal), and each `$((...))` is
    /// expanded and evaluated as the walk reaches it (subst.c:10868
    /// expand_arith_string, subst.c:10877 evalexp) against every bind
    /// the walk has already made — a verdict taken against the
    /// pre-command table alone traps a name an earlier unit of the
    /// same command legitimately bound (rubash#3563 rows 2-3, the
    /// arith-to-arith face: `echo $(( j=2 )) $(( j+1 ))` prints
    /// `2 3`). Simulated element records land on the storage of their
    /// base (assoc entries by key, indexed entries by literal index —
    /// a scalar base converts, as an element assignment converts it
    /// in GNU); a record whose subscript text this pass cannot
    /// resolve (`${a[$k]:=}`) is not materialized — no verdict body
    /// can reference it either, since a body holding `$` gets no
    /// verdict — and stays answered by the simulated table alone.
    pub(super) fn scan_evolved_env_vars(
        &self,
    ) -> std::borrow::Cow<'_, crate::shell::var_table::VarTable> {
        // arith_body_nounset_verdict already evaluates in a scratch copy.
        // Keep the live table borrowed until an earlier expansion has
        // actually supplied bindings for this scan to overlay.
        let env = crate::executor::expand_braced_indices::env_vars_with_pending_subscript_writes(
            &self.shell_state.env_vars,
        );
        let records = crate::executor::expand_braced_indices::scan_sim_snapshot();
        if records.is_empty() {
            return env;
        }
        let mut env = env.into_owned();
        use crate::executor::expand_braced_indices::ScanSimValue;
        // Bare-name records first, element records second: an element
        // record is the more specific statement about its cell (the
        // precedence scan_sim_value applies), so it lands on top of
        // any whole-name record for its base.
        let mut elements: Vec<(&String, &ScanSimValue)> = Vec::new();
        for (name, value) in &records {
            if parse_array_subscript(name).is_some() {
                elements.push((name, value));
                continue;
            }
            match value {
                ScanSimValue::Exact(bound) => {
                    env.insert(name.clone(), bound.clone());
                }
                ScanSimValue::SetUnknown => {
                    // Bound, value unknown to the scan: the entry must
                    // exist so a read does not trap; the empty value
                    // stands in for the unknowable one.
                    if env.get(name).is_none() {
                        env.insert(name.clone(), String::new());
                    }
                }
            }
        }
        for (name, value) in elements {
            let Some((base, key)) = parse_array_subscript(name) else {
                continue;
            };
            if key == "@" || key == "*" {
                continue;
            }
            let bound = match value {
                ScanSimValue::Exact(bound) => bound.clone(),
                ScanSimValue::SetUnknown => String::new(),
            };
            if is_marked_var(&env, ASSOC_VARS, base) {
                let mut entries = crate::executor::assignment_helpers::assoc_entries(
                    env.get(base).map(String::as_str).unwrap_or(""),
                );
                if let Some(slot) = entries.iter_mut().find(|(prior, _)| prior.as_str() == key) {
                    slot.1 = bound;
                } else {
                    entries.push((key.to_string(), bound));
                }
                env.insert(
                    base.to_string(),
                    crate::executor::assignment_helpers::format_assoc_storage(entries),
                );
            } else if let Some(index) =
                clean_integer_literal_subscript(key).and_then(|raw| usize::try_from(raw).ok())
            {
                let mut entries = crate::executor::arrays::indexed_array_entries(
                    env.get(base).map(String::as_str).unwrap_or(""),
                );
                entries.insert(index, bound);
                env.insert(
                    base.to_string(),
                    crate::executor::arrays::format_indexed_array_storage(entries),
                );
            }
        }
        std::borrow::Cow::Owned(env)
    }

    /// rubash#3498: the nounset verdict of one `$((body))` the word
    /// pre-scan reaches. GNU expands the arithmetic text first
    /// (subst.c:3981 expand_arith_string — its `$` reads trap at
    /// param_expand's `unbound_variable:` label, with indexed subscripts
    /// expanded in an unquoted context, subst.c:11147) and then
    /// evaluates it (expr.c:1190-1216 expr_streval traps a bare unset
    /// name), both before the walk moves on to the next word. Returns
    /// the trapped name (if any) plus the comsub bodies met on the way.
    pub(super) fn nounset_arith_expansion_verdict(
        &self,
        body: &str,
    ) -> (Option<String>, Vec<String>) {
        let body = self
            .first_unbound_array_len_offset(body)
            .map_or(body, |cutoff| &body[..cutoff]);
        let reads = crate::executor::arithmetic::arith_body_expansion_reads(body);
        let (unbound, bodies) = self.nounset_unbound_parameter_with_comsubs(&reads);
        // A body still holding an expansion gets no evalexp verdict.
        if unbound.is_some() || crate::executor::arithmetic::arith_expansion_char_present(body) {
            return (unbound, bodies);
        }
        // Judge against the walk's evolved state, not the pre-command
        // table: an earlier `$((...))` of this same command may have
        // bound the very name this body reads (scan_evolved_env_vars).
        let overlaid = self.scan_evolved_env_vars();
        let (trap, writes) =
            crate::executor::arithmetic::arith_body_nounset_verdict(body, &overlaid);
        if trap.is_none() {
            // GNU's walk binds as it expands (subst.c:11229), so the
            // body's assignments are bound for every later word of this
            // command — record them in the simulated bindings the same
            // way `scan_record_assignment` records a `${...:=}` bind
            // (rubash#3563 rows 2-3: `echo $(( k=1 )) $k` prints `1 1`,
            // `echo $(( h[k]=4 )) ${h[k]}` prints `4 4`).
            for (name, value) in &writes {
                self.scan_sim_record_arith_write(name, value, &overlaid);
            }
        }
        (trap, bodies)
    }

    /// Record one arithmetic-body write in the scan's simulated
    /// bindings. Array writes are recorded per changed ELEMENT under
    /// the full `name[key]` spelling — the shape `scan_sim_value`
    /// answers element reads from (and the shape `scan_record_assignment`
    /// records for `${name[key]:=}`) — never under the bare array name:
    /// a base entry would answer element 0 of an indexed array from the
    /// whole-array serialization. Scalar writes record under the name.
    pub(super) fn scan_sim_record_arith_write(
        &self,
        name: &str,
        after: &str,
        env_vars: &crate::shell::var_table::VarTable,
    ) {
        use crate::executor::expand_braced_indices::ScanSimValue;
        let before = env_vars.get(name).map(String::as_str).unwrap_or("");
        if is_marked_var(env_vars, ASSOC_VARS, name) {
            let before_entries = crate::executor::assignment_helpers::assoc_entries(before);
            for (key, value) in crate::executor::assignment_helpers::assoc_entries(after) {
                let prior = before_entries
                    .iter()
                    .find(|(prior_key, _)| *prior_key == key)
                    .map(|(_, prior_value)| prior_value);
                if prior != Some(&value) {
                    crate::executor::expand_braced_indices::scan_sim_record(
                        format!("{name}[{key}]"),
                        ScanSimValue::Exact(value),
                    );
                }
            }
        } else if self.parameter_is_array_variable(name) {
            let before_entries = crate::executor::arrays::indexed_array_entries(before);
            for (index, value) in crate::executor::arrays::indexed_array_entries(after) {
                if before_entries.get(&index) != Some(&value) {
                    crate::executor::expand_braced_indices::scan_sim_record(
                        format!("{name}[{index}]"),
                        ScanSimValue::Exact(value),
                    );
                }
            }
        } else {
            crate::executor::expand_braced_indices::scan_sim_record(
                name.to_string(),
                ScanSimValue::Exact(after.to_string()),
            );
        }
    }

    /// Boundness of the parameter an indirect source names (GNU
    /// subst.c:10164 check_unbound_variable over the find_indir target).
    /// A numeric target names a POSITIONAL parameter, whose boundness is
    /// the positional window (index 0 is `$0`, which always exists), not
    /// the variable table — `${!i}` with i holding a positional index
    /// (bats' bats_all_in loop over "$@", lib/bats-core/common.bash) must
    /// not report `!i` for an in-window index, and must still report it
    /// past the window (rubash#2212).
    pub(super) fn indirect_target_parameter_is_bound(&self, target: &str) -> bool {
        if let Some((tbase, tsub)) = parse_array_subscript(target) {
            if tsub == "@" || tsub == "*" {
                true
            } else if self.is_assoc_parameter_array(tbase) {
                let key = self.assoc_subscript_key(tsub);
                self.parameter_array_storage(tbase)
                    .and_then(|storage| assoc_value_at(&storage, &key))
                    .is_some()
            } else {
                !self.nounset_indexed_element_absent(tbase, tsub)
            }
        } else if matches!(target, "#" | "?" | "-" | "$" | "@") {
            true
        } else if target == "*" {
            !self.shell_state.positional_window().is_empty()
        } else if target == "!" {
            self.shell_state.last_background_pid.is_some()
        } else if let Ok(index) = target.parse::<usize>() {
            index == 0
                || self
                    .shell_state
                    .positional_window()
                    .get(index - 1)
                    .is_some()
        } else {
            self.nounset_variable_bound(target)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::expand_braced_indices::{scan_ctx_begin, scan_sim_record, ScanSimValue};
    use std::borrow::Cow;

    #[test]
    fn arithmetic_scan_borrows_until_it_must_overlay_an_earlier_binding() {
        let mut shell = Executor::new();
        let name = "scan_counter";
        shell.shell_state.env_vars.insert(name.into(), "1".into());
        scan_ctx_begin();
        assert!(matches!(shell.scan_evolved_env_vars(), Cow::Borrowed(_)));
        scan_sim_record(name.into(), ScanSimValue::Exact("2".into()));
        let overlay = shell.scan_evolved_env_vars();
        assert!(matches!(overlay, Cow::Owned(_)));
        assert_eq!(overlay.get(name).map(String::as_str), Some("2"));
        assert_eq!(
            shell.shell_state.env_vars.get(name).map(String::as_str),
            Some("1")
        );
        scan_ctx_begin();
    }
}
