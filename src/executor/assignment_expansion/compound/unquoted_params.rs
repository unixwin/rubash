#[allow(unused_imports)]
use super::super::scan_helpers::*;
use super::super::*;

impl Executor {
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
    pub(super) fn braced_alternate_compound_element_fields(
        &self,
        token_raw: &str,
    ) -> Option<Vec<String>> {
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

    pub(super) fn whole_word_parameter_compound_fields(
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
    pub(super) fn subscripted_parameter_element(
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
