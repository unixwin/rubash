//! Unbound-parameter and braced-parameter nounset analysis.

use super::super::*;

impl Executor {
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
    pub(in crate::executor::parameter_errors) fn nounset_operator_word_unbound(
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
    pub(in crate::executor::parameter_errors) fn nounset_braced_operator_word_unbound(
        &self,
        name: &str,
    ) -> Option<String> {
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

    pub(in crate::executor::parameter_errors) fn nounset_braced_head_is_unbound(
        &self,
        name: &str,
    ) -> Option<String> {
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
}
