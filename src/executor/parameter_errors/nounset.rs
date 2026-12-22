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
                        return (Some(reported), comsubs);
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
                        return (Some(format!("${first}")), comsubs);
                    }
                }
                Some(first) if is_shell_name_start(first) => {
                    let mut name = String::new();
                    while index < chars.len() && is_shell_name_char(chars[index]) {
                        name.push(chars[index]);
                        index += 1;
                    }
                    if let Some(reported) = self.nounset_braced_parameter_is_unbound(&name) {
                        return (Some(reported), comsubs);
                    }
                }
                Some('?') | Some('$') | Some('@') | Some('*') | Some('#') | Some('-') => {
                    index += 1;
                }
                Some('!') => {
                    index += 1;
                    if self.shell_state.last_background_pid.is_none() {
                        return (Some(String::from("$!")), comsubs);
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
                            if unbound.is_some() {
                                return (unbound, comsubs);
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
    pub(super) fn scan_evolved_env_vars(&self) -> crate::shell::var_table::VarTable {
        let mut env =
            crate::executor::expand_braced_indices::env_vars_with_pending_subscript_writes(
                &self.shell_state.env_vars,
            )
            .into_owned();
        let records = crate::executor::expand_braced_indices::scan_sim_snapshot();
        if records.is_empty() {
            return env;
        }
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
        env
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
        if unbound.is_some() {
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

    pub(in crate::executor) fn nounset_unbound_parameter(&self, word: &str) -> Option<String> {
        let mut chars = word.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == DATA_DOLLAR {
                continue;
            }
            if ch == '`' {
                // Backtick command substitution: same forked-child nounset
                // boundary as `$( ... )` (GNU subst.c:7143 command_substitute
                // handles both spellings; probe p5: `echo `echo $U`` prints
                // an empty substitution and the script continues). Skip the
                // whole body — backslash-escaped backticks included — so the
                // parent scan never fires on the child's variables
                // (rubash#307).
                while let Some(body_ch) = chars.next() {
                    if body_ch == '\\' {
                        chars.next();
                        continue;
                    }
                    if body_ch == '`' {
                        break;
                    }
                }
                continue;
            }
            if ch != '$' {
                continue;
            }

            match chars.peek().copied() {
                Some('{') => {
                    chars.next();
                    let mut name = String::new();
                    for name_ch in chars.by_ref() {
                        if name_ch == '}' {
                            break;
                        }
                        name.push(name_ch);
                    }
                    if let Some(reported) = self.nounset_braced_parameter_is_unbound(&name) {
                        return Some(reported);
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
                    chars.next();
                    let index = first.to_digit(10).unwrap_or(0) as usize;
                    if index > 0
                        && self
                            .shell_state
                            .positional_window()
                            .get(index - 1)
                            .is_none()
                    {
                        return Some(format!("${first}"));
                    }
                }
                Some(first) if is_shell_name_start(first) => {
                    let mut name = String::new();
                    while let Some(name_ch) = chars.peek().copied() {
                        if !is_shell_name_char(name_ch) {
                            break;
                        }
                        chars.next();
                        name.push(name_ch);
                    }
                    // Route through the braced check so the nounset test
                    // follows nameref chains to their final target
                    // (nameref25.sub: $r0 with r0->b unset is unbound).
                    if let Some(reported) = self.nounset_braced_parameter_is_unbound(&name) {
                        return Some(reported);
                    }
                }
                Some('?') | Some('$') | Some('@') | Some('*') | Some('#') | Some('-') => {
                    chars.next();
                }
                Some('!') => {
                    // GNU subst.c param_expand case '!' (10533-10550): a
                    // BARE `$!` with no asynchronous pid reports uerror =
                    // "$" + '!' — the diagnostic name carries the sigil
                    // (`$!: unbound variable`, rubash#290), exactly like
                    // the bare `$1`..`$9` arm above (uerror at 10489).
                    // The BRACED `${!}` form is different: it goes through
                    // parameter_brace_expand (10163-10170), whose
                    // err_unboundvar(name) has no `$` — that path is
                    // nounset_braced_parameter_is_unbound and stays "!"
                    // (posixexp1).
                    chars.next();
                    if self.shell_state.last_background_pid.is_none() {
                        return Some(String::from("$!"));
                    }
                }
                Some('(') => {
                    chars.next();
                    if chars.peek().copied() == Some('(') {
                        // `$(( ... ))` is arithmetic expansion, evaluated in
                        // the PARENT (no fork): an unbound name inside is a
                        // parent-side fatal error (GNU expr.c expr_streval;
                        // probe p3: `x=$(($U))' under set -u exits the
                        // script with 1), judged at this walk position
                        // (rubash#3498, see nounset_arith_expansion_verdict).
                        let mut span = vec!['('];
                        span.extend(chars.clone());
                        if let Some((body, end)) = arith_expansion_body_at(&span, 0) {
                            let (unbound, _bodies) = self.nounset_arith_expansion_verdict(&body);
                            if unbound.is_some() {
                                return unbound;
                            }
                            for _ in 1..end {
                                chars.next();
                            }
                        }
                        continue;
                    }
                    // `$( ... )` command substitution: GNU forks
                    // (subst.c:7143 command_substitute -> the child's
                    // parse_and_execute does the nounset check), so an
                    // unbound variable in the body ends only the forked
                    // substitution — the parent word keeps expanding
                    // (rubash#307: `x=$(echo $U)' continues, assignment
                    // takes the comsub status). The parent scan must treat
                    // the whole span as a unit and never look inside — skip
                    // it balanced and quote-aware, like the byte-index
                    // comsub skipper in next_quoted_parameter_expansion_start.
                    let mut depth = 1usize;
                    let mut single = false;
                    let mut double = false;
                    while let Some(body_ch) = chars.next() {
                        match body_ch {
                            '\\' if !single => {
                                chars.next();
                            }
                            '\'' if !double => single = !single,
                            '"' if !single => double = !double,
                            '(' if !single && !double => depth += 1,
                            ')' if !single && !double => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Some(_) | None => {}
            }
        }
        None
    }

    /// GNU subst.c check_unbound_variable / parameter_brace_expand: under
    /// nounset, decide whether the parameter inside `${...}` (or a bare
    /// `$name`) is unbound and, if so, which name GNU reports in the
    /// `unbound variable` diagnostic. An array-element reference evaluates
    /// its subscript arithmetically before the element check, so an unset
    /// name inside the subscript reports that name even when the array
    /// itself is unset (nameref25.sub ok 4 reports `k`, not `r` or `a[k]`).
    /// rubash#1168: for a `${subject<op>word}` fragment whose operator is
    /// `-`/`=`/`+` (either `:`-prefixed or bare), decide whether GNU
    /// would expand `word` at all, and if so scan it for unbound
    /// references with the ordinary word scanner. Branch conditions follow
    /// subst.c parameter_brace_expand check_nullness: the `:` forms test
    /// unset-or-null, the bare forms test unset only; `-`/`=` expand the
    /// word when the test FAILS the subject, `+` when it passes.
    pub(super) fn nounset_operator_word_unbound(
        &self,
        brace_core: &str,
        operator_tail: &str,
    ) -> Option<String> {
        let (colon, op, word) = if let Some(rest) = operator_tail.strip_prefix(':') {
            (true, rest.as_bytes().first().copied()?, &rest[1..])
        } else {
            (
                false,
                operator_tail.as_bytes().first().copied()?,
                &operator_tail[1..],
            )
        };
        if !matches!(op, b'-' | b'=' | b'+') || word.is_empty() {
            return None;
        }
        let subject = &brace_core[..parameter_reference_len(brace_core)];
        // niubash#993 §1: the subject's set/null verdict is judged
        // against the simulated walk first — an earlier `:=`/`=`
        // fragment already bound it by the time this fragment is
        // reached (subst.c:7966 parameter_brace_expand_rhs). A
        // set-unknown simulation settles the `:`-less tests outright
        // (bound is bound); the colon forms need the null-ness the
        // simulation cannot promise, so they scan nothing — a false
        // skip heals at the real expansion while a false scan is a
        // fatal GNU never raises. An undecidable probe keeps the
        // pre-command fetch, the verdict today's scan used.
        let value = match self.scan_error_value(subject) {
            ScanValue::Set(value) => Some(value),
            ScanValue::Unset => None,
            ScanValue::SetUnknown => {
                if colon {
                    return None;
                }
                if op == b'+' {
                    return self.nounset_unbound_parameter(word);
                }
                return None;
            }
            ScanValue::Undecidable => self.parameter_operator_value(subject),
        };
        let word_expanded = match op {
            b'-' | b'=' => {
                if colon {
                    value.as_deref().is_none_or(|v| v.is_empty())
                } else {
                    value.is_none()
                }
            }
            _ => {
                if colon {
                    value.as_deref().is_some_and(|v| !v.is_empty())
                } else {
                    value.is_some()
                }
            }
        };
        if !word_expanded {
            return None;
        }
        self.nounset_unbound_parameter(word)
    }

    pub(in crate::executor) fn nounset_braced_parameter_is_unbound(
        &self,
        name: &str,
    ) -> Option<String> {
        if let Some(reported) = self.nounset_braced_head_is_unbound(name) {
            return Some(reported);
        }
        self.nounset_braced_operator_word_unbound(name)
    }

    /// GNU subst.c parameter_brace_expand: once the head reference's own
    /// unbound check (subst.c:10170-10180) passes, the words the expansion
    /// ALWAYS evaluates are expanded under the same nounset rule — the
    /// substring offset/length (subst.c:8395 verify_substring_values via
    /// expand_arith_string + param_expand), the patsub pattern and
    /// replacement (subst.c:9387 parameter_brace_patsub), the
    /// prefix/suffix removal patterns, and the casemod pattern. An unset
    /// `$name` inside one reports `name: unbound variable` exactly like a
    /// top-level reference (rubash#1149). The lazy default / assign /
    /// alternate / error words are NOT scanned here: GNU expands them
    /// only when the operator fires on the head's state, which the head
    /// check already adjudicated.
    pub(super) fn nounset_braced_operator_word_unbound(&self, name: &str) -> Option<String> {
        // The `#` length form owns its tail elsewhere (its remainders are
        // the `$#` parameter's own operators or bad substitutions), and
        // the `!` indirect form's tails are adjudicated by the indir arms
        // of parameter_expansion_error_in_word_context.
        if name.starts_with(['#', '!']) {
            return None;
        }
        if let Some((_, pattern, replacement, _)) = parse_parameter_replacement(name) {
            if let Some(unbound) = self.nounset_unbound_parameter(pattern) {
                return Some(unbound);
            }
            if let Some(unbound) = self.nounset_unbound_parameter(replacement) {
                return Some(unbound);
            }
            return None;
        }
        if let Some((_, _, pattern)) = parse_parameter_case_mod(name) {
            return self.nounset_unbound_parameter(pattern);
        }
        // Single-char special parameters (`@`, `*`) are in OPERATOR_SET,
        // so parameter_reference_len stops at 0 for them; they are their
        // own one-char reference.
        let ref_len = parameter_reference_len(name);
        let ref_len = if ref_len == 0 {
            name.chars().next().map_or(0, |c| c.len_utf8())
        } else {
            ref_len
        };
        let tail = &name[ref_len..];
        if let Some(rest) = tail.strip_prefix(':') {
            if matches!(rest.chars().next(), Some('-' | '=' | '+' | '?')) {
                return None;
            }
            let (offset, length, has_length) =
                crate::executor::parameter_core::split_top_level_colon(rest);
            if let Some(unbound) = self.nounset_unbound_parameter(offset) {
                return Some(unbound);
            }
            if has_length {
                if let Some(unbound) = self.nounset_unbound_parameter(length) {
                    return Some(unbound);
                }
            }
            return None;
        }
        if let Some(pattern) = tail
            .strip_prefix("##")
            .or_else(|| tail.strip_prefix('#'))
            .or_else(|| tail.strip_prefix("%%"))
            .or_else(|| tail.strip_prefix('%'))
        {
            return self.nounset_unbound_parameter(pattern);
        }
        None
    }

    pub(super) fn nounset_braced_head_is_unbound(&self, name: &str) -> Option<String> {
        if name == "!" {
            // GNU subst.c: the last-background-pid parameter is unset until a
            // background job runs; under nounset it reports an unbound
            // variable (posixexp1).
            return self
                .shell_state
                .last_background_pid
                .is_none()
                .then(|| String::from("!"));
        }

        // GNU subst.c parameter_brace_expand: an indexed-array element
        // reference `a[sub]` evaluates `sub` arithmetically before any
        // operator or element test, so under nounset an unset name inside
        // the subscript reports that name (nameref25.sub: `${a[k]}` and
        // `r->a[k]` with k unset both report `k: unbound variable`, even
        // behind a `:-` operator). Associative subscripts are literal keys
        // and are not evaluated.
        if let Some((abase, sub)) = split_leading_array_ref(name.strip_prefix('#').unwrap_or(name))
        {
            if !self.is_assoc_parameter_array(abase) {
                if let Some(unset) = self.nounset_subscript_unset_name(sub) {
                    return Some(unset);
                }
            }
        }

        // GNU subst.c parameter_brace_expand_indir under nounset:
        // `${!name}` / `${!name@T}` report `!name` when the indirection
        // TARGET is unbound — including a target array whose cell has no
        // elements (check_unbound_variable treats array_cell(v)==0 as
        // unbound for scalar forms; new-exp15 `-uc` runs). An unset
        // indirection source is "invalid indirect expansion" elsewhere,
        // not an unbound diagnostic, and `[@]`/`[*]` list forms (either on
        // the source or produced by the target) are never unbound.
        if let Some(indirect) = name.strip_prefix('!') {
            // rubash#2666: a `@a`/`@A` suffix on the indirection moves the
            // TARGET judgment onto the display-transform rule (any element
            // keeps it bound) — GNU subst.c:8927 parameter_brace_transform
            // admits a NULL value for xc 'a'/'A', and new-exp15.sub line 29
            // `-uc` keeps `${!bar@a}` bound for a sparse `A=([1]=one)`.
            let transform_suffix = indirect
                .strip_suffix("@a")
                .or_else(|| indirect.strip_suffix("@A"));
            let base = transform_suffix.unwrap_or(indirect);
            if base.ends_with("[@]") || base.ends_with("[*]") {
                return None;
            }
            let resolved = self
                .resolved_variable_name(base)
                .unwrap_or_else(|| base.to_string());
            // A positional/special SOURCE (all digits, `#`, `?`, `@`, `*`)
            // has no variable cell of its own: find_indir resolves t from
            // $0 / $# / $? / the positional list (subst.c:7839-7881), and
            // the caller's unbound check (subst.c:10164-10175) still tests
            // the parameter t names and reports the whole `!base`
            // (rubash#3784; GNU 5.3.20: `set -u; BASH_ARGV0=target;
            // echo ${!0}` -> `!0: unbound variable`, status 127).
            if !base.is_empty() && base.chars().all(|c| c.is_ascii_digit())
                || base.len() == 1 && matches!(base, "#" | "?" | "@" | "*")
            {
                let target = self.indirect_holder_target_name(base)?;
                if target.ends_with("[@]") || target.ends_with("[*]") {
                    return None;
                }
                if !Self::is_valid_indirect_target(&target) {
                    return None;
                }
                let bound = if transform_suffix.is_some() {
                    self.nounset_transform_target_bound(&target)
                } else {
                    self.indirect_target_parameter_is_bound(&target)
                };
                return (!bound).then(|| format!("!{base}"));
            }
            // GNU subst.c:7883-7920 parameter_brace_expand_indir + the
            // caller's unbound check at subst.c:10164-10175 — three ordered
            // outcomes for the indirection SOURCE:
            // 1. entry absent (find_variable_last_nameref == 0):
            //    "invalid indirect expansion" fires BEFORE any nounset
            //    check — defer to that scan (return None here);
            // 2. entry exists but declared-unset (bare declare/local):
            //    no indir error, the NULL value leaves the whole expansion
            //    unset, and the caller's err_unboundvar(name) reports the
            //    full `!base` under nounset (WSL 5.3.0: `set -u; declare x;
            //    echo ${!x}` -> `!x: unbound variable`, rubash#529);
            // 3. entry has a value: an invalid target value raises
            //    "invalid variable name" INSIDE parameter_brace_expand_indir
            //    (subst.c:7955-7961) before the caller's unbound check —
            //    defer to that scan too (WSL 5.3.0: `set -u; x=; ${!x}` and
            //    `set -u; x=1bad; ${!x}` both report the VALUE, not `!x`).
            match self.shell_state.env_vars.get(&resolved).cloned() {
                None => {
                    // Outcome 2 only for a declared-unset NON-nameref entry:
                    // a never-set name or an empty-cell / circular nameref
                    // keeps outcome 1 ("invalid indirect expansion" before
                    // any nounset check — variables.c:2070 returns NULL for
                    // an empty-cell nameref even though the entry exists).
                    let plain_entry = matches!(
                        self.nameref_resolution(&resolved),
                        NamerefResolution::NotNameref
                    ) && is_marked_var(
                        &self.shell_state.env_vars,
                        DECLARED_UNSET_VARS,
                        &resolved,
                    );
                    return plain_entry.then(|| format!("!{base}"));
                }
                Some(target) => {
                    if target.ends_with("[@]") || target.ends_with("[*]") {
                        return None;
                    }
                    if !Self::is_valid_indirect_target(&target) {
                        return None;
                    }
                    let bound = if transform_suffix.is_some() {
                        self.nounset_transform_target_bound(&target)
                    } else {
                        self.indirect_target_parameter_is_bound(&target)
                    };
                    return (!bound).then(|| format!("!{base}"));
                }
            }
        }

        // GNU subst.c:9807 parameter_brace_expand: the parameter reference
        // ends at the first `#%^,:-=?+/@}` operator character (string_extract
        // with SX_VARNAME, subst.c:791, skipping well-formed `[...]`
        // subscripts at subst.c:812-818). The unbound check at
        // subst.c:10170-10180 applies only to the substring / patsub /
        // casemod / attribute / `#` / `%` / bare forms — the default,
        // assign and alternate operators (`-`, `=`, `+`, the `:`-prefixed
        // versions) never report unbound, so bail only when the OPERATOR is
        // one of those. A `-`/`=`/`+` inside a pattern after `#`/`%`/`/` is
        // pattern text, not an operator (`${x#[a-]}` still reports x,
        // rubash#311).
        let brace_core = name.strip_prefix('#').unwrap_or(name);
        let operator_tail = &brace_core[parameter_reference_len(brace_core)..];
        let operator_head = operator_tail.as_bytes().first().copied();
        let default_value_operator = matches!(operator_head, Some(b'-') | Some(b'=') | Some(b'+'))
            || (operator_head == Some(b':')
                && matches!(
                    operator_tail.as_bytes().get(1),
                    Some(b'-') | Some(b'=') | Some(b'+') | Some(b'?')
                ));

        // GNU subst.c parameter_brace_expand: the default/assign/
        // alternate operators shield the SUBJECT from the unbound check,
        // but the operator's WORD is a fresh expansion context: when the
        // branch that expands the word is taken, an unbound reference
        // inside it (a bare `$u2` in `${u1:-$u2}`) reports exactly like a
        // top-level one (rubash#1168). A nested `${u2:-deep}` stays
        // shielded by its own operator — the recursive scan applies the
        // same rule per fragment. `:?` is excluded: its word is only
        // expanded on the error path itself.
        if default_value_operator {
            return self.nounset_operator_word_unbound(brace_core, operator_tail);
        }

        if name.is_empty()
            || matches!(name, "#" | "@" | "*" | "?" | "$" | "-" | "0")
            || name.starts_with('!')
            || parse_parameter_error_operator(name, self.posix_mode_enabled()).is_some()
        {
            return None;
        }

        // GNU subst.c parameter_brace_expand: under nounset the attribute
        // transforms ${name@a}/${name@A} report the target as unbound when it
        // has no value, even though the transforms themselves would expand
        // (new-exp15 `-uc` cases; check_unbound_variable precedes
        // string_transform). Run this before the generic `@` bail-out.
        if let Some(stripped) = name.strip_suffix("@a").or_else(|| name.strip_suffix("@A")) {
            // `${arr[@]@a}`/`${arr[*]@a}` expand the element list — like
            // `arr[@]` itself they are never unbound, even when the array
            // has no elements (GNU subst.c:8856 array_transform handles the
            // empty cell without a value check).
            if stripped.ends_with("[@]") || stripped.ends_with("[*]") {
                return None;
            }
            let target = stripped.strip_prefix('!').unwrap_or(stripped);
            let resolved = self
                .resolved_variable_name(target)
                .unwrap_or_else(|| target.to_string());
            // GNU judges the display transforms by the CELL (any element,
            // variables.c:1912 var_isset), not by element 0 — a sparse
            // `A=([1]=one)` stays bound (rubash#2666).
            return (!self.nounset_transform_target_bound(&resolved)).then(|| stripped.to_string());
        }

        // GNU subst.c:10170-10180: `c == '@'` (attribute/transform
        // operator) IS in the unbound-check list, so `${UNSET@Q}` and
        // `${UNSET@[Q]}` report `UNSET`. Only `@` inside the parameter
        // REFERENCE — `[@]`/`[*]` subscripts or @-bearing subscript
        // text — keeps the never-unbound bail (all-element forms are
        // excluded by the `(name[0] == '@' || name[0] == '*') &&
        // name[1] == 0` / all_element_arrayref guard at subst.c:10177).
        let reference_portion = &brace_core[..brace_core.len() - operator_tail.len()];
        if reference_portion.contains('@') {
            return None;
        }

        // GNU subst.c parameter_brace_expand / parameter_brace_expand_length:
        // value-consuming operators (pattern removal, case modification,
        // substitution, and the substring form) require the base parameter's
        // value, so under nounset an unset base reports an unbound variable
        // (posixexp1: the length form printed 0 and the pattern-removal forms
        // printed empty). Default/assign/alternate operators stay excluded
        // above; arrays keep their own semantics.
        let core = name.strip_prefix('#').unwrap_or(name);
        let base_len = core
            .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
            .unwrap_or(core.len());
        let base = &core[..base_len];
        if base.len() < core.len() || core.len() != name.len() {
            // GNU subst.c:9935-9951 parameter_brace_expand: every unbound
            // diagnostic for the `${#...}` length form reports `name+1` —
            // the direct route calls err_unboundvar (name+1) (subst.c:9948)
            // and the scalar route rewrites `#name` to `$name` before
            // expanding (subst.c:8353-8357, reported by expand_word_internal
            // subst.c:11023-11027) — so the `#` never appears in the
            // message (`#UNSET` reports `UNSET`, `#1` reports `1`,
            // `#a[0]` reports `a[0]`; issue #200). `core` is `name`
            // unchanged when there is no leading `#`.
            if let Ok(index) = base.parse::<usize>() {
                // GNU err_unboundvar(name) carries the bare reference
                // (`1`, not `1#pat`).
                let reference = &core[..parameter_reference_len(core)];
                return (index > 0
                    && self
                        .shell_state
                        .positional_window()
                        .get(index - 1)
                        .is_none())
                .then(|| reference.to_string());
            }
            if is_shell_name(base) {
                // GNU subst.c:9807: the parameter reference ends at the
                // first `#%^,:-=?+/@}` operator. With an operator tail,
                // the unbound check at subst.c:10170-10180 runs on the
                // PRE-OPERATOR reference only: `${a[5]#z}` checks element
                // 5 and reports `a[5]`, and err_unboundvar(name) reports
                // the bare reference — `${UNSET#pat}` reports `UNSET`,
                // never the pattern text (rubash#311). Without a tail
                // the value/length forms below keep their routes.
                let reference_end = parameter_reference_len(core);
                if reference_end < core.len() {
                    let reference = &core[..reference_end];
                    if let Some((abase, sub)) = parse_array_subscript(reference) {
                        return self.nounset_array_element_unbound(abase, sub, reference);
                    }
                    // GNU subst.c:10170-10180: the attribute-transform
                    // operator (`c == '@'`) IS in the unbound-check list.
                    // The check judges var_is_set == (temp != 0) where the
                    // fetch ran before the transform, so the value-consuming
                    // transforms (`@Q`, `@K`, `@P`, `@E`, `@U` — parameter_
                    // brace_transform subst.c:8927 returns NULL for a NULL
                    // value) keep the element-0 scalar rule: an empty or
                    // sparse array reports unbound for `${A@Q}` exactly like
                    // the scalar form `${A}` (GNU 5.3.20 matrix,
                    // rubash#2666). The display transforms `@a`/`@A` were
                    // routed above by their own branch.
                    let operator_tail = &core[reference_end..];
                    if operator_tail.len() == 2
                        && operator_tail.as_bytes()[0] == b'@'
                        && matches!(
                            operator_tail.as_bytes()[1],
                            b'a' | b'A' | b'K' | b'Q' | b'P' | b'E' | b'U'
                        )
                    {
                        return (!self.nounset_variable_bound(base)).then(|| reference.to_string());
                    }
                    return (!self.scan_sim_says_bound(base)
                        && !self.dynamic_parameter_is_set(base)
                        && !self.shell_state.env_vars.contains_key(base)
                        && self.session_env_var(base).is_none())
                    .then(|| reference.to_string());
                }
                // GNU subst.c: the VALUE form `${a[k]}` is unbound when the
                // element itself does not exist, reporting the full `a[k]`
                // reference (nameref25.sub ok 1 reports `a[k]: unbound
                // variable` for an empty array). The LENGTH form `${#a[k]}`
                // is owned by array_length_reference (subst.c:7488-7519)
                // instead: a real array never reports unbound there — unset
                // elements have length 0 (subst.c:7538-7539 and 7571-7574;
                // `${#a[5]}` with a=(x) and `${#h[missing]}` with a set
                // assoc both print `0` under nounset, probes 2026-09-27) —
                // while an absent, declared-unset, or scalar base IS unbound
                // (subst.c:7502-7508) via the fatal INTMAX_MIN route
                // (subst.c:9945-9951, e.g. `b[0]: unbound variable` for a
                // set scalar under nounset).
                if let Some((abase, sub)) = parse_array_subscript(core) {
                    if core.len() == name.len() {
                        return self.nounset_array_element_unbound(abase, sub, core);
                    }
                    if sub == "@" || sub == "*" {
                        // The `@`/`*` subscript takes array_length_reference's
                        // non-fatal ksh93 branch (subst.c:7510-7516), which
                        // expand_braced_indexed_parameter reports with the
                        // expansion-error rails; never fatal from here.
                        return None;
                    }
                    return self.nounset_length_reference_unbound(abase, core);
                }
                return (!self.scan_sim_says_bound(base)
                    && !self.dynamic_parameter_is_set(base)
                    && !self.shell_state.env_vars.contains_key(base)
                    && self.session_env_var(base).is_none())
                .then(|| core.to_string());
            }
            return None;
        }

        if let Ok(index) = name.parse::<usize>() {
            return (index > 0
                && self
                    .shell_state
                    .positional_window()
                    .get(index - 1)
                    .is_none())
            .then(|| name.to_string());
        }

        if is_shell_name(name) {
            // GNU subst.c check_unbound_variable: under nounset a nameref
            // is tested through to its final target, so a reference to an
            // unset variable (or to an absent array element) is unbound
            // (nameref25.sub ok 2-4); @/* cells and invalid cells are not.
            if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name) {
                let cell = self
                    .shell_state
                    .env_vars
                    .get(name)
                    .cloned()
                    .unwrap_or_default();
                if cell.ends_with("[@]") || cell.ends_with("[*]") {
                    return None;
                }
                if let Some((base, key)) = parse_array_subscript(&cell) {
                    if self.is_assoc_parameter_array(base) {
                        let assoc_key = self.assoc_subscript_key(key);
                        return self
                            .parameter_array_storage(base)
                            .and_then(|storage| assoc_value_at(&storage, &assoc_key))
                            .is_none()
                            .then(|| name.to_string());
                    }
                    // GNU evaluates the cell's subscript first; an unset
                    // subscript name reports itself rather than the nameref
                    // (nameref25.sub ok 4 reports `k: unbound variable`).
                    if let Some(unset) = self.nounset_subscript_unset_name(key) {
                        return Some(unset);
                    }
                    return self
                        .nounset_indexed_element_absent(base, key)
                        .then(|| name.to_string());
                }
                if is_shell_name(&cell) {
                    let target = self
                        .resolved_variable_name(&cell)
                        .unwrap_or_else(|| cell.clone());
                    return (!self.scan_sim_says_bound(&target)
                        && !self.dynamic_parameter_is_set(&target)
                        && !self.shell_state.env_vars.contains_key(&target)
                        && self.session_env_var(&target).is_none())
                    .then(|| name.to_string());
                }
                return None;
            }
            return (!self.nounset_variable_bound(name)).then(|| name.to_string());
        }

        None
    }

    /// niubash#993 §1: does the in-order scan's simulated-binding table
    /// already hold a `:=`/`=` bind for `name`? Exact set-ness and
    /// set-unknown both count as bound — GNU's
    /// parameter_brace_expand_rhs (subst.c:7966) bound them by the time
    /// a later fragment is judged.
    pub(super) fn scan_sim_says_bound(&self, name: &str) -> bool {
        matches!(
            self.scan_sim_value(name),
            Some(ScanValue::Set(_)) | Some(ScanValue::SetUnknown)
        )
    }

    /// GNU subst.c check_unbound_variable: a variable is unbound under
    /// nounset when it has no value — and an array/assoc cell with zero
    /// elements counts as unset for scalar-form expansions (new-exp15
    /// `-uc`: `${foo}` / `${foo@a}` on `declare -a foo=()` report
    /// `foo: unbound variable`, while `${foo[@]}` stays bound).
    pub(super) fn nounset_variable_bound(&self, name: &str) -> bool {
        // niubash#993 §1: a `:=`/`=` fragment earlier in the same
        // left-to-right expansion walk already bound this name when the
        // reference is judged — the simulated table holds that evolved
        // state (subst.c:7966 parameter_brace_expand_rhs binds as it
        // goes inside expand_word_internal's single walk).
        if self.scan_sim_says_bound(name) {
            return true;
        }
        if self.dynamic_parameter_is_set(name) {
            return true;
        }
        // GNU variables.c: the dynamic stack arrays (BASH_SOURCE,
        // BASH_LINENO, FUNCNAME, BASH_ARGV, BASH_ARGC, PIPESTATUS) are
        // dynamic-var cells whose value is composed live from the
        // call/source stacks, so the scalar form is bound exactly when
        // element 0 of that composed view exists. The env mirror is only
        // refreshed where source frames are pushed, so mirror-based
        // adjudication can report a live array as unbound on paths the
        // push never took (bats#385 under rubash#2212: ${BASH_SOURCE[0]}
        // in a command substitution at a fresh main script's top level).
        // An explicit `unset` of the name (UNSET_DYNAMIC_VARS) keeps the
        // unbound verdict.
        if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            if let Some(view) = self.dynamic_stack_array_values(name) {
                return !view.is_empty();
            }
        }
        // GNU variables.c bind: att_invisible (rubash DECLARED_UNSET_VARS)
        // means the cell carries no value — the name is unbound even when a
        // stale typed-mirror cell or an inherited process-env residue
        // exists (the same invariant the scalar value read applies at
        // variable_state.rs — rubash#409; a `local NAME` declared-unset
        // must report `NAME: unbound variable`, rubash#970). The
        // contains_key conjunct keeps a leftover mark from masking a real
        // binding the way a re-assignment leaves it.
        if is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, name)
            && !self.shell_state.env_vars.contains_key(name)
        {
            return false;
        }
        // GNU variables.c find_variable returns the CELL, and the scalar
        // form reads element/key "0" of it:
        //   subst.c:7787-7790 parameter_brace_expand_word()
        //     assoc_p (var) -> assoc_reference (assoc_cell (var), "0")
        //     array_p (var) -> array_reference (array_cell (var), 0)
        //   array.c:657 array_reference() / assoc.c:120 assoc_reference()
        //     return NULL when that element is absent
        //   subst.c:10162-10169 parameter_brace_expand()
        //     var_is_set == 0 -> err_unboundvar (error.c:448)
        // So the scalar form is bound EXACTLY when element 0 exists: a
        // non-empty array holding no element 0 (`a=([3]=x)`, or `(x y)` after
        // `unset "a[0]"`) is unbound for `${a}`, while `${a[@]}` stays bound
        // because all_element_arrayref exempts the `@`/`*` forms from that
        // check. The previous rule ("the cell holds any element") was wrong
        // in both directions. A scalar whose text merely looks like an array
        // (x='()', rubash #311: liquidprompt tools/config-from-doc.sh) is
        // still bound — it is a scalar cell, not an array one.
        //
        // For arrays and assoc arrays the MIRROR decides, through the same
        // helpers the value read uses (variable_state.rs:462-470
        // scalar_parameter_value -> assoc_value_at(storage, "0") /
        // array_value_at(storage, 0)), so boundness and the value it guards
        // agree by construction. The typed cell is consulted for scalars and
        // for unmarked arrays only: the ASSOC cell has no writer-side sync
        // at all — only declare/printf create it, and every later mirror
        // write (`m[k]=v`, `unset "m[k]"`, `m=(...)`, `printf -v m[k]`, …)
        // leaves it stale (rubash#618) — so trusting it let a stale cell
        // print a value while calling the name bound, or abort a working
        // script as unbound. Both parses are content-addressed memos
        // (arrays/storage.rs:64, assignment_helpers.rs:491) and the value
        // read performs the same one, so this costs a cache hit.
        let assoc_marked = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name);
        let array_marked = is_marked_array_var(&self.shell_state.env_vars, name);
        if assoc_marked || array_marked {
            return self.array_scalar_form_is_bound(name, assoc_marked);
        }
        if let Some(variable) = self.shell_state.variables.get(name) {
            return match &variable.value {
                crate::shell::ShellValue::Scalar(_) => true,
                crate::shell::ShellValue::IndexedArray(entries) => entries.contains_key(&0),
                crate::shell::ShellValue::AssociativeArray(entries) => entries.contains_key("0"),
            };
        }
        match self.shell_state.env_vars.get(name) {
            Some(value) => {
                if value.starts_with(STORAGE_WORD_PREFIX) {
                    let resolved = self
                        .resolved_variable_name(name)
                        .unwrap_or_else(|| name.to_string());
                    return self
                        .parameter_array_storage(&resolved)
                        .map(|storage| {
                            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
                                assoc_value_at(&storage, "0").is_some()
                            } else {
                                array_value_at(&storage, 0).is_some()
                            }
                        })
                        .unwrap_or(false);
                }
                true
            }
            None => !array_marked && self.session_env_var_exact(name).is_some(),
        }
    }

    /// Boundness of the scalar form for an array/assoc-marked name: element
    /// 0 (array.c:657) or key "0" (assoc.c:120), read from the mirror — the
    /// same representation the value read consults, so the two cannot
    /// disagree (see nounset_variable_bound).
    pub(super) fn array_scalar_form_is_bound(&self, name: &str, assoc_marked: bool) -> bool {
        let resolved = self
            .resolved_variable_name(name)
            .unwrap_or_else(|| name.to_string());
        let assoc =
            assoc_marked || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved);
        self.parameter_array_storage(&resolved)
            .map(|storage| {
                if assoc {
                    assoc_value_at(&storage, "0").is_some()
                } else {
                    array_value_at(&storage, 0).is_some()
                }
            })
            .unwrap_or(false)
    }

    /// Boundness of an attribute-transform TARGET (`${name@a}` /
    /// `${name@A}` / the `!indirect@a` forms) under nounset: the
    /// attribute-display transforms never consume the scalar value, so GNU
    /// judges them by the CELL, not by element 0 — variables.c:1912
    /// `var_isset` (`var->value != 0`; for an array cell the pointer is
    /// non-NULL the moment ANY element exists) and subst.c:8927
    /// parameter_brace_transform's `if (value == 0 && xc != 'A' && xc !=
    /// 'a') return NULL`, which lets the display transforms run on a NULL
    /// value. Empirical GNU 5.3.20 matrix (probes 2026-12-16,
    /// new-exp15.sub -uc block): `declare -a A=([1]=one)` keeps `${A@a}`
    /// bound (prints `a`) while the scalar form `${A}` — array.c:657
    /// `array_reference(cell, 0)` — reports `A: unbound variable`; an
    /// empty `declare -a A=()` is unbound for BOTH forms.
    ///
    /// The prologue mirrors `nounset_variable_bound` (simulated `:=`/`=`
    /// binds, dynamic parameters, dynamic stack arrays, declared-unset
    /// invisibility); only the array/assoc verdict differs — ANY element
    /// instead of element 0.
    pub(super) fn nounset_transform_target_bound(&self, name: &str) -> bool {
        if self.scan_sim_says_bound(name) {
            return true;
        }
        if self.dynamic_parameter_is_set(name) {
            return true;
        }
        if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            if let Some(view) = self.dynamic_stack_array_values(name) {
                return !view.is_empty();
            }
        }
        if is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, name)
            && !self.shell_state.env_vars.contains_key(name)
        {
            return false;
        }
        let resolved = self
            .resolved_variable_name(name)
            .unwrap_or_else(|| name.to_string());
        let assoc_marked = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved);
        let array_marked = is_marked_array_var(&self.shell_state.env_vars, &resolved);
        if assoc_marked || array_marked {
            return self
                .parameter_array_storage(&resolved)
                .map(|storage| {
                    if assoc_marked {
                        !assoc_entries(&storage).is_empty()
                    } else {
                        !array_values(&storage).is_empty()
                    }
                })
                .unwrap_or(false);
        }
        if let Some(variable) = self.shell_state.variables.get(name) {
            return match &variable.value {
                crate::shell::ShellValue::Scalar(_) => true,
                crate::shell::ShellValue::IndexedArray(entries) => !entries.is_empty(),
                crate::shell::ShellValue::AssociativeArray(entries) => !entries.is_empty(),
            };
        }
        match self.shell_state.env_vars.get(name) {
            Some(value) => {
                if value.starts_with(STORAGE_WORD_PREFIX) {
                    let resolved = self
                        .resolved_variable_name(name)
                        .unwrap_or_else(|| name.to_string());
                    return self
                        .parameter_array_storage(&resolved)
                        .map(|storage| {
                            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
                                !assoc_entries(&storage).is_empty()
                            } else {
                                !array_values(&storage).is_empty()
                            }
                        })
                        .unwrap_or(false);
                }
                true
            }
            None => !array_marked && self.session_env_var_exact(name).is_some(),
        }
    }

    /// GNU subst.c check_unbound_variable: whether an `a[sub]` element
    /// reference is unbound -- `[@]`/`[*]` are never unbound, an absent
    /// element reports the whole `a[k]` reference text.
    /// GNU subst.c:7502-7508 array_length_reference: in the `${#base[sub]}`
    /// length form, an absent (var == 0), declared-unset (att_invisible ->
    /// DECLARED_UNSET_VARS), or non-array (assoc_p == 0 && array_p == 0,
    /// i.e. a plain scalar) base under nounset returns INTMAX_MIN, which the
    /// caller (subst.c:9945-9951 parameter_brace_expand) turns into a fatal
    /// `base[sub]: unbound variable`. A real array/assoc base never reaches
    /// that branch: unset elements report length 0 (subst.c:7538-7539).
    pub(super) fn nounset_length_reference_unbound(
        &self,
        base: &str,
        reported: &str,
    ) -> Option<String> {
        let storage = self.parameter_array_storage(base);
        let resolved = self
            .resolved_variable_name(base)
            .unwrap_or_else(|| base.to_string());
        let is_array = storage.as_deref().is_some_and(is_array_storage)
            || is_marked_array_var(&self.shell_state.env_vars, &resolved);
        // FUNCNAME is att_invisible outside functions (variables.c:1812),
        // so it is in the unbound class at function_depth == 0 here too.
        let unbound = storage.is_none()
            || (base == "FUNCNAME" && self.shell_state.function_depth == 0)
            || is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, &resolved)
            || !is_array;
        unbound.then(|| reported.to_string())
    }

    /// Build the printed (name, message) pair for a nounset fatal.
    /// GNU parameter_brace_expand evaluates the subscript before
    /// check_unbound_variable, so an indexed reference whose negative
    /// subscript lands before the array start first draws
    /// `base: bad array subscript` and only then the fatal
    /// `base[sub]: unbound variable` (rubash#1170). The nounset scan is
    /// side-effect-free (it can run speculatively), so the earlier line
    /// rides inside the message of the single diagnostic the caller
    /// prints: every print site formats `{prefix}{name}: {message}`,
    /// which reproduces the two GNU lines byte-for-byte. Positive-index
    /// and associative references are valid references and keep the
    /// plain single-line form.
    pub(super) fn nounset_unbound_diagnostic(&self, reported: String) -> (String, String) {
        if let Some((base, sub)) = parse_array_subscript(&reported) {
            if !self.is_assoc_parameter_array(base) {
                let index = self.eval_integer_assignment_value(sub);
                // A scalar/unset base has only element 0, so every
                // negative subscript is an invalid reference; an array
                // base is invalid only when the element is absent (the
                // subscript lands before the array start).
                let invalid = index < 0
                    && (!self.parameter_is_array_variable(base)
                        || self.nounset_indexed_element_absent(base, sub));
                if invalid {
                    return (
                        base.to_string(),
                        format!(
                            "bad array subscript\n{}{reported}: unbound variable",
                            self.diagnostic_prefix()
                        ),
                    );
                }
            }
        }
        (reported, "unbound variable".to_string())
    }

    pub(super) fn nounset_array_element_unbound(
        &self,
        base: &str,
        sub: &str,
        reported: &str,
    ) -> Option<String> {
        if sub == "@" || sub == "*" {
            return None;
        }
        // niubash#993 §1: an `:=`/`=` fragment earlier in this walk may
        // have bound exactly this element — `${a[0]:=el}` makes
        // `${a[0]}` (and the bare `$a` scalar read of element 0)
        // bound for everything the walk judges after it.
        if self.scan_sim_says_bound(&format!("{base}[{sub}]")) {
            return None;
        }
        // Dynamic stack arrays: adjudicate the element against the live
        // composed view, as in nounset_variable_bound — the env mirror
        // below is not refreshed on every path the stack itself takes
        // (bats#385 under rubash#2212).
        if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, base) {
            if let Some(view) = self.dynamic_stack_array_values(base) {
                let index = self.eval_integer_assignment_value(sub);
                let len = view.len() as i128;
                let effective = if index < 0 { len + index } else { index };
                return (effective < 0 || effective >= len).then(|| reported.to_string());
            }
        }
        if self.is_assoc_parameter_array(base) {
            let key = self.assoc_subscript_key(sub);
            return self
                .parameter_array_storage(base)
                .and_then(|storage| assoc_value_at(&storage, &key))
                .is_none()
                .then(|| reported.to_string());
        }
        // Scalar (or unset) base: only element 0 exists, and only when the
        // variable itself is set. Array storage consults the element table.
        // rubash#4689: check the declared array type (`parameter_is_array_variable`),
        // never a bare leading `'('` on a scalar value such as `COMP_WORDS="()"`
        // from prefix assignment `COMP_WORDS=() _get_cword`.
        match self.shell_state.env_vars.get(base) {
            Some(_) if self.parameter_is_array_variable(base) => self
                .nounset_indexed_element_absent(base, sub)
                .then(|| reported.to_string()),
            Some(_) => (self.eval_integer_assignment_value(sub) != 0).then(|| reported.to_string()),
            None => (!self.dynamic_parameter_is_set(base) && self.session_env_var(base).is_none()
                || self.eval_integer_assignment_value(sub) != 0)
                .then(|| reported.to_string()),
        }
    }

    /// GNU arrayfunc.c valid_array_reference + variables.c array_value:
    /// element existence for an indexed-array `a[sub]` reference. `sub` has
    /// already been screened for unset names by the caller.
    pub(super) fn nounset_indexed_element_absent(&self, base: &str, sub: &str) -> bool {
        // niubash#993 §1: a simulated `:=`/`=` bind for this element
        // counts as present.
        if self.scan_sim_says_bound(&format!("{base}[{sub}]")) {
            return false;
        }
        let index = self.eval_integer_assignment_value(sub);
        self.shell_state
            .env_vars
            .get(base)
            .and_then(|storage| {
                resolve_indexed_array_subscript(storage, index)
                    .and_then(|i| array_value_at(storage, i))
            })
            .is_none()
    }

    /// GNU arith.c: while evaluating an indexed-array subscript under
    /// nounset, the first unset variable name in the expression is the one
    /// reported as unbound (nameref25.sub ok 4).
    pub(super) fn nounset_subscript_unset_name(&self, subscript: &str) -> Option<String> {
        if subscript.contains('"') || subscript.contains('\'') {
            return None;
        }
        let mut chars = subscript.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '`' {
                // A command substitution inside the subscript is evaluated
                // by expand_arith_string (subst.c:3981) in a forked child
                // (subst.c:7143) — its variables are the child's business
                // and never leak to this scan (rubash#3540).
                while let Some(body_ch) = chars.next() {
                    if body_ch == '\\' {
                        chars.next();
                        continue;
                    }
                    if body_ch == '`' {
                        break;
                    }
                }
                continue;
            }
            if ch == '$' && chars.peek().copied() == Some('(') {
                chars.next();
                let mut depth = 1usize;
                while let Some(body_ch) = chars.next() {
                    if body_ch == '\\' {
                        chars.next();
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
                }
                continue;
            }
            if !is_shell_name_start(ch) {
                continue;
            }
            let mut token = String::from(ch);
            while let Some(&next) = chars.peek() {
                if !is_shell_name_char(next) {
                    break;
                }
                token.push(next);
                chars.next();
            }
            if !self.dynamic_parameter_is_set(&token)
                && !self.shell_state.env_vars.contains_key(&token)
                && self.session_env_var(&token).is_none()
            {
                return Some(token);
            }
        }
        None
    }

    /// GNU subst.c:3707 get_dollar_var_value: numeric parameter 0 is the
    /// special `$0` cell (dollar_vars[0], the shell/script name), while
    /// 1.. index the positional window. This is the lookup
    /// parameter_brace_expand_word (subst.c:7684 valid_number) performs
    /// for an all-digit NAME, so `${!0}`/`${!00}` indirect through $0's
    /// VALUE, never through $1 (rubash#3784).
    pub(in crate::executor) fn numeric_parameter_value(&self, index: usize) -> Option<String> {
        if index == 0 {
            return Some(self.script_name_value());
        }
        self.shell_state.positional_window().get(index - 1).cloned()
    }

    pub(in crate::executor) fn parameter_error_value(&self, name: &str) -> Option<String> {
        // GNU subst.c:7786 (parameter_brace_expand_word, PF_ALLINDS) +
        // subst.c:10142 (var_is_set/var_is_null): for `${arr[@]}` /
        // `${arr[*]}` the value an operator tests is the whole-array join
        // — NULL only when the array has NO elements, never merely
        // because an all-element subscript is not an element reference.
        // parameter_operator_value implements exactly that rule for
        // `:-`/`:=`; route the error-operator scan through it too, or
        // `${a[@]:?}` on a non-empty array misreads as unset
        // (array_element_parameter_value returns None for `[@]`/`[*]`)
        // and aborts the script (rubash#1174).
        if name.ends_with("[@]") || name.ends_with("[*]") {
            return self.parameter_operator_value(name);
        }
        match name {
            "#" => Some(self.shell_state.positional_window().len().to_string()),
            // GNU chk_atstar (subst.c): `$@`/`$*` are UNSET with zero
            // positional parameters, so `-` substitutes the default word
            // (more-exp.tests `${*-x}` with no args prints x) instead of
            // keeping a null value.
            "@" | "*" if self.shell_state.positional_window().is_empty() => None,
            // GNU string_list_dollar_star: `*` joins with IFS[0]; `@` space.
            "@" => Some(self.shell_state.positional_window().join(" ")),
            "*" => Some(self.positional_params_star_joined()),
            "?" => Some(self.dollar_question_status().to_string()),
            "$" => Some(self.shell_pid_value().to_string()),
            // `$!` is unset until the first background job (variables.c), so
            // `${!-ok 27}` substitutes `ok 27` and `${@-x}`/`${*-x}` with no
            // positionals substitute their default word.
            "!" if self.shell_state.last_background_pid.is_none() => None,
            "!" => Some(self.last_background_pid_value()),
            "-" => Some(self.shell_option_flags()),
            "0" => Some(self.script_name_value()),
            _ => {
                // GNU subst.c:10131: the five dynamic stack arrays
                // fetch element 0 of the live ARRAY object for the
                // operator tests — NULL when it has no element 0
                // (rubash#2334; see dynamic_stack_array_scalar).
                if let Some(fetch) = self.dynamic_stack_array_scalar(name) {
                    return fetch;
                }
                if let Some(value) = self.dynamic_parameter_value(name) {
                    return Some(value);
                }
                if let Ok(index) = name.parse::<usize>() {
                    return self.numeric_parameter_value(index);
                }
                if let Some(value) = self.array_element_parameter_value(name) {
                    return Some(value);
                }
                // GNU var_is_set/var_is_null on a BARE array name read
                // element 0 (variables.c get_string_value; assoc: key
                // "0"): an assoc without key "0", or a sparse indexed
                // array with no element 0, is NULL for the error
                // operators even though other elements exist. The raw
                // storage string is non-empty for any non-empty array,
                // so reading it directly made `${m:?}`/`${a:?}` on such
                // arrays silently pass (rubash#1597).
                if self.shell_state.env_vars.attr_of(name).nameref {
                    return match self.nameref_resolution(name) {
                        NamerefResolution::Target(target) => self.parameter_error_value(&target),
                        NamerefResolution::Circular => self.circular_fallback_value(name),
                        NamerefResolution::MaxDepth | NamerefResolution::Unresolved => None,
                        NamerefResolution::NotNameref => {
                            match self.shell_state.env_vars.get(name) {
                                Some(value) if self.parameter_is_array_variable(name) => {
                                    self.scalar_parameter_value(name, value)
                                }
                                value => value.cloned(),
                            }
                        }
                    };
                }
                match self.shell_state.env_vars.get(name) {
                    Some(value) if self.parameter_is_array_variable(name) => {
                        self.scalar_parameter_value(name, value)
                    }
                    value => value.cloned(),
                }
            }
        }
    }
}
