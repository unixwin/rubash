//! `subst.c expand_subscript_string` for associative-array subscripts.
//!
//! GNU reaches it from two places and both must produce the same key:
//!
//!   * the assignment path -- `assign_array_element_internal`
//!     (`arrayfunc.c:392-398`) after `general.c:480 assignment()` split the
//!     SYNTACTIC word into name / subscript / value;
//!   * the arithmetic path -- `array_variable_part` -> `array_value_internal`
//!     (`arrayfunc.c:1483`) reached from `expr_streval` (`expr.c:1150`).
//!
//! The subscript is word-expanded exactly once, with `W_NOSPLIT2 |
//! W_NOPROCSUB`: parameter, command, arithmetic and tilde expansion plus
//! quote removal, and no field splitting, no pathname expansion and no
//! process substitution. The result is the key verbatim and is never
//! re-expanded.

mod compound;
mod helpers;
use helpers::{
    compound_element_diagnostic_word, compound_element_word,
    compound_element_word_has_no_expansion, compound_token_diagnostic_word, decode_ansi_c_spans,
    decode_deferred_compound_body, dequote_compound_subscript, encode_compound_assoc_key,
    mask_subscript_escapes, plain_binary_add_sub_subscript_index,
    split_double_quoted_subscript_plain_name, split_subscript_plain_name, strip_gnu_ctlesc_pairs,
    wholly_double_quoted_literal,
};
pub(in crate::executor) use helpers::{
    decode_subscript_reparse_markers, diagnostic_single_quote, is_plain_literal_subscript,
    quote_remove_ansi_c_spans, transform_arith_ansi_c_spans, wholly_single_quoted_literal,
    ArithAnsiSpanMode,
};
pub(crate) use helpers::{mark_expanded_once_data_squotes, valid_array_reference_env};
pub(super) use helpers::{scan_compound_subscript, CompoundSubscriptTail};

use super::*;
use crate::executor::markers::{ASSIGN_HOISTED_SQUOTE, DATA_DOLLAR, STORAGE_WORD_PREFIX};

/// GNU `array_expand_once` (arrayfunc.c:50) / `SET_VFLAGS`
/// (builtins/common.h:277-289) provenance for a subscript reaching an
/// array consumer.
///
/// GNU tags the word's subscript with `VA_NOEXPAND` / `ASS_NOEXPAND` (and
/// `VA_ONEWORD` for `W_ARRAYREF`) when the option is set, so the text that
/// arrives at `array_expand_index` / `expand_subscript_string` is already
/// the once-expanded data and must be consumed verbatim. When the option
/// is unset the consumer performs its own `expand_subscript_string` pass —
/// the "second expansion" GNU applies to builtin operands.
#[derive(Clone, Copy, Debug)]
pub(in crate::executor) enum SubscriptSource<'a> {
    /// Text that was never word-expanded — the body of a `${a[...]}`
    /// parameter expansion or raw subscript text inside arithmetic.
    /// It receives its single `expand_subscript_string` expansion here,
    /// matching GNU's assign_array_element_internal / array_value_internal
    /// callers (arrayfunc.c:392-425, 1483, 1560-1601).
    Raw(&'a str),
    /// Text that already went through word expansion once — a builtin argv
    /// operand (`declare`/`unset`/`printf -v`/`read`/`test -v`), a `[[ ]]`
    /// operand, or a stored compound-assignment element subscript. With
    /// `array_expand_once` it is the final data (`VA_NOEXPAND` /
    /// `ASS_NOEXPAND`); without it the consumer performs the second
    /// `expand_subscript_string` pass GNU performs.
    ExpandedOnce(&'a str),
    /// Verbatim in both modes — a subscript word GNU protected with
    /// `Q_ARITH` during word expansion, or an already-decoded opaque key.
    Protected(&'a str),
}

/// How a builtin-operand subscript resolves: mirrors which GNU flag
/// (ASS_NOEXPAND / AV_NOEXPAND, or none) the consumer's caller attached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::executor) enum OperandSubscriptMode {
    /// Option-gated: verbatim with array_expand_once, a deferred
    /// expand_subscript_string pass without it (SET_VFLAGS /
    /// assoc_noexpand paths).
    ExpandedOnce,
    /// Verbatim in both modes (protected expansion products).
    Verbatim,
    /// Re-expanded unconditionally — GNU consumers that call
    /// assign_array_element / array_expand_index without NOEXPAND flags
    /// (e.g. a quoted `declare "a[$x]=v"` operand, which never carried
    /// W_ASSIGNMENT).
    AlwaysExpand,
}

/// Result of resolving and evaluating an indexed-array subscript
/// (arrayfunc.c:1353-1391 `array_expand_index` -> `evalexp`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::executor) enum IndexedSubscript {
    /// Valid index (possibly negative; the caller applies GNU's
    /// max-index-relative adjustment).
    Index(i128),
    /// The resolved text was empty. GNU's behavior is consumer-specific:
    /// `a[]=v` prints `a[]: bad array subscript` (rc 1) while
    /// `unset 'a[]'` is a silent no-op (rc 0), so the caller decides.
    Empty,
    /// Evaluation failed; the "operand expected" diagnostic
    /// (expr.c `evalerror` via `lasttp`) was already printed.
    Error,
}

/// Legacy single-byte data markers shared with the lexer and the
/// embedded-parameter walker (see `executor/parameter_errors.rs`).
const LITERAL_BACKSLASH: char = crate::executor::markers::DATA_BACKSLASH;
const LITERAL_SINGLE_QUOTE: char = crate::executor::markers::DATA_SQUOTE;
const LITERAL_DOUBLE_QUOTE: char = crate::executor::markers::DATA_DQUOTE;
const LITERAL_BACKTICK: char = crate::executor::markers::DATA_BACKTICK;
const LITERAL_DOLLAR: char = crate::executor::markers::DATA_DOLLAR;

impl Executor {
    /// One `expand_subscript_string` pass over the raw subscript text.
    pub(in crate::executor) fn expand_subscript_string(&self, raw: &str) -> String {
        self.expand_subscript_string_inner(raw, false, false)
    }

    /// The assignment-word variant (`arrayfunc.c:392-398
    /// assign_array_element_internal`, the `akey = expand_subscript_string
    /// (sub, 0)` arm). GNU reaches `expand_subscript_string` from entries
    /// whose `$'...'` spans are decoded at DIFFERENT phases: the assignment
    /// word is decoded by the LEXER at parse time (parse.y:5551-5572
    /// read_token_word's `$'` arm — `ansiexpand` at :5566 then
    /// `sh_single_quote` re-quote), so the decoded bytes reach the runtime
    /// pass as single-quoted word data and a decoded backslash survives
    /// (`A[$'a\\b']=v` stores key `a\b`, byte-verified against GNU bash
    /// 5.3.0). The `${A[...]}` reader hands the raw `$'...'` spelling to the
    /// runtime decode WITHOUT that protection, so its decoded backslash is
    /// re-read as escape syntax and drops (`${A[$'a\\b']}` keys on `ab` —
    /// GNU's own write/read asymmetry, probed 2026-10-13). Only the
    /// assignment entries use this variant; readers keep
    /// [`Executor::expand_subscript_string`].
    pub(in crate::executor) fn expand_assignment_subscript_string(&self, raw: &str) -> String {
        self.expand_subscript_string_inner(raw, true, false)
    }

    /// GNU arrayfunc.c:1368 `array_expand_index`'s pass:
    /// `expand_arith_string` (subst.c:3981) — parameter, command and
    /// arithmetic expansion but NO tilde expansion, so `unset 'a[~]'` /
    /// `${a[~]}` reach `evalexp` with the raw `~` and the operand-expected
    /// diagnostic prints `~` verbatim (rubash#3582; the assoc-grade pass
    /// above tilde-expands a leading `~` to $HOME).
    fn expand_subscript_string_arith(&self, raw: &str) -> String {
        self.expand_subscript_string_inner(raw, false, true)
    }

    fn expand_subscript_string_inner(
        &self,
        raw: &str,
        preserve_ansi_backslashes: bool,
        arith_grade: bool,
    ) -> String {
        // whitelist literal fast lane: a subscript of plain bytes needs no
        // expansion work at all. GNU subst.c:11063 expand_subscript_string
        // -> expand_string runs one word expansion with W_NOSPLIT2 |
        // W_NOPROCSUB (no field splitting, no pathname expansion, no
        // process substitution); with no introducer present (`$`, backtick)
        // and no quoting/escape syntax (`'`, `"`, `\`), the mask pass is
        // identity, the walker copies every byte verbatim (its quote,
        // backtick, paren, brace and tilde arms cannot fire — the admitted
        // set holds none of those bytes and never starts with `~`), and
        // the tail marker strips are no-ops (no sentinel byte can reach
        // them: sentinels are C0 controls / PUA / E300s, all outside the
        // admitted ASCII set). So the result is the input bytes unchanged.
        // Whitelist admission (rubash#117): any other byte falls through
        // to the full path unchanged. `=`/`[`/`]`/`@`/whitespace/non-ASCII
        // are deliberately excluded — they cost nothing to re-check and
        // keep this proof to one paragraph.
        if is_plain_literal_subscript(raw) {
            return raw.to_string();
        }
        if let Some(literal) = wholly_double_quoted_literal(raw) {
            return literal.to_string();
        }
        // whitelist fast lane: `prefix$name+suffix` with exactly one plain
        // `$name` read and literal text around it. The walker below would
        // copy the literal bytes verbatim (no field splitting, no pathname
        // expansion, no re-scan of results — subst.c:11063
        // expand_subscript_string -> expand_string) and resolve the one read
        // through dynamic_parameter_value -> shell_variable_value ->
        // session_env_var_exact, so splicing that value in directly is
        // byte-identical while skipping the mask allocation, the walker
        // frame, the tail marker-strip copies and the tilde re-check.
        // Whitelist admission (rubash#117): doubt falls through to the slow
        // path unchanged.
        if let Some(expanded) = self.expand_subscript_plain_name_fast(raw) {
            return expanded;
        }
        // Nothing expands inside a single-quoted span, so a subscript covered
        // entirely by single quotes is literal data: `A['$v']` keys on `$v`
        // and `A['a\b']` keeps the backslash.
        if let Some(literal) = wholly_single_quoted_literal(raw) {
            return literal;
        }
        // GNU subst.c:11063 expand_subscript_string -> expand_string ->
        // expand_word_internal: the `$'...'` arm ANSI-C decodes the span
        // (ansicstr, lib/sh/strtrans.c:130). Raw subscript text that bypassed
        // the lexer still carries `$'...'` source form; decode it to the
        // carrier-marked data form the embedded walker already consumes.
        let raw_owned;
        let raw = if raw.contains("$'") {
            raw_owned = decode_ansi_c_spans(raw, preserve_ansi_backslashes);
            raw_owned.as_str()
        } else {
            raw
        };
        // Quote removal belongs to the LEXER token -- `\X` loses its backslash
        // there -- while the parameter/command/arithmetic walker below only
        // reads data. Resolve the escapes first so the walker never mistakes a
        // quoted `$`, `` ` `` or quote for an expansion (GNU subst.c
        // `expand_word_internal` sees the same already-dequoted characters).
        //
        // rubash#3023: a `$"..."` span in raw subscript text is a
        // double-quoted span with quote-syntax markup (the lexer cooks it
        // that way, but raw subscript text bypasses the lexer). Drop the
        // dollar before the walker sees it — otherwise the `$` glues onto
        // the content (`${a[$"1+2"]}` resolved to `$"1+2` and failed
        // "operand expected"; assoc keys stored the literal `$"..."`).
        // Runs after the `$'` decode above: a `$"` inside a decoded `$'...'`
        // span is single-quoted data, and the helper's sq tracking leaves
        // it alone.
        let raw_owned_locale;
        let raw = if raw.contains("$\"") {
            raw_owned_locale = super::arithmetic::decode_locale_quote_spans(raw);
            raw_owned_locale.as_str()
        } else {
            raw
        };
        let masked = mask_subscript_escapes(raw);
        let expanded = self.expand_embedded_parameters(&masked);
        // Expansion-produced whitespace rides the \x1c/E309 data tags so the
        // field/compound splitter leaves it alone; a resolved subscript is
        // cooked text only (GNU expand_subscript_string -> expand_string
        // yields plain bytes), so the tags come off here — otherwise a key
        // like `20 40 80` stores marker-laden bytes that never match the
        // canonical form reads and the kvlist path produce. The decoded
        // `$'...'` blank guard (E401) comes off with them: a resolved key is
        // plain bytes in GNU (the CTLESC-quoted blank is word DATA whose
        // protection the finished word drops), so `A[$'x\ty']` must store and
        // look up the same clean key the `$k` / `"x<TAB>y"` spellings
        // produce. E400-aware: user data U+E401 rides the E400 pair and
        // survives (rubash#735; issue #734 item 2 — the marker leaked into
        // `declare -p` through the stored key).
        //
        // rubash#618 fast lane: each pass is a marker strip whose only effect
        // on a marker-free value is a fresh allocation (str::replace always
        // copies; restore_bare_sentinels and strip_ansi_c_ifs_guard are
        // identity when their sentinel is absent). A plain `k$i` key carries
        // no marker, so test the three sentinels first and keep the expanded
        // value in place — GNU's dequote walks a marker-free C string without
        // copying (subst.c dequote_string). The passes never introduce one
        // another's sentinel, so the guarded chain is byte-identical.
        let expanded = if expanded.contains(crate::executor::markers::IFS_GLUE)
            || expanded.contains(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG)
            || expanded.contains(crate::executor::markers::ANSI_C_IFS_GUARD)
        {
            crate::executor::markers::strip_ansi_c_ifs_guard(
                &crate::executor::markers::restore_bare_sentinels(
                    &expanded.replace(crate::executor::markers::IFS_GLUE, ""),
                    // E309 is registry-zone — a typed `$'\uE309'` arrives
                    // E400-escaped and is user data; strip only the BARE tag
                    // (rubash#840).
                    &[(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, "")],
                ),
            )
        } else {
            expanded
        };
        // A leading unquoted `~` tilde-expands; `x~` and `a:~` stay literal
        // and `"~"` never reaches here (its first character is the quote).
        // Skipped on the arith-grade pass: GNU's expand_arith_string
        // (subst.c:3981) has no tilde arm (rubash#3582).
        if raw.starts_with('~') && !arith_grade {
            return tilde_expand::expand_word_prefix(&expanded, &self.shell_state.env_vars)
                .unwrap_or(expanded);
        }
        expanded
    }

    /// Splice a lone plain `$name` read into literal subscript text.
    ///
    /// Byte-identity with the slow path rests on the admission shape enforced
    /// by [`split_subscript_plain_name`]: the mask pass copies the text
    /// unchanged (no backslash, so no escape arm fires), the walker copies
    /// every non-`$` byte verbatim (its quote/backtick/paren/brace arms
    /// cannot fire on the admitted bytes, and subscript expansion performs
    /// no field splitting or pathname expansion — subst.c:11063), the one
    /// `$name` resolves through the same dynamic -> shell -> process-env
    /// chain, and the tail marker strips are no-ops (no sentinel byte can
    /// reach them: the raw text is marker-free and a marker-bearing value
    /// is rejected). The tilde check reads the raw text, which the shape
    /// guarantees does not start with `~`. `preserve_ansi_backslashes` is
    /// irrelevant: the `$'` decode it gates needs a quote the shape
    /// forbids. GNU owner: subst.c:11063 expand_subscript_string.
    fn expand_subscript_plain_name_fast(&self, raw: &str) -> Option<String> {
        let (prefix, name, suffix, double_quoted) =
            if let Some((p, n, s)) = split_subscript_plain_name(raw) {
                (p, n, s, false)
            } else {
                let (p, n, s) = split_double_quoted_subscript_plain_name(raw)?;
                (p, n, s, true)
            };
        // Mirror fast_plain_copy conservatism (assignment_expansion.rs): a
        // nounset shell reports unbound names with diagnostics the splice
        // cannot reproduce, so it keeps the slow path entirely.
        if self.shell_state.env_vars.shell_option_enabled("nounset") {
            return None;
        }
        if crate::executor::embedded_parameters::expand_depth_limit_reached() {
            if double_quoted {
                return None;
            }
            // The walker returns the masked word unchanged past its depth
            // limit, and masking is identity on the admitted shape.
            return Some(raw.to_string());
        }
        if self.dynamic_parameter_value(name).is_some() {
            // Dynamics (RANDOM/SECONDS/LINENO/...) re-evaluate per expansion
            // with side effects the splice must not duplicate or skip.
            return None;
        }
        let attrs = self.shell_state.env_vars.attr_of(name);
        let value: std::borrow::Cow<'_, str> = if !attrs.nameref
            && !attrs.array
            && !attrs.assoc
            && !attrs.declared_unset
            && !matches!(name, "BASH_ARGC" | "BASH_ARGV" | "BASH_LINENO" | "DIRSTACK")
        {
            if let Some(v) = self.shell_state.env_vars.get(name) {
                std::borrow::Cow::Borrowed(v)
            } else if let Some(v) = self.session_env_var_exact(name) {
                std::borrow::Cow::Owned(v)
            } else {
                std::borrow::Cow::Borrowed("")
            }
        } else {
            std::borrow::Cow::Owned(
                self.shell_variable_value(name)
                    .or_else(|| self.session_env_var_exact(name))
                    .unwrap_or_default(),
            )
        };
        // A value carrying sentinel bytes would be transformed by the
        // walker's tail restores (DATA_BACKSLASH, PARAM_NAME_END_MARKER)
        // and the subscript marker-strip chain (IFS_GLUE, E309, E401):
        // keep the slow path, which owns those decodings.
        if crate::executor::markers::contains_word_marker_bytes(&value) {
            return None;
        }
        if prefix.is_empty() && suffix.is_empty() {
            return Some(value.into_owned());
        }
        let mut out = String::with_capacity(prefix.len() + value.len() + suffix.len());
        out.push_str(prefix);
        out.push_str(&value);
        out.push_str(suffix);
        Some(out)
    }

    /// Retroactive `array_expand_once` application (arrayfunc.c:50,
    /// builtins/common.h:277-289 `SET_VFLAGS`): resolve the subscript text
    /// to the form that reaches `array_expand_index` (indexed arrays) or
    /// the associative key store. The result is OPAQUE once-expanded data
    /// — callers must never run it through `expand_subscript_string` /
    /// `expand_embedded_parameters` again, which is what kept executing
    /// `$(...)` text a second time (audit C11).
    pub(in crate::executor) fn resolve_array_subscript(
        &self,
        source: SubscriptSource<'_>,
    ) -> String {
        self.resolve_array_subscript_with(source, false)
    }

    /// The indexed-array entry (`array_expand_index`, arrayfunc.c:1353):
    /// the subscript resolves through `expand_arith_string`, not the
    /// assoc-grade `expand_subscript_string` — no tilde expansion
    /// (rubash#3582).
    pub(in crate::executor) fn resolve_indexed_subscript(
        &self,
        source: SubscriptSource<'_>,
    ) -> String {
        self.resolve_array_subscript_with(source, true)
    }

    fn resolve_array_subscript_with(
        &self,
        source: SubscriptSource<'_>,
        arith_grade: bool,
    ) -> String {
        // The cross-pass memo must not serve an assoc-grade resolve to an
        // arith-grade caller (or back): a leading `~` resolves differently
        // between the two grades.
        let grade_tag = if arith_grade {
            crate::executor::markers::SUBSCRIPT_ARITH_GRADE_TAG
        } else {
            ""
        };
        let expand = |this: &Self, text: &str| {
            if arith_grade {
                this.expand_subscript_string_arith(text)
            } else {
                this.expand_subscript_string(text)
            }
        };
        match source {
            SubscriptSource::Protected(text) => text.to_string(),
            SubscriptSource::Raw(raw) => {
                // Pure literal and single-plain-`$name` subscripts have no
                // expansion side effects and are independent of arith_grade
                // (never start with unquoted `~`), so bypass the cross-pass
                // key allocation and memo table entirely.
                if is_plain_literal_subscript(raw) {
                    return raw.to_string();
                }
                if let Some(literal) = wholly_double_quoted_literal(raw) {
                    return literal.to_string();
                }
                if let Some(expanded) = self.expand_subscript_plain_name_fast(raw) {
                    return expanded;
                }
                // expand_subscript_string runs expansion side effects
                // (`$((i++))`, `$(...)`): dedup repeated resolves of the
                // same `${}` fragment across the validate/pre-scan/real
                // passes (SUB_RES_XPASS docs).
                let key_owned;
                let key_text = if arith_grade {
                    key_owned = format!("{grade_tag}{raw}");
                    key_owned.as_str()
                } else {
                    raw
                };
                let Some(key) = crate::executor::expand_braced_indices::sub_site_key(key_text)
                else {
                    return expand(self, raw);
                };
                if let Some(hit) = crate::executor::expand_braced_indices::sub_res_lookup(&key) {
                    return hit;
                }
                let resolved = expand(self, raw);
                crate::executor::expand_braced_indices::sub_res_store(key, resolved.clone());
                resolved
            }
            SubscriptSource::ExpandedOnce(text) => {
                if is_plain_literal_subscript(text) {
                    return text.to_string();
                }
                if crate::builtins::shopt::option_enabled(
                    &self.shell_state.env_vars,
                    "array_expand_once",
                ) {
                    // VA_NOEXPAND / ASS_NOEXPAND: the first expansion was the
                    // word expansion; the consumer uses the text verbatim.
                    text.to_string()
                } else {
                    if let Some(literal) = wholly_double_quoted_literal(text) {
                        return literal.to_string();
                    }
                    if let Some(expanded) = self.expand_subscript_plain_name_fast(text) {
                        return expanded;
                    }
                    // expand_subscript_string re-parses the subscript text:
                    // operand-resident quotes are SYNTAX (`unset
                    // 'assoc["@"]'` unsets key `@`), while quote characters
                    // produced by expansions inside the pass stay data
                    // (subst.c:11063 -> expand_word_internal: produced text
                    // is not re-lexed). Marking the whole operand's quotes
                    // as data here is wrong — it breaks the deferred-quote
                    // semantics the builtin paths rely on.
                    let key_owned;
                    let key_text = if arith_grade {
                        key_owned = format!("{grade_tag}{text}");
                        key_owned.as_str()
                    } else {
                        text
                    };
                    let Some(key) = crate::executor::expand_braced_indices::sub_site_key(key_text)
                    else {
                        return expand(self, text);
                    };
                    if let Some(hit) = crate::executor::expand_braced_indices::sub_res_lookup(&key)
                    {
                        return hit;
                    }
                    let resolved = expand(self, text);
                    crate::executor::expand_braced_indices::sub_res_store(key, resolved.clone());
                    resolved
                }
            }
        }
    }

    /// GNU arrayfunc.c:1353-1391 `array_expand_index` -> `evalexp`: resolve
    /// the indexed-array subscript once (option-aware), then evaluate the
    /// resolved text under `evalexp`'s no-expansion rules — a surviving
    /// `$(...)` or `$name` fails "operand expected" (expr.c:1120) instead
    /// of executing. Arithmetic side effects (`a[i++]=v`) still apply.
    /// The "operand expected" diagnostic is printed here; `Empty` is left
    /// for the caller because GNU's empty-subscript behavior differs per
    /// consumer (`a[]=v` errors, `unset 'a[]'` is silent).
    pub(in crate::executor) fn eval_indexed_subscript(
        &mut self,
        source: SubscriptSource<'_>,
    ) -> IndexedSubscript {
        let expand = matches!(source, SubscriptSource::Protected(_));
        // GNU arrayfunc.c:1368: indexed subscripts resolve through
        // expand_arith_string (no tilde), not expand_subscript_string
        // (rubash#3582).
        let resolved = self.resolve_indexed_subscript(source);
        if resolved.is_empty() {
            return IndexedSubscript::Empty;
        }
        // The same `${}` fragment is re-checked by layered passes; GNU's
        // single array_expand_index evaluates the resolved text once.
        let memo_key = crate::executor::expand_braced_indices::sub_site_key(&resolved);
        if let Some(hit) = memo_key
            .as_ref()
            .and_then(crate::executor::expand_braced_indices::sub_idx_lookup)
        {
            return hit;
        }
        if let Some(index) =
            plain_binary_add_sub_subscript_index(&resolved, &self.shell_state.env_vars)
        {
            let result = IndexedSubscript::Index(index);
            if let Some(key) = memo_key {
                crate::executor::expand_braced_indices::sub_idx_store(key, result);
            }
            return result;
        }
        let result = match self.eval_indexed_subscript_expression(&resolved, expand) {
            Some(index) => IndexedSubscript::Index(index),
            None => {
                // Silent on a nounset trap (message already printed once);
                // the abort itself is raised by each status-sensitive caller
                // via raise_nounset_subscript_abort, because only the caller
                // knows whether its own status/message must yield (rubash#639).
                self.report_indexed_subscript_error_unless_nounset(&resolved);
                IndexedSubscript::Error
            }
        };
        if let Some(key) = memo_key {
            crate::executor::expand_braced_indices::sub_idx_store(key, result);
        }
        result
    }

    /// `&self` variant of [`Executor::eval_indexed_subscript`] for the
    /// `&self` parameter-expansion walkers (`${a[sub]}`, `${#a[sub]}` —
    /// subst.c `array_variable_part` -> `array_expand_index` -> `evalexp`).
    /// Arithmetic side effects (`a[i++]`) are evaluated in a cloned env and
    /// queued through `PENDING_SUBSCRIPT_WRITES` for the mutable caller to
    /// apply; an evaluation failure prints the operand-expected diagnostic
    /// and raises the evalerror abort exactly like the mutable variant.
    pub(in crate::executor) fn eval_indexed_subscript_deferred(
        &self,
        source: SubscriptSource<'_>,
    ) -> IndexedSubscript {
        let resolved = self.resolve_indexed_subscript(source);
        if resolved.is_empty() {
            // GNU arrayfunc.c:1356 array_expand_index -> expr.c:417
            // evalexp -> subexpr: empty expanded text evaluates to 0
            // (valid), so `${a[$j]}` with an empty $j reads element 0
            // (rubash#1004). A literally empty `${a[]}`/`${#a[]}` never
            // reaches eval (parse-level "bad substitution", probed on
            // both shells), so guard the literal shape and map only an
            // expansion that VANISHED. Assoc bases never reach this
            // indexed evaluator with an empty key (their arm errors
            // first); unset/write keep the mutable evaluator unchanged.
            if let SubscriptSource::Raw(raw) = source {
                if raw.is_empty() {
                    return IndexedSubscript::Empty;
                }
            }
            return IndexedSubscript::Index(0);
        }
        // Same single-evaluation dedup as eval_indexed_subscript: the
        // layered `${}` passes re-resolve the identical site+text.
        let memo_key = crate::executor::expand_braced_indices::sub_site_key(&resolved);
        if let Some(hit) = memo_key
            .as_ref()
            .and_then(crate::executor::expand_braced_indices::sub_idx_lookup)
        {
            return hit;
        }
        // rubash#375: pure-decimal literal admission, the same class the
        // mutable variant admits inside eval_indexed_subscript_expression
        // (GNU arrayfunc.c:1368 array_expand_index -> evalexp: digits are
        // their own value). This deferred `&self` variant exists to capture
        // arithmetic WRITES from side-effecting subscripts (`a[i++]`,
        // subst.c array_variable_part) by cloning the whole variable table
        // and diffing it after the evaluation; a digits-only literal can
        // produce no writes (no assignment operator, no operand names),
        // consults no dynamic variable (no names), draws no RNG, and
        // cannot fail to parse — skipping the clone+diff+eval pipeline is
        // byte-identical to running it. Measured ~24us per read under a
        // DEBUG trap (bats' bats_capture_stack_trace reads
        // ${BASH_LINENO[i]}-style subscripts per stack frame per firing).
        if let Some(index) = crate::executor::arithmetic::literal_decimal_subscript(&resolved) {
            let result = IndexedSubscript::Index(index);
            if let Some(key) = memo_key {
                crate::executor::expand_braced_indices::sub_idx_store(key, result);
            }
            return result;
        }
        // Pure-variable fast path, the `&self` twin of the mutable lane in
        // `eval_indexed_subscript_expression`: one scalar load instead of the
        // whole-table clone, the full parse and the whole-map write diff.
        // Queued subscript writes shadow the base table (same-word
        // left-to-right side effects), so a non-empty queue stays slow.
        // The hit is memoized like the slow path's result so the layered
        // passes evaluate the subscript once per word.
        if crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
            .with(|pending| pending.borrow().is_empty())
        {
            if let Some(index) = crate::executor::arithmetic::plain_variable_subscript_index(
                &resolved,
                &self.shell_state.env_vars,
            )
            .or_else(|| plain_binary_add_sub_subscript_index(&resolved, &self.shell_state.env_vars))
            {
                let result = IndexedSubscript::Index(index);
                if let Some(key) = memo_key {
                    crate::executor::expand_braced_indices::sub_idx_store(key, result);
                }
                return result;
            }
        }
        let overlaid =
            crate::executor::expand_braced_indices::env_vars_with_pending_subscript_writes(
                &self.shell_state.env_vars,
            );
        // GNU arrayfunc.c:1370 array_expand_index -> evalexp -> expr.c:1183
        // expr_streval: operand names resolve through find_variable, which
        // sees dynamic variables — `${a[RANDOM%3]}` draws from the same RNG
        // state as `$((RANDOM%3))` (rubash#299).
        let dynamic_values = self.arith_dynamic_context();
        // GNU arrayfunc.c:1373-1377 array_expand_index clears
        // this_command_name around evalexp — the subscript's own
        // diagnostics carry no command label even inside an
        // enclosing `(( ))` (rubash#3295).
        let (result, writes) = {
            let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
            eval_conditional_arith_value_with_writes(
                &resolved,
                &overlaid,
                Some(&self.shell_state.random_state),
                Some(&dynamic_values),
                if matches!(&overlaid, std::borrow::Cow::Borrowed(_)) {
                    Some(&self.shell_state.variables)
                } else {
                    None
                },
            )
        };
        if !writes.is_empty() {
            crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
                .with(|pending| pending.borrow_mut().extend(writes));
        }
        let result = match result {
            Some(index) => IndexedSubscript::Index(index),
            None => {
                self.report_indexed_subscript_error_unless_nounset(&resolved);
                // This variant runs while expanding a PENDING command's
                // words (subst.c expand_word_internal -> param_expand), so
                // GNU's evalerror DISCARD abandons the command itself:
                // `echo "x=${a[$c]}"` never runs echo. The fatal expansion
                // flags give command_execute.rs its ExpansionFailure skip;
                // evalerror_pending then bounds the discard to the failing
                // command's source line. The &mut variant deliberately does
                // NOT set them — its callers run inside an already-running
                // command (assignments, builtins) where the flag would leak
                // into and wrongly skip the NEXT command.
                self.shell_state.arithmetic_expansion_error.set(true);
                self.shell_state.arithmetic_fatal_error.set(true);
                IndexedSubscript::Error
            }
        };
        if let Some(key) = memo_key {
            crate::executor::expand_braced_indices::sub_idx_store(key, result);
        }
        result
    }

    /// GNU `test -v name[sub]` / `[ -v name[sub] ]` (test.c:650-668):
    /// `aflags = array_expand_once ? AV_NOEXPAND : 0` is passed to
    /// `valid_array_reference`, which consumes VA_* bits — and AV_NOEXPAND
    /// (0x020) sets none of them (arrayfunc.h:62 vs :69-70), so the operand
    /// is ALWAYS validated flag-0, the quote-aware matched-pair scan:
    /// `a[80's]` is an unterminated quote and `a[]]` an empty subscript in
    /// every option state. The ELEMENT lookup does consume AV flags
    /// (get_array_value -> array_variable_name, arrayfunc.c:1414-1420):
    /// array_expand_once takes the subscript verbatim, otherwise the
    /// deferred `expand_subscript_string` pass runs once.
    /// The returned operand carries the FINAL form for the env-only builtin
    /// lookup: `name[<index>]` for indexed subscripts and `name[\x1e<hex>]`
    /// for associative keys (the carrier encoding keeps `]`/`=`/quoting
    /// inside a key from corrupting the re-parse). `Err(())` means
    /// evaluation already failed — the operand-expected diagnostic was
    /// printed and the evalerror abort raised, so the caller only supplies
    /// status 1.
    pub(in crate::executor) fn rewrite_operand_array_subscript(
        &mut self,
        operand: &str,
    ) -> Result<String, ()> {
        let expand_once =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "array_expand_once");
        // GNU test.c:664-675: `-v` sets AV_ATSTARKEYS iff the derived
        // compat level is above 51.
        let atstarkeys =
            crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 51;
        self.rewrite_operand_subscript_typed(
            operand,
            if expand_once {
                OperandSubscriptMode::Verbatim
            } else {
                OperandSubscriptMode::ExpandedOnce
            },
            None,
            false,
            false,
            atstarkeys,
        )
    }

    /// `rewrite_operand_array_subscript` with the VA_ONEWORD half of
    /// `SET_VFLAGS` (builtins/common.h:279): `printf -v`/`wait -p` set it
    /// when `array_expand_once` is on and the operand word carried
    /// W_ARRAYREF; test -v and the declare family never do.
    pub(in crate::executor) fn rewrite_operand_array_subscript_flags(
        &mut self,
        operand: &str,
        oneword: bool,
    ) -> Result<String, ()> {
        self.rewrite_operand_subscript_typed(
            operand,
            OperandSubscriptMode::ExpandedOnce,
            None,
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "array_expand_once"),
            oneword,
            // Bind paths (printf -v/wait -p) always encode assoc `@`/`*`
            // literally — the AV_ATSTARKEYS/compat split is `-v`-only.
            true,
        )
    }

    /// `[[ -v name[sub] ]]` (execute_cmd.c:4008-4031): the operand expands
    /// under `cond_expand_word(op, 3)` (Q_ARITH, subst.c:4077) and GNU
    /// then calls `set_expand_once(0, 0)`, so test.c's -v machinery always
    /// validates and tokenizes the expanded operand flag-0 — the quote-aware
    /// matched-pair scan in EVERY option state — and resolves the subscript
    /// with one more `expand_array_subscript` pass.
    ///
    /// `arrayref` is the TEST_ARRAYEXP bit: `valid_array_reference(raw,
    /// VA_NOEXPAND)` passed on the RAW operand (execute_cmd.c:4015). GNU
    /// then keeps every `]`/`'`/`"` PRODUCED by expansion inside the
    /// subscript backslash-protected (`set -x` prints `[[ -v F[\]] ]]` for
    /// k=`]`), so flag-0 reads them as escaped data and the subscript
    /// extends to the LAST `]` — modeled below as the last-`]` boundary on
    /// the cooked text with cooked quotes hoisted to data carriers before
    /// the expand pass. A raw word that fails flag-1 (`F[]]`) has no
    /// protected `]` and fails flag-0 outright.
    ///
    /// The faithful boundary derivation needs the RAW token: under Q_ARITH
    /// an unquoted `[` runs `expand_array_subscript` (subst.c:11500-11506
    /// `case '['`), whose `skipsubscript(.., 0)` takes the flag-0 span of
    /// the RAW subscript, expands it once (`expand_subscript_string`) and
    /// `sh_backslash_quote`s the result (abstab: `[ ] $ ` ~ \ ' "`) —
    /// `dequote_string` strips only CTLESC pairs, so the escapes survive
    /// into arg1 and the flag-0 re-scan sees the structural `]` as the
    /// LAST unescaped one. test.c's `case 'v'` ignores its flags argument
    /// entirely (TEST_ARRAYEXP is dead in 5.3), so the raw token alone
    /// fixes the boundary: when the raw word IS `name[sub]` with the
    /// flag-0 `]` ending the token, the cooked operand is
    /// `name[<once-expanded sub>]` — the content between the first `[` and
    /// the final byte, taken VERBATIM (Protected: GNU's second
    /// `expand_subscript_string` pass only unescapes). An expansion that
    /// empties the subscript makes arg1 `name[]`, which flag-0 rejects
    /// (`len == 1`, arrayfunc.c:1322), so the whole word falls back to a
    /// scalar lookup.
    pub(in crate::executor) fn rewrite_conditional_v_operand(
        &mut self,
        operand: &str,
        arrayref: bool,
        raw: Option<&str>,
    ) -> Result<String, ()> {
        if let Some(raw_token) = raw {
            if let Some((rname, _raw_sub)) = parse_array_subscript(raw_token) {
                if is_shell_name(rname)
                    && operand.starts_with(rname)
                    && operand[rname.len()..].starts_with('[')
                    && operand.ends_with(']')
                {
                    let content = &operand[rname.len() + 1..operand.len() - 1];
                    let assoc = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, rname);
                    // GNU test.c:664-675 (`-v` adds AV_ATSTARKEYS iff the
                    // level is above 51) + arrayfunc.c:1511-1515: without
                    // AV_ATSTARKEYS (compat) assoc `@`/`*` takes the
                    // whole-array branch, so it passes through for the
                    // `[@]` fast path in builtins/test/variable.rs;
                    // otherwise it encodes as a literal key below.
                    let whole_array = matches!(content, "@" | "*")
                        && (!assoc
                            || crate::builtins::shopt::compatibility_level(
                                &self.shell_state.env_vars,
                            ) <= 51);
                    if content.is_empty() || whole_array {
                        return Ok(operand.to_string());
                    }
                    if assoc {
                        let key = self.resolve_array_subscript(SubscriptSource::Protected(content));
                        return Ok(format!(
                            "{rname}[{}]",
                            crate::executor::arithmetic::encode_arithmetic_assoc_key(&key)
                        ));
                    }
                    return match self.eval_indexed_subscript(SubscriptSource::Protected(content)) {
                        IndexedSubscript::Index(index) => Ok(format!("{rname}[{index}]")),
                        IndexedSubscript::Empty => Ok(operand.to_string()),
                        IndexedSubscript::Error => Err(()),
                    };
                }
            }
        }
        let Some((name, subscript)) = parse_expanded_array_subscript(operand) else {
            return Ok(operand.to_string());
        };
        if !is_shell_name(name) {
            return Ok(operand.to_string());
        }
        let assoc = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name);
        // GNU test.c:664-675 (`-v` adds AV_ATSTARKEYS iff the level is
        // above 51) + arrayfunc.c:1511-1515: the whole-array branch runs
        // for indexed `@`/`*` in every mode, and for assoc `@`/`*` only
        // WITHOUT AV_ATSTARKEYS (compat) — those pass through for the
        // `[@]` fast path in builtins/test/variable.rs, while default-mode
        // assoc `@`/`*` falls through to the literal-key encoding below.
        let whole_array = matches!(subscript, "@" | "*")
            && (!assoc
                || crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) <= 51);
        if whole_array {
            return Ok(operand.to_string());
        }
        // TEST_ARRAYEXP implies the raw token ended with `]` (flag-1 needs
        // it as terminator), so the cooked text ends with `]` too and a
        // non-empty subscript is the whole validity question. Without it,
        // flag-0 decides on the cooked text directly.
        // GNU's cond_expand_word \-protects every `'`/`"`/`]` the expansion
        // PRODUCED (set -x shows `[[ -v H[80\'s] ]]`), so the flag-0 scan
        // reads cooked quote bytes as data. The cooked text here carries no
        // such protection, so hoist cooked `'`/`"` to the \x17/\x18 data
        // carriers before running the flag-0 validity scan — an expansion-
        // produced `'` is data, never an opening quote.
        let hoisted_operand = operand
            .replace('\'', crate::executor::markers::DATA_SQUOTE_STR)
            .replace('"', crate::executor::markers::DATA_DQUOTE_STR);
        let valid = if arrayref && assoc {
            !subscript.is_empty()
        } else {
            valid_array_reference_env(&hoisted_operand, false, false, &self.shell_state.env_vars)
        };
        if !valid {
            return Ok(operand.to_string());
        }
        // TEST_ARRAYEXP: the raw token already was a valid array reference,
        // so get_array_value's aflags carry AV_NOEXPAND and the cooked
        // subscript is the key VERBATIM — array_expand_index skips
        // expand_subscript_string entirely (aa[$key] with key='$(date >&2)'
        // must NOT execute the command substitution). Non-TEST_ARRAYEXP
        // operands take the flag-0 tokenize + one deferred
        // expand_subscript_string pass on the quote-hoisted subscript —
        // produced `'`/`"` stay data while `$x`/`$(...)` still expand.
        let hoisted;
        let source = if arrayref {
            SubscriptSource::Protected(subscript)
        } else {
            hoisted = subscript
                .replace('\'', crate::executor::markers::DATA_SQUOTE_STR)
                .replace('"', crate::executor::markers::DATA_DQUOTE_STR);
            SubscriptSource::Raw(&hoisted)
        };
        if assoc {
            let key = self.resolve_array_subscript(source);
            if key.is_empty() && !arrayref {
                // GNU expand_subscript_string -> array_expand_index: a
                // flag-0-valid reference whose subscript expands to nothing
                // ('aa[$undef]', 'aa[$(true)]') reports
                // `aa: bad array subscript` (sh_badsubscript) instead of
                // silently testing a literal name.
                eprintln!("{}{name}: bad array subscript", self.error_prefix());
            }
            return Ok(format!(
                "{name}[{}]",
                crate::executor::arithmetic::encode_arithmetic_assoc_key(&key)
            ));
        }
        match self.eval_indexed_subscript(source) {
            IndexedSubscript::Index(index) => Ok(format!("{name}[{index}]")),
            IndexedSubscript::Empty => {
                if !arrayref {
                    eprintln!("{}{name}: bad array subscript", self.error_prefix());
                }
                Ok(operand.to_string())
            }
            IndexedSubscript::Error => Err(()),
        }
    }

    /// `assoc` overrides the variable-type probe: GNU decide indexed-vs-
    /// associative from the variable the builtin will actually bind, which
    /// for a function-scope `declare name[sub]=v` is the fresh LOCAL
    /// indexed array `making_array_special` creates (declare.def:641-642,
    /// 959-962) — a global assoc of the same name is shadowed and must not
    /// route the operand down the assoc path.
    /// `noexpand`/`oneword` are the VA_NOEXPAND/VA_ONEWORD flag set the
    /// caller derived (SET_VFLAGS builtins/common.h:279 for
    /// read/printf -v/wait -p, `array_expand_once ? AV_NOEXPAND : 0` for
    /// test -v, forced 0 for `[[ -v ]]` which calls set_expand_once(0,0)
    /// at execute_cmd.c:4027). With VA_NOEXPAND|VA_ONEWORD an assoc
    /// operand's subscript closes at the LAST `]` (`printf -v A[$k]` with
    /// k=`]` stores key `]`).
    /// `atstarkeys` is GNU test.c's AV_ATSTARKEYS (`-v`: set iff
    /// `shell_compatibility_level > 51`): with it, assoc `@`/`*` encode as
    /// literal keys; without it (compat) they pass through for the
    /// whole-array branch. Bind-path callers always pass true.
    pub(in crate::executor) fn rewrite_operand_subscript_typed(
        &mut self,
        operand: &str,
        mode: OperandSubscriptMode,
        assoc: Option<bool>,
        noexpand: bool,
        oneword: bool,
        atstarkeys: bool,
    ) -> Result<String, ()> {
        // W_ARRAYREF arrives in-band as an ARRAYREF_FLAG prefix on the
        // operand text (execute_cmd.c:4366 fix_arrayref_words); callers
        // already derived the VA_ONEWORD half via word_is_arrayref, so strip
        // the carrier byte before name/subscript parsing.
        let operand = crate::builtins::arrayref::take_arrayref_flag(operand).1;
        // tokenize_array_reference (arrayfunc.c:1286-1324) picks the scan
        // from the VA bits: VA_ONEWORD takes `strlen(t) - 1` — the LAST
        // byte `]` closes and no quote/escape scan runs (`printf -v
        // A[$rkey]` with rkey=`]` arrives as `A[]]`, whose flag-0 scan
        // closes at the FIRST `]` and leaves an empty subscript); an assoc
        // base under VA_NOEXPAND uses skipsubscript flag-1 (the first `]`
        // closes; quotes and backslashes are data — `declare
        // B["foo[bar"]=v` under assoc_expand_once); every other case runs
        // the flag-0 quote-aware scan.
        let operand_open = operand.find('[');
        let va_parsed: Option<(&str, &str)> = if oneword {
            operand_open.and_then(|open| {
                operand.get(open + 1..).and_then(|sub| {
                    (sub.len() >= 2 && sub.ends_with(']'))
                        .then(|| (&operand[..open], &sub[..sub.len() - 1]))
                })
            })
        } else if noexpand
            && operand_open.is_some_and(|open| {
                is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &operand[..open])
            })
        {
            operand_open.and_then(|open| {
                operand.get(open + 1..).and_then(|sub| {
                    sub.find(']')
                        .filter(|close| *close >= 1 && *close == sub.len() - 1)
                        .map(|close| (&operand[..open], &sub[..close]))
                })
            })
        } else {
            None
        };
        let Some((name, subscript)) = va_parsed.or_else(|| parse_expanded_array_subscript(operand))
        else {
            return Ok(operand.to_string());
        };
        let is_assoc =
            assoc.unwrap_or_else(|| is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name));
        // GNU test.c:664-675 (`-v`: `aflags |= AV_ATSTARKEYS` iff
        // `shell_compatibility_level > 51`) + arrayfunc.c:1511-1515
        // array_value_internal: the whole-array branch runs when
        // `(isassoc == 0 || !(flags & AV_ATSTARKEYS)) && ALL_ELEMENT_SUB`.
        // Indexed `@`/`*` always passes through (element resolution is
        // bypassed in every mode); assoc `@`/`*` passes through only
        // WITHOUT AV_ATSTARKEYS (compat: the `[@]` fast path in
        // builtins/test/variable.rs reports any-element), and encodes as
        // a literal key below otherwise. Bind-path callers (printf/read/
        // declare element stores) always encode literally.
        if !is_shell_name(name) || (matches!(subscript, "@" | "*") && (!is_assoc || !atstarkeys)) {
            return Ok(operand.to_string());
        }
        if mode != OperandSubscriptMode::AlwaysExpand {
            // GNU printf.def:305 / read.def:405 order: the builtin validates
            // the operand with valid_array_reference(name, arrayflags)
            // BEFORE binding. The naive parse above accepts `a[80's]`, but
            // the flag-0 matched-pair scan (subst.c:2186 skipsubscript)
            // treats the `'` as an unterminated quote — invalid. Pass the
            // operand through so the consumer emits `not a valid
            // identifier` (sh_invalidid) instead of binding `80s`. The
            // AlwaysExpand mode models GNU paths that never run this
            // operand check (declare-family assignment words).
            if !valid_array_reference_env(operand, noexpand, oneword, &self.shell_state.env_vars) {
                return Ok(operand.to_string());
            }
        }
        let source = match mode {
            OperandSubscriptMode::ExpandedOnce => SubscriptSource::ExpandedOnce(subscript),
            OperandSubscriptMode::Verbatim => SubscriptSource::Protected(subscript),
            // The subscript text is re-expanded unconditionally, matching
            // GNU's array_expand_index without AV_NOEXPAND /
            // assign_array_element_internal without ASS_NOEXPAND.
            OperandSubscriptMode::AlwaysExpand => SubscriptSource::Raw(subscript),
        };
        if is_assoc {
            let key = self.resolve_array_subscript(source);
            return Ok(format!(
                "{name}[{}]",
                crate::executor::arithmetic::encode_arithmetic_assoc_key(&key)
            ));
        }
        match self.eval_indexed_subscript(source) {
            IndexedSubscript::Index(index) => Ok(format!("{name}[{index}]")),
            // GNU leaves an empty subscript to the consumer (`test -v 'a[]'`
            // is a quiet false), so the operand passes through unchanged.
            IndexedSubscript::Empty => Ok(operand.to_string()),
            IndexedSubscript::Error => Err(()),
        }
    }

    /// GNU `invalid_subscript` diagnostic (arrayfunc.c `err_badarraysub`):
    /// `<lhs>: bad array subscript`, emitted by the assignment paths for an
    /// empty resolved subscript.
    pub(in crate::executor) fn report_bad_array_subscript(&self, lhs: &str) {
        eprintln!("{}{}: bad array subscript", self.error_prefix(), lhs);
        use std::io::Write;
        let _ = std::io::stderr().flush();
    }
}
