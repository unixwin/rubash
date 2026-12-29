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
        if !token_raw.as_bytes().contains(&b'{') {
            return None;
        }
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
}
