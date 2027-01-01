use super::*;
use crate::executor::assignment_expansion::{hoist_data_double_quotes, hoist_data_single_quotes};
use crate::executor::markers::STORAGE_WORD_PREFIX;

mod substring;
pub(in crate::executor) use substring::split_top_level_colon;

struct ArrayExtent {
    assoc: bool,
    count: usize,
    max_index: Option<usize>,
}

#[inline]
fn fast_safe_scalar_result(val: &str, quoted: bool) -> Option<String> {
    if quoted && val.is_empty() {
        return None;
    }
    if !val.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+' | b'/' | b':' | b',')
    }) {
        return None;
    }
    Some(val.to_string())
}

#[inline]
fn is_fast_trim_pattern(pat: &str) -> bool {
    pat.bytes().all(|b| {
        (0x20..0x7F).contains(&b)
            && !matches!(
                b,
                b'?' | b'['
                    | b']'
                    | b'\\'
                    | b'$'
                    | b'`'
                    | b'\''
                    | b'"'
                    | b'~'
                    | b'('
                    | b')'
                    | b'@'
                    | b'!'
                    | b'+'
                    | b'{'
                    | b'}'
            )
    })
}

#[inline]
fn is_fast_literal_pat(pat: &str) -> bool {
    pat.bytes().all(|b| {
        (0x20..0x7F).contains(&b)
            && !matches!(
                b,
                b'*' | b'?'
                    | b'['
                    | b']'
                    | b'\\'
                    | b'$'
                    | b'`'
                    | b'\''
                    | b'"'
                    | b'~'
                    | b'('
                    | b')'
                    | b'@'
                    | b'!'
                    | b'+'
                    | b'{'
                    | b'}'
                    | b'/'
            )
    })
}

#[inline]
fn is_fast_literal_rep(rep: &str) -> bool {
    rep.bytes().all(|b| {
        (0x20..0x7F).contains(&b)
            && !matches!(
                b,
                b'&' | b'\\' | b'$' | b'`' | b'\'' | b'"' | b'~' | b'{' | b'}'
            )
    })
}

impl Executor {
    pub(in crate::executor) fn is_brace_expand_enabled(&self) -> bool {
        self.shell_state
            .env_vars
            .shell_option_enabled("braceexpand")
    }
    pub(in crate::executor) fn expand_word_mut(&mut self, word: &str) -> String {
        self.expand_word_mut_with_context(word, SubstitutionQuoteContext::Unquoted)
    }

    /// Typed boundary for substitution-bearing words; ordinary expansion keeps
    /// the existing String API until its caller can preserve fragment provenance.
    pub(in crate::executor) fn expand_word_mut_typed_with_context(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
    ) -> Option<ExpandedWord> {
        if let Some(output) = self.expand_backtick_substitution_typed(
            word,
            matches!(context, SubstitutionQuoteContext::DoubleQuoted),
        ) {
            let mut expanded = ExpandedWord::default();
            expanded.append_substitution(output);
            return Some(expanded);
        }
        None
    }

    #[inline]
    fn fast_plain_scalar_value(&self, name: &str) -> Option<&str> {
        if !is_shell_name(name) {
            return None;
        }
        // Pure name check: never invoke `dynamic_parameter_value` here,
        // because dynamic getters like `RANDOM`/`SRANDOM` advance state and
        // `SECONDS`/`GROUPS` materialize cells on read.
        if name.starts_with("BASH")
            || name.starts_with("COMP_")
            || matches!(
                name,
                "SECONDS"
                    | "EPOCHSECONDS"
                    | "EPOCHREALTIME"
                    | "RANDOM"
                    | "SRANDOM"
                    | "FUNCNAME"
                    | "GROUPS"
                    | "LINENO"
                    | "SHELLOPTS"
                    | "PIPESTATUS"
                    | "HISTCMD"
                    | "DIRSTACK"
                    | "_"
            )
        {
            return None;
        }
        let env = &self.shell_state.env_vars;
        if !matches!(
            env.get("IFS").map(String::as_str),
            None | Some(" \t\n") | Some("")
        ) {
            return None;
        }
        let attrs = env.attr_of(name);
        if attrs.nameref || attrs.array || attrs.assoc || attrs.declared_unset {
            return None;
        }
        // Returning `None` for unset variables preserves `set -u` (`nounset`)
        // diagnostics on the full pipeline while allowing set scalars to take
        // the fast lane even when `nounset` is active.
        env.get(name).map(String::as_str)
    }

    /// Fast lane for whole-word `$name`, `${name}`, `${#name}`,
    /// `${name:off[:len]}`, `${name#pat}`/`${name##pat}`/`${name%pat}`/`${name%%pat}`,
    /// and `${name/pat/rep}`/`${name//pat/rep}` (unquoted or double-quoted via
    /// `QUOTED_WORD_PREFIX` / `STORAGE_WORD_PREFIX`) on plain ASCII scalar
    /// variables. Skips `SubXpassFrame`, `WordCtxGuard`,
    /// `apply_parameter_assignment_expansions_in_word`, and the full walker.
    #[inline]
    fn fast_plain_var_word(&self, word: &str) -> Option<String> {
        let (quoted, stripped) =
            if let Some(rest) = word.strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX) {
                (true, rest)
            } else if let Some(rest) = word.strip_prefix(STORAGE_WORD_PREFIX) {
                (true, rest)
            } else {
                (false, word)
            };
        let body = stripped.strip_prefix('$')?;
        let Some(braced) = body
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
        else {
            let name = body
                .strip_suffix(crate::executor::markers::PARAM_NAME_END_MARKER)
                .unwrap_or(body);
            let val = self.fast_plain_scalar_value(name)?;
            return fast_safe_scalar_result(val, quoted);
        };

        // 1. `${#name}` length fast path.
        if let Some(len_name) = braced.strip_prefix('#') {
            let val = self.fast_plain_scalar_value(len_name)?;
            if !val.bytes().all(|b| (0x20..0x7F).contains(&b)) {
                return None;
            }
            return Some(val.len().to_string());
        }

        // 2. Scan the leading identifier prefix to dispatch plain `${name}` vs
        //    simple braced operators (`:`, `#`, `%`, `/`) without extra passes.
        let bytes = braced.as_bytes();
        let mut name_end = 0usize;
        while name_end < bytes.len()
            && (bytes[name_end].is_ascii_alphanumeric() || bytes[name_end] == b'_')
        {
            name_end += 1;
        }
        if name_end == 0 {
            return None;
        }
        let name = &braced[..name_end];
        if name_end == bytes.len() {
            let val = self.fast_plain_scalar_value(name)?;
            return fast_safe_scalar_result(val, quoted);
        }

        let op_rest = &braced[name_end..];
        match bytes[name_end] {
            // 3. `${name:off}` / `${name:off:len}` with non-negative ASCII integer literals.
            b':' => {
                let spec = &op_rest[1..];
                if !spec.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                    return None;
                }
                let (off_s, len_opt) = match spec.split_once(':') {
                    Some((o, l)) => {
                        if l.is_empty() || !l.bytes().all(|b| b.is_ascii_digit()) {
                            return None;
                        }
                        (o, Some(l.parse::<usize>().ok()?))
                    }
                    None => (spec, None),
                };
                if off_s.is_empty() || !off_s.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let off = off_s.parse::<usize>().ok()?;
                let val = self.fast_plain_scalar_value(name)?;
                if !val.bytes().all(|b| (0x20..0x7F).contains(&b)) {
                    return None;
                }
                let start = off.min(val.len());
                let end = match len_opt {
                    Some(l) => start.saturating_add(l).min(val.len()),
                    None => val.len(),
                };
                fast_safe_scalar_result(&val[start..end], quoted)
            }
            // 4. `${name#pat}` / `${name##pat}` / `${name%pat}` / `${name%%pat}`.
            b'#' | b'%' => {
                if crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "nocasematch")
                {
                    return None;
                }
                let is_prefix = bytes[name_end] == b'#';
                let (longest, pat) = if is_prefix {
                    if let Some(p) = op_rest.strip_prefix("##") {
                        (true, p)
                    } else {
                        (false, &op_rest[1..])
                    }
                } else if let Some(p) = op_rest.strip_prefix("%%") {
                    (true, p)
                } else {
                    (false, &op_rest[1..])
                };
                if pat.is_empty() || !is_fast_trim_pattern(pat) {
                    return None;
                }
                let val = self.fast_plain_scalar_value(name)?;
                if !val.bytes().all(|b| (0x20..0x7F).contains(&b)) {
                    return None;
                }
                let trimmed = if !pat.as_bytes().contains(&b'*') {
                    if is_prefix {
                        val.strip_prefix(pat).unwrap_or(val)
                    } else {
                        val.strip_suffix(pat).unwrap_or(val)
                    }
                } else if is_prefix {
                    let lit = pat.strip_prefix('*')?;
                    if lit.is_empty() || lit.as_bytes().contains(&b'*') {
                        return None;
                    }
                    if longest {
                        val.rfind(lit).map_or(val, |pos| &val[pos + lit.len()..])
                    } else {
                        val.find(lit).map_or(val, |pos| &val[pos + lit.len()..])
                    }
                } else {
                    let lit = pat.strip_suffix('*')?;
                    if lit.is_empty() || lit.as_bytes().contains(&b'*') {
                        return None;
                    }
                    if longest {
                        val.find(lit).map_or(val, |pos| &val[..pos])
                    } else {
                        val.rfind(lit).map_or(val, |pos| &val[..pos])
                    }
                };
                fast_safe_scalar_result(trimmed, quoted)
            }
            // 5. `${name/pat/rep}` / `${name//pat/rep}` plain ASCII literal replace.
            b'/' => {
                if crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "nocasematch")
                {
                    return None;
                }
                let (replace_all, body) = if let Some(rest) = op_rest.strip_prefix("//") {
                    (true, rest)
                } else {
                    (false, &op_rest[1..])
                };
                if body.starts_with(['#', '%', '/']) {
                    return None;
                }
                let (pat, rep) = match body.split_once('/') {
                    Some((p, r)) => (p, r),
                    None => (body, ""),
                };
                if pat.is_empty() || !is_fast_literal_pat(pat) || !is_fast_literal_rep(rep) {
                    return None;
                }
                let val = self.fast_plain_scalar_value(name)?;
                if !val.bytes().all(|b| (0x20..0x7F).contains(&b)) {
                    return None;
                }
                let replaced = if replace_all {
                    val.replace(pat, rep)
                } else {
                    val.replacen(pat, rep, 1)
                };
                fast_safe_scalar_result(&replaced, quoted)
            }
            _ => None,
        }
    }

    pub(in crate::executor) fn expand_word_mut_with_context(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        // Literal fast path (GNU subst.c:11229 expand_word_internal): a
        // whitelisted word carries no expansion syntax, so the whole
        // pipeline below — the SubXpassFrame/WordCtxGuard scopes, the
        // `:=` pre-scan, split_assignment_word, and every whole-word
        // substitution arm — is provably inert on it and expand_word
        // returns it unchanged. The whitelist is closed under its
        // exclusions (see is_expand_fast_literal_word); any other shape
        // falls through unchanged. Quote context is irrelevant: the word
        // holds no quote, substitution, or marker byte for the context
        // to reinterpret.
        if crate::executor::assignment_helpers::is_expand_fast_literal_word(word) {
            return word.to_string();
        }
        if let Some(val) = self.fast_plain_var_word(word) {
            return val;
        }
        // One cross-pass subscript-eval memo scope per word expansion:
        // the `:=` pre-scan, assignment apply, and real expansion of the
        // same `${}` fragment share its single GNU evaluation. `${}` body
        // expansions reaching here inside an enclosing word keep that
        // word's context so their nested sites stay under its path.
        let _xpass = crate::executor::expand_braced_indices::SubXpassFrame::new();
        let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new_if_absent();
        if word
            .rfind('=')
            .is_some_and(|eq_pos| word[..eq_pos].contains("${"))
        {
            self.apply_parameter_assignment_expansions_in_word(word);
        }

        if let Some(word) = word.strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX) {
            return self.expand_embedded_parameters_mut(word);
        }

        if let Some(word) = word.strip_prefix(STORAGE_WORD_PREFIX) {
            //  marks a quoted word; quoted defaults never tilde-expand.
            return self
                .expand_quoted_parameter_word_mut(word, SubstitutionQuoteContext::DoubleQuoted);
        }

        // GNU subst.c:11497-11512 (expand_word_internal, case '~'):
        // the tilde pass inside the word walk — the resolved prefix
        // joins as a quoted string and the walk continues with the
        // remainder through this entry's general continuation (the
        // embedded walk below; a remainder starts at the `/` that
        // ended the prefix, so it is never an assignment word or a
        // whole-word form). The &self entry
        // (expand_word::expand_tilde_prefix_word) runs the same pass.
        // Quoted words never reach here: the QUOTED_WORD_PREFIX and
        // STORAGE_WORD_PREFIX strips above own them, and a
        // DoubleQuoted context never tilde-expands.
        if matches!(context, SubstitutionQuoteContext::Unquoted) && word.starts_with('~') {
            if let Some((prefix, remainder)) =
                tilde_expand::tilde_prefix_split(word, &self.shell_state.env_vars)
            {
                if !remainder.is_empty() {
                    let protected = tilde_expand::protect_tilde_prefix(&prefix, self.current_ifs());
                    let walked =
                        self.expand_embedded_parameters_mut_with_context(remainder, context);
                    return format!("{protected}{walked}");
                }
            }
        }

        // GNU general.c:480 assignment(): whether a word is an assignment is
        // decided on the raw token — legal_variable_starter, then
        // legal_variable_chars, then an optional bracketed subscript. A `$`
        // outside a subscript bracket (`$x=v`, `a$b=v`, `A:$((i++)) i=v`) is
        // never an assignment name, so the word expands once as an ordinary
        // word. Expanding the name portion here to test it applied expansion
        // side effects ($((i++)), $(...) writes) for non-assignment words and
        // then discarded the result, so the word expanded twice below.
        // Static assignment words still route through split_assignment_word;
        // `name[$i]=v` reaches the same element-assignment result via the
        // single generic expansion.

        if let Some((name, value)) = split_assignment_word(word) {
            // GNU general.c:480 assignment() only marks an UNQUOTED token
            // W_ASSIGNMENT. The lexer signals the quoted case by placing
            // \x1c (QUOTED_ASSIGNMENT_VALUE) right after `=`
            // (word.rs mark_quoted_assignment_value): such a word is one
            // ordinary word — `a=` is literal text and the RHS is not an
            // assignment RHS. Taking the assignment path below would hoist
            // `'`-quotes inside `$(...)` bodies to SQ_DATA sentinels and
            // smuggle them into the nested parse as data (the PUA byte then
            // became a command name, rubash#117). Expand it as a plain word
            // with the caller's quote context instead.
            if let Some(rhs) = value.strip_prefix(tilde_expand::QUOTED_ASSIGNMENT_VALUE) {
                // rubash#301 (argument-position `NAME='...'`-shaped words):
                // the lexer erased the RHS quote delimiters, and a raw `\`
                // that came from inside a `'...'`/`"..."` span is DATA —
                // GNU parse.y:5419-5436 read_token_word keeps the span and
                // subst.c:11881-11886 (expand_word_internal case '\'') ->
                // add_quoted_string -> quote_string (subst.c:4773)
                // CTLESC-protects every span character, so expand_word_list
                // never reads it as source escape syntax. The embedded
                // walker's `\\` arm collapses a raw pair to one `\`
                // (`echo n='a\\b'` printed `n=a\b`; GNU prints `n=a\\b`), so
                // carry each span-origin backslash as DATA_BACKSLASH — the
                // walker's tail restore (embedded_mutations.rs) and
                // materialize_expanded_command_word decode it back to `\`
                // before argv/glob. Every unquoted-source escape was already
                // lexer-converted (`\\`→DATA_BACKSLASH, `\$`→DATA_DOLLAR,
                // quotes.rs backslash arm), so a surviving raw `\` in this
                // cooked RHS can only be quote-span data. A live `${...}`
                // body's `\` is pattern syntax and a `$(...)`/backtick
                // body's `\` is nested-parse syntax, so those words bail
                // out unchanged (same conservative guard as needs_hoist
                // below); a live unbraced `$name` mixes fine — the walker
                // expands it while the converted backslashes ride as data.
                let rhs_owned;
                // `$[...]` bodies are nested-parse syntax of the same
                // class as the `$(`/`${`/backtick bodies excluded
                // below: the extraction (subst.c:1301) reads the
                // body's backslashes as pass structure, so re-spelling
                // them as data carriers makes a passed `]`/`[` read
                // as a plain character — `$[1\]]` in an
                // assignment-shaped argument word closed at the first
                // `]` and `$[1\[2]` nested instead of erroring the way
                // GNU's extraction does (rubash#2374).
                let rhs = if rhs.contains('\\')
                    && !rhs.contains("${")
                    && !rhs.contains("$(")
                    && !rhs.contains("$[")
                    && !rhs.contains('`')
                {
                    rhs_owned = rhs.replace('\\', crate::executor::markers::DATA_BACKSLASH_STR);
                    rhs_owned.as_str()
                } else {
                    rhs
                };
                return self.expand_embedded_parameters_mut_with_context(
                    &format!("{name}={rhs}"),
                    context,
                );
            }
            let compound_assignment = value.starts_with(COMPOUND_ASSIGNMENT_MARKER);
            let raw_value = value
                .strip_prefix(COMPOUND_ASSIGNMENT_MARKER)
                .unwrap_or(value);
            // GNU subst.c:4357 expand_string_assignment (W_ASSIGNMENT,
            // subst.c:11432): unquoted element values of a compound
            // assignment undergo the assignment tilde pass on their RAW
            // text, before parameter expansion, so tilde text produced by
            // $params is never re-expanded (array.tests: `declare -a
            // n=([0]=~/a:~/b)` stores the expanded paths while
            // `n=([0]=~/a [1]=$p)` keeps $p's result literal). Quoted
            // elements stay literal.
            let tilde_raw_owned;
            let raw_value = if raw_value.starts_with('(') && raw_value.ends_with(')') {
                tilde_raw_owned = self.expand_tilde_in_compound_assignment(name, raw_value);
                &tilde_raw_owned
            } else {
                raw_value
            };
            // Compound-claim gate (rubash#3034): the function below
            // implements GNU expand_compound_array_assignment
            // (arrayfunc.c:557), which only ever runs on a genuine compound
            // assignment — a decision the parser makes positionally
            // (parse.y:5648-5657: only an unquoted `(` immediately after `=`
            // starts parse_compound_assignment, parse.y:7104) and records as
            // COMPOUND_ASSIGNMENT_MARKER. A parenthesized word WITHOUT the
            // marker is a quoted scalar whose parens are literal data
            // (subst.c:4357 expand_string_assignment); claiming it as an
            // element list let the ARRAY_FIELD_SPLIT_MARKER-tagged field
            // transport (`\x10"..."`) leak into scalar storage
            // (`y="($x)"` stored `(\x10"v1.0")`).
            if compound_assignment {
                if let Some(expanded) =
                    self.expand_unquoted_parameter_compound_assignment(raw_value)
                {
                    let marker = COMPOUND_ASSIGNMENT_MARKER.to_string();
                    return format!("{name}={marker}{expanded}");
                }
            }
            // whitelist fast lane: `name=literal+$name` resolves through
            // fast_assignment_plain_splice (provable splice, see its
            // admission proof) instead of the hoist + embedded-walker +
            // tilde pipeline below. Only non-compound values qualify (the
            // compound marker byte is outside the splice's closed set).
            if let Some(spliced) = (!compound_assignment)
                .then(|| {
                    self.fast_assignment_plain_splice(raw_value)
                        .or_else(|| self.fast_plain_var_word(raw_value))
                })
                .flatten()
            {
                return format!("{name}={spliced}");
            }
            // Same compound-claim gate as above (rubash#3034).
            if compound_assignment {
                if let Some(expanded) = self.expand_compound_positional_at_assignment(
                    raw_value,
                    false,
                    self.compound_assignment_is_assoc(name),
                ) {
                    let marker = COMPOUND_ASSIGNMENT_MARKER.to_string();
                    return format!("{name}={marker}{expanded}");
                }
            }
            // A CA-marked compound value without expansions must reach the
            // array storage verbatim: the expansion pass performs assignment
            // quote removal, which destroys the element quote grouping the
            // storage parser needs (declare -a e=([0]="x y") must keep one
            // element, GNU arrayfunc.c). Words containing $ or ` still take
            // the expansion path below. Unmarked compound values (including
            // the declare -a d='(...)' whole-single-quoted form) need a
            // parser-side marker instead; do NOT widen this guard, it would
            // suppress glob and brace expansion inside compound values.
            if compound_assignment && !value.contains('$') && !value.contains('`') {
                return format!("{name}={COMPOUND_ASSIGNMENT_MARKER}{raw_value}");
            }
            // Raw `"` surviving in the token value are single-quote DATA
            // (remove_shell_quotes consumed the active delimiters). Hoist
            // them across the embedded-parameter re-scan exactly like the
            // assignment-storage path, or an argument word shaped
            // `echo K='a"b'` loses the quote when this re-scan re-reads the
            // bare quote as a delimiter.
            const DQ_DATA: &str = crate::executor::markers::ASSIGN_DATA_DQUOTE_STR;
            // GNU arrayfunc.c:581 parse_string_to_word_list preserves the
            // W_QUOTED flag on each compound-assignment word; the expansion
            // pass expands words individually. Rubash expands the whole body
            // as one string, whose quote removal consumes `'` delimiters
            // and destroys single-quote word grouping (`foo=('a b' 1 "$v1" 2)`
            // would lose the `'a b'` boundary). Hoist `'` to a sentinel
            // before expansion and restore after, exactly as DQ_DATA does
            // for `"`.
            // \u{E303} is DATA_BACKTICK in assignment_expansion.rs; use a
            // free codepoint or the sentinel decodes as a backtick.
            const SQ_DATA: &str = crate::executor::markers::ASSIGN_HOISTED_SQUOTE_STR;
            // Quotes inside a `$(...)`/backtick body are syntax for the
            // nested parse (subst.c:7143 command_substitute re-parses the
            // body; parse.y parse_comsub PST_NOEXPAND keeps them out of the
            // outer pass), never data to hoist — the sentinel would reach
            // the comsub source verbatim. Same invariant as
            // expand_assignment_value_hoisting's `$(`-guard.
            // GNU arrayfunc.c:557 expand_compound_array_assignment tokenizes
            // the raw parenthesized text first; the preserve variant keeps
            // element quote syntax through the walker so the storage
            // tokenizer sees GNU's raw words, covering the `$(`/backtick
            // bodies the hoist guard excludes (assoc11.sub quote elements,
            // `d=(x $(echo 'y z') w)` assoc glue).
            let expanded = if compound_assignment {
                crate::executor::expand_word::without_pending_diagnostic_raw(|| {
                    self.expand_compound_assignment_parameters_mut(&format!(
                        "{COMPOUND_ASSIGNMENT_MARKER}{raw_value}"
                    ))
                })
            } else {
                let has_quotes = raw_value.bytes().any(|b| b == b'"' || b == b'\'');
                let needs_hoist =
                    has_quotes && !raw_value.contains("$(") && !raw_value.contains('`');
                let hoisted: std::borrow::Cow<'_, str> = if needs_hoist {
                    std::borrow::Cow::Owned(hoist_data_single_quotes(
                        &hoist_data_double_quotes(raw_value, DQ_DATA),
                        SQ_DATA,
                    ))
                } else {
                    std::borrow::Cow::Borrowed(raw_value)
                };
                // GNU subst.c:10278 (parameter_brace_expand's `bad
                // substitution` default) names the WHOLE word
                // expand_word_internal was expanding. This arm split the
                // word at `=` and re-roots the RHS walk at the RHS alone,
                // so record the whole word for the RHS expansion: the
                // walker's `${` arm keeps an already-recorded enclosing
                // word (PendingDiagnosticWordGuard is install-if-absent),
                // and the fragment gates take it (rubash#3441: `echo
                // a=${-x}` reported `${-x}` instead of `a=${-x}`).
                // Compound values are excluded: GNU names the ELEMENT word
                // there (`[0]=${-x}` for `a=([0]=${-x})`), which needs
                // element-boundary tracking of its own. A here-document
                // body is runtime text GNU never ran parse_comsub on —
                // its `$(` spans cite raw (rubash#3543). When a raw
                // record is active the citation is rebuilt from the raw
                // word instead, so no cooked record is installed
                // (rubash#4029).
                crate::executor::expand_word::with_pending_diagnostic_word_if(
                    !crate::executor::expand_word::pending_diagnostic_raw_active(),
                    word,
                    matches!(context, SubstitutionQuoteContext::HereDocument),
                    || {
                        let mut out = self.expand_embedded_parameters_mut(&hoisted);
                        if needs_hoist || !out.is_ascii() {
                            if out.contains(DQ_DATA) {
                                out = out.replace(DQ_DATA, "\"");
                            }
                            if out.contains(SQ_DATA) {
                                out = out.replace(SQ_DATA, "'");
                            }
                            out = crate::executor::assignment_expansion::restore_sq_content_markers(
                                out,
                            );
                        }
                        out
                    },
                )
            };
            // A compound `( ... )` RHS already took its per-element tilde
            // pass (assign_assoc_from_kvlist key/value split,
            // arrayfunc.c:630) — a whole-text `:`-tilde would wrongly
            // expand `~` inside key-position elements like `p:~/r` that
            // GNU leaves literal.
            if !compound_assignment
                && raw_value.as_bytes().contains(&b'~')
                && !expanded.contains('=')
                && tilde_expand::assignment_value_needs_tilde_expansion(raw_value, true)
                && (self
                    .shell_state
                    .env_vars
                    .get("__RUBASH_POSIX_MODE")
                    .map(String::as_str)
                    != Some("1")
                    || expanded.starts_with("~/"))
            {
                return format!("{name}={}", self.expand_assignment_tilde(&expanded));
            }

            return format!("{name}={expanded}");
        }

        // rubash#376: admit only a REAL whole-word `$((...))` — the first
        // balanced `))` must be the word's last characters. A prefix+suffix
        // strip pairs the first `$((` with the LAST `))` and merges
        // `$((1+1)):$((2+2))` into one bogus expression; GNU closes each
        // `$((` independently (parse.y:4470 parse_comsub ->
        // parse.y:3877 parse_matched_pair) and keeps walking the word
        // (parse.y:5521).
        if let Some(expression) =
            crate::executor::parameter_ops::whole_word_arithmetic_substitution_body(word)
        {
            if let Some(value) = self.eval_arithmetic_expansion_value(expression) {
                return value.to_string();
            }
            // rubash#4689: check non-fatal expansion errors (e.g. `${#UNDEF[@]}`
            // under `set -u`) BEFORE `arithmetic_expansion_is_fatal(expression)`
            // so an already-diagnosed non-fatal error is not promoted to fatal
            // with a bogus syntax error (mirroring `embedded_mutations.rs`).
            if self.shell_state.arithmetic_nonfatal_error.get()
                && !self.shell_state.arithmetic_fatal_error.get()
                && !self.shell_state.arithmetic_nounset_error.get()
            {
                return String::new();
            }
            // rubash#2715: a `;` in the extracted expression is NOT a
            // recognition failure — the classification verdict already
            // ran in whole_word_arithmetic_substitution_body (via
            // dollar_double_paren_is_arithmetic), mirroring subst.c's
            // chk_arithsub decision before expansion. A `;` here is
            // spliced text (a comsub body's own separator or its
            // output) and the evalexp failure below is the verdict.
            let actual_fatal = self
                .shell_state
                .arithmetic_last_error_category
                .take()
                .is_some();
            if actual_fatal
                || crate::executor::arithmetic::arithmetic_expansion_is_fatal(expression)
            {
                self.shell_state.arithmetic_fatal_error.set(true);
                if !self.shell_state.arithmetic_expansion_error.replace(true) {
                    // GNU evalexp reports against the post-expansion string
                    // (expand_arith_string ran before it); the captured eval
                    // input echoes `$var` values, not the literal text.
                    let eval_input = self.arithmetic_last_eval_input.borrow().clone();
                    let display = if eval_input.is_empty() {
                        expression
                    } else {
                        eval_input.as_str()
                    };
                    let message = crate::executor::arithmetic::arithmetic_error_message(
                        display,
                        true,
                        &self.shell_state.env_vars,
                    )
                    .unwrap_or_else(|| {
                        format!(
                            "{display}: arithmetic syntax error in expression (error token is \"{display}\")"
                        )
                    });
                    self.write_diagnostic_fd2(
                        format!("{}{}\n", self.error_prefix(), message).as_bytes(),
                    );
                }
                return String::new();
            }
            // A `set -u` unbound-variable failure in the arithmetic context is
            // fatal in GNU Bash (expr.c expr_streval raises FORCE_EOF): the
            // diagnostic was already printed and the enclosing command list is
            // abandoned. Do not fall through to the command-substitution
            // retry below — GNU never re-parses the expansion text as a
            // command, and doing so produced a spurious
            // `b: command not found` (issue #67).
            if self.shell_state.arithmetic_nounset_error.get() {
                return String::new();
            }
            // GNU param_expand failed the arithmetic string before evalexp
            // (rubash#533 bad substitution): the expansion is discarded —
            // no command-substitution retry. The nonfatal marker drives
            // expand_command_words' ExpansionFailure(1) so the command list
            // is abandoned and the reader continues.
            if self.shell_state.arithmetic_nonfatal_error.get() {
                return String::new();
            }
            // rubash#2715: GNU never retries an arithmetic-classified
            // `$((` as command substitution after evalexp fails
            // (subst.c:10858-10895 — the comsub goto is the
            // classification branch, taken before expand_arith_string
            // runs). The failure is expand_wdesc_error: print the
            // arithmetic diagnostic against the spliced text, discard
            // the expansion, and let the nonfatal marker abandon the
            // command while the script continues.
            self.shell_state.arithmetic_nonfatal_error.set(true);
            if !self.shell_state.arithmetic_expansion_error.replace(true) {
                let eval_input = self.arithmetic_last_eval_input.borrow().clone();
                let display = if eval_input.is_empty() {
                    expression
                } else {
                    eval_input.as_str()
                };
                let message = crate::executor::arithmetic::arithmetic_error_message(
                    display,
                    true,
                    &self.shell_state.env_vars,
                )
                .unwrap_or_else(|| {
                    format!(
                        "{display}: arithmetic syntax error in expression (error token is \"{display}\")"
                    )
                });
                self.write_diagnostic_fd2(
                    format!("{}{}\n", self.error_prefix(), message).as_bytes(),
                );
            }
            return String::new();
        }

        // Current-shell forms are special `${...}` expansions, not ordinary
        // parameter names. GNU param_expand recognizes them before the generic
        // whole-word braced-parameter path. A funsub nested inside an outer
        // parameter form (`${word-${ echo x; }}`) stays on the parameter
        // path, whose alternate expansion executes it.
        if word_contains_current_shell_command_substitution(word) && funsub_span_is_top_level(word)
        {
            return self
                .expand_embedded_parameters_mut_with_context_preserve_quoted_nulls(word, context);
        }

        // A whole-word `${...}` must go to the braced parameter expander.
        // Routing it through expand_embedded_parameters_mut re-collects the
        // same `${...}` and calls expand_word_mut again, recursing forever
        // (`echo ${foo:-$(echo x)}` overflowed the stack in comsub.tests).
        // The mutable expander preserves prompt/preexec side effects such as
        // Starship's `${var:$((var="$(cmd)",0)):0}` PS0 assignment.
        if word
            .strip_prefix("${")
            .and_then(|rest| rest.strip_suffix('}'))
            .is_some()
        {
            let posix_dquote = matches!(context, SubstitutionQuoteContext::DoubleQuoted)
                && self.posix_mode_enabled();
            let spans = if posix_dquote {
                braced_parameter_spans_whole_word_in_context(word, true, true)
            } else {
                braced_parameter_spans_whole_word(word)
            };
            if spans {
                return self.expand_quoted_parameter_word_mut(word, context);
            }
        }

        if word.contains("$((") || word.contains("$[") {
            return self
                .expand_embedded_parameters_mut_with_context_preserve_quoted_nulls(word, context);
        }

        if let Some(source) = word
            .strip_prefix("$(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            if command_substitution_spans_whole_word(word) {
                // rubash#4190: the word is exactly this one substitution
                // — occurrence ordinal 0 at offset 0 of the site frame
                // (no frame is stamped outside command-word expansion,
                // where the mark simply never resolves).
                self.comsub_site_mark
                    .set(Some(crate::executor::ComsubSiteMark {
                        ordinal: 0,
                        line_offset: 0,
                    }));
                return self
                    .expand_command_substitution_mut_typed_with_context(source, context)
                    .text_lossy();
            }
        }

        // Embedded $() substitutions may contain full command lists or
        // compound commands, so use the mutable path that can execute an AST.
        if word.contains("$(") {
            return self
                .expand_embedded_parameters_mut_with_context_preserve_quoted_nulls(word, context);
        }

        if word.contains('`') {
            if let Some(expanded) = self.expand_word_mut_typed_with_context(word, context) {
                return expanded.materialize_lossy_at_boundary();
            }
            // rubash#485: a word whose backtick substitutions are EMBEDDED
            // (not whole-word) expands on the mutable walker. The legacy
            // &self fallback cannot publish a substitution's exit status on
            // completion, so a later $? in the same word (backtick form of
            // `echo a$(exit 3)b $?`) never saw GNU's promotion (subst.c
            // command_substitute sets last_command_exit_value when the parent
            // reaps the substitution child). The mutable walker is already
            // the production path for every $( )-bearing word (arm above);
            // embedded backticks get the same routing and the same promotion
            // sites.
            return self
                .expand_embedded_parameters_mut_with_context_preserve_quoted_nulls(word, context);
        }

        // GNU subst.c:7663 parameter_brace_expand_word hands the
        // `${var op word}` word half back to expand_word_internal, whose
        // scan owns the `<`/`>` process-substitution cases
        // (subst.c:11365-11385): an alternate like `9:${foo+<(echo G)}`
        // embedded in a larger word materializes /dev/fd/N. That needs a
        // substitution child, so — like the `$(`/backtick arms above —
        // the word takes the mutable walker; the &self expand_word could
        // only render the span literal (new-exp1.sub). The alternate
        // walker's materializer keeps GNU's quote rules (a `"<("` or
        // value-borne `<(` stays data).
        if word.contains("${") && (word.contains("<(") || word.contains(">(")) {
            return self
                .expand_embedded_parameters_mut_with_context_preserve_quoted_nulls(word, context);
        }

        self.expand_word(word)
    }

    /// subst.c: `$?` reads last_command_exit_value, which command_substitute
    /// overwrites with the substitution child's wait status as soon as the
    /// substitution completes — so a `$?` word to the right of a substitution
    /// in the same command observes the substitution's status, not the
    /// previous command's (issue #485: `echo "$(cd nope && pwd)" $?` is 1).
    /// The overlay lives only for the current word expansion; outside it this
    /// is exactly exit_code.
    pub(in crate::executor) fn dollar_question_status(&self) -> i32 {
        self.word_expansion_comsub_exit
            .get()
            .unwrap_or(self.exit_code)
    }

    pub(in crate::executor) fn expand_parameter_named_value(&self, name: &str) -> String {
        match name {
            "#" => return self.shell_state.positional_window().len().to_string(),
            // GNU string_list_dollar_star (subst.c): `*` joins with IFS[0]
            // in scalar contexts (assignments, quoted joins); the same rule
            // the unbraced `$*` walker path applies. `@` stays space-joined.
            "@" => return self.shell_state.positional_window().join(" "),
            "*" => return self.positional_params_star_joined(),
            "?" => return self.dollar_question_status().to_string(),
            "$" => return self.shell_pid_value().to_string(),
            "!" => return self.last_background_pid_value(),
            "-" => return self.shell_option_flags(),
            "0" => return self.script_name_value(),
            _ => {}
        }

        if let Ok(index) = name.parse::<usize>() {
            return self
                .shell_state
                .positional_window()
                .get(index.saturating_sub(1))
                .cloned()
                .unwrap_or_default();
        }

        if is_shell_name(name) {
            return self
                .dynamic_parameter_value(name)
                .or_else(|| self.shell_variable_value(name))
                .unwrap_or_default();
        }

        String::new()
    }

    /// GNU subst.c:~4038 `expand_arith_string` fast path: a trimmed optional-sign
    /// decimal integer literal (no leading zero) needs no expansion (no `$`,
    /// backtick, CTLESC, or quote), so it can be parsed directly — skipping the
    /// assoc-subscript scan, embedded-parameter walk and `$(( ))` arithmetic
    /// machinery that `eval_parameter_substring_offset*` runs per operand (the
    /// ~43us/op hot path for `${s:5:3}`). Anything otherwise (a real arithmetic
    /// expression, leading-0 octal, hex, letters, or a `'`-quoted span) returns
    /// None and falls through to the full eval, so GNU `evalexp` base handling and
    /// the invalid-offset expansion-error path are preserved unchanged.
    fn literal_arith_integer_text(s: &str) -> Option<isize> {
        let t = s.trim();
        let body = t
            .strip_prefix('+')
            .or_else(|| t.strip_prefix('-'))
            .unwrap_or(t);
        if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // Bash arithmetic treats a leading 0 as octal (e.g. 010 == 8). Keep only
        // the decimal no-leading-zero form so GNU evalexp base handling is not
        // bypassed. "0"/"+0"/"-0" (body == "0") are fine.
        if body.len() > 1 && body.starts_with('0') {
            return None;
        }
        t.parse::<isize>().ok()
    }
}

pub(in crate::executor) fn current_shell_command_substitution_span(word: &str) -> Option<&str> {
    let marker = "$";
    let mut search_start = 0usize;
    while let Some(relative) = word.get(search_start..)?.find(marker) {
        let start = search_start + relative;
        if word.as_bytes().get(start + 1) != Some(&b'{') {
            search_start = start + 1;
            continue;
        }
        let after_open = start + 2;
        let first = word.get(after_open..)?.chars().next()?;
        // Bash 5.3 param_expand (parser.h:85 FUNSUB_CHAR) treats `${`
        // followed by blank/newline/`|` as a foreground current-shell
        // command substitution (`${ command; }` / `${|command;}`), not a
        // parameter expansion. Every other character keeps the classic
        // parameter spelling (`${-3}`, `${#:}` stay `bad substitution`
        // candidates).
        if super::command_substitution::funsub_introducer(first).is_none() {
            search_start = after_open;
            continue;
        }
        // The extent must come from the SAME scan the collectors run
        // (extract_funsub_body_tail): `#` comments and heredoc bodies are
        // opaque and `}` closes only in command position. The previous
        // depth count read a `'` in `# don't` or `it's` as an opening
        // quote and ran to EOF, so funsub words carrying comments or
        // heredocs fell through to `bad substitution` (rubash#3823
        // f1/h2/h3).
        let mut chars = word[after_open..].chars().peekable();
        let (body, _valsub) = super::command_substitution::extract_funsub_body(&mut chars)?;
        // extract_funsub_body consumed the introducer, the verbatim body,
        // and the closing `}` — every consumed char but the `}` is pushed
        // into `body`, so the `}` sits body.chars().count() + 1 chars
        // past the introducer within the tail slice.
        let close_in_tail = word[after_open..]
            .char_indices()
            .nth(body.chars().count() + 1)
            .map(|(offset, _)| offset)?;
        return word.get(start..after_open + close_in_tail + 1);
    }
    None
}

pub(in crate::executor) fn word_contains_current_shell_command_substitution(word: &str) -> bool {
    current_shell_command_substitution_span(word).is_some()
}

/// True when the word's first funsub/valsub span is not nested inside an
/// outer `${...}` parameter form. A nested span (`${word-${ echo x; }}`)
/// must expand through the outer parameter's operator machinery, not the
/// top-level funsub routing: the walker cannot run an outer parameter form,
/// and re-routing the whole word to itself recursed until the stack
/// overflowed (probe ${word-${ echo funsub; }}).
pub(in crate::executor) fn funsub_span_is_top_level(word: &str) -> bool {
    let Some(span) = current_shell_command_substitution_span(word) else {
        return false;
    };
    let base = word.as_ptr() as usize;
    let Some(start) = (span.as_ptr() as usize).checked_sub(base) else {
        return false;
    };
    let bytes = word.as_bytes();
    let mut opens = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut index = 0usize;
    while index < start.min(bytes.len()) {
        let ch = bytes[index] as char;
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
            continue;
        }
        match ch {
            '\'' if !double => {
                single = !single;
                index += 1;
            }
            '"' if !single => {
                double = !double;
                index += 1;
            }
            '$' if !single && bytes.get(index + 1) == Some(&b'{') => {
                opens += 1;
                index += 2;
            }
            '}' if !single && !double => {
                opens = opens.saturating_sub(1);
                index += 1;
            }
            _ => index += 1,
        }
    }
    opens == 0
}

#[cfg(test)]
mod current_shell_detector_tests {
    use super::{
        current_shell_command_substitution_span, word_contains_current_shell_command_substitution,
    };

    #[test]
    fn detects_current_shell_braced_command_body() {
        // Bash 5.3 param_expand (parser.h FUNSUB_CHAR): `${` followed by
        // whitespace or `|` opens a foreground current-shell command
        // substitution.
        let word = "${| value=new; echo alpha; echo; }";
        assert_eq!(current_shell_command_substitution_span(word), Some(word));
        assert!(word_contains_current_shell_command_substitution(word));
        assert!(word_contains_current_shell_command_substitution(
            "prefix${| echo reply; }suffix"
        ));
        // `${| echo reply }suffix`: the `}` is glued to `suffix` — a word
        // BEGINNING with `}` is required to close (parse.y:5400-5416), so
        // the body never terminates and there is no funsub span (GNU
        // 5.3.20: `unexpected EOF while looking for matching `}'`, rc 2).
        assert!(!word_contains_current_shell_command_substitution(
            "prefix${| echo reply }suffix"
        ));
    }

    #[test]
    fn whitespace_led_braced_body_is_current_shell() {
        // Bash 5.3: `${ printf '%s\n' aa bb cc dd; }` captures command
        // output in the current shell (comsub2.tests). Plain command-group
        // braces inside the body must not close the span early.
        assert!(word_contains_current_shell_command_substitution(
            "${ printf '%s\\n' aa bb cc dd; }"
        ));
        assert!(word_contains_current_shell_command_substitution(
            "AA${ printf 'x'; }BB"
        ));
        assert!(word_contains_current_shell_command_substitution(
            "${ func() { echo func-inside; }; }"
        ));
    }

    #[test]
    fn ignores_ordinary_braced_parameters() {
        assert!(!word_contains_current_shell_command_substitution(
            "${value}"
        ));
        assert!(!word_contains_current_shell_command_substitution(
            "${value:-fallback}"
        ));
    }
}

#[cfg(test)]
mod fast_plain_var_word_tests {
    use super::*;

    #[test]
    fn fast_plain_var_word_handles_scalar_braced_and_length() {
        let mut exec = Executor::new();
        exec.shell_state
            .env_vars
            .insert("s".to_string(), "hello_world".to_string());
        exec.shell_state
            .env_vars
            .insert("empty".to_string(), String::new());
        exec.shell_state
            .env_vars
            .insert("utf8".to_string(), "αβγ".to_string());

        assert_eq!(
            exec.fast_plain_var_word("$s").as_deref(),
            Some("hello_world")
        );
        assert_eq!(
            exec.fast_plain_var_word("${s}").as_deref(),
            Some("hello_world")
        );
        assert_eq!(exec.fast_plain_var_word("${#s}").as_deref(), Some("11"));
        assert_eq!(exec.fast_plain_var_word("${#empty}").as_deref(), Some("0"));
        let dq_s = format!("{}$s", STORAGE_WORD_PREFIX);
        assert_eq!(
            exec.fast_plain_var_word(&dq_s).as_deref(),
            Some("hello_world")
        );
        // Empty quoted scalar must defer so QUOTED_NULL_MARKER is preserved.
        let dq_empty = format!("{}$empty", STORAGE_WORD_PREFIX);
        assert_eq!(exec.fast_plain_var_word(&dq_empty), None);
        // Non-ASCII length defers to char-counting path.
        assert_eq!(exec.fast_plain_var_word("${#utf8}"), None);
        // Custom IFS defers to the full path so IFS chars in the ASCII
        // whitelist (e.g. `:`, `,`, `/`, digits) are never mis-split.
        exec.shell_state
            .env_vars
            .insert("path_val".to_string(), "a:b".to_string());
        exec.shell_state
            .env_vars
            .insert("IFS".to_string(), ":".to_string());
        assert_eq!(exec.fast_plain_var_word("$path_val"), None);
        let dq_path = format!("{}$path_val", STORAGE_WORD_PREFIX);
        assert_eq!(exec.fast_plain_var_word(&dq_path), None);
        assert_eq!(exec.fast_plain_var_word("${#path_val}"), None);
        // Restore default IFS so the name guards below (not the IFS guard)
        // determine deferral for dynamic variables and `_`.
        exec.shell_state.env_vars.remove("IFS");
        assert_eq!(
            exec.fast_plain_var_word("$s").as_deref(),
            Some("hello_world")
        );
        // Dynamic variables like RANDOM must defer WITHOUT invoking the getter
        // (which would advance the PRNG twice on a single expansion), and `_`
        // must defer even when an eligible mirror value exists in env_vars.
        let seed_ast = crate::parser::parse(&crate::lexer::tokenize("RANDOM=42"));
        let mut exec_ref = Executor::new();
        exec_ref.execute_ast(&seed_ast).unwrap();
        let expected_first = exec_ref.dynamic_parameter_value("RANDOM");
        exec.execute_ast(&seed_ast).unwrap();
        exec.shell_state
            .env_vars
            .insert("RANDOM".to_string(), "12345".to_string());
        exec.shell_state
            .env_vars
            .insert("_".to_string(), "mirror_val".to_string());
        assert_eq!(exec.fast_plain_var_word("$RANDOM"), None);
        assert_eq!(exec.fast_plain_var_word("$_"), None);
        assert_eq!(exec.fast_plain_var_word("${_}"), None);
        assert_eq!(exec.dynamic_parameter_value("RANDOM"), expected_first);
    }
}
