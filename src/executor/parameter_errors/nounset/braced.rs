//! Unbound-parameter and braced-parameter nounset analysis.

use super::super::*;

impl Executor {
    /// Zero-allocation fast path for `set -u` (`nounset`) pre-scans.
    /// Returns `true` only when `word` is guaranteed to contain no command
    /// substitutions, no `:=`/`=` assignment side effects, and no unbound
    /// parameters (either no `$`/backtick at all, or a single plain scalar
    /// `$name` / `${name}` / `${#name}` / `${name:digits[:digits]}` /
    /// `${name#/##/%/%%pat}` / `${name///pat/rep}` whose target is a set,
    /// non-nameref, non-array scalar in `env_vars`). Any other shape returns
    /// `false` and falls through to the full nounset walker.
    #[inline]
    pub(super) fn fast_word_is_bound_under_nounset(&self, word: &str) -> bool {
        let bytes = word.as_bytes();
        if !bytes.contains(&b'$') && !bytes.contains(&b'`') {
            return true;
        }
        if bytes.contains(&b'`') {
            return false;
        }
        let stripped = word
            .strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX)
            .or_else(|| word.strip_prefix(crate::executor::markers::STORAGE_WORD_PREFIX))
            .unwrap_or(word);
        let candidate = if stripped.starts_with('$') {
            stripped
        } else if let Some((lhs, rhs)) = stripped.split_once('=') {
            if is_shell_name(lhs) && rhs.starts_with('$') {
                rhs
            } else {
                return false;
            }
        } else {
            return false;
        };
        let rest = &candidate[1..];
        if rest.as_bytes().contains(&b'$') {
            return false;
        }
        let Some(braced) = rest
            .strip_prefix('{')
            .and_then(|inner| inner.strip_suffix('}'))
        else {
            let name = rest
                .strip_suffix(crate::executor::markers::PARAM_NAME_END_MARKER)
                .unwrap_or(rest);
            return self.fast_nounset_plain_scalar_is_bound(name);
        };
        if braced
            .bytes()
            .any(|b| matches!(b, b'{' | b'}' | b'\\' | b'\'' | b'"'))
        {
            return false;
        }
        if let Some(len_name) = braced.strip_prefix('#') {
            return self.fast_nounset_plain_scalar_is_bound(len_name);
        }
        let bbytes = braced.as_bytes();
        let mut name_end = 0usize;
        while name_end < bbytes.len()
            && (bbytes[name_end].is_ascii_alphanumeric() || bbytes[name_end] == b'_')
        {
            name_end += 1;
        }
        if name_end == 0 {
            return false;
        }
        let name = &braced[..name_end];
        if name_end == bbytes.len() {
            return self.fast_nounset_plain_scalar_is_bound(name);
        }
        let op_rest = &braced[name_end..];
        let op_safe = match bbytes[name_end] {
            b':' => {
                let spec = &op_rest[1..];
                spec.as_bytes().first().is_some_and(u8::is_ascii_digit)
                    && spec.bytes().all(|b| b.is_ascii_digit() || b == b':')
            }
            b'#' | b'%' | b'/' => !op_rest.bytes().any(|b| matches!(b, b'=' | b'[' | b']')),
            _ => false,
        };
        op_safe && self.fast_nounset_plain_scalar_is_bound(name)
    }

    #[inline]
    fn fast_nounset_plain_scalar_is_bound(&self, name: &str) -> bool {
        if !is_shell_name(name) {
            return false;
        }
        let env = &self.shell_state.env_vars;
        let attrs = env.attr_of(name);
        !attrs.nameref
            && !attrs.array
            && !attrs.assoc
            && !attrs.declared_unset
            && env.contains_key(name)
    }

    pub(in crate::executor) fn nounset_unbound_parameter(&self, word: &str) -> Option<String> {
        if self.fast_word_is_bound_under_nounset(word) {
            return None;
        }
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
}

#[path = "braced_head.rs"]
mod braced_head;
