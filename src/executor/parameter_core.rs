use super::*;
use crate::executor::assignment_expansion::{hoist_data_double_quotes, hoist_data_single_quotes};
use crate::executor::markers::STORAGE_WORD_PREFIX;

struct ArrayExtent {
    assoc: bool,
    count: usize,
    max_index: Option<usize>,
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

    /// Fast lane for whole-word `$name`, `${name}`, and `${#name}` (unquoted or
    /// double-quoted via `QUOTED_WORD_PREFIX` / `STORAGE_WORD_PREFIX`) on plain
    /// scalar variables. Skips `SubXpassFrame`, `WordCtxGuard`,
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
        let (is_len, name) = if let Some(braced) = body
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
        {
            if let Some(len_name) = braced.strip_prefix('#') {
                (true, len_name)
            } else {
                (false, braced)
            }
        } else {
            let name = body
                .strip_suffix(crate::executor::markers::PARAM_NAME_END_MARKER)
                .unwrap_or(body);
            (false, name)
        };
        if !is_shell_name(name) {
            return None;
        }
        let env = &self.shell_state.env_vars;
        if !matches!(
            env.get("IFS").map(String::as_str),
            None | Some(" \t\n") | Some("")
        ) {
            return None;
        }
        if env.shell_option_enabled("nounset")
            || is_marked_var(env, NAMEREF_VARS, name)
            || is_marked_var(env, ARRAY_VARS, name)
            || is_marked_var(env, ASSOC_VARS, name)
            || is_marked_var(env, DECLARED_UNSET_VARS, name)
            // Pure name check: never invoke `dynamic_parameter_value` here,
            // because dynamic getters like `RANDOM`/`SRANDOM` advance state and
            // `SECONDS`/`GROUPS` materialize cells on read.
            || matches!(
                name,
                "SECONDS"
                    | "EPOCHSECONDS"
                    | "EPOCHREALTIME"
                    | "BASH_MONOSECONDS"
                    | "RANDOM"
                    | "SRANDOM"
                    | "BASHPID"
                    | "BASH_SUBSHELL"
                    | "BASH_ARGV0"
                    | "FUNCNAME"
                    | "BASH_SOURCE"
                    | "BASH_LINENO"
                    | "BASH_ARGV"
                    | "BASH_ARGC"
                    | "GROUPS"
                    | "LINENO"
                    | "BASH_COMMAND"
                    | "SHELLOPTS"
                    | "BASHOPTS"
                    | "PIPESTATUS"
                    | "HISTCMD"
                    | "_"
            )
        {
            return None;
        }
        let val = env.get(name).map(String::as_str)?;
        if is_len {
            if !val.bytes().all(|b| (0x20..0x7F).contains(&b)) {
                return None;
            }
            return Some(val.len().to_string());
        }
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

    /// The RAW length text of a substring operand, exactly as written
    /// after the offset/length separator colon (GNU subst.c:8395
    /// verify_substring_values: `t = skiparith(substr, ':')`, then `t++`
    /// past the colon; the negative-length diagnostic at subst.c:8487/
    /// 8502 reports that slice verbatim — `${v:1: -1}` reports ` -1`,
    /// leading blank included, never the evaluated number; rubash#2713).
    /// `None` when the operand has no top-level separator colon or no
    /// length part.
    pub(in crate::executor) fn parameter_substring_raw_length_text(name: &str) -> Option<&str> {
        let (_var_name, rest, has_colon) = split_top_level_colon(name);
        if !has_colon {
            return None;
        }
        let (_offset, length, has_length) = split_top_level_colon(rest);
        if has_length {
            Some(length)
        } else {
            None
        }
    }

    /// The element count and highest index of an ordinary array named by a
    /// `name[@]` / `name[*]` operand, read from the parsed view: the slice
    /// verdicts need no element text, so none is rendered or cloned. `None`
    /// for every other operand, including the computed arrays.
    fn stored_array_extent(&self, var_name: &str) -> Option<ArrayExtent> {
        let base = var_name
            .strip_suffix("[@]")
            .or_else(|| var_name.strip_suffix("[*]"))?;
        if !is_shell_name(base) || !self.parameter_is_array_variable(base) {
            return None;
        }
        let name = self.resolved_variable_name(base)?;
        if name.starts_with("BASH")
            || matches!(
                name.as_str(),
                "PIPESTATUS" | "FUNCNAME" | "GROUPS" | "DIRSTACK"
            )
        {
            return None;
        }
        if self.is_assoc_parameter_array(base) {
            let count = self.shell_state.env_vars.assoc_view(&name)?.entries.len();
            return Some(ArrayExtent {
                assoc: true,
                count,
                max_index: None,
            });
        }
        let entries = self.shell_state.env_vars.indexed_view(&name)?;
        Some(ArrayExtent {
            assoc: false,
            count: entries.len(),
            max_index: entries.keys().next_back().copied(),
        })
    }

    /// GNU verify_substring_values' `len` (subst.c:8428-8452): the bound
    /// an offset is range-checked against, by value kind — VT_POSPARMS
    /// (`@`/`*`): `number_of_args() + 1`, plus one when the offset is 0
    /// (counting from $0); VT_ARRAYVAR under `[@]`/`[*]`: assoc element
    /// count / indexed max index, plus one for a negative offset;
    /// VT_VARIABLE / VT_ARRAYMEMBER: the value's character length.
    /// `None` when this layer cannot price the bound (e.g. no storage
    /// rendering for the array); the caller then keeps the eager
    /// evaluation order rather than guessing.
    fn substring_offset_bound(&self, var_name: &str, offset: isize) -> Option<i128> {
        // rubash#4633: for `!src` indirect operands (including `!y[@]`,
        // `!y[*]`, `!y[0]`), range-check the offset against the RESOLVED
        // target parameter's bound (array max_index / positional count /
        // scalar length), never against `!src`'s raw operator value.
        if let Some(body) = self
            .indirect_parameter_body(var_name)
            .filter(|body| !body.is_empty())
        {
            if is_shell_name(body) {
                if let Some(target_name) = self.nameref_target_name(body) {
                    return Some(
                        crate::executor::expand_braced_indices::parameter_char_length(&target_name)
                            as i128,
                    );
                }
            }
            let target = self.indirect_holder_target_name(body)?;
            if !Self::is_valid_indirect_target(&target) {
                return None;
            }
            return self.substring_offset_bound(&target, offset);
        }
        if var_name == "@" || var_name == "*" {
            let mut bound = self.shell_state.positional_window().len() as i128 + 1;
            if offset == 0 {
                bound += 1;
            }
            return Some(bound);
        }
        if let Some(extent) = self.stored_array_extent(var_name) {
            let bound = if extent.assoc {
                extent.count as i128
            } else {
                extent.max_index.map_or(-1, |index| index as i128)
            };
            return Some(if offset < 0 { bound + 1 } else { bound });
        }
        if let Some(base) = var_name
            .strip_suffix("[@]")
            .or_else(|| var_name.strip_suffix("[*]"))
        {
            if self.parameter_is_array_variable(base) {
                let storage = self.parameter_array_storage(base)?;
                if self.is_assoc_parameter_array(base) {
                    let count =
                        crate::executor::assignment_helpers::assoc_entries(&storage).len() as i128;
                    return Some(if offset < 0 { count + 1 } else { count });
                }
                let entries = crate::executor::arrays::indexed_array_entries(&storage);
                let max_index = entries
                    .keys()
                    .next_back()
                    .map(|index| *index as i128)
                    .unwrap_or(-1);
                return Some(if offset < 0 { max_index + 1 } else { max_index });
            }
        }
        let value = self.parameter_operator_value(var_name)?;
        Some(crate::executor::expand_braced_indices::parameter_char_length(&value) as i128)
    }

    /// GNU subst.c:8459-8464: a negative offset is first adjusted by the
    /// bound; the offset is out of range when it then exceeds the bound
    /// or is still negative, and verify_substring_values returns -1
    /// BEFORE the length text is expanded or evaluated (rubash#2752).
    pub(in crate::executor) fn substring_offset_out_of_range(
        &self,
        var_name: &str,
        offset: isize,
    ) -> bool {
        let Some(bound) = self.substring_offset_bound(var_name, offset) else {
            return false;
        };
        let adjusted = if offset < 0 {
            offset as i128 + bound
        } else {
            offset as i128
        };
        adjusted > bound || adjusted < 0
    }

    /// Probe/verdict-only parse of a `${var:offset:length}` form: the
    /// offset/length are evaluated (so the verdict sees the same
    /// operands), but any arithmetic writes they produce are DISCARDED
    /// -- a probe must never apply a side effect the real expansion
    /// will apply itself, or the write would land twice (rubash#3649).
    pub(in crate::executor) fn parse_parameter_substring<'a>(
        &self,
        name: &'a str,
    ) -> Option<(&'a str, isize, Option<isize>)> {
        let mut writes = Vec::new();
        self.parse_parameter_substring_impl(name, false, &mut writes)
    }

    /// Like [`Executor::parse_parameter_substring`], but returns the
    /// arithmetic writes (name, new value) the offset/length evaluation
    /// produced, so the caller that USES the parsed result can commit
    /// them exactly once via `queue_pending_subscript_writes`
    /// (rubash#3649). A caller whose parse is only a probe must use the
    /// plain parse instead.
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    pub(in crate::executor) fn parse_parameter_substring_with_writes<'a>(
        &self,
        name: &'a str,
    ) -> Option<((&'a str, isize, Option<isize>), Vec<(String, String)>)> {
        let mut writes = Vec::new();
        let parsed = self.parse_parameter_substring_impl(name, false, &mut writes);
        parsed.map(|parsed| (parsed, writes))
    }

    /// Verdict-scan twin of [`Executor::parse_parameter_substring`]: the
    /// parameter-expansion error pre-scan (parameter_errors.rs) is a
    /// verdict-only pass layered over the real expansion, so its parse
    /// must not perform the NULL probe through the REPORTING element
    /// fetch — GNU fetches the parameter exactly once, inside the real
    /// `parameter_brace_expand` (subst.c:9777), and a probe fetch in the
    /// scan prints `err_badarraysub` a second (and, via
    /// parameter_operator_value's error-value fallback, a third) time
    /// for a bad subscript (rubash#3225, the same single-fetch
    /// discipline #2527 applied to the operator arms). The scan parse
    /// derives NULL-ness from `pre_scan_operator_value` instead: a
    /// provably-set parameter continues the full parse (offset/length
    /// evaluation included, so the negative-length verdict sees the
    /// same operands), and anything else — provably unset, or a
    /// subscript the probe cannot settle without evaluating — takes
    /// the NULL shortcut, which is verdict-equivalent for the scan's
    /// only question: GNU's substring error fires only for a non-NULL
    /// value, and the scan's verdict arm itself re-derives invalidity
    /// through the same probe, answering "no error" for exactly the
    /// undecidable shapes.
    pub(in crate::executor) fn parse_parameter_substring_for_scan<'a>(
        &self,
        name: &'a str,
    ) -> Option<(&'a str, isize, Option<isize>)> {
        // The scan is verdict-only: discard the offset/length writes
        // (rubash#3649) -- the real expansion applies them.
        let mut writes = Vec::new();
        let parsed = self.parse_parameter_substring_impl(name, true, &mut writes);
        // The scan is verdict-only: its offset/length evaluation must
        // not leave diagnostics behind, or the real expansion's drain
        // prints them a second time (rubash#3296; #3225 precedent --
        // a probe judges truth, it does not report). The verdict
        // itself travels in the return value.
        crate::executor::arithmetic::clear_arith_eval_events();
        parsed
    }

    fn parse_parameter_substring_impl<'a>(
        &self,
        name: &'a str,
        scan_mode: bool,
        writes_out: &mut Vec<(String, String)>,
    ) -> Option<(&'a str, isize, Option<isize>)> {
        // Use split_top_level_colon to skip `:` inside $(...), ${...}, and
        // quoted regions — a plain split_once(':') would match `$( : )` in
        // `${x+ab "$( : )"}` and misroute a `+`-operator word to the substring
        // path (quote.tests quote3.sub).
        let (var_name, rest, has_colon) = split_top_level_colon(name);
        if !has_colon {
            return None;
        }
        let var_name = var_name.trim_end();
        // GNU string_extract (parse.y) stops the variable name at the first
        // character in "#%^,:-=?+/@}" — so a name containing `/` (e.g.
        // `XPATH//` from `${XPATH//:/ }`) is a pattern substitution, not a
        // substring. Reject names with operator characters before attempting
        // substring parsing. `#` is excluded because it is a valid special
        // parameter name (${#} = positional param count).
        if var_name.is_empty()
            || var_name
                .chars()
                .any(|c| matches!(c, '/' | '%' | '^' | ',' | '~'))
            // GNU subst.c parameter_brace_expand: string_extract stops the
            // variable name at the first character in `#%^,:-=?+/@}`, so a
            // `:` inside an operator word (`${var+"a: b"}`) never reaches
            // the substring path — the operator parse owns it. Require a
            // valid parameter name before `:` (covers shell names, special
            // parameters, positional digits, `!name`, array subscripts).
            // A bare `!` is admitted alongside the `!name` indirect form:
            // it is the `$!` special parameter itself (indirection needs
            // a following name character), and GNU slices it like every
            // other special parameter (rubash#3063).
            || !(crate::executor::parameter_ops::is_parameter_error_name(var_name)
                || var_name == "!")
        {
            return None;
        }
        if matches!(rest.chars().next(), Some('=' | '+' | '?')) {
            return None;
        }
        if rest.starts_with('-') {
            return None;
        }

        // Split offset/length on a *top-level* `:` only: `${v:${w:-4}}` has
        // offset `${w:-4}` whose inner `:` is default-value syntax, not the
        // slice separator (Bash extracts nested `${...}` as one unit).
        let (offset_str, length_str, has_length) = split_top_level_colon(rest);
        let offset_str = offset_str.trim_start();
        if rest.is_empty() {
            // `${v:}`: an empty substring operand. The braced-name gate
            // rejects this shape as a bad substitution
            // (braced_name_has_empty_substring_operand); this layer keeps
            // returning None so a stray call can never slice. A
            // whitespace-only operand (`${v: }`) is NOT empty — GNU's
            // evalexp reads it as offset 0 (rubash#758).
            return None;
        }

        // GNU subst.c:9050-9057 parameter_brace_substring: when the
        // parameter's value is NULL (unset) — and the name is not exactly
        // `@` or `*` — the expansion returns NULL before
        // verify_substring_values ever evaluates the offset/length
        // arithmetic, so an unset variable with garbage offsets expands to
        // empty with no diagnostic (rubash#3024: `${foo:t5:h2:l}` with
        // `foo` unset must print an empty line, rc 0). The offset text is
        // never expanded: a comsub or `$((i++))` inside the offsets never
        // runs. A set-but-null variable has a non-NULL value, so its
        // offsets are still evaluated and bad offsets still error. The
        // operator-value probe answers exactly GNU's NULL test (None
        // iff unset — plain names, unset array elements, unset indirect
        // targets, unset positionals, whole arrays with no elements);
        // the element fetch is AEPV-memoized, so a side-effecting
        // subscript still runs once per expansion. The (0, Some(0))
        // slice of the caller's empty value is the empty string.
        // In scan mode the probe is the non-reporting
        // `pre_scan_operator_value` (see parse_parameter_substring_for_scan):
        // only a provably-set parameter proceeds to offset/length
        // evaluation; unset and undecidable shapes take the shortcut.
        let value_is_null = if let Some(extent) = self.stored_array_extent(var_name) {
            extent.count == 0
        } else if scan_mode {
            !matches!(self.pre_scan_operator_value(var_name), Some(Some(_)))
        } else {
            self.parameter_operator_value(var_name).is_none()
        };
        if !matches!(var_name, "@" | "*") && value_is_null {
            return Some((var_name, 0, Some(0)));
        }

        let offset = if offset_str.is_empty() {
            0
        } else if let Some(lit) = Self::literal_arith_integer_text(offset_str) {
            // GNU subst.c:~4038 expand_arith_string literal fast path +
            // evalexp of a bare integer literal, computed once per operand.
            lit
        } else {
            match self.eval_parameter_substring_offset(var_name, offset_str) {
                (Some(value), writes) => {
                    writes_out.extend(writes);
                    value
                }
                (None, writes) => {
                    writes_out.extend(writes);
                    // GNU subst.c verify_substring_values: an invalid offset
                    // expression is an arithmetic error (expok == 0), not a
                    // "not a substring" result. parameter_brace_substring
                    // returns &expand_param_error, which propagates as an
                    // expansion error. Returning None here would let the
                    // caller fall through to non-substring handlers (e.g.
                    // ${#} length), producing wrong output.
                    if self
                        .shell_state
                        .arithmetic_last_error_category
                        .take()
                        .is_some()
                    {
                        self.report_substring_arithmetic_error(var_name, offset_str);
                        return Some((var_name, 0, Some(0)));
                    }
                    return None;
                }
            }
        };
        // GNU verify_substring_values (subst.c:8459-8464): the offset
        // bounds check runs BEFORE the length text is expanded or
        // evaluated — an out-of-range offset returns -1 (empty result,
        // no diagnostic), so the length operand's side effects and
        // errors never happen (rubash#2752). The (0, Some(0)) sentinel
        // is the same empty slice the unset early return above yields.
        if self.substring_offset_out_of_range(var_name, offset) {
            return Some((var_name, 0, Some(0)));
        }
        let length = if !has_length {
            None
        } else if length_str.is_empty() {
            Some(0)
        } else if let Some(lit) = Self::literal_arith_integer_text(length_str) {
            // GNU literal fast path (same as offset above), computed once.
            Some(lit)
        } else {
            match self.eval_parameter_substring_offset(var_name, length_str) {
                (Some(value), writes) => {
                    writes_out.extend(writes);
                    Some(value)
                }
                (None, writes) => {
                    writes_out.extend(writes);
                    if self
                        .shell_state
                        .arithmetic_last_error_category
                        .take()
                        .is_some()
                    {
                        self.report_substring_arithmetic_error(var_name, length_str);
                        return Some((var_name, 0, Some(0)));
                    }
                    return None;
                }
            }
        };

        Some((var_name, offset, length))
    }

    pub(in crate::executor) fn eval_parameter_substring_offset(
        &self,
        var_name: &str,
        value: &str,
    ) -> (Option<isize>, Vec<(String, String)>) {
        // GNU parameter_brace_expand sets this_command_name = varname
        // for the whole `${var:...}` expansion (subst.c:9372-9378), so
        // arithmetic diagnostics produced by the offset/length
        // evalexp carry the parameter name as their label
        // (rubash#3295).
        let _arith_label =
            crate::executor::arithmetic::arith_eval_label_scope(Some(var_name.to_string()));
        // GNU verify_substring_values (subst.c:8395) hands the RAW operand
        // text to expand_arith_string/evalexp; evalerror (expr.c:1526-1537)
        // skips only the expression's LEADING whitespace at display time
        // and reports lasttp verbatim, trailing blanks included. Trimming
        // the tail here would rewrite both the echoed expression and the
        // error token (`${v: 1 + }` must report token "+ ", not "+";
        // rubash#2713), so only the head is trimmed — display layers skip
        // leading blanks exactly like evalerror does.
        let expression = value
            .strip_prefix("$((")
            .and_then(|inner| inner.strip_suffix("))"))
            .or_else(|| {
                value
                    .strip_prefix('(')
                    .and_then(|inner| inner.strip_suffix(')'))
            })
            .unwrap_or(value)
            .trim_start();
        // GNU subst.c:11395-11404 expand_array_subscript (under Q_ARITH):
        // a `name[sub]` inside the offset/length expands its subscript once
        // and backslash-quotes the products (abstab), so `A[$k]` with
        // k=`$(echo %)` keys on the literal `$(echo %)`. Encoding the assoc
        // key FIRST matters: if the $-passes below ran on `A[$k2]` first,
        // the raw `$(echo %)` product would sit inside the brackets and the
        // encoder would execute it a second time.
        let expression = self.expand_substring_assoc_subscripts(expression);
        let expression = self.expand_arithmetic_special_parameters(&expression);
        // Expand nested parameter expansions in the offset/length expression
        // first: `${v:${w:-4}}` has offset `${w:-4}` which must become `4`
        // before arithmetic evaluation (Bash evaluates the slice offset as
        // an arithmetic expression after parameter expansion).
        let expression = self.expand_embedded_parameters(&expression);
        // rubash#3649: the offset/length arithmetic runs against a
        // snapshot env on this `&self` path, so its writes (e.g. `i+=1`)
        // must ride back out with the result instead of being dropped --
        // the caller that USES the parsed substring commits them exactly
        // once (see parse_parameter_substring_with_writes). Deliberately
        // NO overlay of queued writes here: the same fragment is parsed
        // more than once by layered fan-out probes, and every parse must
        // read the same live value.
        // GNU subst.c:10873-10878 arithsub clears this_command_name
        // around evalexp: an operand that IS the `$(( ... ))`
        // expansion evaluates its evalexp under the NULL window, not
        // the varname window (rubash#3296). The textual strip above
        // conflates the arithsub evalexp with the outer verify
        // evalexp, so NULL only the final evaluation -- the expansion
        // preamble still runs under the varname window, as in GNU's
        // expand_arith_string. A `(...)` operand keeps the varname
        // label (subst.c:8395 verify path does not NULL).
        let dollar_arith_operand = value
            .strip_prefix("$((")
            .is_some_and(|inner| inner.ends_with("))"));
        let (evaluated, writes, category) = {
            let _arith_label = dollar_arith_operand
                .then(|| crate::executor::arithmetic::arith_eval_label_scope(None));
            eval_conditional_arith_value_categorized_with_writes(
                &expression,
                &self.shell_state.env_vars,
            )
        };
        if evaluated.is_none() {
            self.shell_state
                .arithmetic_last_error_category
                .set(category);
            // Save the expanded expression so report_substring_arithmetic_error
            // can use it — GNU evalexp operates on the expanded text, so the
            // error token must come from the post-expansion form (e.g.
            // `${HOME:`echo }`}` → offset `}` not `` `echo }` ``).
            *self.arithmetic_last_error_expression.borrow_mut() = expression.to_string();
        }
        let Some(evaluated) = evaluated else {
            return (None, writes);
        };
        (isize::try_from(evaluated).ok(), writes)
    }

    /// `&self` counterpart of
    /// [`Executor::expand_arithmetic_assoc_subscripts`] for the substring
    /// offset/length scan: finds `name[sub]` references to associative
    /// variables and replaces the subscript with the opaque encoded key
    /// after one `expand_subscript_string` pass.
    fn expand_substring_assoc_subscripts(&self, expression: &str) -> String {
        let bytes = expression.as_bytes();
        if !bytes.contains(&b'[') {
            return expression.to_string();
        }
        let mut output = String::with_capacity(expression.len());
        let mut index = 0usize;
        while index < bytes.len() {
            let ch = bytes[index];
            if !(ch.is_ascii_alphabetic() || ch == b'_') {
                let next = expression[index..].chars().next().unwrap_or_default();
                output.push(next);
                index += next.len_utf8();
                continue;
            }
            let start = index;
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            let name = &expression[start..index];
            if index < bytes.len()
                && bytes[index] == b'['
                && is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name)
            {
                // The subscript ends at skipsubscript's balance-0 `]`
                // (subst.c:11129 expand_array_subscript -> subst.c:2186,
                // flags 0 — the shared scan in arrays/storage.rs): a
                // quoted `]` inside the key (`${s:${m['x]y']}}`) is
                // data, not the closer (rubash#2605 round 3; the naive
                // first-`]` hunt read the key as `'x`).
                if let Some(close) = skipsubscript_close(bytes, index) {
                    let raw = &expression[index + 1..close];
                    if !raw.is_empty() {
                        let key = self.expand_subscript_string(raw);
                        output.push_str(name);
                        output.push('[');
                        output.push_str(&crate::executor::arithmetic::encode_arithmetic_assoc_key(
                            &key,
                        ));
                        output.push(']');
                        index = close + 1;
                        continue;
                    }
                }
            }
            output.push_str(name);
        }
        output
    }

    pub(in crate::executor) fn parse_parameter_substring_mut<'a>(
        &mut self,
        name: &'a str,
    ) -> Option<(&'a str, isize, Option<isize>)> {
        let (var_name, rest, has_colon) = split_top_level_colon(name);
        if !has_colon {
            return None;
        }
        let var_name = var_name.trim_end();
        // GNU string_extract (parse.y) stops the variable name at the first
        // character in "#%^,:-=?+/@}" — so a name containing `/` (e.g.
        // `XPATH//` from `${XPATH//:/ }`) is a pattern substitution, not a
        // substring. Reject names with operator characters before attempting
        // substring parsing. `#` is excluded because it is a valid special
        // parameter name (${#} = positional param count).
        if var_name.is_empty()
            || var_name
                .chars()
                .any(|c| matches!(c, '/' | '%' | '^' | ',' | '~'))
            // GNU subst.c parameter_brace_expand: string_extract stops the
            // variable name at the first character in `#%^,:-=?+/@}`, so a
            // `:` inside an operator word (`${var+"a: b"}`) never reaches
            // the substring path — the operator parse owns it. Require a
            // valid parameter name before `:` (covers shell names, special
            // parameters, positional digits, `!name`, array subscripts).
            // A bare `!` is admitted alongside the `!name` indirect form:
            // it is the `$!` special parameter itself (indirection needs
            // a following name character), and GNU slices it like every
            // other special parameter (rubash#3063).
            || !(crate::executor::parameter_ops::is_parameter_error_name(var_name)
                || var_name == "!")
        {
            return None;
        }
        if matches!(rest.chars().next(), Some('=' | '+' | '?')) {
            return None;
        }
        if rest.starts_with('-') {
            return None;
        }

        let (offset_str, length_str, has_length) = split_top_level_colon(rest);
        let offset_str = offset_str.trim_start();
        if rest.is_empty() {
            // `${v:}`: an empty substring operand. The braced-name gate
            // rejects this shape as a bad substitution
            // (braced_name_has_empty_substring_operand); this layer keeps
            // returning None so a stray call can never slice. A
            // whitespace-only operand (`${v: }`) is NOT empty — GNU's
            // evalexp reads it as offset 0 (rubash#758).
            return None;
        }

        // GNU subst.c:9050-9057 parameter_brace_substring: when the
        // parameter's value is NULL (unset) — and the name is not exactly
        // `@` or `*` — the expansion returns NULL before
        // verify_substring_values ever evaluates the offset/length
        // arithmetic, so an unset variable with garbage offsets expands to
        // empty with no diagnostic (rubash#3024: `${foo:t5:h2:l}` with
        // `foo` unset must print an empty line, rc 0). The offset text is
        // never expanded: a comsub or `$((i++))` inside the offsets never
        // runs. A set-but-null variable has a non-NULL value, so its
        // offsets are still evaluated and bad offsets still error. The
        // operator-value probe answers exactly GNU's NULL test (None
        // iff unset — plain names, unset array elements, unset indirect
        // targets, unset positionals, whole arrays with no elements);
        // the element fetch is AEPV-memoized, so a side-effecting
        // subscript still runs once per expansion. The (0, Some(0))
        // slice of the caller's empty value is the empty string.
        // Placed before the single-quoted-operand check: GNU returns
        // before verify_substring_values, so an unset variable never
        // reaches the evalexp that would fail the quoted span either.
        let value_is_null = match self.stored_array_extent(var_name) {
            Some(extent) => extent.count == 0,
            None => self.parameter_operator_value(var_name).is_none(),
        };
        if !matches!(var_name, "@" | "*") && value_is_null {
            return Some((var_name, 0, Some(0)));
        }

        // GNU verify_substring_values hands the RAW operand text to evalexp:
        // a single-quoted span is a string operand, never a number (expr.c
        // readtok fails it as "operand expected"), and unlike the
        // double-quoted `${x:1:"2"}` form the quotes are not stripped
        // (rubash#539: `${x:1:'2'}` is an arithmetic error, never `bc`).
        if let Some(span) = single_quoted_operand_span(offset_str) {
            let display = quoted_operand_display_text(offset_str, &span);
            self.report_single_quoted_substring_operand(var_name, &display);
            return Some((var_name, 0, Some(0)));
        }
        if let Some(span) = single_quoted_operand_span(length_str) {
            let display = quoted_operand_display_text(length_str, &span);
            self.report_single_quoted_substring_operand(var_name, &display);
            return Some((var_name, 0, Some(0)));
        }

        let offset = if offset_str.is_empty() {
            0
        } else if let Some(lit) = Self::literal_arith_integer_text(offset_str) {
            // GNU subst.c:~4038 expand_arith_string literal fast path +
            // evalexp of a bare integer literal, computed once per operand.
            lit
        } else {
            match self.eval_parameter_substring_offset_mut(var_name, offset_str) {
                Some(value) => value,
                None => {
                    // GNU subst.c verify_substring_values: an invalid offset
                    // expression is an arithmetic error (expok == 0), not a
                    // "not a substring" result. parameter_brace_substring
                    // returns &expand_param_error, which propagates as an
                    // expansion error. Returning None here would let the
                    // caller fall through to non-substring handlers (e.g.
                    // ${#} length), producing wrong output.
                    if self
                        .shell_state
                        .arithmetic_last_error_category
                        .take()
                        .is_some()
                    {
                        self.report_substring_arithmetic_error(var_name, offset_str);
                        return Some((var_name, 0, Some(0)));
                    }
                    return None;
                }
            }
        };
        // Same verify_substring_values bounds gate as the &self parse:
        // an out-of-range offset discards the length operand
        // unevaluated (subst.c:8459-8464; rubash#2752).
        if self.substring_offset_out_of_range(var_name, offset) {
            return Some((var_name, 0, Some(0)));
        }
        let length = if !has_length {
            None
        } else if length_str.is_empty() {
            Some(0)
        } else if let Some(lit) = Self::literal_arith_integer_text(length_str) {
            // GNU literal fast path (same as offset above), computed once.
            Some(lit)
        } else {
            match self.eval_parameter_substring_offset_mut(var_name, length_str) {
                Some(value) => Some(value),
                None => {
                    if self
                        .shell_state
                        .arithmetic_last_error_category
                        .take()
                        .is_some()
                    {
                        self.report_substring_arithmetic_error(var_name, length_str);
                        return Some((var_name, 0, Some(0)));
                    }
                    return None;
                }
            }
        };

        Some((var_name, offset, length))
    }

    fn eval_parameter_substring_offset_mut(
        &mut self,
        var_name: &str,
        value: &str,
    ) -> Option<isize> {
        // Same varname label window as eval_parameter_substring_offset
        // (subst.c:9372-9378; rubash#3295).
        let _arith_label =
            crate::executor::arithmetic::arith_eval_label_scope(Some(var_name.to_string()));
        // Raw operand text, head-trimmed only — same GNU evalerror
        // contract as eval_parameter_substring_offset (subst.c:8395,
        // expr.c:1526-1537; rubash#2713).
        let expression = value
            .strip_prefix("$((")
            .and_then(|inner| inner.strip_suffix("))"))
            .or_else(|| {
                value
                    .strip_prefix('(')
                    .and_then(|inner| inner.strip_suffix(')'))
            })
            .unwrap_or(value)
            .trim_start();
        // Same expand_array_subscript protection as the &self variant:
        // encode `name[sub]` assoc subscripts before the $-passes, so
        // expansion products inside the subscript stay verbatim keys.
        // Reader entry: `$'...'` spans decode (issue rubash#828).
        let expression = self.expand_arithmetic_assoc_subscripts(
            expression,
            false,
            crate::executor::subscript_expansion::ArithAnsiSpanMode::Decode,
        );
        let expression = self.expand_arithmetic_special_parameters(&expression);
        let expression = self.expand_embedded_parameters_mut(&expression);
        // The offset/length evalexp runs under parameter_brace_expand's
        // this_command_name = varname window (subst.c:9372-9378), not
        // arithsub's NULL -- inherit the label scope installed above
        // (rubash#3295). Except when the operand IS the `$(( ... ))`
        // expansion: its evalexp runs under arithsub's NULL window
        // (subst.c:10873-10878; rubash#3296) -- see the &self variant.
        let dollar_arith_operand = value
            .strip_prefix("$((")
            .is_some_and(|inner| inner.ends_with("))"));
        let evaluated = {
            let _arith_label = dollar_arith_operand
                .then(|| crate::executor::arithmetic::arith_eval_label_scope(None));
            self.eval_arithmetic_expansion_value_inherit_label(&expression)
        };
        if evaluated.is_none() {
            // Save the expanded expression for report_substring_arithmetic_error
            // (same rationale as eval_parameter_substring_offset).
            *self.arithmetic_last_error_expression.borrow_mut() = expression.to_string();
        }
        isize::try_from(evaluated?).ok()
    }

    /// GNU subst.c parameter_brace_substring sets `this_command_name` to the
    /// parameter name before calling verify_substring_values → evalexp. When
    /// evalexp fails (expr.c evalerror), the diagnostic is formatted as
    /// `<varname>: <expression>: <msg> (error token is "<token>")` — the
    /// varname prefix comes from `this_command_name`, the expression from the
    /// offset/length text. Rubash mirrors this by prepending the varname to
    /// the standard `arithmetic_error_message` output.
    fn report_substring_arithmetic_error(&self, var_name: &str, expression: &str) {
        self.shell_state.arithmetic_fatal_error.set(true);
        if !self.shell_state.arithmetic_expansion_error.replace(true) {
            // Prefer the expanded expression saved by eval_parameter_substring_offset
            // — GNU evalexp runs after parameter/command substitution, so the
            // error token must come from the post-expansion form (e.g.
            // `${HOME:`echo }`}` → `}` not `` `echo }` ``).
            let saved = self.arithmetic_last_error_expression.borrow().clone();
            let expression = if saved.is_empty() {
                expression.to_string()
            } else {
                saved
            };
            let expression = expression.as_str();
            let mut message = crate::executor::arithmetic::arithmetic_error_message(
                expression,
                true,
                &self.shell_state.env_vars,
            )
            .unwrap_or_else(|| {
                format!(
                    "{expression}: arithmetic syntax error in expression (error token is \"{expression}\")"
                )
            });
            // GNU expr.c: when the expression is entirely an operator with no
            // left operand (e.g. `${#:%}` where the offset is `%`), the parser
            // raises "arithmetic syntax error: operand expected" from expvalue
            // (expr.c:1120), not "arithmetic syntax error in expression" from
            // trailing input (expr.c:485). Rubash's arithmetic_error_message
            // checks trailing_input_token before trailing_operator_error, so a
            // bare operator is misclassified as trailing input. Detect the
            // parse-failed-entirely case (trailing token == entire expression)
            // and fix the message to match GNU.
            if message.contains("arithmetic syntax error in expression") {
                if let Some((token, _)) =
                    crate::executor::arithmetic::trailing_input_token(expression)
                {
                    if token.trim() == expression.trim() {
                        // expr.c:1120 — context-free message (5.3.0 keeps the
                        // `arithmetic` prefix everywhere; see
                        // arithmetic::arithmetic_error_message's doc comment).
                        let operand_expected = "arithmetic syntax error: operand expected";
                        let display = expression.trim_start();
                        message =
                            format!("{display}: {operand_expected} (error token is \"{token}\")");
                    }
                }
            }
            self.write_diagnostic_fd2(
                format!("{}{}: {}\n", self.error_prefix(), var_name, message).as_bytes(),
            );
            use std::io::Write;
            let _ = std::io::stderr().flush();
        }
    }

    /// GNU verify_substring_values → evalexp on the raw single-quoted
    /// operand: expr.c readtok fails a quoted span as a string operand —
    /// `<var>: <text>: arithmetic syntax error: operand expected (error
    /// token is "<text>")` — with the varname from this_command_name
    /// (parameter_brace_substring). `span` is the display text chosen by
    /// quoted_operand_display_text: the bare span (rubash#539), or the
    /// whole operand when trailing blanks belong to it (rubash#2713).
    fn report_single_quoted_substring_operand(&self, var_name: &str, span: &str) {
        self.shell_state.arithmetic_fatal_error.set(true);
        if !self.shell_state.arithmetic_expansion_error.replace(true) {
            self.write_diagnostic_fd2(
                format!(
                    "{}{}: {}: arithmetic syntax error: operand expected (error token is \"{}\")\n",
                    self.error_prefix(),
                    var_name,
                    span,
                    span
                )
                .as_bytes(),
            );
            use std::io::Write;
            let _ = std::io::stderr().flush();
        }
    }
}

/// GNU verify_substring_values hands evalexp the raw operand text, so
/// when the operand is exactly one single-quoted span plus surrounding
/// blanks, evalerror's echoed expression and its lasttp token are the
/// whole (leading-trimmed) operand — trailing blanks included
/// (`${v: '1' }` reports `'1' ` as both, rubash#2713). A span embedded in
/// a larger expression keeps the span-only report (rubash#539).
fn quoted_operand_display_text(operand: &str, span: &str) -> String {
    let display = operand.trim_start();
    if display.trim_end() == span {
        display.to_string()
    } else {
        span.to_string()
    }
}

/// Splits a slice rest (`offset[:length]`) on the first *top-level* colon,
/// skipping `:` inside nested `${...}` groups: `${v:${w:-4}}` must split on
/// the colon after `v`, not on the `:` inside `${w:-4}`.
/// The first single-quoted span in a substring offset/length operand that
/// is NOT part of a nested substitution: quotes inside `${...}`/`$(...)`/
/// backtick spans belong to the nested expansion, `$'...'` is ANSI-C
/// quoting (never an operand quote), and `\` escapes its successor.
/// Returns the span text including its quotes (the GNU error token).
fn single_quoted_operand_span(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'`' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'`' {
                    if bytes[index] == b'\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            b'$' if bytes.get(index + 1) == Some(&b'\'') => index += 2,
            b'$' if bytes.get(index + 1) == Some(&b'{') => {
                let after = &text[index + 2..];
                match crate::executor::parameter_ops::matching_parameter_brace(after) {
                    Some(end) => index = index + 2 + end + 1,
                    None => index += 2,
                }
            }
            b'$' if bytes.get(index + 1) == Some(&b'(') => {
                let mut depth = 0usize;
                while index < bytes.len() {
                    match bytes[index] {
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                index += 1;
                                break;
                            }
                        }
                        b'\'' => {
                            index += 1;
                            while index < bytes.len() && bytes[index] != b'\'' {
                                index += 1;
                            }
                        }
                        _ => {}
                    }
                    index += 1;
                }
            }
            b'\'' => {
                let mut end = index + 1;
                while end < bytes.len() && bytes[end] != b'\'' {
                    end += 1;
                }
                let span_end = (end + 1).min(text.len());
                return Some(text[index..span_end].to_string());
            }
            _ => index += 1,
        }
    }
    None
}

pub(in crate::executor) fn split_top_level_colon(input: &str) -> (&str, &str, bool) {
    // GNU subst.c skip_to_delim (subst.c:2198-2300) finds the offset/length
    // separator colon with full shell-syntax awareness. In arithmetic context
    // (SD_ARITHEXP, used by parameter_brace_substring) it additionally:
    //   - counts each top-level `?` so the *following* `:` is treated as the
    //     ternary's own separator, not the slice separator (subst.c:2254-2264);
    //   - skips a whole `(...)` group via extract_delimited_string
    //     (subst.c:2282-2296), so colons inside parens are literal data.
    // Without this, `${v:j?1:0:j}` split as offset `j?1` / length `0:j`
    // instead of GNU's offset `j?1:0` / length `j`.
    let mut brace_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut skipcol = 0usize;
    let mut escaped = false;
    let bytes = input.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        let ch = bytes[index];
        if ch == b'\\' {
            escaped = true;
            index += 1;
            continue;
        }
        if ch == b'$' && bytes.get(index + 1) == Some(&b'{') {
            brace_depth += 1;
            index += 2;
            continue;
        }
        if ch == b'}' && brace_depth > 0 {
            brace_depth -= 1;
            index += 1;
            continue;
        }
        if brace_depth == 0 {
            if ch == b'(' {
                paren_depth += 1;
                index += 1;
                continue;
            }
            if ch == b')' && paren_depth > 0 {
                paren_depth -= 1;
                index += 1;
                continue;
            }
            if paren_depth == 0 {
                if ch == b'?' {
                    // A `?` in the very first position, immediately
                    // followed by the separator colon, is the parameter
                    // NAME itself (`$?`), not a ternary marker. GNU
                    // extracts the name in param_expand before
                    // skip_to_delim's ternary rule (subst.c:2262) ever
                    // scans text: that rule runs via skiparith on the
                    // post-colon substring text only (subst.c:8407, in
                    // verify_substring_values). Counting the name's own
                    // `?` here would eat the name's colon and split
                    // `?:0:1` as name `?:0`, killing the substring parse
                    // at the name gate (rubash#3063).
                    if !(index == 0 && bytes.get(index + 1) == Some(&b':')) {
                        skipcol += 1;
                    }
                    index += 1;
                    continue;
                }
                if ch == b':' {
                    if skipcol > 0 {
                        skipcol -= 1;
                        index += 1;
                        continue;
                    }
                    return (&input[..index], &input[index + 1..], true);
                }
            }
        }
        index += 1;
    }
    (input, "", false)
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
