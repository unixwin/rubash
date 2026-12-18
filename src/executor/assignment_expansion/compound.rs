use super::*;
#[allow(unused_imports)]
use super::scan_helpers::*;

impl Executor {

    /// Whether the compound-assignment target `name` is an associative
    /// array: the live ASSOC_VARS marking, or the declare-assoc hint for a
    /// name this command is about to declare with `declare -A` /
    /// `typeset -A` / `local -A` (rubash#3500 — GNU declare.def creates the
    /// variable before expanding the operand value, but rubash expands
    /// command words before the builtin runs, so a fresh `declare -A`
    /// operand would otherwise look indexed at expansion time).
    pub(in crate::executor) fn compound_assignment_is_assoc(&self, name: &str) -> bool {
        let base = name.strip_suffix('+').unwrap_or(name);
        let base = base.split('[').next().unwrap_or(base);
        is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base)
            || crate::executor::expand_word::declare_assoc_hint_contains(base)
    }

    pub(in crate::executor) fn expand_compound_positional_at_assignment(
        &self,
        value: &str,
        quoted: bool,
        assoc: bool,
    ) -> Option<String> {
        self.expand_compound_positional_at_assignment_impl(value, quoted, false, assoc)
    }

    /// GNU eval-argument flatten (xtrace evidence, gg7.sh E1): an
    /// assignment-shaped word after `eval` expands as a NORMAL word -- the
    /// per-element results join with a bare space and NO synthetic
    /// re-quoting (`eval b2=("${x[@]}")` with x=("a b" c) receives
    /// `b2=(a b c)` and eval's reparse splits it into three elements).
    /// Declaration builtins take the re-quoted assignment flatten instead.
    pub(in crate::executor) fn expand_compound_positional_at_assignment_bare(
        &self,
        value: &str,
        assoc: bool,
    ) -> Option<String> {
        self.expand_compound_positional_at_assignment_impl(value, false, true, assoc)
    }

    fn expand_compound_positional_at_assignment_impl(
        &self,
        value: &str,
        quoted: bool,
        bare: bool,
        assoc: bool,
    ) -> Option<String> {
        let inner = value.strip_prefix('(')?.strip_suffix(')')?;
        let mut changed = false;
        let mut values = Vec::new();
        // Bare (eval-argument) flatten stores expansion results verbatim:
        // quote_array_value's synthetic wrapping would change what eval's
        // re-parsed string looks like versus GNU (gg7.sh E1/E2 divergence).
        macro_rules! store {
            ($v:expr) => {
                if bare {
                    $v.to_string()
                } else {
                    quote_array_value($v)
                }
            };
            // Literal fallback element: bare mode keeps the raw storage
            // token (quotes intact) so eval's reparse sees the same
            // quoting GNU's verbatim flatten produces.
            ($v:expr, $raw:expr) => {
                if bare {
                    $raw.clone()
                } else {
                    quote_array_value($v)
                }
            };
        }
        // Bare (eval-argument) flatten keeps the RAW token text: literal
        // quoted elements like 'a b' must reach eval's reparse with their
        // quotes intact so the element stays one field.
        for token_raw in split_storage_words(inner) {
            let token = unquote_storage_value(&token_raw);
            // GNU subst.c string_list_dollar_at: "$@" expands to one word
            // per positional parameter. The compound-assignment hoist
            // delivers "$@" either as a bare `$@` (split-form path) or as
            // \u{E302}$@\u{E302} (atomic lexer path, DQ_DATA markers).
            let token_stripped = crate::executor::markers::trim_bare_sentinel_suffix(
                token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                crate::executor::markers::ASSIGN_DATA_DQUOTE,
            );
            // GNU arrayfunc.c:557 expand_compound_array_assignment splits
            // the RHS text with parse_string_to_word_list FIRST (each word
            // keeps its W_QUOTED flag) and only then runs
            // expand_words_no_vars on every word (arrayfunc.c:609), so a
            // quoted positional element keeps one word per parameter: the
            // braced "${@}" is the same $@ list ($@ and ${@} are the same
            // parameter — subst.c:7600 chk_atstar sets quoted_dollar_at
            // for `@` under Q_DOUBLE_QUOTES, and subst.c:3025
            // string_list_pos_params dispatches both spellings identically).
            // The atomic-lexer shape (\u{E302}${@}\u{E302}) previously fell
            // through to the plain-element path, whose joined text the
            // storage tokenizer then re-split on IFS whitespace —
            // `R=( "${@}" )` with params 'a b' 'a c' 'x z' stored six
            // elements instead of three (sort-pos-params example).
            let token_is_quoted_wrap = token != token_stripped;
            // GNU arrayfunc.c:557 expand_compound_array_assignment ->
            // parse_string_to_word_list (585) hands every compound word to
            // expand_words_no_vars (610) -> subst.c:12590
            // expand_word_list_internal: "Words with the W_QUOTED or
            // W_NOSPLIT bits set, or for which no expansion is done, do not
            // undergo word splitting" — every other word is field-split on
            // the CURRENT IFS. A QUOTED "$@" keeps one word per parameter
            // (W_DOLLARAT, subst.c:3025 string_list_pos_params); an UNQUOTED
            // $@ / ${@} joins the parameters into ONE string with the first
            // IFS character and the standard field splitter runs on the
            // joined text (subst.c:2957 string_list_dollar_at, quoted == 0;
            // the verified joined-string model of
            // field_split_positional_values_with_ifs). Probes 2026-09-28
            // (GNU 5.3.0): `set -- "a.b" c; IFS=.; A=($@)` stores 3
            // [a][b][c]; `A=(${@})` with `set -- a b` stores 2 (rubash#298).
            let token_is_at_word = token_stripped == "$@"
                || token == "${@}"
                || (token_is_quoted_wrap && token_stripped == "${@}")
                || token.strip_prefix(STORAGE_WORD_PREFIX) == Some("${@}");
            let token_raw_core = crate::executor::markers::trim_bare_sentinel_suffix(
                token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                crate::executor::markers::ASSIGN_DATA_DQUOTE,
            );
            let token_raw_single_quoted = token_raw_core.starts_with('\'')
                && token_raw_core.ends_with('\'')
                && token_raw_core.len() >= 2;
            if token_is_at_word && token_raw_single_quoted {
                // '$@' / '${@}': single quotes suppress the expansion —
                // parse.y read_token_word keeps '...' literal, so the
                // element is the raw text (probe 2026-09-28: A=('${@}')
                // stores `${@}`, GNU 5.3.0).
                values.push(store!(&token, token_raw));
            } else if token_is_at_word {
                changed = true;
                // Quote provenance lives in token_raw: the storage splitter
                // keeps the delimiters there while `token` is already
                // unquoted (E302 wrap, a `"`-quoted word, or the \x1d
                // quoted-RHS marker all mean W_QUOTED).
                let at_quoted = token_is_quoted_wrap
                    || token.starts_with(STORAGE_WORD_PREFIX)
                    || (token_raw_core.starts_with('"')
                        && token_raw_core.ends_with('"')
                        && token_raw_core.len() >= 2);
                if at_quoted {
                    values.extend(
                        self.shell_state
                            .positional_window()
                            .iter()
                            .map(|value| store!(value)),
                    );
                } else {
                    // UNQUOTED $@ / ${@}: joined with IFS[0], then field
                    // split; the fields ride as ONE glued storage word
                    // (compound_field_split_transport) so append_array_value
                    // re-splits them into one element per field and
                    // pathname-expands each — GNU expand_word_list_internal
                    // globs each field after splitting — while an assoc
                    // kvpair consumer keeps the word unsplit
                    // (arrayfunc.c:630).
                    let fields = field_split_positional_values_with_ifs(
                        self.shell_state.positional_window_cloned(),
                        self.shell_state.env_vars.get("IFS").map(String::as_str),
                    );
                    if bare {
                        values.extend(fields);
                    } else {
                        values.extend(compound_field_split_transport(
                            &self
                                .shell_state
                                .positional_window()
                                .join(&self.ifs_first_char_separator()),
                            fields,
                            &self.ifs_first_char_separator(),
                        ));
                    }
                }
            } else if (token_is_quoted_wrap && (token_stripped == "${*}" || token_stripped == "$*"))
                || token.strip_prefix(STORAGE_WORD_PREFIX) == Some("${*}")
            {
                // GNU subst.c:3043-3048 string_list_pos_params: a quoted
                // $* / ${*} is ONE word — the parameters joined with the
                // first character of IFS (string_list_dollar_star). The
                // joined element must be quote-wrapped for storage or the
                // storage tokenizer re-splits it on IFS whitespace.
                changed = true;
                values.push(store!(&self
                    .shell_state
                    .positional_window()
                    .join(&self.ifs_first_char_separator())));
            } else if let Some(indirect_keys_name) = whole_word_braced_parameter_body(&token)
                .or_else(|| {
                    whole_word_braced_parameter_body(
                        crate::executor::markers::trim_bare_sentinel_suffix(
                            token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        ),
                    )
                })
                .filter(|body| body.starts_with('!'))
                .and_then(|body| {
                    let name = &body[1..];
                    (name.ends_with("[@]") || name.ends_with("[*]")).then_some(name)
                })
            {
                // GNU subst.c:10017-10046 parameter_brace_expand's
                // `${!ARRAY[@]}` / `${!ARRAY[*]}` arm -> arrayfunc.c:1669
                // array_keys (assoc_keys_to_word_list /
                // array_keys_to_word_list) -> string_list_pos_params: `@`
                // sets W_DOLLARAT (subst.c:10034-10040), so a quoted
                // `"${!h[@]}"` compound element is ONE WORD PER KEY — the
                // same quoted-$@ split inside double quotes — while `*` is
                // string_list_dollar_star's single IFS[0]-joined word.
                // indirect_compound_assignment_values implements that
                // fan-out (and the nameref / indirection fallthrough).
                match self.indirect_compound_assignment_values(indirect_keys_name, true) {
                    Some(mut expanded) => {
                        changed = true;
                        values.append(&mut expanded);
                    }
                    None => values.push(store!(&token, token_raw)),
                }
            } else if let Some(prefix) = whole_word_braced_parameter_body(&token)
                .or_else(|| {
                    token
                        .strip_prefix(STORAGE_WORD_PREFIX)
                        .and_then(whole_word_braced_parameter_body)
                })
                .or_else(|| {
                    whole_word_braced_parameter_body(
                        crate::executor::markers::trim_bare_sentinel_suffix(
                            token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        ),
                    )
                })
                .and_then(|body| body.strip_prefix('!'))
                .and_then(|rest| rest.strip_suffix('@'))
                .filter(|prefix| !prefix.is_empty() && is_shell_name(prefix))
            {
                // GNU subst.c:9978-10007 parameter_brace_expand: a
                // whole-word "${!PREFIX@}" is the variable-name list
                // (all_variables_matching_prefix -> sort_variables,
                // strcmp order — variables.c:4250-4262) delivered with
                // string_list_dollar_at semantics, so inside a compound
                // assignment it contributes ONE ELEMENT PER NAME, like
                // a quoted "${arr[@]}" — an empty match contributes
                // zero elements, like "$@". The generic String path
                // joins the names with IFS[0] into a single element
                // (rubash#2387: ble.sh's teardown captures names into
                // an array this way; the joined element later reaches
                // `unset "${names[@]}"` as one space-joined word,
                // which unset rejects as an invalid identifier). The
                // `*` form stays on the generic path:
                // string_list_dollar_star is a single IFS[0]-joined
                // word in every context. Name elements are shell
                // identifiers, so the quoted fan-out and the unquoted
                // join-then-split coincide; this arm serves both.
                changed = true;
                let mut names: Vec<&str> = self
                    .shell_state
                    .env_vars
                    .keys()
                    .map(String::as_str)
                    .filter(|name| is_shell_name(name) && name.starts_with(prefix))
                    .collect();
                names.sort_unstable();
                values.extend(names.iter().map(|name| store!(*name)));
            } else if let Some((array_name, at_list_quoted)) = token
                .strip_prefix(STORAGE_WORD_PREFIX)
                .and_then(whole_word_braced_parameter_body)
                .and_then(|body| body.strip_suffix("[@]"))
                .filter(|name| !name.starts_with('!'))
                .map(|name| (name, true))
                .or_else(|| {
                    // The atomic lexer path (skip_word_at) preserves the
                    // element's wrapping quotes as raw text, so the hoist
                    // pass delivers `"${a[@]}"` as
                    // \u{E302}${a[@]}\u{E302} with no \x1d quoted-RHS
                    // marker; the [@] list must still fan out per element
                    // (array.tests: local v=("${foo[@]}") keeps 'b c' one
                    // element). A `!`-prefixed body is the keys form
                    // (`${!h[@]}`), never a variable named `!h`. Quote
                    // provenance rides the RAW token (unquote_storage_value
                    // already decoded `token`): the \u{E302} wrap, or real
                    // `"` delimiters the storage splitter kept in
                    // token_raw, both mean W_QUOTED — one storage element
                    // per member, no field split, no glob (rubash#369).
                    let trimmed = crate::executor::markers::trim_bare_sentinel_suffix(
                        token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                        crate::executor::markers::ASSIGN_DATA_DQUOTE,
                    );
                    whole_word_braced_parameter_body(trimmed)
                        .and_then(|body| body.strip_suffix("[@]"))
                        .filter(|name| !name.starts_with('!'))
                        .map(|name| {
                            (
                                name,
                                token != trimmed
                                    || (token_raw_core.starts_with('"')
                                        && token_raw_core.ends_with('"')
                                        && token_raw_core.len() >= 2),
                            )
                        })
                })
            {
                // rubash#375: the six dynamic stack arrays read members
                // straight from the live view instead of rendering the
                // `[i]=v` storage text and re-parsing it — GNU keeps
                // BASH_LINENO/BASH_SOURCE/... as real ARRAY objects
                // (variables.c INIT_DYNAMIC_VAR / push_call_frame), so a
                // quoted `"${name[@]}"` copy (bats_debug_trap's two array
                // copies per DEBUG firing) is an O(n) member walk, never
                // a render+reparse round trip. Regular (and assoc-marked)
                // names keep the storage render below.
                if !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, array_name) {
                    if let Some(members) = self.dynamic_stack_array_values(array_name) {
                        changed = true;
                        if at_list_quoted || bare {
                            values.extend(members.iter().map(|value| store!(value)));
                        } else {
                            // UNQUOTED dynamic `${name[@]}`: same IFS
                            // field-split + glob transport as the storage
                            // arm below (expand_words_no_vars).
                            let joined = members.join(&self.ifs_first_char_separator());
                            let fields = field_split_positional_values_with_ifs(
                                members,
                                self.shell_state.env_vars.get("IFS").map(String::as_str),
                            );
                            if bare {
                                values.extend(fields);
                            } else {
                                // Same glued transport as the storage arm
                                // below (compound_field_split_transport).
                                values.extend(compound_field_split_transport(
                                    &joined,
                                    fields,
                                    &self.ifs_first_char_separator(),
                                ));
                            }
                        }
                        continue;
                    }
                }
                if let Some(storage) = self.parameter_array_storage(array_name) {
                    changed = true;
                    if at_list_quoted || bare {
                        values.extend(array_values(&storage).iter().map(|value| store!(value)));
                    } else {
                        // UNQUOTED `${name[@]}` compound element
                        // (rubash#377): GNU expand_compound_array_assignment
                        // (arrayfunc.c:557) -> expand_words_no_vars
                        // (subst.c:12590) -> expand_word_list_internal
                        // (subst.c:13219) runs the unquoted at-list through
                        // string_list_pos_params (subst.c:3030, the
                        // `pchar == '@' && quoted == 0` arms -> string_list_
                        // dollar_star/dollar_at with IFS[0] joins), then the
                        // standard field splitter, and finally
                        // glob_expand_word_list (subst.c:13264) pathname-
                        // expands every surviving field — `a=('*' '*');
                        // arr=(${a[@]})` stores the matches. The fields ride
                        // as ONE glued storage word (compound_field_split_
                        // transport, U+E309-tagged separators — the joined-
                        // string model of field_split_positional_values_
                        // with_ifs; an empty member between neighbors is an
                        // empty field under a non-whitespace IFS and
                        // vanishes under the default one): indexed storage
                        // re-splits per field and pathname-expands each, an
                        // assoc kvpair consumer keeps the word unsplit
                        // (arrayfunc.c:630). A `store!` quoted storage word
                        // would CTLESC-protect the glob characters (the
                        // inverse of the #369 quoted-element fix).
                        let members = array_values(&storage);
                        values.extend(compound_field_split_transport(
                            &members.join(&self.ifs_first_char_separator()),
                            field_split_positional_values_with_ifs(
                                members,
                                self.shell_state.env_vars.get("IFS").map(String::as_str),
                            ),
                            &self.ifs_first_char_separator(),
                        ));
                    }
                } else {
                    values.push(store!(""));
                }
            } else if let Some(mut expanded) = self.compound_guard_list_values(&token_raw, bare) {
                // GNU parameter_brace_expand (subst.c:10345-10444) +
                // parameter_brace_expand_rhs (subst.c:7966): the guard
                // `${var+"${arr[@]}"}` with var set expands the rhs, and a
                // quoted `[@]` rhs is a multi-word list — subst.c:8023-8027
                // sets *qdollaratp for it, so even inside the compound
                // element the list keeps one word per array member
                // (arrayfunc.c:557 expand_compound_array_assignment expands
                // each word; bash_completion's
                // `cfg=("${cfg[@]}" ${cfg[@]+"${cfg[@]}"})` idiom, rubash#147).
                // The String path joins the members into one element.
                changed = true;
                values.append(&mut expanded);
            } else if let Some(indirect_name) = token
                .strip_prefix(STORAGE_WORD_PREFIX)
                .and_then(whole_word_braced_parameter_body)
                .and_then(|name| name.strip_prefix('!'))
                .or_else(|| {
                    // The atomic lexer path (skip_word_at) preserves the
                    // element's wrapping quotes as raw text, so the hoist
                    // pass delivers `"${!ref}"` as
                    // \u{E302}${!ref}\u{E302} with no \x1d quoted-RHS
                    // marker; the indirect reference must still fan out
                    // per element (new-exp4.sub Case08 `"${!xx}"` with
                    // xx=arrayA[@]). Only match when \u{E302} wrapping is
                    // actually present so unquoted `${!ref}` falls through
                    // to the unquoted indirect branch below.
                    if token.starts_with(ASSIGN_DATA_DQUOTE)
                        && crate::executor::markers::ends_with_bare_sentinel(
                            &token,
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        )
                    {
                        whole_word_braced_parameter_body(
                            crate::executor::markers::trim_bare_sentinel_suffix(
                                token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                                crate::executor::markers::ASSIGN_DATA_DQUOTE,
                            ),
                        )
                        .and_then(|name| name.strip_prefix('!'))
                    } else {
                        None
                    }
                })
            {
                // GNU compound assignment of quoted "${!ref}": a direct
                // array reference in the braced name is the KEYS expansion
                // (arrayfunc.c array_keys), anything else is indirection
                // through the target value (new-exp9.sub / new-exp4.sub
                // Case06-08).
                match self.indirect_compound_assignment_values(indirect_name, true) {
                    Some(mut expanded) => {
                        changed = true;
                        values.append(&mut expanded);
                    }
                    None => values.push(store!(&token, token_raw)),
                }
            } else if let Some(indirect_name) =
                whole_word_braced_parameter_body(&token).and_then(|name| name.strip_prefix('!'))
            {
                // The lexer strips the token's quotes and marks the whole
                // quoted-RHS value, so the value-level flag decides between
                // the quoted (joined) and unquoted (field split) semantics
                // (new-exp4.sub Case05-08).
                match self.indirect_compound_assignment_values(indirect_name, quoted) {
                    Some(mut expanded) => {
                        changed = true;
                        values.append(&mut expanded);
                    }
                    None => values.push(store!(&token, token_raw)),
                }
            } else if let Some((var_name, pattern, replacement, global)) = {
                // The hoist pass carries the element's wrapping quotes as
                // DQ_DATA markers; strip them before matching the patsub
                // shape (`\u{E302}${a[@]/#/"q"}\u{E302}`). Parse the RAW
                // token rather than `token`: unquote_storage_value already
                // decoded `\'`/`\"` escapes to bare quotes, which
                // mark_patsub_replacement_quotes then re-reads as quote
                // SYNTAX and eats (array6.sub: `${a[@]/#/-iname \'}` must
                // keep \' as escaped-quote data entering
                // expand_patsub_replacement_text, GNU subst.c
                // parameter_brace_patsub's own quote pass).
                let core = crate::executor::markers::trim_bare_sentinel_suffix(
                    token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                    crate::executor::markers::ASSIGN_DATA_DQUOTE,
                );
                let core = core
                    .strip_prefix("\\\"")
                    .and_then(|inner| inner.strip_suffix("\\\""))
                    .or_else(|| {
                        core.strip_prefix('"')
                            .and_then(|inner| inner.strip_suffix('"'))
                    })
                    .unwrap_or(core);
                whole_word_braced_parameter_body(core)
                    .and_then(parse_parameter_replacement)
                    .filter(|(var_name, _, _, _)| {
                        var_name.ends_with("[@]")
                            || var_name.ends_with("[*]")
                            || *var_name == "@"
                            || *var_name == "*"
                    })
            } {
                // A quoted `${a[@]/pat/rep}` (or `${@/pat/rep}`) element
                // expands PER ELEMENT (GNU subst.c param_expand +
                // arrayfunc.c: the [@] word list stays a list inside the
                // compound assignment). The generic word expander would join
                // it into one string, collapsing the array to a single
                // element.
                let storage_name = var_name
                    .strip_suffix("[@]")
                    .or_else(|| var_name.strip_suffix("[*]"))
                    .unwrap_or(var_name);
                let storage_opt = self.parameter_array_storage(storage_name);
                let element_values: Vec<String> = if var_name == "@" || var_name == "*" {
                    self.shell_state.positional_window_cloned()
                } else {
                    match storage_opt {
                        Some(storage) => array_values(&storage),
                        None => Vec::new(),
                    }
                };
                // GNU subst.c:9367 parameter_brace_patsub (`value == 0`
                // returns NULL before getpattern): with no elements at all
                // — an empty array, or an empty positional list — the
                // pattern word is never expanded (rubash#3501). The raw
                // token is kept for the generic re-expansion, which yields
                // zero elements for an empty `@`/`*
                // (arrayfunc.c:557 expand_words_no_vars).
                if element_values.is_empty() {
                    values.push(store!(&token, token_raw));
                } else {
                    let pattern =
                        self.expand_parameter_pattern_word(&pattern.replace(r"\/", "/").replace(
                            [
                                crate::executor::markers::DATA_BACKSLASH,
                                crate::executor::markers::DATA_DQUOTE,
                            ],
                            "/",
                        ));
                    let replacement = self.expand_patsub_replacement_text(replacement);
                    changed = true;
                    // GNU expand_words_no_vars (arrayfunc.c:557): an UNQUOTED
                    // element word's expansion is field-split on IFS
                    // whitespace (a3=(${a[@]/#/-iname \'}) stores the four
                    // elements -iname 'abc -iname 'def, not two quoted
                    // pairs); a quoted element stays one word.
                    let element_quoted = {
                        let core = crate::executor::markers::trim_bare_sentinel_suffix(
                            token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        );
                        core.starts_with("\\\"")
                            || core.starts_with('"')
                            || token_raw.starts_with(ASSIGN_DATA_DQUOTE)
                    };
                    let split_fields = |text: String| -> Vec<String> {
                        if element_quoted {
                            vec![text]
                        } else {
                            let fields = field_split_values_with_ifs(
                                &text,
                                self.shell_state.env_vars.get("IFS").map(String::as_str),
                            );
                            if fields.is_empty() {
                                vec![text]
                            } else {
                                fields
                            }
                        }
                    };
                    if var_name.ends_with("[*]") || var_name == "*" {
                        // A quoted `[*]` form joins into ONE compound element
                        // (GNU join_array_values with the first IFS char).
                        let joined = element_values
                            .iter()
                            .map(|value| {
                                self.replace_patsub_pattern(value, &pattern, &replacement, global)
                            })
                            .collect::<Vec<_>>()
                            .join(&self.ifs_first_char_separator());
                        for field in split_fields(joined) {
                            values.push(store!(&field));
                        }
                    } else {
                        for value in &element_values {
                            let replaced =
                                self.replace_patsub_pattern(value, &pattern, &replacement, global);
                            for field in split_fields(replaced) {
                                values.push(store!(&field));
                            }
                        }
                    }
                }
            } else if let Some(quoted_at_operator) = {
                // GNU subst.c parameter_brace_expand: `${a[@]#pat}` /
                // `${a[@]%,pat}` / `${a[@]^}` with a `@` subscript map the
                // operator over EVERY element (subst.c:5777
                // array_remove_pattern / array.c:449 array_modcase through
                // string_list_pos_params '@'), so a quoted element list
                // stays one word per element inside the compound assignment
                // — the generic word expander would join it into one
                // string and collapse the array. This fan-out exists for
                // patsub and slices just above; extend it to pattern
                // removal and case modification. Only the QUOTED element
                // form is claimed here: the unquoted form already fans out
                // through expand_unquoted_parameter_compound_assignment's
                // field-split path (probed 2026-09-26: `h=(${f[@]#x})` is
                // correct there, `h=("${f[@]#x}")` collapsed).
                let core = crate::executor::markers::trim_bare_sentinel_suffix(
                    token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                    crate::executor::markers::ASSIGN_DATA_DQUOTE,
                );
                let element_quoted = token_raw.starts_with(ASSIGN_DATA_DQUOTE)
                    || core.starts_with("\\\"")
                    || core.starts_with('"');
                if !element_quoted {
                    None
                } else {
                    let core = core
                        .strip_prefix("\\\"")
                        .and_then(|inner| inner.strip_suffix("\\\""))
                        .or_else(|| {
                            core.strip_prefix('"')
                                .and_then(|inner| inner.strip_suffix('"'))
                        })
                        .unwrap_or(core);
                    whole_word_braced_parameter_body(core).and_then(|body| {
                        let array_target = |var_name: &str| {
                            var_name.ends_with("[@]")
                                || var_name.ends_with("[*]")
                                || var_name == "@"
                                || var_name == "*"
                        };
                        if let Some((var_name, pattern, operation)) =
                            parse_indirect_pattern_removal(body)
                        {
                            array_target(var_name).then(|| QuotedAtOperator::PatternRemoval {
                                var_name,
                                pattern: pattern.to_string(),
                                operation,
                            })
                        } else {
                            parse_parameter_case_mod(body).and_then(
                                |(var_name, operation, pattern)| {
                                    array_target(var_name).then(|| QuotedAtOperator::CaseMod {
                                        var_name,
                                        operation,
                                        pattern: pattern.to_string(),
                                    })
                                },
                            )
                        }
                    })
                }
            } {
                let storage_name = quoted_at_operator
                    .var_name()
                    .strip_suffix("[@]")
                    .or_else(|| quoted_at_operator.var_name().strip_suffix("[*]"))
                    .unwrap_or(quoted_at_operator.var_name());
                let element_values: Vec<String> = if quoted_at_operator.var_name() == "@"
                    || quoted_at_operator.var_name() == "*"
                {
                    self.shell_state.positional_window_cloned()
                } else {
                    match self.parameter_array_storage(storage_name) {
                        Some(storage) => array_values(&storage),
                        None => Vec::new(),
                    }
                };
                // Same gate as the patsub arm above (rubash#3501): an empty
                // element list — empty array or empty positional list —
                // never expands the pattern word; the raw token is kept for
                // the generic re-expansion. The gate stays empty-only even
                // for PatternRemoval: this arm handles QUOTED `[@]` words,
                // and GNU diagnoses a quoted one-element "" list — the
                // value word carries the QUOTED_NULL marker, so the
                // removal gate's `*temp == '\0'` test (subst.c:10320)
                // does not fire (the unquoted form IS silent; see the
                // joined-word rule in pattern_word_is_silent).
                if element_values.is_empty() {
                    values.push(store!(&token, token_raw));
                } else {
                    changed = true;
                    let starred = quoted_at_operator.var_name().ends_with("[*]")
                        || quoted_at_operator.var_name() == "*";
                    match &quoted_at_operator {
                        QuotedAtOperator::PatternRemoval {
                            pattern, operation, ..
                        } => {
                            let pattern = self.expand_parameter_pattern_word(pattern);
                            let modified: Vec<String> = element_values
                                .iter()
                                .map(|value| {
                                    remove_parameter_pattern(
                                        value,
                                        &pattern,
                                        *operation,
                                        self.extglob_enabled(),
                                    )
                                })
                                .collect();
                            if starred {
                                values
                                    .push(store!(&modified.join(&self.ifs_first_char_separator())));
                            } else {
                                for value in &modified {
                                    values.push(store!(value));
                                }
                            }
                        }
                        QuotedAtOperator::CaseMod {
                            operation, pattern, ..
                        } => {
                            let pattern = self.expand_embedded_parameters(pattern);
                            let modified: Vec<String> = element_values
                                .iter()
                                .map(|value| apply_parameter_case_mod(value, *operation, &pattern))
                                .collect();
                            if starred {
                                values
                                    .push(store!(&modified.join(&self.ifs_first_char_separator())));
                            } else {
                                for value in &modified {
                                    values.push(store!(value));
                                }
                            }
                        }
                    }
                }
            } else if let Some(name) = token
                .strip_prefix(STORAGE_WORD_PREFIX)
                .and_then(whole_word_braced_parameter_body)
                .or_else(|| {
                    // The atomic lexer path (skip_word_at) wraps the
                    // element's quotes in DQ_DATA markers instead of the
                    // \x1d quoted-RHS marker: `"${a[@]:2}"` arrives as
                    // \u{E302}${a[@]:2}\u{E302}. The [@]:off[:len] slice
                    // must still fan out per element (GNU arrayfunc.c:557
                    // expand_compound_array_assignment expands each word
                    // through the real expander — new-exp5.sub
                    // `b=("${a[@]:2}")` stores C and D as two elements).
                    if token_raw.starts_with(ASSIGN_DATA_DQUOTE)
                        && crate::executor::markers::ends_with_bare_sentinel(
                            &token_raw,
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        )
                    {
                        whole_word_braced_parameter_body(
                            crate::executor::markers::trim_bare_sentinel_suffix(
                                token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                                crate::executor::markers::ASSIGN_DATA_DQUOTE,
                            ),
                        )
                    } else if token_raw.starts_with('"') {
                        whole_word_braced_parameter_body(&token)
                    } else {
                        None
                    }
                })
            {
                if let Some(((var_name, offset, length), writes)) =
                    self.parse_parameter_substring_with_writes(name)
                {
                    if var_name == "@" {
                        // rubash#3649: this parse's result is used as the
                        // element values, so commit its offset/length writes.
                        self.queue_pending_subscript_writes(writes);
                        changed = true;
                        values.extend(
                            positional_parameter_substring_with_zero(
                                self.shell_state.positional_window(),
                                &self.script_name_value(),
                                offset,
                                length,
                            )
                            .iter()
                            .map(|value| store!(value)),
                        );
                        continue;
                    }
                    let starred = var_name.ends_with("[*]");
                    if let Some(array_name) = var_name
                        .strip_suffix("[@]")
                        .or_else(|| var_name.strip_suffix("[*]"))
                    {
                        // rubash#3649: this parse's result is used as the
                        // element values, so commit its offset/length writes.
                        self.queue_pending_subscript_writes(writes);
                        if let Some(storage) = self.parameter_array_storage(array_name) {
                            changed = true;
                            // A scalar base under [@]/[*] is VT_VARIABLE:
                            // slice the string itself, signed length
                            // included (subst.c:9083; rubash#1600). Real
                            // arrays keep the element-slice path.
                            let sliced = if self.parameter_is_array_variable(array_name) {
                                array_parameter_slice(
                                    &storage,
                                    offset,
                                    length.and_then(|length| usize::try_from(length).ok()),
                                )
                            } else {
                                self.array_subscript_range_values(array_name, offset, length)
                                    .unwrap_or_default()
                            };
                            if starred {
                                // GNU array_subrange + string_list_pos_params:
                                // a quoted `arr[*]:off` joins the slice into
                                // ONE word with IFS[0] (new-exp5.sub nd=1).
                                values.push(store!(&sliced.join(&self.ifs_first_char_separator())));
                            } else {
                                values.extend(sliced.iter().map(|value| store!(value)));
                            }
                            continue;
                        }
                    }
                }
                if let Some(mut fields) =
                    self.whole_word_parameter_compound_fields(&token_raw, false)
                {
                    // Whole-word $param/${param...} element: one storage
                    // expansion, then IFS field split (or a single joined
                    // element when quoted) — never a re-parseable string
                    // (GNU arrayfunc.c:557 expand_compound_array_assignment,
                    // see whole_word_parameter_compound_fields).
                    changed = true;
                    values.append(&mut fields);
                } else if let Some(mut fields) =
                    self.braced_alternate_compound_element_fields(&token_raw)
                {
                    // GNU parameter_brace_expand case '+'/'-' (subst.c:10342/
                    // 10348) expands the alternate through
                    // expand_string_for_rhs (subst.c:7993); when the rhs is a
                    // word list (`l->next`, subst.c:8023-8027 — a quoted
                    // `"${name[@]}"`, its slice `"${name[@]:X:Y}"`, or a
                    // quoted-empty alternate) each word is its own element
                    // (arrayfunc.c:557 expand_compound_array_assignment ->
                    // expand_words_no_vars per word). The plain-element
                    // String path joins the list and drops the empty quoted
                    // element: `c=( ${b[@]+"${b[@]:0:2}"} )` with b=("" x)
                    // stored ONE element instead of two (rubash#315,
                    // liquidprompt test_array).
                    changed = true;
                    values.append(&mut fields);
                } else {
                    values.extend(self.compound_plain_element_value_fields(
                        &token_raw,
                        bare,
                        &mut changed,
                        assoc,
                    ));
                }
            } else {
                // GNU expand_words_no_vars -> shell_expand_word_list expands
                // simple $0, $1, ... $N positional parameters in compound
                // assignment words (array.tests: ARGV=( [0]=$0 "$@" )).
                // single_unquoted_parameter_name rejects digit names, so
                // handle them here. The token may be `[N]=$0` (subscript
                // form) or bare `$0`.
                let core = crate::executor::markers::trim_bare_sentinel_suffix(
                    token.trim_start_matches(ASSIGN_DATA_DQUOTE),
                    crate::executor::markers::ASSIGN_DATA_DQUOTE,
                );
                let (prefix, param) = match core.split_once('=') {
                    Some((p, v)) => (Some(p), v),
                    None => (None, core),
                };
                if let Some(name) = param.strip_prefix('$') {
                    // GNU parse.y: a backslash-escaped `\$` in a compound
                    // assignment word is a literal `$`, not a parameter
                    // expansion (array.tests:408 `declare -a x=(\$0)`
                    // stores `$0`, not the script path). token_raw keeps
                    // the backslash; check it before expanding.
                    let raw_param = token_raw
                        .trim_matches(ASSIGN_DATA_DQUOTE)
                        .split_once('=')
                        .map(|(_, v)| v)
                        .unwrap_or(crate::executor::markers::trim_bare_sentinel_suffix(
                            token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
                            crate::executor::markers::ASSIGN_DATA_DQUOTE,
                        ));
                    if raw_param.starts_with("\\$") {
                        values.push(token_raw.clone());
                        continue;
                    }
                    // The bare element is double-quoted (GNU W_QUOTED,
                    // arrayfunc.c:581 parse_string_to_word_list) when
                    // token_raw wraps the parameter in quote delimiters.
                    // Two deliveries exist: the hoisted \u{E302} pair,
                    // which the E302 trim in `core` exposes as
                    // token != core, and a raw `"` pair, which is how
                    // the declare/local operand route delivers the word
                    // (expand_word_mut_with_context does not hoist).
                    // Judging quotedness by the hoisted form alone
                    // field-split a raw-quoted `"$1"` element on its
                    // IFS whitespace (rubash#1504).
                    let quoted_bare = prefix.is_none()
                        && (token != core
                            || (raw_param.len() >= 2
                                && raw_param.starts_with('"')
                                && raw_param.ends_with('"')));
                    if name.chars().all(|c| c.is_ascii_digit()) && !name.is_empty() {
                        // GNU subst.c:3707 get_dollar_var_value: `${00}` is
                        // $0, `${01}` is $1 (rubash#3784).
                        let expanded = name
                            .parse::<usize>()
                            .ok()
                            .and_then(|index| self.numeric_parameter_value(index));
                        if let Some(value) = expanded {
                            changed = true;
                            // Preserve [N]= subscript form without
                            // quote_array_value wrapping so both indexed
                            // and assoc storage recognize [key]=value.
                            // A quoted bare element (`"$1"`, delivered as
                            // \u{E302}$1\u{E302}) is ONE word in GNU —
                            // arrayfunc.c:557 parse_string_to_word_list
                            // keeps W_QUOTED, so expand_words_no_vars
                            // (arrayfunc.c:609) never splits it — and must
                            // be quote-wrapped for storage or the storage
                            // tokenizer re-splits its IFS whitespace
                            // (`R=( "$1" )` with $1='a b' stored two
                            // elements, sort-pos-params family).
                            if quoted_bare {
                                values.push(store!(&value));
                                continue;
                            }
                            if let Some(p) = prefix {
                                // [N]=$1: W_ASSIGNMENT|W_NOSPLIT
                                // (parse.y:5786-5796) — the whole expanded
                                // value lands at the subscript, unsplit.
                                values.push(format!("{p}={value}"));
                                continue;
                            }
                            // BARE unquoted $N (rubash#298): GNU
                            // expand_words_no_vars (arrayfunc.c:609 ->
                            // subst.c:12590 expand_word_list_internal)
                            // field-splits the expansion on the CURRENT
                            // IFS — `set -- a.b.c; IFS=.; A=($1)` stores 3
                            // elements [a][b][c] (GNU 5.3.0). An expansion
                            // that produces nothing contributes no field
                            // (subst.c:13219: `set --; A=($1)` stores 0).
                            if value.is_empty() {
                                continue;
                            }
                            let fields = field_split_values_with_ifs(
                                &value,
                                self.shell_state.env_vars.get("IFS").map(String::as_str),
                            );
                            if bare {
                                values.extend(fields);
                            } else {
                                // One glued storage word (assoc consumers keep
                                // it unsplit, arrayfunc.c:630; indexed storage
                                // re-splits per field, arrayfunc.c:610) — see
                                // compound_field_split_transport.
                                values.extend(compound_field_split_transport(
                                    &value,
                                    fields,
                                    &self.ifs_first_char_separator(),
                                ));
                            }
                            continue;
                        }
                    }
                    // GNU expand_words_no_vars also expands dynamic
                    // variables like $LINENO that shell_variable_value
                    // does not cover. Only expand names that
                    // dynamic_parameter_value knows about; ordinary
                    // variables are left for
                    // expand_unquoted_parameter_compound_assignment to
                    // avoid breaking $(...) command substitution.
                    if let Some(value) = self.dynamic_parameter_value(name) {
                        changed = true;
                        if let Some(p) = prefix {
                            values.push(format!("{p}={value}"));
                        } else if quoted_bare {
                            // Same W_QUOTED invariant as the $N arm
                            // above: a quoted bare dynamic word is one
                            // element, never field-split (rubash#1504).
                            values.push(store!(&value));
                        } else {
                            // BARE unquoted dynamic word ($EPOCHREALTIME,
                            // $LINENO...): same GNU expand_words_no_vars
                            // field-split contract as $N above —
                            // `IFS=.; A=($EPOCHREALTIME)` stores 2 elements
                            // (GNU 5.3.0; probe 2026-09-28).
                            if !value.is_empty() {
                                let fields = field_split_values_with_ifs(
                                    &value,
                                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                                );
                                if bare {
                                    values.extend(fields);
                                } else {
                                    // Same glued transport as the $N arm above
                                    // (compound_field_split_transport).
                                    values.extend(compound_field_split_transport(
                                        &value,
                                        fields,
                                        &self.ifs_first_char_separator(),
                                    ));
                                }
                            }
                        }
                        continue;
                    }
                }
                if let Some(mut fields) =
                    self.whole_word_parameter_compound_fields(&token_raw, false)
                {
                    // Whole-word $param/${param...} element: one storage
                    // expansion, then IFS field split (or a single joined
                    // element when quoted) — never a re-parseable string
                    // (GNU arrayfunc.c:557 expand_compound_array_assignment,
                    // see whole_word_parameter_compound_fields).
                    changed = true;
                    values.append(&mut fields);
                    continue;
                }
                if let Some(mut fields) = self.braced_alternate_compound_element_fields(&token_raw)
                {
                    // Braced-alternate element with a word-list rhs
                    // (`${b[@]+"${b[@]:0:2}"}`, `${b[@]+""}`): one element
                    // per rhs word, quoted-null retention included
                    // (parameter_brace_expand_rhs word lists, rubash#315).
                    changed = true;
                    values.append(&mut fields);
                    continue;
                }
                if let Some(word) = self.subscripted_parameter_element(&token_raw, assoc, bare) {
                    // Raw `[sub]=$param` word: W_ASSIGNMENT|W_NOSPLIT
                    // (parse.y:5786-5796) — the whole expanded value lands
                    // at the subscript, unsplit (see
                    // subscripted_parameter_element).
                    changed = true;
                    values.push(word);
                    continue;
                }
                // A `[subscript]=` element keeps its prefix glued to the first
                // stored field; only the bare-element form takes the GNU
                // per-word quoted/split treatment above.
                if core.starts_with('[') {
                    values.push(self.compound_plain_element_value(
                        &token_raw,
                        bare,
                        &mut changed,
                        assoc,
                    ));
                } else {
                    values.extend(self.compound_plain_element_value_fields(
                        &token_raw,
                        bare,
                        &mut changed,
                        assoc,
                    ));
                }
            }
        }
        changed.then(|| format!("({})", values.join(" ")))
    }

    /// A guard token `${var<op>LIST}` whose used side is a quoted whole-list
    /// `"${arr[@]}"` / `"$@"`, expanded to one storage value per list member
    /// (GNU parameter_brace_expand_rhs sets *qdollaratp at subst.c:8023-8027
    /// when the rhs expands to a list, so the members keep their word
    /// boundaries in the compound element). `None` leaves the token on the
    /// general element paths.
    fn compound_guard_list_values(&self, token_raw: &str, bare: bool) -> Option<Vec<String>> {
        if bare {
            // The eval-argument flatten keeps element text verbatim for its
            // reparse; only the storage-form path re-quotes members.
            return None;
        }
        let core = crate::executor::markers::trim_bare_sentinel_suffix(
            token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
            crate::executor::markers::ASSIGN_DATA_DQUOTE,
        );
        let body = core.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(core);
        if !body.starts_with("${") || !body.ends_with('}') {
            return None;
        }
        if !crate::executor::parameter_ops::braced_parameter_spans_whole_word(body) {
            return None;
        }
        let inner = &body[2..body.len() - 1];
        let (var_name, alternate, use_when_set, require_non_empty) =
            if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(inner, ":+")
            {
                (var_name, alternate, true, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(inner, '+')
            {
                (var_name, alternate, true, false)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(inner, ":-")
            {
                (var_name, alternate, false, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(inner, '-')
            {
                (var_name, alternate, false, false)
            } else {
                return None;
            };
        // Only the quoted whole-list rhs carries the multi-word contract.
        let quoted = alternate.starts_with('"') && alternate.ends_with('"') && alternate.len() >= 2;
        let list_body = if quoted {
            &alternate[1..alternate.len() - 1]
        } else {
            alternate
        };
        let members: Vec<String> = if list_body == "$@" || list_body == "${@}" {
            self.shell_state.positional_window_cloned()
        } else {
            let array_name = whole_word_braced_parameter_body(list_body)
                .and_then(|name| name.strip_suffix("[@]"))
                .filter(|name| is_shell_name(name))?;
            self.parameter_array_storage(array_name)
                .map(|storage| array_values(&storage))
                .unwrap_or_default()
        };
        let value = self.parameter_operator_value(var_name);
        let word_used = if use_when_set {
            value.is_some() && (!require_non_empty || !value.unwrap_or_default().is_empty())
        } else {
            value.is_none() || (require_non_empty && value.unwrap_or_default().is_empty())
        };
        if word_used {
            return Some(members.into_iter().map(|m| quote_array_value(&m)).collect());
        }
        match (var_name, use_when_set) {
            // `+`/`:+` with the parameter unset or null: the guard expands
            // to nothing, so the element contributes zero members.
            (_, true) => Some(Vec::new()),
            // `-`/`:-` with the parameter set (non-null for `:-`): the used
            // side is the parameter itself. A list operand keeps per-member
            // boundaries (subst.c:9990-9993 list semantics); everything else
            // stays on the general element path.
            ("@", false) => Some(
                self.shell_state
                    .positional_window()
                    .iter()
                    .map(|m| quote_array_value(m))
                    .collect(),
            ),
            (name, false)
                if name.ends_with("[@]") && name.strip_suffix("[@]").is_some_and(is_shell_name) =>
            {
                Some(
                    self.parameter_array_storage(name.strip_suffix("[@]").unwrap_or(name))
                        .map(|storage| {
                            array_values(&storage)
                                .into_iter()
                                .map(|m| quote_array_value(&m))
                                .collect()
                        })
                        .unwrap_or_default(),
                )
            }
            _ => None,
        }
    }

    /// The catch-all element fallback: GNU arrayfunc.c:557
    /// expand_compound_array_assignment expands EVERY element word through
    /// the real expander — an element this pass does not specially recognize
    /// (a guard like `${arr[@]+"${arr[@]}"}` after a quoted element, a
    /// command substitution, an ordinary `${var:-word}`) must still expand,
    /// not freeze its raw text into the stored array (rubash#147: the guard
    /// literal leaked as an element whenever another element had already set
    /// `changed`). The compound walker's preserve-quotes contract keeps
    /// literal tokens byte-identical, so routing through it only differs
    /// where expansion actually applies.
    ///
    /// GNU splits the result per word, not per joined string:
    /// parse_string_to_word_list (arrayfunc.c:585) runs FIRST and gives each
    /// word its W_QUOTED flag (parse.y:5781 read_token_word sets W_QUOTED for
    /// any quoted segment; parse.y:5387 sets `quoted = 1` for any backslash
    /// escape), then expand_words_no_vars (arrayfunc.c:609) ->
    /// subst.c:13219 expand_word_list_internal: "Words with the W_QUOTED or
    /// W_NOSPLIT bits set, or for which no expansion is done, do not undergo
    /// word splitting" — every other word is field-split on the CURRENT IFS
    /// (isifs() tests the live IFS, subst.c:11397+). The old implementation
    /// pushed the walker's joined text and let the storage boundary
    /// (split_indexed_tagged_token) split at every U+E309-marked whitespace
    /// char regardless of IFS, so `R=( $v )` with v=$'a b\na c' under
    /// IFS=$'\n' stored four elements instead of GNU's two, an empty IFS
    /// still split, a quoted `"$v"` element split, and non-whitespace IFS
    /// chars never split (probes 2026-09-27, WSL GNU Bash 5.3.0).
    /// rubash#2417: a compound element word with a quoted list span
    /// GLUED to other text (`pre"${arr[@]}"post`, `pre"${!foo_@}"post`,
    /// `pre"$@"post`): GNU expand_word_internal returns a word LIST for
    /// the element (subst.c word expansion -> string_list_pos_params /
    /// array value list), so the span contributes one element per
    /// member with the adjacent text glued to the first/last member —
    /// the fan-out the whole-word arms above apply when the span is the
    /// entire token. The plain-element path below expands the token to
    /// ONE string (the quoted span joins its members), collapsing the
    /// element. Returns the storage-serialized fields, or None when the
    /// token holds no glued quoted list span.
    fn glued_quoted_list_element_fields(
        &self,
        token_raw: &str,
        changed: &mut bool,
    ) -> Option<Vec<String>> {
        if !token_raw.contains('"')
            && !token_raw.contains(crate::executor::markers::ASSIGN_DATA_DQUOTE)
        {
            return None;
        }
        let chars: Vec<char> = token_raw.chars().collect();
        let mut fields: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut segment_start = 0usize;
        let mut found = false;
        while let Some(span) = find_glued_list_span(&chars, segment_start) {
            let prefix: String = chars[segment_start..span.prefix_end].iter().collect();
            cur.push_str(&self.expand_glued_compound_text(&prefix));
            let members = self.glued_list_span_members(&span.kind)?;
            found = true;
            match members.len() {
                0 => {}
                1 => cur.push_str(&members[0]),
                _ => {
                    cur.push_str(&members[0]);
                    fields.push(std::mem::take(&mut cur));
                    let last = members.len() - 1;
                    fields.extend(members[1..last].iter().cloned());
                    cur = members[last].clone();
                }
            }
            segment_start = span.resume;
        }
        if !found {
            return None;
        }
        let suffix: String = chars[segment_start..].iter().collect();
        cur.push_str(&self.expand_glued_compound_text(&suffix));
        fields.push(cur);
        *changed = true;
        Some(
            fields
                .into_iter()
                .map(|field| quote_array_value(&field))
                .collect(),
        )
    }

    /// Members of one glued quoted list span, from the same sources the
    /// whole-word fan-out arms use (array storage / dynamic stack view,
    /// array keys, the ${!prefix@} name list, positional parameters).
    fn glued_list_span_members(&self, kind: &GluedListKind) -> Option<Vec<String>> {
        match kind {
            GluedListKind::Positional => Some(self.shell_state.positional_window_cloned()),
            GluedListKind::ArrayAt(name) => {
                if !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name) {
                    if let Some(members) = self.dynamic_stack_array_values(name) {
                        return Some(members);
                    }
                }
                match self.parameter_array_storage(name) {
                    Some(storage) => Some(array_values(&storage)),
                    // An unset array contributes zero members; the glued
                    // text still forms one element.
                    None => Some(Vec::new()),
                }
            }
            GluedListKind::IndirectKeys(name) => {
                let values = self.indirect_compound_assignment_values(name, true)?;
                Some(
                    values
                        .iter()
                        .map(|value| unquote_storage_value(value))
                        .collect(),
                )
            }
            GluedListKind::IndirectNames(prefix) => {
                // GNU subst.c:9978-10007: all_variables_matching_prefix
                // in sort_variables (strcmp) order.
                let mut names: Vec<&str> = self
                    .shell_state
                    .env_vars
                    .keys()
                    .map(String::as_str)
                    .filter(|name| is_shell_name(name) && name.starts_with(prefix.as_str()))
                    .collect();
                names.sort_unstable();
                Some(names.iter().map(|name| name.to_string()).collect())
            }
        }
    }

    /// Expand one text segment between glued list spans with the same
    /// pipeline the plain-element path applies to a whole token
    /// (compound walker + element text + carrier decode), then drop the
    /// quote delimiters the walker preserved: inside a glued field the
    /// segment's quoting is syntax, its content is data. Bare E302
    /// carriers are the hoisted spelling of those delimiters (value
    /// data quotes travel as DATA_DQUOTE and were already restored to
    /// `"` by compound_element_expansion_text); raw `"` pairs toggle
    /// out the same way.
    fn expand_glued_compound_text(&self, segment: &str) -> String {
        if segment.is_empty() {
            return String::new();
        }
        // Provenance gate for the delimiter drop below: only quote
        // spellings the raw segment itself carried as syntax are
        // dropped from the expanded text; a quote spelling the segment
        // never had can only be expansion-result data.
        let had_hoisted_dquote = segment.contains(crate::executor::markers::ASSIGN_DATA_DQUOTE);
        let had_raw_dquote = segment.contains('"');
        let expanded = self.expand_embedded_parameters_compound(segment);
        let text = compound_element_expansion_text(&expanded);
        let text = decode_compound_expansion_carriers(
            &text.replace(crate::executor::markers::IFS_GLUE, ""),
        );
        let mut output = String::new();
        for ch in text.chars() {
            match ch {
                crate::executor::markers::ASSIGN_DATA_DQUOTE if had_hoisted_dquote => {}
                '"' if had_raw_dquote => {}
                _ => output.push(ch),
            }
        }
        output
    }

    pub(super) fn compound_plain_element_value_fields(
        &self,
        token_raw: &str,
        bare: bool,
        changed: &mut bool,
        assoc: bool,
    ) -> Vec<String> {
        if bare {
            // Bare (eval-argument) flatten keeps the raw token verbatim.
            return vec![token_raw.to_string()];
        }
        if let Some(fields) = self.glued_quoted_list_element_fields(token_raw, changed) {
            return fields;
        }
        // rubash#3500: install the element word (or the bare value for an
        // assoc element) as the pending diagnostic raw word, so a bad
        // substitution inside this element names the element/segment, not
        // the `${...}` fragment (GNU subst.c:10278).
        let expanded = match compound_element_diag_word(token_raw, assoc) {
            CompoundElementDiag::Element(word) | CompoundElementDiag::Value(word) => {
                crate::executor::expand_word::with_pending_diagnostic_raw(&word, false, || {
                    self.expand_embedded_parameters_compound(token_raw)
                })
            }
        };
        if expanded == token_raw {
            // No expansion ran: a literal element word never undergoes word
            // splitting (subst.c:13219 — "for which no expansion is done").
            return vec![token_raw.to_string()];
        }
        *changed = true;
        let text = compound_element_expansion_text(&expanded);
        if compound_element_word_is_quoted(token_raw) {
            // W_QUOTED (any quote or backslash escape in the word,
            // parse.y:5781/5387): one element, never split (probe
            // 2026-09-27: `R=( a"$v"b )` with v='x:y', IFS=: stores
            // [ax:yb], GNU 5.3.0). A raw-quoted element's delimiters were
            // preserved by the walker — drop the one outer pair. The
            // IFS_GLUE sentinel is field-splitting state (posixexp2 37): a
            // quoted element never splits, so it strips here like GNU's
            // dequote drops CTLESC (subst.c:4807).
            // A word whose quoting still rides as the assignment hoist's
            // carriers (E307 single-quote spans, E302 double-quote spans,
            // E308 hoisted `\\`) had its quote removal happen inside
            // expand_word_internal already (parse.y:5419-5436
            // parse_matched_pair drops the `'` delimiters; subst.c:11881+
            // case '\''), and GNU set_word_flags (subst.c:12177) marks
            // only WHOLLY quoted words W_QUOTED — this MIXED word still
            // field-splits on IFS characters outside the spans
            // (word_list_split -> list_string), while span content and
            // quoted-expansion output (unmarked by the walker's E302
            // state) stay glued like CTLESC-protected bytes. Splitting it
            // as one never-split element stored the expansion adjacent to
            // LIVE quote delimiters (rubash#295: `Y=($W'Q')` with
            // W='a b\tc' kept one element instead of [a][b\tcQ]).
            if token_has_hoisted_quote_carriers(token_raw) {
                // A word wrapped in ONE hoisted double-quote span and
                // nothing else is WHOLLY quoted: GNU parse_string_to_word_list
                // (arrayfunc.c:581) sets W_QUOTED on the whole word and
                // expand_words_no_vars (arrayfunc.c:610 -> subst.c:13219
                // expand_word_list_internal) never field-splits it, however
                // much IFS whitespace its expansion produced. The mixed-word
                // splitter below cannot see this case: compound_element_
                // expansion_text already removed the whole-token E302 wrap
                // (its documented whole-wrap rule), so the text it hands
                // over carries no span delimiters at all and the splitter
                // would cut the bare expansion text on every IFS character
                // (rubash#1504: `a=("a $v")` with v='b c' stored a/b/c
                // instead of one `a b c` element). Detect the whole wrap on
                // token_raw — exactly one bare E302 at each end and no bare
                // E302 inside (an interior bare E302 means adjacent spans
                // or span-plus-tail, which stay on the splitter path) — and
                // store the visible text as the single element it is.
                let dq = crate::executor::markers::ASSIGN_DATA_DQUOTE;
                let wholly_dquoted = token_raw.starts_with(dq)
                    && crate::executor::markers::ends_with_bare_sentinel(token_raw, dq)
                    && token_raw.chars().count() >= 2
                    && !crate::executor::markers::contains_bare_sentinel(
                        &token_raw[dq.len_utf8()..token_raw.len() - dq.len_utf8()],
                        dq,
                    );
                if wholly_dquoted {
                    let text =
                        decode_compound_expansion_carriers(&dequote_compound_dquote_interior(
                            &text.replace(crate::executor::markers::IFS_GLUE, ""),
                        ));
                    return vec![quote_array_value(&text)];
                }
                // The splitter re-serializes each field as STORAGE SYNTAX —
                // span content re-wrapped in `'...'` (literal data, the
                // CTLESC-protected bytes of add_quoted_string), expansion
                // and literal text left bare so pathname expansion still
                // globs it (GNU probes 2026-09-29: `Y=($X'Q2')` with
                // X='a*b' stores the match aZZbQ2; `("$D"/*.txt)` stores
                // the directory's files — issue #148).
                return split_requoted_hoisted_compound_word(
                    &text,
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                );
            }
            let text = if token_raw.starts_with('"')
                && token_raw.ends_with('"')
                && text.starts_with('"')
                && text.ends_with('"')
                && text.len() > 1
            {
                dequote_compound_dquote_interior(&text[1..text.len() - 1])
            } else if text.contains('"') || text.contains('\'') {
                // A PARTIALLY quoted word (brace products like `"$A"/x.bash`
                // from brace_expand_compound_body_words): keep the walker's
                // balanced quote syntax as the storage token. Storage's own
                // passes honor it — glob.rs compound_element_glob_pattern
                // re-encodes quoted characters as CTLESC-protected data
                // while an unquoted `*` suffix pathname-expands (GNU
                // arrayfunc.c:574+610: `arr=("dir"/*.txt)` stores the
                // matches) and unquote_storage_value removes the quote
                // delimiters from the final element. Dequoting and
                // rewrapping here instead quote-protected the unquoted glob
                // suffix, so rubash#251's `_omb_util_glob_expand` products
                // stored a literal `*`. The walker's preserve mode keeps
                // quote delimiters paired (embedded_parameters.rs `"`
                // arm), so the token stays one storage word.
                return vec![text.replace(crate::executor::markers::IFS_GLUE, "")];
            } else {
                text
            };
            let text = decode_compound_expansion_carriers(
                &text.replace(crate::executor::markers::IFS_GLUE, ""),
            );
            return vec![quote_array_value(&text)];
        }
        // Fully unquoted word WITH an expansion: GNU field-splits the whole
        // expansion string on the current IFS — literal IFS chars of the
        // word participate too (probe 2026-09-27: `R=( x$v )` with
        // v=$'a b\na c' under IFS=$'\n' stores [xa b][a c]). The fields ride
        // as ONE glued storage word (compound_field_split_transport,
        // U+E309-tagged separators) so an associative consumer keeps the
        // word unsplit (arrayfunc.c:630 assign_assoc_from_kvlist — assoc
        // keys/values never field-split) while indexed storage re-splits
        // per field and pathname-expands each one (arrays.rs
        // append_array_value marker arm — GNU expand_word_list_internal
        // globs each field after splitting).
        // An expansion that produces nothing contributes NO field
        // (subst.c:13219): `set --; A=($1)` stores 0 elements — the
        // non-whitespace-IFS split of "" would otherwise yield one empty
        // field (rubash#298).
        if text.is_empty() {
            return Vec::new();
        }
        compound_field_split_transport(
            &text,
            field_split_values_with_ifs(
                &crate::executor::markers::ansi_c_ifs_guard_to_ifs_glue(&text),
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            )
            .into_iter()
            // The walker protected expansion-result data (backslash/$/
            // backtick) with the E30D/E30A/E30B carriers (GNU
            // subst.c:11862 add_quoted_string); decode to visible data
            // before the transport serializes the final field. A decoded
            // field may no longer be a verbatim substring of `text` — the
            // transport then falls back to synthetic separators.
            .map(|field| decode_compound_expansion_carriers(&field))
            .collect::<Vec<_>>(),
            &self.ifs_first_char_separator(),
        )
    }

    fn compound_plain_element_value(
        &self,
        token_raw: &str,
        bare: bool,
        changed: &mut bool,
        assoc: bool,
    ) -> String {
        if bare {
            return token_raw.to_string();
        }
        // rubash#3500: same element-word install as
        // compound_plain_element_value_fields (see there).
        let expanded = match compound_element_diag_word(token_raw, assoc) {
            CompoundElementDiag::Element(word) | CompoundElementDiag::Value(word) => {
                crate::executor::expand_word::with_pending_diagnostic_raw(&word, false, || {
                    self.expand_embedded_parameters_compound(token_raw)
                })
            }
        };
        if expanded != token_raw {
            *changed = true;
        }
        expanded
    }

    /// Compound-assignment element values for a `"${!ref}"` token (GNU
    /// parameter_brace_expand_indir plus the array-assignment element
    /// splitting): a direct array reference in the braced name expands as
    /// KEYS (arrayfunc.c array_keys), any other value is indirection
    /// through the target parameter -- `@`/`*` targets keep their
    /// $@/$* word semantics, `[@]`/`[*]` targets expand the array values,
    /// and scalars read their value cell (field split when the token is
    /// unquoted). Returns None for unrecognized names so the token stays
    /// literal.
    fn indirect_compound_assignment_values(
        &self,
        indirect_name: &str,
        quoted: bool,
    ) -> Option<Vec<String>> {
        if let Some(array_name) = indirect_name
            .strip_suffix("[@]")
            .or_else(|| indirect_name.strip_suffix("[*]"))
        {
            if is_shell_name(array_name) {
                let storage_name = self.resolved_variable_name(array_name)?;
                let storage = self.parameter_array_storage(array_name)?;
                let keys = if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &storage_name) {
                    assoc_keys(
                        &storage,
                        assoc_nbuckets(&self.shell_state.env_vars, &storage_name),
                    )
                } else {
                    array_indices(&storage)
                };
                if indirect_name.ends_with("[*]") {
                    return Some(vec![quote_array_value(
                        &keys.join(&self.ifs_first_char_separator()),
                    )]);
                }
                return Some(
                    keys.into_iter()
                        .map(|key| quote_array_value(&key))
                        .collect(),
                );
            }
        }

        // A nameref indirection yields the referenced NAME itself, not the
        // target value (GNU parameter_brace_expand_indir subst.c:7896).
        if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, indirect_name) {
            return None;
        }
        let target_expr = self.resolve_indirect_target_expr(indirect_name)?;
        match target_expr.as_str() {
            "@" => {
                return Some(
                    self.shell_state
                        .positional_window()
                        .iter()
                        .map(|value| quote_array_value(value))
                        .collect(),
                )
            }
            "*" => {
                return Some(vec![quote_array_value(
                    &self
                        .shell_state
                        .positional_window()
                        .join(&self.ifs_first_char_separator()),
                )])
            }
            _ => {}
        }
        let starred = target_expr.ends_with("[*]");
        if starred || target_expr.ends_with("[@]") {
            let values = self.indirect_target_values(&target_expr);
            if starred {
                if quoted {
                    return Some(vec![quote_array_value(
                        &values.join(&self.ifs_first_char_separator()),
                    )]);
                }
                return Some(
                    field_split_array_values_with_ifs(
                        values,
                        self.shell_state.env_vars.get("IFS").map(String::as_str),
                    )
                    .into_iter()
                    .map(|value| quote_array_value(&value))
                    .collect(),
                );
            }
            return Some(
                values
                    .into_iter()
                    .map(|value| quote_array_value(&value))
                    .collect(),
            );
        }
        // Same bare-array decoding as the word path: implicit
        // `name=(...)` storage may be unmarked, so prefer
        // indirect_target_values before the parameter resolution.
        let mut target_values = self.indirect_target_values(&target_expr);
        let scalar = if target_values.len() == 1 {
            target_values.remove(0)
        } else if target_values.len() > 1 {
            target_values.join(&self.ifs_first_char_separator())
        } else {
            self.parameter_pattern_scalar_value(&target_expr)
                .unwrap_or_default()
        };
        if quoted {
            return Some(vec![quote_array_value(&scalar)]);
        }
        Some(
            field_split_values_with_ifs(
                &scalar,
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            )
            .into_iter()
            .map(|value| quote_array_value(&value))
            .collect(),
        )
    }

    /// GNU arrayfunc.c:557-605 expand_compound_array_assignment runs brace
    /// expansion on the RAW element words (parse_string_to_word_list
    /// tokenization, arrayfunc.c:581) before any parameter expansion
    /// (expand_words_no_vars -> subst.c:12590 expand_word_list_internal:
    /// WEXP_BRACEEXP precedes WEXP_PARAMEXP, subst.c:12570/13235-13240).
    /// Split the raw `( ... )` body into storage words and brace-expand each
    /// word, re-joining the products as separate elements. A raw
    /// `[sub]=value` word keeps its braces literal: GNU
    /// quote_array_assignment_chars (arrayfunc.c:633-650) quote_assign-wraps
    /// it and marks W_NOGLOB before expansion, so the brace scanner sees a
    /// fully quoted word (`c=([k]={1,2})` stores one literal element).
    pub(super) fn brace_expand_compound_body_words(&self, value: &str) -> String {
        let Some(inner) = value.strip_prefix('(').and_then(|v| v.strip_suffix(')')) else {
            return value.to_string();
        };
        if !inner.contains('{') {
            return value.to_string();
        }
        let mut products: Vec<String> = Vec::new();
        let mut changed = false;
        for stored_word in crate::executor::assignment_helpers::split_storage_words(inner) {
            if !stored_word.contains('{')
                || stored_word.starts_with(crate::executor::markers::STORAGE_WORD_PREFIX)
                || (stored_word.starts_with('[') && stored_word.contains('='))
            {
                // A fully double-quoted word (\x1d marker) never
                // brace-expands — GNU subst.c:13235 brace_expand_word_list
                // sees words whose W_QUOTED flag the tokenizer preserved,
                // and quoted braces are data.
                products.push(stored_word);
                continue;
            }
            // Decode the lexer's DATA-quote sentinels (E301/E302) back to
            // real quote characters before expanding: GNU braces.c operates
            // on the RAW word (quotes intact), and the brace products are
            // raw word text again — `{"$A","$B"}` yields the products
            // `"$A"` `"$B"` with their member quotes. The downstream
            // compound walkers understand real quote syntax; leaving the
            // sentinels would make the products carry unpaired carriers
            // that storage re-quoting turns into stray quotes.
            let word = crate::executor::markers::restore_bare_sentinels(
                &stored_word,
                // Registry-zone sentinels: a typed `$'\uE301'`/`$'\uE302'`
                // arrives E400-escaped and is user data — only BARE
                // carriers restore (rubash#840).
                &[
                    (crate::executor::markers::ASSIGN_DATA_DQUOTE, "\""),
                    (crate::executor::markers::ASSIGN_DATA_SQUOTE, "'"),
                ],
            );
            let expanded = crate::expand::braces::expand_braces_tagged(&word);
            if expanded.len() > 1 || expanded.first().is_some_and(|p| p.text != word) {
                // rubash#3969: expand_words_no_vars hands every product
                // to expand_word_internal as a fresh word
                // (subst.c:13240-13256), so a raw backquote that never
                // closes — a sequence's `` ` `` element glued to more
                // text, `{a..A}x` / `{a..A}{1..2}` — is the same
                // expand_word_error the command-word path reports
                // (subst.c:11587 `bad substitution: no closing "`" in
                // …`), abandoning the whole assignment. The lone `` ` ``
                // product stays a literal element (subst.c:11574-11576).
                // Judge each product in GNU's expansion order and stop
                // at the first verdict.
                if let Some(tail) = expanded.iter().find_map(|p| {
                    crate::expand::braces::unclosed_backquote_index(&p.text)
                        .map(|index| &p.text[index..])
                }) {
                    self.report_brace_product_backquote_failure(tail);
                    return value.to_string();
                }
                changed = true;
                products.extend(expanded.iter().map(compound_brace_product_transport));
            } else {
                products.push(stored_word);
            }
        }
        if !changed {
            return value.to_string();
        }
        format!("({})", products.join(" "))
    }

    pub(in crate::executor) fn expand_unquoted_parameter_compound_assignment(
        &self,
        value: &str,
    ) -> Option<String> {
        let inner = value.strip_prefix('(')?.strip_suffix(')')?.trim();
        // GNU arrayfunc.c:581 parse_string_to_word_list + subst.c:11881:
        // a single-quoted whole-word element is literal data — the quotes
        // suppress the expansion itself, not just field splitting. Do not
        // claim it here; the plain-element path keeps it literal
        // (rubash#733: `declare d1=('$h')` stores `$h`, not the value of h).
        if inner.len() >= 2 && inner.starts_with('\'') && inner.ends_with('\'') {
            return None;
        }
        let unquoted_inner = strip_matching_quotes(inner);
        let is_quoted = unquoted_inner != inner;
        let parameter = if is_quoted { unquoted_inner } else { inner };
        let fields = self.whole_word_parameter_compound_fields(parameter, is_quoted)?;
        Some(format!("({})", fields.join(" ")))
    }

    /// GNU arrayfunc.c:557 expand_compound_array_assignment on a whole-word
    /// `$name` / `${name...}` element token: expand_words_no_vars
    /// (subst.c:12590) expands the word exactly once from storage — text
    /// that arrived through the variable's value is data, so a `$(...)`
    /// inside it never re-executes — then field-splits the unquoted result
    /// and globs each field. Field-split products are plain words:
    /// W_ASSIGNMENT is set only by the parser on raw `[sub]=value` tokens
    /// (parse.y:5786-5796 read_token_word, `assignment (token,
    /// PST_COMPASSIGN)')`, so assign_compound_array_list
    /// (arrayfunc.c:745-747 `(list->word->flags & W_ASSIGNMENT) && w[0]=='['`)
    /// assigns them sequentially. Tag each field with
    /// ARRAY_FIELD_SPLIT_MARKER so the element splitter does not re-read
    /// `[sub]=` text produced by expansion (issue #198: `var=($value)` with
    /// value='[$(echo total 0)]=1 [2]=2]'). A double-quoted token keeps
    /// W_QUOTED no-split semantics (subst.c:12050 `word->flags & W_NOSPLIT`
    /// arm of expand_word_internal's caller): ONE element, joined text —
    /// `${arr[*]}` joins with IFS[0] there (issue #194). Single-quoted
    /// tokens are literal data and are not claimed (return None).
    /// Whole-token `${var+alt}` / `${var-alt}` (and `:+`/`:-`) compound
    /// elements whose alternate is a double-quoted at-list reference —
    /// `"${name[@]}"`, its slice `"${name[@]:X:Y}"` — or a quoted-empty
    /// word. GNU parameter_brace_expand (case '+'/'-', subst.c:10342/
    /// 10348) expands the alternate via expand_string_for_rhs
    /// (subst.c:7993); a word-list rhs (`l->next`, subst.c:8023-8027)
    /// keeps one element per word through expand_compound_array_assignment
    /// (arrayfunc.c:557), and a quoted-empty alternate is a quoted null
    /// that stores ONE empty element (subst.c:11940-11944). Everything
    /// else returns None and keeps the plain-element path (rubash#315:
    /// `c=( ${b[@]+"${b[@]:0:2}"} )` with b=("" foobar) stores two
    /// elements, `h=( ${b[@]+""} )` stores one empty).
    fn braced_alternate_compound_element_fields(&self, token_raw: &str) -> Option<Vec<String>> {
        let core = crate::executor::markers::trim_bare_sentinel_suffix(
            token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
            crate::executor::markers::ASSIGN_DATA_DQUOTE,
        );
        let body = whole_word_braced_parameter_body(core)?;
        let (var_name, alternate, use_when_set, require_non_empty) =
            if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(body, ":+")
            {
                (var_name, alternate, true, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(body, '+')
            {
                (var_name, alternate, true, false)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(body, ":-")
            {
                (var_name, alternate, false, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(body, '-')
            {
                (var_name, alternate, false, false)
            } else {
                return None;
            };
        let value = self.parameter_operator_value(var_name);
        let word_used = if use_when_set {
            value.is_some() && (!require_non_empty || !value.unwrap_or_default().is_empty())
        } else {
            value.is_none() || (require_non_empty && value.unwrap_or_default().is_empty())
        };
        if !word_used {
            // Unused alternate: keep the existing plain-element path (it
            // already expands the parameter's own value for the used side
            // of `-`/`:-`); claiming here would drop `${a[@]-x}`-style
            // value expansions.
            return None;
        }
        // Peel the alternate's ONE outer quote pair (literal `"` or the
        // lexer's E302 wrap); the class claimed here is the quoted at-list.
        let (alt_core, quoted) = if alternate.starts_with('"') && alternate.ends_with('"') {
            (&alternate[1..alternate.len() - 1], true)
        } else if alternate.starts_with(ASSIGN_DATA_DQUOTE)
            && crate::executor::markers::ends_with_bare_sentinel(
                alternate,
                crate::executor::markers::ASSIGN_DATA_DQUOTE,
            )
        {
            (
                crate::executor::markers::trim_bare_sentinel_suffix(
                    alternate.trim_start_matches(ASSIGN_DATA_DQUOTE),
                    crate::executor::markers::ASSIGN_DATA_DQUOTE,
                ),
                true,
            )
        } else {
            (alternate, false)
        };
        if quoted && alt_core.is_empty() {
            // Quoted-empty alternate: one stored empty element (W_HASQUOTEDNULL,
            // subst.c:11940-11944).
            return Some(vec![format!(
                "{ARRAY_FIELD_SPLIT_MARKER}{}",
                quote_compound_field_value("")
            )]);
        }
        if !quoted {
            return None;
        }
        let empty_element = || {
            vec![format!(
                "{ARRAY_FIELD_SPLIT_MARKER}{}",
                quote_compound_field_value("")
            )]
        };
        let Some(list_body) = whole_word_braced_parameter_body(alt_core) else {
            // Not a whole-word braced expansion: a quoted-null rhs (nested
            // unset guard, e.g. `${a[@]+"${a[2]+x}"}`) still stores ONE
            // empty element (quoted_null_braced_alternate).
            return self
                .quoted_null_braced_alternate(alternate)
                .then(empty_element);
        };
        // Slice form `${name[@]:off[:len]}` fans out per element
        // (mirror of the direct-token slice arm above).
        if let Some(((var_name, offset, length), writes)) =
            self.parse_parameter_substring_with_writes(list_body)
        {
            let starred = var_name.ends_with("[*]");
            if let Some(array_name) = var_name
                .strip_suffix("[@]")
                .or_else(|| var_name.strip_suffix("[*]"))
            {
                // rubash#3649: this parse's result is used as the element
                // values, so commit its offset/length arithmetic writes.
                self.queue_pending_subscript_writes(writes);
                let storage = self.parameter_array_storage(array_name)?;
                // Scalar base under [@]/[*]: VT_VARIABLE string slice
                // with the signed length (subst.c:9083; rubash#1600).
                let sliced = if self.parameter_is_array_variable(array_name) {
                    array_parameter_slice(
                        &storage,
                        offset,
                        length.and_then(|length| usize::try_from(length).ok()),
                    )
                } else {
                    self.array_subscript_range_values(array_name, offset, length)
                        .unwrap_or_default()
                };
                return Some(if starred {
                    vec![format!(
                        "{ARRAY_FIELD_SPLIT_MARKER}{}",
                        quote_compound_field_value(&sliced.join(&self.ifs_first_char_separator()))
                    )]
                } else {
                    sliced
                        .iter()
                        .map(|value| {
                            format!(
                                "{ARRAY_FIELD_SPLIT_MARKER}{}",
                                quote_compound_field_value(value)
                            )
                        })
                        .collect()
                });
            }
            return None;
        }
        // Plain `"${name[@]}"` / `"${name[*]}"`: one element per member
        // ([*] joined with IFS[0]).
        let Some((_array_name, storage)) = list_body
            .strip_suffix("[@]")
            .or_else(|| list_body.strip_suffix("[*]"))
            .filter(|array_name| is_shell_name(array_name))
            .and_then(|array_name| {
                self.parameter_array_storage(array_name)
                    .map(|storage| (array_name, storage))
            })
        else {
            return self
                .quoted_null_braced_alternate(alternate)
                .then(empty_element);
        };
        if list_body.ends_with("[*]") {
            return Some(vec![format!(
                "{ARRAY_FIELD_SPLIT_MARKER}{}",
                quote_compound_field_value(
                    &array_values(&storage).join(&self.ifs_first_char_separator())
                )
            )]);
        }
        Some(
            array_values(&storage)
                .into_iter()
                .map(|value| {
                    format!(
                        "{ARRAY_FIELD_SPLIT_MARKER}{}",
                        quote_compound_field_value(&value)
                    )
                })
                .collect(),
        )
    }

    /// A quoted-null alternate rhs: the quoted word expands to nothing
    /// (empty literal, or a nested guard whose parameter is unset under
    /// `+` / empty under `:+`), so the rhs is a QUOTED_NULL word that
    /// still stores ONE empty element (subst.c:8036-8044 QUOTED_NULL +
    /// W_HASQUOTEDNULL through expand_compound_array_assignment).
    /// Decided without expanding the rhs, so expansion side effects
    /// cannot run twice.
    fn quoted_null_braced_alternate(&self, alternate: &str) -> bool {
        let Some(inner) = alternate
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
        else {
            return false;
        };
        if inner.is_empty() {
            return true;
        }
        let Some(body) = whole_word_braced_parameter_body(inner) else {
            return false;
        };
        if let Some((var_name, _)) =
            super::expand_braced_ops::split_once_outside_subscript_str(body, ":+")
        {
            return self
                .parameter_operator_value(var_name)
                .is_none_or(|value| value.is_empty());
        }
        if let Some((var_name, _)) =
            super::expand_braced_ops::split_once_outside_subscript(body, '+')
        {
            return self.parameter_operator_value(var_name).is_none();
        }
        false
    }

    fn whole_word_parameter_compound_fields(
        &self,
        token: &str,
        force_quoted: bool,
    ) -> Option<Vec<String>> {
        let dq_wrapped = token.starts_with(ASSIGN_DATA_DQUOTE)
            && crate::executor::markers::ends_with_bare_sentinel(
                token,
                crate::executor::markers::ASSIGN_DATA_DQUOTE,
            );
        let core = crate::executor::markers::trim_bare_sentinel_suffix(
            token.trim_start_matches(ASSIGN_DATA_DQUOTE),
            crate::executor::markers::ASSIGN_DATA_DQUOTE,
        );
        let unquoted = strip_matching_quotes(core);
        // A list slice (`${@:off:len}`, `${arr[@]:off:len}`) fans out
        // through the dedicated slice arms; never claim it as a
        // single-value element. The `-`/`=`/`?` inside its offset or
        // length arithmetic (e.g. `${@:1:$#-1}`) is not a word
        // operator, but whole_word_parameter_single_value's operator
        // heuristic would misread it as `${name-word}` and collapse
        // the slice into one joined element (rubash#4419).
        if let Some(body) = whole_word_braced_parameter_body(unquoted) {
            if let Some((var_name, _, _)) = self.parse_parameter_substring(body) {
                if var_name == "@"
                    || var_name == "*"
                    || var_name.ends_with("[@]")
                    || var_name.ends_with("[*]")
                {
                    return None;
                }
            }
        }
        // Double quotes suppress field splitting; single quotes additionally
        // suppress the expansion itself, so a `'$v'` element stays literal.
        let is_double_quoted = force_quoted
            || dq_wrapped
            || (unquoted != core && core.starts_with('"') && core.ends_with('"'));
        if !is_double_quoted && unquoted != core {
            return None;
        }
        let value = self.whole_word_parameter_single_value(unquoted, is_double_quoted)?;
        if is_double_quoted {
            // A quoted whole-word element's product is a QUOTED storage
            // word (GNU W_QUOTED): expand_word_internal delivers the
            // parameter result through add_quoted_string (subst.c:11862)
            // -> quote_string (subst.c:4773), so every character is
            // CTLESC-protected when glob_expand_word_list (subst.c:12602)
            // gates on unquoted_glob_pattern_p (pathexp.c:57, `case
            // CTLESC` skips the protected char at pathexp.c:120-122) — a
            // quoted `"$x"` with x='*' is data, never a pattern
            // (rubash#369). Transport it as the plain `"..."` storage
            // word the `store!` products use: the element glob gate
            // (glob.rs compound_element_glob_pattern) treats the quote
            // span as syntax and CTLESC-protects its characters, exactly
            // GNU's re-parse of the element text (arrayfunc.c:575
            // parse_string_to_word_list keeps W_QUOTED per word). The
            // ARRAY_FIELD_SPLIT_MARKER form must NOT be used here: it is
            // the transport for UNQUOTED field-split products, whose
            // quotes are storage serialization DATA and whose fields the
            // marker arm pathname-expands (A=($x) globs); the marker arm
            // runs its glob AFTER unquote_storage_value strips the
            // wrapper, so a marker-tagged quoted product loses its
            // quoting state and globs (arr=("$x") stored the matches).
            return Some(vec![quote_compound_field_value(&value)]);
        }
        // GNU subst.c:13219: an unquoted expansion that produces nothing
        // contributes NO field — `A=($unsetvar)` stores 0 elements
        // (rubash#298; the non-whitespace-IFS split of "" would otherwise
        // yield one empty field). The fields ride as ONE glued storage word
        // (compound_field_split_transport) so an associative consumer can
        // keep them unsplit (arrayfunc.c:630 assign_assoc_from_kvlist) while
        // indexed storage re-splits per field (arrayfunc.c:610).
        if value.is_empty() {
            return Some(Vec::new());
        }
        Some(compound_field_split_transport(
            &value,
            field_split_values_with_ifs(
                &crate::executor::markers::ansi_c_ifs_guard_to_ifs_glue(&value),
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            )
            .into_iter()
            .map(|field| decode_compound_expansion_carriers(&field))
            .collect::<Vec<_>>(),
            &self.ifs_first_char_separator(),
        ))
    }

    /// The single expansion of a whole-word `$name` / `${name...}` parameter
    /// token (shared by the element and `[sub]=` word forms). Returns None
    /// when the token is not a whole-word parameter.
    fn whole_word_parameter_single_value(&self, unquoted: &str, quoted: bool) -> Option<String> {
        if let Some(name) = single_unquoted_parameter_name(unquoted) {
            return Some(self.shell_variable_value(name).unwrap_or_default());
        }
        let body = whole_word_braced_parameter_body(unquoted)?;
        // rubash#4447: a LIST slice body (`${@:off:len}`,
        // `${arr[@]:off:len}`, ...) whose length text starts with `-`
        // is misread by the word-operator probe below as a
        // `${name-word}` expansion -- the `:-` it sees is the slice's
        // length separator, not the default operator. When the body
        // is a valid substring (the verdict parse succeeds), decline
        // the single-value claim so the dedicated slice fan-out arms
        // own the element: a valid out-of-range slice contributes
        // ZERO elements, never one glued empty value. An invalid
        // substring (in-range negative length) keeps today's path,
        // whose expansion raises `substring expression < 0`.
        if let Some((var_name, _, _)) = self.parse_parameter_substring(body) {
            let is_list_form = matches!(var_name, "@" | "*")
                || var_name.ends_with("[@]")
                || var_name.ends_with("[*]");
            if is_list_form {
                return None;
            }
        }
        // Whole-word `${name:=word}` / `${name:-word}` / `${name=word}` /
        // `${name-word}` / `${name:?word}` / `${name?word}`: the operator
        // WORD is the expansion result, so it takes ONE expand_word pass —
        // the same `${}` re-expansion the embedded walker performs — but
        // through this helper the compound splitter sees the token as a
        // whole-word parameter and keeps a quoted token's product glued.
        // GNU `"${v:=x y}"` in `("${v:=x y}")` is wholly W_QUOTED: the
        // default's space is data, storing ONE element `x y` (rubash#432);
        // the generic walker left live IFS whitespace in the product and the
        // re-quoted splitter split it into `x` + `y`. `+`/`:+` alternates
        // keep their dedicated fanout path
        // (braced_alternate_compound_element_fields): when their word is
        // unused the VALUE side expands, with at-list per-word semantics
        // (rubash#315). At-list names (`[@]`/`[*]`) and indirect (`!`) /
        // length (`#`) bodies stay out of this arm for the same reason.
        if let Some(body) = whole_word_braced_parameter_body(unquoted) {
            if !body.starts_with('!') && !body.starts_with('#') {
                let has_word_operator = [":-", ":=", ":?"].iter().any(|op| {
                    super::expand_braced_ops::split_once_outside_subscript_str(body, op).is_some()
                }) || ['-', '=', '?'].iter().any(|op| {
                    super::expand_braced_ops::split_once_outside_subscript(body, *op)
                        .is_some_and(|(var_name, _)| !var_name.ends_with(':'))
                });
                if has_word_operator {
                    let word = format!("${{{body}}}");
                    return Some(if quoted {
                        let value = self.expand_quoted_parameter_word(&word);
                        crate::executor::markers::strip_ifs_glue(
                            &crate::executor::markers::strip_ansi_c_ifs_guard(&value),
                        )
                    } else {
                        self.expand_word(&word)
                    });
                }
            }
        }
        let name = body;
        match self.array_element_parameter_value(name) {
            Some(value) => Some(value),
            None => {
                // Indexed `${arr[*]}`: array_element_parameter_value returns
                // None for `*`/`@` subscripts by design (its single-element
                // contract, arrays/executor.rs), but the whole-word element
                // wants string_list_dollar_star's IFS[0] join of ALL members
                // (subst.c:9210+ list_of_params ->
                // join_array_parameter_values; issue #194:
                // var=( "${arr[*]}" ) is ONE element "A B C").
                let array_name = name
                    .strip_suffix("[*]")
                    .filter(|name| is_shell_name(name))?;
                // rubash#375: dynamic stack arrays join from the live view.
                if let Some(joined) = self.dynamic_array_joined(name) {
                    return Some(joined);
                }
                let storage = self.parameter_array_storage(array_name)?;
                Some(self.join_array_parameter_values(&storage, name))
            }
        }
    }

    /// GNU parse.y:5786-5796 read_token_word sets
    /// W_ASSIGNMENT|W_NOSPLIT|W_NOGLOB on a raw `[sub]=value` compound word
    /// (the `assignment (token, PST_COMPASSIGN)` check), so
    /// expand_words_no_vars expands the whole word as ONE string — no field
    /// split, no glob — and assign_compound_array_list (arrayfunc.c:839-842
    /// `val = w + len + 2`) takes everything after the first `]=` as the
    /// element value verbatim. A `[sub]=$param` / `[sub]="$param"` element
    /// therefore stores the single expanded value at the subscript, and
    /// `[..]=` text inside that value is never re-read as a subscript
    /// (issue #198 matrix: `M=([2]=$v)` with v='[9]=q [r]=w' stores
    /// M[2]='[9]=q [r]=w').
    fn subscripted_parameter_element(
        &self,
        token_raw: &str,
        assoc: bool,
        bare: bool,
    ) -> Option<String> {
        let (sub_end, tail) =
            crate::executor::subscript_expansion::scan_compound_subscript(token_raw, 0)?;
        if tail != crate::executor::subscript_expansion::CompoundSubscriptTail::Assignment {
            return None;
        }
        let after = &token_raw[sub_end + 1..];
        let (operator, rhs) = after
            .strip_prefix("+=")
            .map(|rhs| ("+=", rhs))
            .unwrap_or(("=", after.strip_prefix('=')?));
        let dq_wrapped = rhs.starts_with(ASSIGN_DATA_DQUOTE)
            && crate::executor::markers::ends_with_bare_sentinel(
                rhs,
                crate::executor::markers::ASSIGN_DATA_DQUOTE,
            );
        let core = crate::executor::markers::trim_bare_sentinel_suffix(
            rhs.trim_start_matches(ASSIGN_DATA_DQUOTE),
            crate::executor::markers::ASSIGN_DATA_DQUOTE,
        );
        let unquoted = strip_matching_quotes(core);
        // W_NOSPLIT applies to the whole word regardless of RHS quoting; a
        // single-quoted RHS is literal (no expansion), handled elsewhere.
        if !dq_wrapped && unquoted != core && core.starts_with('\'') {
            return None;
        }
        // rubash#3500: install the element word (or the bare value for an
        // assoc element) around the whole-word expansion, so a bad
        // substitution inside the RHS names the element (GNU subst.c:10278).
        // A quoted value keeps the fragment's own word. The bare
        // (eval-argument) flatten re-serializes the word for eval's
        // re-parse, where the assignment executes afresh with its own
        // declare context, so no word is installed there.
        let rhs_quoted =
            dq_wrapped || (unquoted != core && core.starts_with('"') && core.ends_with('"'));
        let value = match compound_element_diag_word(token_raw, assoc) {
            CompoundElementDiag::Element(word) | CompoundElementDiag::Value(word) if !bare => {
                crate::executor::expand_word::with_pending_diagnostic_raw(&word, false, || {
                    self.whole_word_parameter_single_value(unquoted, rhs_quoted)
                })
            }
            _ => self.whole_word_parameter_single_value(unquoted, rhs_quoted),
        }?;
        Some(format!(
            "{}{}{}",
            &token_raw[..sub_end + 1],
            operator,
            quote_compound_field_value(&value)
        ))
    }

    pub(in crate::executor) fn expand_quoted_array_assignment_value(
        &self,
        value: &str,
    ) -> Option<String> {
        let value = value.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(value);
        let name = whole_word_braced_parameter_body(value)?;
        let array_name = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"))
            .filter(|array_name| is_shell_name(array_name))?;
        // rubash#375: dynamic stack arrays join from the live view.
        if let Some(joined) = self.dynamic_array_joined(name) {
            return Some(joined);
        }
        self.parameter_array_storage(array_name)
            .map(|value| self.join_array_parameter_values(&value, name))
    }

    pub(in crate::executor) fn expand_assignment_value_with_status(
        &mut self,
        name: &str,
        value: &str,
    ) -> (String, Option<i32>) {
        let result = self.expand_assignment_value_result(name, value);
        (result.value, result.substitution_status)
    }
}
