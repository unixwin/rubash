use super::arrays::{array_read_rhs, ArrayRead};
use super::*;
use crate::executor::embedded_mutations::collect_command_substitution_source;
use crate::executor::markers::{
    ASSIGN_DATA_DQUOTE, ASSIGN_HOISTED_SQUOTE, DATA_DOLLAR, STORAGE_WORD_PREFIX,
};
use crate::lexer::dolbrace::{BraceContext, DolbraceState};

mod braced_typed;
mod compound;
mod compound_diag;
mod compound_tilde;
mod mixed_and_fast;
pub(in crate::executor) use compound_diag::dbg_aav_enabled;
pub(super) use compound_diag::{
    compound_brace_product_transport, compound_element_diag_word, CompoundElementDiag,
};
mod fast_rhs;
mod quote_hoist;
mod scan_helpers;

pub(in crate::executor) use quote_hoist::{
    hoist_data_backslashes, hoist_data_double_quotes, hoist_data_single_quotes,
    restore_sq_content_markers,
};
#[allow(unused_imports)]
use scan_helpers::*;
#[allow(unused_imports)]
pub(in crate::executor) use scan_helpers::{
    decode_compound_expansion_carriers, split_compound_element_words,
    split_requoted_hoisted_compound_word, token_has_hoisted_quote_carriers,
};

/// Hoisted data-quote sentinels: expand_assignment_value_inner lifts the
/// lexer's \x17/\x18 escaped-quote carriers out of the embedded-parameter
/// walker so they are not re-read as quote syntax (subst.c:4692
/// dequote_escapes keeps CTLESC-escaped quotes as data). The embedded
/// walker still tracks DATA_DOUBLE_QUOTE as a "..." region boundary for
/// its in_double state so `$'` inside it stays literal (issue #109).
pub(in crate::executor) const DATA_DOUBLE_QUOTE: &str =
    crate::executor::markers::ASSIGN_DATA_DQUOTE_STR;
/// Whitelist bytes needing no expansion on an assignment RHS (#609).
pub(in crate::executor) const FAST_RHS_LITERAL: &[u8] = b"_-@%+=:,./-";

/// Whether `value` holds a carrier that only the general copy decodes. The
/// first test looks for their lead bytes in whole blocks, without an early
/// exit, so the compiler can vectorize it.
pub(in crate::executor) fn holds_ifs_carrier(value: &str) -> bool {
    let lead = |b: u8| (b == markers::IFS_GLUE as u8) | (b == 0xee);
    value
        .as_bytes()
        .chunks(64)
        .any(|block| block.iter().fold(false, |hit, &b| hit | lead(b)))
        && value.contains([markers::IFS_GLUE, markers::ANSI_C_IFS_GUARD])
}

/// The cooked token of a quoted word holds its source text and nothing but
/// word-boundary carriers beside it.
pub(in crate::executor) fn cooked_is_source_text(cooked: &str, source: &str) -> bool {
    let visible = |c: &char| matches!(c, ' '..='~' | '\n' | '\t');
    cooked.chars().filter(visible).eq(source.chars())
}

pub(in crate::executor) enum FastPlainRhs<'a> {
    Literal(&'a str),
    Var(&'a str),
    /// `${a[s]}` and its length/default shapes (arrays/plain_read.rs).
    Array(ArrayRead<'a>),
    Indirect(&'a str),
    IndirectIndexed(&'a str, i64),
}

fn parse_fast_non_octal_index(sub: &str) -> Option<i64> {
    let bytes = sub.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    if bytes.len() > 1 && bytes[0] == b'0' {
        return None;
    }
    if !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    sub.parse::<i64>().ok()
}

fn classify_fast_indirect_body<'a>(indirect: &'a str) -> Option<FastPlainRhs<'a>> {
    if is_shell_name(indirect) && !matches!(indirect, "RANDOM" | "SRANDOM" | "PIPESTATUS") {
        return Some(FastPlainRhs::Indirect(indirect));
    }
    let (base, rest) = indirect.split_once('[')?;
    let sub = rest.strip_suffix(']')?;
    if !is_shell_name(base) || matches!(base, "RANDOM" | "SRANDOM" | "PIPESTATUS") {
        return None;
    }
    let index = parse_fast_non_octal_index(sub)?;
    Some(FastPlainRhs::IndirectIndexed(base, index))
}

/// Classify a plain scalar assignment RHS (`name=literal`, `name=$var`,
/// `name=${var}`, `name="$var"`, `name=${!ref}`, `name="${!ref}"`,
/// `name=${!arr[0]}`, or `name="${!arr[0]}"`) without reading or allocating.
pub(in crate::executor) fn classify_fast_plain_scalar_rhs<'a>(
    value: &'a str,
    raw: Option<&'a str>,
) -> Option<FastPlainRhs<'a>> {
    let raw = raw?;
    if let Some(read) = array_read_rhs(value, raw) {
        return Some(FastPlainRhs::Array(read));
    }
    if value == raw {
        if let Some(inner) = raw.strip_prefix("${").and_then(|r| r.strip_suffix('}')) {
            if is_shell_name(inner) && !matches!(inner, "RANDOM" | "SRANDOM") {
                return Some(FastPlainRhs::Var(inner));
            }
            if let Some(indirect) = inner.strip_prefix('!') {
                return classify_fast_indirect_body(indirect);
            }
        }
        if raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || FAST_RHS_LITERAL.contains(&b))
        {
            return Some(FastPlainRhs::Literal(raw));
        }
        let name = raw.strip_prefix('$')?;
        if is_shell_name(name) && !matches!(name, "RANDOM" | "SRANDOM") {
            return Some(FastPlainRhs::Var(name));
        }
        return None;
    }
    if let Some(indirect) = raw
        .strip_prefix("\"${!")
        .and_then(|r| r.strip_suffix("}\""))
    {
        let stripped_value = value
            .strip_prefix(markers::QUOTED_WORD_VALUE_PREFIX_STR)
            .or_else(|| value.strip_prefix(STORAGE_WORD_PREFIX));
        if stripped_value == Some(&raw[1..raw.len() - 1]) {
            return classify_fast_indirect_body(indirect);
        }
    }
    let src = raw.strip_prefix("\"$")?.strip_suffix('"')?;
    let tail = value.strip_prefix(markers::QUOTED_WORD_VALUE_PREFIX_STR)?;
    let inner = tail
        .strip_prefix('$')?
        .strip_suffix(markers::PARAM_NAME_END_MARKER_STR)?;
    if inner != src || !is_shell_name(src) || matches!(src, "RANDOM" | "SRANDOM") {
        return None;
    }
    Some(FastPlainRhs::Var(src))
}
#[derive(Debug, Eq, PartialEq)]
pub(in crate::executor) struct AssignmentExpansionResult {
    pub(in crate::executor) value: String,
    pub(in crate::executor) substitution_status: Option<i32>,
    pub(in crate::executor) arithmetic_error: bool,
    pub(in crate::executor) arithmetic_nonfatal_error: bool,
}

/// One parsed element operator of a quoted `"${a[@]#pat}"` /
/// `"${a[@]^}"` word inside a compound array assignment — the forms GNU
/// maps over every element (subst.c:5777 array_remove_pattern, array.c:449
/// array_modcase), so each element becomes one compound-assignment word
/// instead of the generic expander's single joined string.
pub(super) enum QuotedAtOperator<'a> {
    PatternRemoval {
        var_name: &'a str,
        pattern: String,
        operation: PatternRemoval,
    },
    CaseMod {
        var_name: &'a str,
        operation: CaseMod,
        pattern: String,
    },
}

impl QuotedAtOperator<'_> {
    pub(super) fn var_name(&self) -> &str {
        match self {
            QuotedAtOperator::PatternRemoval { var_name, .. }
            | QuotedAtOperator::CaseMod { var_name, .. } => var_name,
        }
    }
}

impl Executor {
    // #609 slice 1: `name=literal|$other|"$other"` fast expansion (GNU
    // subst.c:3524 do_assignment_internal; variables.c:3225 bind_variable).
    fn fast_plain_scalar_rhs(&self, value: &str, raw: Option<&str>) -> Option<String> {
        let raw = raw?;
        if let Some(read) = array_read_rhs(value, raw) {
            if self.shell_state.env_vars.shell_option_enabled("nounset") {
                return None;
            }
            return self
                .plain_array_read(read)
                .map(std::borrow::Cow::into_owned);
        }
        if value == raw {
            // Whole-word braced simple parameter `NAME=${name}`: GNU
            // subst.c:9777 parameter_brace_expand takes the same
            // parameter_brace_expand_word/param_expand path as `$name` when
            // the body is a bare identifier with no operator, so it reuses
            // the `$name` shortcut below (fast_plain_copy already refuses
            // dynamics, RANDOM/SRANDOM, and `set -u`). A body that is not a
            // plain shell name (`${a[0]}`, `${!r}`, `${s:-w}`, `${#s}`)
            // fails fast_plain_copy and falls through unchanged.
            if let Some(inner) = raw.strip_prefix("${").and_then(|r| r.strip_suffix('}')) {
                if let Some(copied) = self.fast_plain_copy(inner) {
                    return Some(copied);
                }
            }
            let mut bytes = raw.bytes();
            if bytes.all(|b| b.is_ascii_alphanumeric() || FAST_RHS_LITERAL.contains(&b)) {
                return Some(raw.to_string());
            }
            return self.fast_plain_copy(raw.strip_prefix('$')?);
        }
        let src = raw.strip_prefix("\"$")?.strip_suffix('"')?;
        let tail = value.strip_prefix(markers::QUOTED_WORD_VALUE_PREFIX_STR)?;
        let inner = tail
            .strip_prefix('$')?
            .strip_suffix(markers::PARAM_NAME_END_MARKER_STR)?;
        if inner != src {
            return None;
        }
        self.fast_plain_copy(src)
    }
    /// `NAME=word` / `NAME="word"` made of literal text and typed
    /// references: reads and operators instead of the quoting, tilde and
    /// walker passes.
    pub(in crate::executor) fn typed_rhs(&self, value: &str, raw: &str) -> Option<String> {
        // Unquoted: the cooked token may carry word-boundary bytes between
        // the references.
        if !raw.starts_with('"') {
            return cooked_is_source_text(value, raw)
                .then(|| self.expand_typed_assignment_body(raw))?;
        }
        let body = raw.strip_prefix('"')?.strip_suffix('"')?;
        let cooked = value.strip_prefix(markers::QUOTED_WORD_VALUE_PREFIX_STR)?;
        if !cooked_is_source_text(cooked, body) {
            return None;
        }
        self.expand_typed_quoted_body(body)
    }
    // Borrowed read behind `$name`: one clone of the walker's cell
    // (shell_variable_value); dynamics and `set -u` stay general.
    fn fast_plain_copy(&self, src: &str) -> Option<String> {
        if !is_shell_name(src) || matches!(src, "RANDOM" | "SRANDOM") {
            return None;
        }
        if self.dynamic_parameter_value(src).is_some()
            || self.shell_state.env_vars.shell_option_enabled("nounset")
        {
            return None;
        }
        let value = self.shell_variable_value(src).unwrap_or_default();
        (!holds_ifs_carrier(&value)).then_some(value)
    }

    /// `literal$text` splice for the word-funnel assignment path
    /// (`parameter_core.rs`): `m[k$i]=v$i` reaches the funnel as
    /// `m=` + cooked `v$i`, and the funnel's inline expansion (hoist,
    /// embedded walker, tilde re-check) is provably the splice below on
    /// this shape. GNU subst.c:11229 expand_word_internal copies such a
    /// word's literal bytes and resolves the one read through the same
    /// dynamic -> shell -> process-env chain, with no field splitting,
    /// no globbing and no re-scan. Admission mirrors the subscript
    /// plain-name lane (rubash#117 whitelist; doubt falls through):
    /// exactly one `$`, a bare shell name after it, an optional single
    /// trailing PARAM_NAME_END_MARKER (the lexer's quoted-word boundary,
    /// consumed as a boundary by the walker, never data), and plain
    /// bytes before it (the closed literal set — no introducer, quote,
    /// escape, tilde, glob, paren, brace, or marker byte can occur;
    /// cooked literal-`$` carriers arrive as DATA_DOLLAR, outside the
    /// set, so mixed encodings fall through).
    /// Conservatism mirrors fast_plain_copy (nounset/dynamics refuse)
    /// plus the walker's session_env_var_exact fallback and a full
    /// marker-bytes refusal, so the resolved bytes are byte-identical:
    /// hoisting is identity (no quotes/backslash), the walker's DQ/SQ
    /// replaces and sq restores are identity (no sentinels), the tail
    /// DATA_BACKSLASH/PARAM_NAME_END_MARKER restores only remove the
    /// stripped boundary, and the assignment tilde tail cannot fire
    /// (no leading `~` admittable).
    pub(in crate::executor) fn fast_assignment_plain_splice(&self, value: &str) -> Option<String> {
        let value = value
            .strip_suffix(markers::PARAM_NAME_END_MARKER)
            .unwrap_or(value);
        // Assignment words reaching the funnel carry live `$` reads as a
        // literal `$` (the parser's cooked value and the whole-word
        // cooked text alike); a DATA_DOLLAR (\x1f) byte is protection
        // carrier for a literal `$` (classification.rs) and the walker
        // outputs it unexpanded — so match the source byte, and the
        // closed prefix set below (which excludes \x1f) rejects any
        // value mixing the two encodings.
        let dollar = value.find('$')?;
        let (prefix, rest) = value.split_at(dollar);
        if !prefix.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'+' | b'/' | b':' | b',')
        }) {
            return None;
        }
        let name = &rest[1..];
        if !is_shell_name(name) {
            return None;
        }
        if self.dynamic_parameter_value(name).is_some()
            || self.shell_state.env_vars.shell_option_enabled("nounset")
        {
            return None;
        }
        let resolved = self
            .shell_variable_value(name)
            .or_else(|| self.session_env_var_exact(name))
            .unwrap_or_default();
        if crate::executor::markers::contains_word_marker_bytes(&resolved) {
            return None;
        }
        let mut out = String::with_capacity(prefix.len() + resolved.len());
        out.push_str(prefix);
        out.push_str(&resolved);
        Some(out)
    }

    /// Assignment expansion with the parser-preserved verbatim RHS available.
    ///
    /// GNU subst.c:11349-11378 (`expand_word_internal`): an unquoted `<(`/`>(`
    /// in the word runs as a process substitution — in assignment position
    /// exactly like argument position — and `extract_process_subst`
    /// (subst.c:1311) hands the body to `process_substitute` (subst.c:6362)
    /// VERBATIM, with its quoting intact, before quote removal touches the
    /// rest of the word. Rubash's assignment value arrives already de-quoted
    /// by the lexer, so the substitution body must be re-derived from the raw
    /// RHS (`CommandNode::assignment_raws`) here; the replacement path is
    /// plain text, and the remaining raw text keeps its quoting for the
    /// normal expansion chain below. A `<(`/`>(` that is quoted in the raw
    /// text is data (GNU `add_character` branch) and never takes this path.
    pub(in crate::executor) fn expand_assignment_value_with_raw(
        &mut self,
        name: &str,
        value: &str,
        raw: Option<&str>,
    ) -> String {
        if let Some(fast) = self
            .fast_plain_scalar_rhs(value, raw)
            .or_else(|| self.fast_operator_rhs(value, raw))
        {
            return fast;
        }
        if let Some(expanded) = raw.and_then(|raw| self.typed_rhs(value, raw)) {
            return expanded;
        }
        // rubash#1463 route (b): a pure assignment word whose RHS mixes
        // quoted and unquoted segments reaches here with only the
        // whole-value QUOTED marker — the lexer dequoted it and destroyed
        // which colon segments' tildes were quoted, so the marker pass in
        // expand_assignment_value_inner suppresses EVERY tilde (`a=~/x:'q'`
        // kept `~/x`). The raw RHS the parser retained still knows: expand
        // exactly the unquoted tilde prefixes in the raw text, re-derive
        // the cooked value through the lexer's own word_value_from_raw
        // (the same dequote the original token got), and let the normal
        // chain finish — the remaining quoted tildes stay marker-guarded.
        if value.starts_with(tilde_expand::QUOTED_ASSIGNMENT_VALUE) {
            if let Some(raw) = raw {
                if let Some(rewritten) = tilde_expand::expand_unquoted_tildes_in_raw_assignment_rhs(
                    raw,
                    &self.shell_state.env_vars,
                ) {
                    let full = format!("{name}={rewritten}");
                    let (rederived, _) =
                        crate::lexer::word_value_from_raw(&full, self.posix_mode_enabled(), false);
                    if let Some(rhs) = rederived
                        .strip_prefix(name)
                        .and_then(|rest| rest.strip_prefix('='))
                    {
                        return self.expand_assignment_value(name, rhs);
                    }
                }
            }
        }
        if let Some(raw) = raw.filter(|raw| {
            (value.contains("<(") || value.contains(">("))
                && crate::parser::raw_word_has_unquoted_process_substitution(raw)
        }) {
            if let Ok(materialized) =
                self.materialize_assignment_process_substitutions_from_raw(raw)
            {
                // rubash#1690: the materialized text is re-derived from the
                // raw RHS, which never carried the cooked value's markers.
                // Dropping COMPOUND_ASSIGNMENT_MARKER here made the inner
                // expansion treat a compound RHS as a plain scalar, so
                // `a=(<(echo one) <(echo two))` stored ONE element whose
                // text was the whole parenthesized string. GNU
                // arrayfunc.c:557 expand_compound_array_assignment splits
                // the body into element words first and expands each one,
                // so compoundness is a property of the assignment, not of
                // the expansion route the value happened to take.
                let materialized = if value.starts_with(tilde_expand::QUOTED_ASSIGNMENT_VALUE) {
                    format!("{}{materialized}", tilde_expand::QUOTED_ASSIGNMENT_VALUE)
                } else if value.starts_with(COMPOUND_ASSIGNMENT_MARKER) {
                    format!("{COMPOUND_ASSIGNMENT_MARKER}{materialized}")
                } else {
                    materialized
                };
                return self.expand_assignment_value(name, &materialized);
            }
        }
        self.expand_assignment_value(name, value)
    }

    pub(in crate::executor) fn expand_assignment_value_result_with_raw(
        &mut self,
        name: &str,
        value: &str,
        raw: Option<&str>,
    ) -> AssignmentExpansionResult {
        self.last_command_substitution_status.set(None);
        let expanded = match raw {
            Some(raw) if !value.starts_with(COMPOUND_ASSIGNMENT_MARKER) => {
                crate::executor::expand_word::with_pending_diagnostic_raw(raw, false, || {
                    self.expand_assignment_value_with_raw(name, value, Some(raw))
                })
            }
            _ => self.expand_assignment_value_with_raw(name, value, raw),
        };
        let substitution_status = self.last_command_substitution_status.get();
        self.last_command_substitution_status.set(None);
        let arithmetic_error = self.shell_state.arithmetic_expansion_error.replace(false);
        let arithmetic_nonfatal_error = self.shell_state.arithmetic_nonfatal_error.replace(false);
        // rubash#3287: the three arithmetic error flags are ONE error
        // record — the expansion-error latch, the fatal severity and the
        // nonfatal severity — and this boundary is where the record is
        // consumed (the caller adjudicates from `arithmetic_error`).
        // The old code left `arithmetic_fatal_error` standing, so a
        // fatal `$(( ))` on an assignment RHS leaked into the NEXT
        // command: `eval_arithmetic_command_value_with_flags` bails
        // out early on a set fatal flag, and the `(( ))` / `let` /
        // `for (( ))` after a fatal fast assignment was silently
        // skipped. GNU has no cross-command error state at all
        // (expr.c:1525 evalerror longjmps out of the failing
        // evaluation only), so a consumed record must not survive
        // its own command.
        self.shell_state.arithmetic_fatal_error.set(false);
        AssignmentExpansionResult {
            value: expanded,
            substitution_status,
            arithmetic_error,
            arithmetic_nonfatal_error,
        }
    }

    pub(in crate::executor) fn expand_assignment_value_result(
        &mut self,
        name: &str,
        value: &str,
    ) -> AssignmentExpansionResult {
        self.last_command_substitution_status.set(None);
        let expanded = self.expand_assignment_value(name, value);
        let substitution_status = self.last_command_substitution_status.get();
        self.last_command_substitution_status.set(None);
        let arithmetic_error = self.shell_state.arithmetic_expansion_error.replace(false);
        let arithmetic_nonfatal_error = self.shell_state.arithmetic_nonfatal_error.replace(false);
        // rubash#3287: same one-record consumption as the _with_raw
        // sibling above — the fatal flag must not outlive the
        // expansion whose error it records.
        self.shell_state.arithmetic_fatal_error.set(false);
        AssignmentExpansionResult {
            value: expanded,
            substitution_status,
            arithmetic_error,
            arithmetic_nonfatal_error,
        }
    }

    /// Raw double quotes surviving in a token value are single-quote DATA at
    /// this point: remove_shell_quotes already consumed the active ones, so a
    /// remaining `"` can only come from a single-quoted segment (GNU keeps it
    /// literal in the assigned value). The downstream embedded-parameter
    /// re-scan would re-process it as syntax, so carry those quotes with the
    /// internal DATA_DOUBLE_QUOTE marker across expansion and restore them on
    /// the way out (assignment_expansion hoist/restore contract).
    pub(in crate::executor) fn expand_assignment_value(
        &mut self,
        name: &str,
        value: &str,
    ) -> String {
        // GNU subst.c param_expand carries PF_ASSIGNRHS through the whole
        // assignment value expansion (W_ASSIGNMENT words); key-list `@`
        // expansions read this flag to pick the dollar_at join. Command
        // substitution and subshells run on fresh Executor instances, so
        // the flag does not leak past a substitution boundary, matching
        // GNU dropping PF_ASSIGNRHS there.
        let saved_assignment_rhs = self.inside_assignment_rhs.replace(true);
        let expanded = self.expand_assignment_value_hoisting(name, value);
        self.inside_assignment_rhs.set(saved_assignment_rhs);
        // The IFS_GLUE sentinel is field-splitting transport: an assignment
        // VALUE never field-splits (the unquoted branch's tail already strips
        // it with the same words, "no meaning once the value no longer
        // field-splits"). Source-decoded ANSI-C blanks now arrive glue-
        // protected too (quotes.rs escape_decoded_ansi_c_quotes — GNU
        // CTLESC-quotes every decoded byte, so `v=$'a b'` stores three
        // characters, rubash#379); strip the pairs at this boundary so no
        // scalar store keeps the carrier. cow_replace keeps the marker-free
        // RHS (every plain `a=x` / `${a#p}` in a loop) at one scan and one
        // final allocation instead of two intermediate copies.
        // The guard strip is E400-aware: user U+E401 data (E400 E401)
        // must survive (rubash#735).
        let stripped = crate::executor::markers::cow_replace(
            &expanded,
            crate::executor::markers::IFS_GLUE_STR,
            "",
        );
        let stripped = crate::executor::markers::strip_ansi_c_ifs_guard_cow(&stripped).into_owned();
        stripped
    }

    pub(super) fn expand_assignment_value_hoisting(&mut self, name: &str, value: &str) -> String {
        // Only hoist when no command-substitution payload is present: quotes
        // inside a $()/backtick body are syntax for the nested parse, not data.
        if (!value.contains('"') && !value.contains('\'') && !value.contains("\\\\"))
            || value.contains('`')
            || value.contains("$(")
            || contains_command_substitution_payload(value)
        {
            return self.expand_assignment_value_inner(name, value);
        }
        const DQ_DATA: &str = crate::executor::markers::ASSIGN_DATA_DQUOTE_STR;
        // NOTE: \u{E303}/\u{E304} are already taken below by DATA_BACKTICK /
        // DATA_ESCAPED_DQUOTE; these sentinels must use free codepoints.
        const SQ_DATA: &str = crate::executor::markers::ASSIGN_HOISTED_SQUOTE_STR;
        const BS_DATA: &str = crate::executor::markers::ASSIGN_HOISTED_BACKSLASH_STR;
        // GNU arrayfunc.c:581 parse_string_to_word_list preserves the
        // W_QUOTED flag on each compound-assignment word; the expansion pass
        // expands words individually. Rubash expands the whole body as one
        // string, whose quote removal consumes `'` and `"` delimiters and
        // destroys word grouping (`foo=('a b' 1 "$v1" 2)` would lose the
        // `'a b'` boundary). Hoist both quote families to sentinels before
        // expansion and restore after, exactly as DQ_DATA already did for `"`.
        // Similarly, `\\` (escaped backslash) must be hoisted or
        // expand_embedded_parameters_mut turns it into `\`, which then
        // escapes the following space in split_storage_words (assoc11.sub).
        let hoisted_dq = hoist_data_double_quotes(value, DQ_DATA);
        let hoisted_sq = hoist_data_single_quotes(&hoisted_dq, SQ_DATA);
        let hoisted_bs = hoist_data_backslashes(&hoisted_sq, BS_DATA);
        let expanded = self.expand_assignment_value_inner(name, &hoisted_bs);
        // cow_replace chain: a value with no hoisted markers borrows through
        // instead of paying a full String copy per restore link (GNU
        // dequote_list walks in place).
        let restored = crate::executor::markers::cow_replace(&expanded, DQ_DATA, "\"");
        let restored = crate::executor::markers::cow_replace(&restored, SQ_DATA, "'");
        let restored = crate::executor::markers::cow_replace(&restored, BS_DATA, "\\\\");
        restore_sq_content_markers(restored.into_owned())
    }

    fn expand_assignment_value_inner(&mut self, name: &str, value: &str) -> String {
        // GNU expand_string_for_assignment (subst.c:4365) sets
        // expand_no_split_dollar_star=1 for the whole assignment-RHS
        // expansion, so `${*/a/x}` on the RHS joins with IFS[0]
        // (string_list_dollar_star) instead of the unquoted dollar_at space
        // join (array26.sub: `A=${*/a/x}` under IFS='' yields `xabb`).
        struct AssignmentRhsGuard(bool);
        impl Drop for AssignmentRhsGuard {
            fn drop(&mut self) {
                super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(self.0));
            }
        }
        let _assignment_rhs = AssignmentRhsGuard(
            super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.replace(true)),
        );
        // One cross-pass subscript-eval memo scope per assignment value —
        // `${a[i++]:=x}` on an RHS is one GNU evaluation across the
        // pre-scan and the expansion below. Its own word context keeps
        // the RHS's fragment sites distinct from the command words'.
        let _xpass = crate::executor::expand_braced_indices::SubXpassFrame::new();
        let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new(
            crate::executor::expand_braced_indices::next_word_ctx(),
        );
        // The verbatim single-element fast path is only for storage-shaped
        // values without expansions: a compound value containing a
        // parameter expansion (e.g. (${!xx})) must reach the compound
        // expander below or the expansion text lands in the array as a
        // literal element (new-exp4.sub Case05).
        if !value.contains("$(") && !value.contains('`') && !value.contains('$') {
            if let Some(array_value) = normalize_single_element_array_assignment(value) {
                return array_value;
            }
        }

        let quoted = value.starts_with(tilde_expand::QUOTED_ASSIGNMENT_VALUE);
        let value = tilde_expand::strip_assignment_quote_marker(value);
        let compound_assignment = value.starts_with(COMPOUND_ASSIGNMENT_MARKER);
        let value = value
            .strip_prefix(COMPOUND_ASSIGNMENT_MARKER)
            .unwrap_or(value);
        // GNU subst.c expand_word_internal: tilde expansion runs on the
        // RAW word before parameter expansion, so a glued `~$u` is judged
        // as the literal user name "$u" — the passwd lookup fails and the
        // segment stays verbatim while `$u` still expands into it
        // (rubash#1417: `u=/x; v=~$u` is `~/x`, never `$HOME/x`; a tilde
        // produced BY a parameter is likewise never re-expanded). Apply
        // the pass up front here and suppress the post-expansion pass at
        // the bottom of this function, which operated on expanded text.
        //
        // rubash#2651: GNU performs that pass INSIDE the one walk and
        // joins the result as a quoted string (subst.c:11862
        // add_quoted_string), so the resolved text is data for the rest
        // of the walk. This port rewrites the string up front and walks
        // the result, so the rewrite must carry the same protection:
        // expand_assignment_tilde_protected carrier-encodes each
        // resolved prefix, and only the raw tails stay live. Without it
        // a `$x` inside $HOME was expanded a second time — in every
        // mode, not only the POSIX/eval shape the report filed.
        let tilde_first = !quoted
            && !compound_assignment
            && !value.contains('=')
            && tilde_expand::assignment_value_needs_tilde_expansion(value, true);
        let tilde_resolved;
        let value = if tilde_first {
            tilde_resolved = self.expand_assignment_tilde_protected(value);
            &tilde_resolved
        } else {
            value
        };
        // GNU subst.c:11358-11381 (expand_word_internal cases '<'/'>'):
        // process substitution is recognized only while the word walker is
        // scanning the ORIGINAL word text; results of parameter expansion
        // are appended as data via add_string/sub_append_string
        // (subst.c:11352-11356) and are never rescanned for `<('. So a
        // `<('/`>(' that shows up in the EXPANDED value only because a
        // variable's value carried it (bats-preprocess
        // `line="${line//$'\r'/}"` over a file whose text contains `<(cmd)`
        // — rubash#364) is data, not a substitution. Gate the
        // post-expansion fallback materialization on the PRE-expansion RHS
        // carrying a literal `<('/`>(' span: `var=$other` and
        // `var="${other//X/Y}"` have none, so their results stay literal.
        // A wholly double-quoted RHS (`var="<(x)"`) is data too (the
        // subst.c case-'<' branch checks Q_DOUBLE_QUOTES), hence `!quoted`.
        // rubash#3605 new-exp1: a `<(`/ `>(` inside a `${var op word}`
        // operand is materialized where that operand is expanded (the
        // expand_embedded_parameters_alternate_mut funnel,
        // embedded_mutations.rs) when — and only when — its arm is
        // chosen. The cooked rescan below
        // therefore has to ignore `$`-introduced groups: for
        // `y=${x:-<(echo b)}` with x set the alternative never expands,
        // and the `<(echo a)` in the cooked text is x's VALUE — data,
        // never a substitution (expand_word_internal appends expanded
        // values without re-scanning them, subst.c:11229-11385). Only a
        // top-level unquoted span in the raw RHS still needs this
        // fallback materialization.
        let rhs_has_procsub_text = !quoted
            && (value.contains("<(") || value.contains(">("))
            && crate::parser::raw_word_has_unquoted_process_substitution(value);
        // A quoted value with no expansion syntax is already fully decoded
        // and must not go through the general expansion walker, which would
        // also run quote removal on quote syntax that the value legitimately
        // carries as DATA.
        //
        // The pending markers are NOT the same in both sub-cases, so the
        // restore below is not uniform:
        //   * A single-quoted word (`FOO='$$'`) reaches here with the
        //     walker's C0 carriers still in place -- the lexer stores `$`
        //     as U+001F, backtick as U+001A, backslash as U+0014. They are
        //     markers here, not data, and must be restored to the real
        //     characters. Skipping this is what leaked U+001F into storage
        //     and made `declare -x FOO` print the value as $'\037\037':
        //     declare/storage.rs::quote_declare_value emits ansic_quote for
        //     any value holding a control character, and a leaked carrier
        //     satisfied that test. GNU stores real `24 24` here, so the
        //     restore keeps rubash's storage byte-compatible with GNU's.
        //   * A $'...' word has already been ANSI-C decoded, so a byte in
        //     the C0 range is genuine DATA (`$'\037'` is a real U+001F) and
        //     restoring it would corrupt the value. Those words carry the
        //     PUA quote markers from escape_decoded_ansi_c_quotes instead.
        // The two families are disjoint, so restoring the C0 carriers
        // unconditionally is safe: a $'...' value never contains one,
        // because the decoder octal-escapes every control byte rather than
        // substituting a carrier for it.
        if quoted
            && !compound_assignment
            && !value.contains('$')
            && !value.contains('`')
            && !value.contains("$(")
        {
            // Order matters. The carriers are restored while the ANSI-C
            // data bytes are still tagged: a byte that survived decoding is
            // held as the U+E000 raw-byte marker pair, not as its literal
            // code point, so it cannot be mistaken for a carrier. Only
            // after the carriers are gone are the tags decoded into real
            // bytes (that final step is what makes $'\037' store a genuine
            // U+001F and render as $'\037', while '$$' stores 24 24 and
            // renders as "\$\$", both matching GNU).
            let restored = value
                .replace(DATA_DOLLAR, "$")
                .replace(crate::executor::markers::DATA_BACKTICK, "`")
                .replace(crate::executor::markers::DATA_BACKSLASH, "\\")
                // `\"` and `'` inside double quotes travel as the walker's
                // data-quote markers (\x18 for \" and \x17 for ' inside "
                // quotes, quotes.rs skip_double_quoted / quoted=='\'' arm):
                // restoring them here is what keeps the stored value
                // byte-identical to GNU's `q"q` (niubash#103 regression —
                // commit 7ab91ffd introduced the \x18 marker but this fast
                // path never un-did it, so the value leaked U+0018 into
                // storage and into files written by printf). The PUA quote
                // markers below are the $'...' family and are disjoint.
                .replace(crate::executor::markers::DATA_DQUOTE, "\"")
                .replace(crate::executor::markers::DATA_SQUOTE, "'");
            // The ANSI-C markers are registry-zone sentinels: a typed
            // `$'\uE010'`/`$'\uE011'` arrives as the escaped member of an
            // E400 pair and is user data — only BARE carriers restore
            // (rubash#840 divergence 3 family).
            let restored = crate::executor::markers::restore_bare_sentinels(
                &restored,
                &[
                    (crate::executor::markers::ANSI_C_QUOTE_MARKER, "'"),
                    (crate::executor::markers::ANSI_C_DQUOTE_MARKER, "\""),
                ],
            );
            // The lexer marks quoted glob metacharacters (*?[!@+) with a
            // leading CTLESC (\x11) so the glob engine treats them as data.
            // This fast path skips the general expander (which strips \x11),
            // so dequote here the same way glob.rs dequote_pathname does:
            // drop the \x11 sentinel and keep the following character.
            //
            // `restored` is already canonical storage form and must NOT go
            // through the bytes_to_shell_text(shell_text_to_raw_bytes(..))
            // round-trip it used before: that boundary treats every control
            // byte as data and re-encodes it as a U+E000 marker pair, which
            // also sweeps the lexer's marker-role C0 chars (0x17 hoisted
            // quote, 0x14 backslash, 0x1a backtick) into data pairs. The
            // downstream quote-restore passes then find no 0x17 to turn
            // back into a literal quote and the character is dropped
            // (x="a'b'c" stored aE000-pair bE000-pair c; echo "${x//\'/\'}"
            // printed abc instead of a'b'c, quote.tests 77-80/88).
            // Data bytes from $'...' stay as U+E000 pairs here -- exactly
            // how the ANSI-C decoder emits them -- and every consumer that
            // needs raw bytes decodes the pairs at its exact-once boundary
            // (shell_text_to_raw_bytes), so nothing is lost by keeping them.
            let restored = dequote_ctlesc(&restored);
            return restored;
        }
        // GNU parse.y FUNSUB_CHAR / subst.c param_expand: a `${ command; }` or
        // `${| command; }` span is a nofork substitution, not a parameter
        // form — and its body may itself hold `$(...)`, so it must reach the
        // embedded-parameter walker (which routes top-level funsub spans to
        // execution) before the `$(`/backtick fast paths below claim the
        // inner substitution and leave the `${` literal (comsub2.tests:
        // `x=${ echo ${ echo one;} $(echo two) }`).
        if !compound_assignment
            && crate::executor::parameter_core::word_contains_current_shell_command_substitution(
                value,
            )
            && crate::executor::parameter_core::funsub_span_is_top_level(value)
        {
            return self.expand_embedded_parameters_mut_with_context(
                value,
                if quoted {
                    SubstitutionQuoteContext::DoubleQuoted
                } else {
                    SubstitutionQuoteContext::Unquoted
                },
            );
        }
        // GNU subst.c:4357 expand_string_assignment (W_ASSIGNMENT,
        // subst.c:11432): unquoted element values of a compound assignment
        // undergo the assignment tilde pass on the RAW element text, before
        // parameter expansion, so tilde text produced by $params is never
        // re-expanded (array.tests: aa=([0]=~/a:~/b) expands both segments
        // while w=([0]=~/a [1]=$p) keeps $p's result literal). Quoted
        // elements stay literal; quoted whole-RHS values skip the pass.
        let tilde_value =
            if compound_assignment && !quoted && value.starts_with('(') && value.ends_with(')') {
                std::borrow::Cow::Owned(self.expand_tilde_in_compound_assignment(name, value))
            } else {
                std::borrow::Cow::Borrowed(value)
            };
        let value: &str = &tilde_value;
        // GNU arrayfunc.c:557-605 expand_compound_array_assignment splits the
        // raw parenthesized body into words FIRST (parse_string_to_word_list,
        // arrayfunc.c:581) and runs brace expansion on those RAW words BEFORE
        // parameter expansion: expand_words_no_vars (arrayfunc.c:605) ->
        // subst.c:12590 expand_word_list_internal(list, WEXP_NOVARS), whose
        // WEXP_BRACEEXP bit (subst.c:12570) runs brace_expand_word_list
        // (subst.c:13235) ahead of shell_expand_word_list (subst.c:13240).
        // Rubash expanded parameters across the whole body first and only
        // checked braces on the re-quoted products (arrays.rs append_array
        // _value), so a brace group whose members carry quoted parameters —
        // locations=({"$A","$B"}/lib/"$n".{bash,sh}, oh-my-bash module
        // discovery, rubash#251) — arrived outer-wrapped in data quotes and
        // never expanded. Brace-expand the raw storage words here and hand
        // the walker the products as separate elements, GNU's order.
        let brace_value = if compound_assignment
            && !quoted
            && value.starts_with('(')
            && value.ends_with(')')
            && self.is_brace_expand_enabled()
        {
            std::borrow::Cow::Owned(self.brace_expand_compound_body_words(value))
        } else {
            std::borrow::Cow::Borrowed(value)
        };
        let value: &str = &brace_value;
        // The previous early return for "\\$(" treated "\\$(" (literal backslash + comsub)
        // as a literal, breaking cases like c=\$\'\\$(printf ...)\' where the
        // "\\$(" is actually "\\" (escaped backslash) + "$(comsub)" that must expand.
        // Let the general expander handle escaping correctly (it distinguishes
        // "\$(" (escaped) from "\\$(" (backslash + comsub)).
        if quoted && value.contains(":$((") {
            return self.expand_quoted_prompt_arithmetic_assignment(value);
        }
        let value = if quoted && (value.contains("$(") || value.contains('`')) {
            strip_matching_quotes(value)
        } else {
            value
        };
        if quoted {
            if let Some(expanded) = self.expand_quoted_array_assignment_value(value) {
                return expanded;
            }
        }
        if compound_assignment
            && value.starts_with('(')
            && value.ends_with(')')
            && !value.contains('$')
            && !value.contains('`')
        {
            return format!("{COMPOUND_ASSIGNMENT_MARKER}{value}");
        }
        if !quoted && !compound_assignment {
            if let Some(expanded) = self.expand_fast_assignment_value(value) {
                return expanded;
            }
        }
        self.apply_parameter_assignment_expansions_in_word(value);
        // Compound-claim gate (rubash#3034): the two functions below
        // implement GNU expand_compound_array_assignment (arrayfunc.c:557),
        // which only ever runs on a genuine compound assignment — a decision
        // the parser makes positionally (parse.y:5648-5657: only an unquoted
        // `(` immediately after `=` starts parse_compound_assignment,
        // parse.y:7104) and records as COMPOUND_ASSIGNMENT_MARKER. A
        // parenthesized word WITHOUT the marker is a quoted scalar whose
        // parens are literal data (subst.c:4357 expand_string_assignment);
        // claiming it as an element list let the
        // ARRAY_FIELD_SPLIT_MARKER-tagged field transport (`\x10"..."`)
        // leak into scalar storage (`y="($x)"` stored `(\x10"v1.0")`,
        // and the same shape through `y='('$x')'`, argument words
        // `echo "y=($x)"`, and prefix assignments).
        if compound_assignment {
            if let Some(expanded) = self.expand_compound_positional_at_assignment(
                value,
                quoted,
                self.compound_assignment_is_assoc(name),
            ) {
                if dbg_aav_enabled() {
                    eprintln!("[ECPAT] value={value:?} expanded={expanded:?}");
                }
                return format!("{COMPOUND_ASSIGNMENT_MARKER}{expanded}");
            }
            if let Some(expanded) = self.expand_unquoted_parameter_compound_assignment(value) {
                if dbg_aav_enabled() {
                    eprintln!("[EUPCA] value={value:?} expanded={expanded:?}");
                }
                return format!("{COMPOUND_ASSIGNMENT_MARKER}{expanded}");
            }
        }

        if !compound_assignment && !value.starts_with("$((") && !value.starts_with("$[") {
            if let Some(source) = value
                .strip_prefix("$(")
                .and_then(|rest| rest.strip_suffix(')'))
                // GNU expands each $() span in the RHS separately ("$(a)$(b)"
                // concatenates two substitution outputs, subst.c string
                // extraction never spans across substitutions). Keep the
                // single-substitution fast path only for words that are
                // exactly one $() group; multi-span values fall through to
                // expand_mixed_command_substitution_assignment (issue
                // niubash#71).
                .filter(|_| command_substitution_spans_whole_word(value))
            {
                let result = self.expand_command_substitution_mut_typed_with_context(
                    source,
                    if quoted {
                        SubstitutionQuoteContext::DoubleQuoted
                    } else {
                        SubstitutionQuoteContext::Unquoted
                    },
                );
                return result.assignment_text();
            }
        }

        if !compound_assignment {
            if let Some(output) = self.expand_backtick_substitution_typed(value, quoted) {
                return output.assignment_text();
            }
            if let Some(separator) = value.find('=') {
                let (prefix, rhs) = value.split_at(separator);
                if is_shell_name(prefix) {
                    if let Some(output) = self.expand_backtick_substitution_typed(&rhs[1..], quoted)
                    {
                        return format!("{prefix}={}", output.assignment_text());
                    }
                }
            }
            if let Some(expanded) = self.expand_mixed_command_substitution_assignment(value) {
                return expanded;
            }
        }

        if let Some(expanded) = self.expand_backtick_substitution(value) {
            return expanded;
        }

        let expanded = if quoted {
            // GNU expand_string_internal with Q_DOUBLE_QUOTES (subst.c:11432
            // W_ASSIGNMENT): the whole quoted RHS is one double-quoted
            // region, so `${param<op>word}` fragments inside it expand their
            // rhs in double-quote context — a backslash before an ordinary
            // character is literal data (`v="pre${x:+p\q}post"` stores
            // `prep\qpost`, rubash#209 probe 13). The lexer consumed the
            // delimiting quotes, so the walker cannot track this locally —
            // pass the context here.
            let expanded_value = self.expand_embedded_parameters_mut_with_context(
                value,
                SubstitutionQuoteContext::DoubleQuoted,
            );
            // Prompt transforms consume Bash's `\!` and `\#` escapes after
            // parameter expansion. Keep those two quoted backslashes until
            // `${var@P}` reaches prompt_expansion; ordinary shell escapes
            // still undergo the normal assignment quote-removal pass.
            {
                let mut restored = preserve_prompt_escapes(&expanded_value).replace(
                    [
                        crate::executor::markers::CTLESC,
                        crate::executor::markers::IFS_GLUE,
                    ],
                    "",
                );
                if value.contains([
                    crate::executor::markers::PROTECTED_ESCAPED_SQUOTE,
                    crate::executor::markers::DATA_SQUOTE,
                    crate::executor::markers::DATA_DQUOTE,
                ]) {
                    // No `\'`->`'` collapse here: a source `\'` already
                    // arrives as the bare \x17 carrier (lexer quotes.rs
                    // backslash arm), and a `\` sitting in front of the
                    // carrier is a LITERAL backslash that rode at the end
                    // of a single-quoted span — GNU parse.y parse_matched_pair
                    // keeps `\` as data inside '...' and dequote_string
                    // (subst.c:4807) removes only quote delimiters, so
                    // `'^([^\''`...` stores `^([^\'` with the backslash
                    // (rubash#144; collapsing it lost the backslash).
                    restored = restored
                        .replace(
                            [
                                crate::executor::markers::PROTECTED_ESCAPED_SQUOTE,
                                crate::executor::markers::DATA_SQUOTE,
                            ],
                            "'",
                        )
                        .replace(crate::executor::markers::DATA_DQUOTE, "\"");
                }
                restored
            }
        } else {
            // GNU strips quote syntax that parameter expansion introduced into
            // an unquoted assignment RHS (`v=${IFS+'}'z}` stores `}z`). Quotes
            // inside protected substitution payloads are data, so leave those
            // values alone. Escaped-quote markers (\x17 from \' and \x18 from
            // \" in the source word) are DATA quotes: parse.y records a
            // backslash-escaped quote as a quoted literal that survives quote
            // removal into the stored value (`x=a\'b` stores `a'b`). Hoist the
            // markers out of the quote-removal pass so the data quotes they
            // become are not re-stripped as syntax, then restore them.
            const DATA_SINGLE_QUOTE: &str = crate::executor::markers::ASSIGN_DATA_SQUOTE_STR;
            // GNU parse.y/arrayfunc.c: a compound array assignment preserves
            // the raw parenthesized text so split_storage_words sees the
            // original quoting. The embedded parameter walker treats a bare
            // backtick as command substitution and strips the backslash from
            // `\`` (and from `\"`), which corrupts compound elements like
            // `[0x0060]=\`` (unicode1.sub). Hoist escaped backticks (and the
            // backslash before `"`) out of the walker for compound
            // assignments so they survive as literal element text.
            let compound_paren_value = value.starts_with('(') && value.ends_with(')');
            // In preserve mode the walker emits escape pairs verbatim with
            // quote-context awareness, so hoisting `\X` here is both
            // redundant and wrong: a context-blind `.replace("\\'", ..)`
            // eats the backslash inside the single-quoted element `'\'`
            // and leaves an unclosed quote that swallows the rest of the
            // list (assoc11.sub). Only the \x17/\x18 quote sentinels still
            // need hoisting for this path.
            // cow_replace: the hoist borrows through when no DATA_SQUOTE /
            // DATA_DQUOTE sentinel rides in the value (the common unquoted
            // `${a#pat}`-style RHS), instead of copying per link.
            let hoisted = crate::executor::markers::cow_replace(
                value,
                crate::executor::markers::DATA_SQUOTE_STR,
                DATA_SINGLE_QUOTE,
            );
            let hoisted_value = crate::executor::markers::cow_replace(
                &hoisted,
                crate::executor::markers::DATA_DQUOTE_STR,
                DATA_DOUBLE_QUOTE,
            )
            .into_owned();
            // GNU arrayfunc.c:557 expand_compound_array_assignment tokenizes
            // the raw parenthesized text first; each element's own quote
            // syntax must survive the walker so split_storage_words sees the
            // same words GNU's tokenizer produced. The preserve variant
            // keeps '...'/"..." delimiters in the output instead of
            // dequoting them into bare quote data that the re-split would
            // read back as syntax (assoc11.sub: ('"' dquote "'" squote)).
            let expanded_value = if compound_paren_value {
                if dbg_aav_enabled() {
                    eprintln!("[ECAPM] in={hoisted_value:?}");
                }
                let out = self.expand_compound_assignment_parameters_mut(&hoisted_value);
                if dbg_aav_enabled() {
                    eprintln!("[ECAPM] out={out:?}");
                }
                out
            } else {
                // Assignment-RHS walker mode: parameter-expansion results
                // carry their backslashes as ASSIGN_EXPANSION_BACKSLASH so
                // the quote-removal pass below cannot read expansion data
                // as source-word escape syntax (GNU subst.c:11862
                // add_quoted_string -> quote_string, subst.c:4773;
                // rubash#218: v=${1-U} with `\\` data).
                self.expand_embedded_parameters_assignment_rhs_mut(&hoisted_value)
            };
            // A compound assignment never takes a whole-value quote-removal
            // pass: element words carry their own quote structure through the
            // embedded walker, and quotes that patsub replacement produced as
            // DATA (array6.sub ${a[@]/#/-iname '"}) would be re-stripped as
            // syntax here.
            let compound_paren_value = value.starts_with('(') && value.ends_with(')');
            // GNU subst.c:4807 dequote_word only removes quote syntax from the
            // original word, not quotes introduced by parameter expansion
            // (those are CTLESC-protected). A bare `"` or `'` in the expanded
            // value that came from ${arr[0x0022]} (whose value is `"`) is DATA,
            // not syntax. Only strip when the original word carried quote
            // syntax (e.g. `v=${IFS+'}'z}` stores `}z`).
            let stripped = if !compound_paren_value
                && expanded_value.contains(['\'', '"'])
                && word_level_quote_syntax(&hoisted_value)
                && !contains_command_substitution_payload(&expanded_value)
            {
                std::borrow::Cow::Owned(crate::lexer::remove_shell_quotes(&expanded_value))
            } else {
                // cow_replace discipline: the no-quote case borrows instead
                // of cloning the expanded value (GNU dequote_word walks in
                // place; nothing is removed).
                std::borrow::Cow::Borrowed(expanded_value.as_str())
            };
            // GNU parse.y:5368-5397 read_token_word: a backslash outside any
            // quote removes itself and keeps the next char literal. In a
            // compound assignment, the backslash is part of the element
            // token structure and must survive for split_storage_words to
            // recognize it (unicode1.sub [0x0020]=\ stores a space, not an
            // empty element). unescape_remaining_shell_escapes would strip
            // the backslash from `\ `, turning it into a bare space that
            // the storage tokenizer treats as a field separator.
            let unescaped = if compound_paren_value {
                stripped
            } else {
                // GNU subst.c:4807 dequote_word runs on the stored
                // assignment value: CTLESC carriers the expansion put in
                // front of quoted glob metacharacters (e.g. the `\*` in
                // `v=${x:+a\*b}`) are dropped because an assignment value
                // never undergoes pathname expansion (rubash#209), and the
                // IFS_GLUE sentinel has no meaning once the value no longer
                // field-splits. Backslashes that came OUT of a parameter
                // expansion (ASSIGN_EXPANSION_BACKSLASH) are data — GNU's
                // add_quoted_string CTLESC-protected them, so the unescape
                // pass above never saw them as `\` (rubash#218) — restore
                // them to real backslashes here. Nested single-expression
                // chain keeps every Cow's source alive to the end of the
                // statement, so a marker-free value borrows all the way
                // through with zero intermediate copies.
                let unescaped = unescape_remaining_shell_escapes_cow(&stripped);
                let unescaped = crate::executor::markers::dequote_ctlesc_pairs_cow(&unescaped);
                let unescaped = crate::executor::markers::cow_replace(
                    &unescaped,
                    crate::executor::markers::IFS_GLUE_STR,
                    "",
                );
                let unescaped = crate::executor::markers::restore_bare_sentinels(
                    &unescaped,
                    &[(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\")],
                );
                // rubash#3663: restore the lexer's DATA_BACKSLASH carrier
                // only AFTER the unescape pass above. The carrier is the
                // decoded form of a source `\\`, i.e. data, not escape
                // syntax — restoring it in the walker tail handed this pass
                // a raw `\` it folded as a source escape, so `x=a\\*e`
                // stored `a*e` (and `x=a\\?b` stored `a?b`) while `\\[`
                // and `\\b` survived only because `[`/`b` are outside the
                // pass's escape set. GNU's dequote_string (subst.c:4807)
                // strips only CTLESC bytes, so a literal `\` in the
                // expanded value is never re-read as an escape; this is
                // the same defer-and-restore-later discipline rubash#3088
                // established for the operator-word walker. The restore
                // rides the pair-aware helper (not a blind cow_replace)
                // because the marker lint requires it; a bare U+0014 here
                // is the carrier by construction (ANSI-C bytes arrive as
                // U+E000 pairs, never as a bare U+0014).
                crate::executor::markers::restore_bare_sentinels(
                    &unescaped,
                    &[(crate::executor::markers::DATA_BACKSLASH, "\\")],
                )
                .into()
            };
            // Final data-marker restores, one E400-aware scan: every
            // sentinel is registry-zone, so a typed `$'\uE301'`..`$'\uE306'`
            // arriving as the escaped member of an E400 pair is user data
            // and only BARE carriers restore (rubash#840).
            crate::executor::markers::restore_bare_sentinels(
                &unescaped,
                &[
                    (crate::executor::markers::ASSIGN_DATA_SQUOTE, "'"),
                    (crate::executor::markers::ASSIGN_DATA_DQUOTE, "\""),
                    (crate::executor::markers::ASSIGN_DATA_BACKTICK, "\\`"),
                    (crate::executor::markers::ASSIGN_ESCAPED_DQUOTE, "\\\""),
                    (crate::executor::markers::ASSIGN_ESCAPED_SQUOTE, "\\'"),
                    (crate::executor::markers::ASSIGN_ESCAPED_BACKSLASH, "\\\\"),
                ],
            )
        };
        let mut expanded = decode_command_substitution_payload(&expanded);
        if rhs_has_procsub_text {
            if let Ok(materialized) = self.materialize_assignment_process_substitutions(&expanded) {
                expanded = materialized;
            }
        }
        if value.starts_with('(') && value.ends_with(')') {
            if compound_assignment {
                return format!("{COMPOUND_ASSIGNMENT_MARKER}{expanded}");
            }
            return expanded;
        }
        if value.contains('=') {
            return expanded;
        }

        if quoted {
            return expanded;
        }

        // GNU subst.c: expand_word_internal applies tilde expansion to the
        // RAW word before parameter expansion. A tilde that comes from
        // ${param} expansion is never re-expanded (unicode1.sub: EChar=${Array[0x7e]}
        // where the value is "~" must stay literal). GNU expands `~` at the
        // start of the RHS and after every `:` in an assignment value
        // (subst.c:11410-11460 internal_tilde + assignoff tracking).
        if !tilde_first
            && !expanded.contains('=')
            && tilde_expand::assignment_value_needs_tilde_expansion(value, true)
        {
            self.expand_assignment_tilde(&expanded)
        } else {
            expanded
        }
    }
}
