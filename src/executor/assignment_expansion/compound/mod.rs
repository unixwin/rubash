mod element_fields;
mod unquoted_params;
mod unquoted_params_whole;

#[allow(unused_imports)]
use super::scan_helpers::*;
use super::*;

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
        for token_raw in crate::executor::assignment_helpers::split_storage_words(inner) {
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
                    let replacement =
                        self.expand_patsub_replacement_text(replacement, element_quoted);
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
                // Preserve empty quote spans beside an unquoted parameter
                // (`$1""`, `""$x`) before the positional/dynamic path trims
                // quote markers from both ends of the token; ordinary
                // whole-word `$param` stays below so dynamic variables like
                // `$EPOCHREALTIME` still hit the dynamic handler first.
                if let Some(mut fields) = self.quoted_null_beside_parameter_fields(&token_raw) {
                    changed = true;
                    values.append(&mut fields);
                    continue;
                }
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
}
