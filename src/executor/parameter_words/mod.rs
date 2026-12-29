use super::*;
use crate::executor::markers::STORAGE_WORD_PREFIX;

mod quote_helpers;

use quote_helpers::*;
pub(in crate::executor) use quote_helpers::{
    decode_double_quotes_in_quoted_parameter_word, dequote_stored_parameter_value,
    restore_deferred_operator_backslashes, unescape_parameter_operator_result,
};

/// The RUBASH_TRACE_APPAE debug switch is fixed for the process lifetime,
/// so read it once (same contract as trace_stdio_write's cached switch): a
/// raw std::env::var_os per `${...}` walker tail took the std::env lock and
/// scanned the environment on every parameter expansion in every loop
/// (rubash#437 measured the same pattern at 122ns/call missing / 1.2us
/// present on Windows).
fn apfae_trace_enabled() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("RUBASH_TRACE_APPAE").is_some())
}

thread_local! {
    /// Depth pool of synthetic `${name}` words for
    /// [`Executor::expand_braced_parameter_fragment_in_word`]. One buffer is
    /// live per nesting level, so sibling fragments reuse the same allocation
    /// and a nested fragment only allocates while an outer buffer is checked
    /// out. See that function for the GNU anchor.
    static SYNTHETIC_FRAGMENT_WORD: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Check out a synthetic-`${...}` buffer from the depth pool (see above).
/// The caller fills it, expands through it, and returns it via
/// [`recycle_synthetic_fragment_word`]; buffers are returned to the pool on
/// every path so a nested fragment only allocates while an outer buffer is
/// checked out.
pub(in crate::executor) fn pop_synthetic_fragment_word() -> String {
    SYNTHETIC_FRAGMENT_WORD
        .with(|pool| pool.borrow_mut().pop())
        .unwrap_or_default()
}

/// Return a buffer checked out via [`pop_synthetic_fragment_word`].
pub(in crate::executor) fn recycle_synthetic_fragment_word(word: String) {
    SYNTHETIC_FRAGMENT_WORD.with(|pool| pool.borrow_mut().push(word));
}

/// The EAGER secondary texts of a `${...}` body (rubash#1588): the
/// spans GNU expands while computing the fragment's own value, before
/// and regardless of the operator outcome — the leading name's
/// subscript, a substring's offset and length texts, and the pattern
/// (and replacement) texts of the trim / patsub / case-modification
/// operators. An operator's WORD (`:-`, `=`, `:?`, ...) is NOT eager:
/// it expands only when the operator selects it (rubash#1564), so it
/// is deliberately absent here. Extraction mirrors the value side's
/// own parsers (split_top_level_colon, parse_parameter_replacement,
/// parse_parameter_case_mod) so the apply view cannot drift from the
/// value view.
fn secondary_assignment_texts(inner: &str) -> Vec<&str> {
    // Both consumers only visit nested assignment fragments. No eager
    // span can introduce bytes absent from the enclosing source. Keep
    // lazy operator words out of this pass (subst.c:10346-10438).
    if !inner.contains('=') || !inner.contains("${") {
        return Vec::new();
    }
    let mut texts = Vec::new();
    // The leading name ends at the earliest top-level operator: every
    // operator split is tried and the shortest left-hand side wins
    // (string_extract, subst.c:9805, stops at the first operator
    // character outside a subscript).
    fn shorter<'a>(current: &'a str, candidate: &'a str) -> &'a str {
        if candidate.len() < current.len() {
            candidate
        } else {
            current
        }
    }
    let mut name = inner;
    for op in [":-", ":+", ":=", ":?", "##", "%%"] {
        if let Some((lhs, _)) =
            super::expand_braced_ops::split_once_outside_subscript_str(inner, op)
        {
            name = shorter(name, lhs);
        }
    }
    for op in ['-', '+', '=', '?', '#', '%'] {
        if let Some((lhs, _)) = super::expand_braced_ops::split_once_outside_subscript(inner, op) {
            name = shorter(name, lhs);
        }
    }
    if let Some((lhs, _, _, _)) = super::parameter_ops::parse_parameter_replacement(inner) {
        name = shorter(name, lhs);
    }
    if let Some((lhs, _, _)) = super::parameter_case::parse_parameter_case_mod(inner) {
        name = shorter(name, lhs);
    }
    let (colon_name, colon_rest, has_colon) = super::parameter_core::split_top_level_colon(inner);
    if has_colon {
        name = shorter(name, colon_name.trim_end());
    }
    // Subscript of the leading name (a `#` length prefix or `!`
    // indirect prefix may precede the name proper).
    for candidate in [
        name,
        name.strip_prefix('#').unwrap_or(name),
        name.strip_prefix('!').unwrap_or(name),
    ] {
        if let Some((_, subscript)) = parse_array_subscript(candidate) {
            texts.push(subscript);
            break;
        }
    }
    let rest = &inner[name.len()..];
    if rest.starts_with('/') {
        // Patsub: pattern and replacement are both eager.
        if let Some((_, pattern, replacement, _)) =
            super::parameter_ops::parse_parameter_replacement(inner)
        {
            texts.push(pattern);
            texts.push(replacement);
        }
    } else if rest.starts_with(['^', ',', '~']) {
        if let Some((_, _, pattern)) = super::parameter_case::parse_parameter_case_mod(inner) {
            texts.push(pattern);
        }
    } else if rest.starts_with("##") || rest.starts_with("%%") {
        texts.push(&rest[2..]);
    } else if rest.starts_with(['#', '%']) {
        texts.push(&rest[1..]);
    } else if has_colon
        && !matches!(colon_rest.chars().next(), Some('=' | '+' | '?'))
        && !colon_rest.starts_with('-')
        && !colon_name.trim_end().is_empty()
        && !colon_name
            .trim_end()
            .chars()
            .any(|c| matches!(c, '/' | '%' | '^' | ',' | '~'))
        && crate::executor::parameter_ops::is_parameter_error_name(colon_name.trim_end())
    {
        // Substring: offset and length texts are arithmetic-expanded
        // eagerly (same admission as parse_parameter_substring).
        let (offset, length, has_length) = super::parameter_core::split_top_level_colon(colon_rest);
        texts.push(offset);
        if has_length {
            texts.push(length);
        }
    }
    texts
}

/// The assignment targets bound through a body's eager secondary
/// texts (rubash#1588) — the #1169 freeze must cover these too, since
/// the pre-scan now applies them before the word's real pass.
fn secondary_assignment_targets<'a>(texts: &[&'a str]) -> Vec<&'a str> {
    fn collect<'a>(text: &'a str, out: &mut Vec<&'a str>) {
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            let after = &rest[start + 2..];
            let Some(end) = matching_parameter_brace(after) else {
                break;
            };
            let nested = &after[..end];
            if let Some(target) = parameter_assignment_target(nested) {
                out.push(target);
            }
            for text in secondary_assignment_texts(nested) {
                collect(text, out);
            }
            rest = &after[end + 1..];
        }
    }
    let mut targets = Vec::new();
    for &text in texts {
        collect(text, &mut targets);
    }
    targets
}

/// The variable a `${...}` body assigns through a top-level `:=` or `=`
/// operator (base name, subscript stripped), when it is a plain shell
/// name — the target whose later assignment can leak into earlier
/// fragments of the same word (rubash#1169).
fn parameter_assignment_target(inner: &str) -> Option<&str> {
    // rubash#1960: the `:=` split's left-hand side is not always the
    // target — in `${v=x:=y}` the first operator is `=` and the `:=`
    // is word text, so a `:=` candidate whose base is not a shell name
    // falls through to the `=` split instead of reporting no target.
    for (name, _word) in [
        super::expand_braced_ops::split_once_outside_subscript_str(inner, ":="),
        super::expand_braced_ops::split_once_outside_subscript(inner, '='),
    ]
    .into_iter()
    .flatten()
    {
        let base = name.split('[').next().unwrap_or(name);
        if is_shell_name(base) {
            return Some(base);
        }
    }
    None
}

/// Whether `word` carries a top-level `${...}` fragment that assigns —
/// through a top-level `=`/`:=` or an eager secondary text (subscript /
/// substring / pattern spans), the same targets the assignment pre-scan
/// in `apply_parameter_assignment_expansions_in_word` hoists
/// (rubash#1169). Command-substitution bodies are skipped: their
/// assignments belong to the child context, exactly as the pre-scan
/// skips them. The quoted reroutes added for rubash#4004 consult this:
/// a word with an assignment fragment keeps the master's routing,
/// because the #1169 freeze/apply machinery keys on those routes — a
/// quoted-entry render bypasses the frozen-fragment consult, so an
/// earlier fragment would read the post-assignment value
/// (issue3045's `case_subject_left_to_right_freeze`).
pub(in crate::executor) fn word_has_assignment_fragment(word: &str) -> bool {
    if !word.contains('=') {
        return false;
    }
    let mut quotes = WordPrefixScanner::new(word.starts_with(STORAGE_WORD_PREFIX));
    let mut consumed = 0usize;
    while let Some(rel) = word[consumed..].find("${") {
        let start = consumed + rel;
        let (_, inside_cs) = quotes.scan(&word[..start]);
        let body_start = start + 2;
        let Some(end) = matching_parameter_brace(&word[body_start..]) else {
            break;
        };
        if inside_cs {
            consumed = body_start + end + 1;
            continue;
        }
        let inner = &word[body_start..body_start + end];
        if parameter_assignment_target(inner).is_some()
            || !secondary_assignment_targets(&secondary_assignment_texts(inner)).is_empty()
        {
            return true;
        }
        consumed = body_start + end + 1;
    }
    false
}

/// Whether `name` — the left-hand side of a top-level `=`/`:=` split of
/// a `${...}` body — is syntactically an assignment target: a plain shell
/// name, a subscripted name (`name[sub]`, the admission
/// apply_array_element_parameter_assignment itself uses), or either form
/// behind the `!` indirect prefix. GNU parameter_brace_expand
/// (subst.c:9777) extracts the parameter name first and dispatches on the
/// FIRST operator character (subst.c:9886-9917), so an `=`/`:=` that sits
/// inside another operator's word is word text, never an assignment
/// operator: in `${a:-x=...}` the body's operator is `:-` and the `x=`
/// segment is literal default-word text. The pre-scan's split finds that
/// `=` anyway; without this form check it expanded the split's "value" —
/// the rest of the default word, nested fragment included — as if
/// applying a bind, then discarded it when every apply arm rejected the
/// name. That phantom evaluation ran side effects GNU never runs (the
/// word expands only when its operator selects it, subst.c:7663
/// parameter_brace_expand_word) and recurred at every nesting level,
/// multiplying the inner expansion into the rubash#1953 exponential.
fn parameter_assignment_target_form(name: &str) -> bool {
    let bare = name.strip_prefix('!').unwrap_or(name);
    if is_shell_name(bare) {
        return true;
    }
    if matches!(parse_array_subscript(bare), Some((base, _)) if is_shell_name(base)) {
        return true;
    }
    // GNU parameter_brace_expand_rhs with an indirect parameter binds the
    // parameter the SOURCE VALUE names (subst.c:8529 get_var_and_type ->
    // parameter_brace_find_indir, subst.c:8151 bind_variable), so a
    // positional/special source is an assignment form too:
    // `${!0:=d}` binds the parameter $0 names (rubash#3784).
    name.starts_with('!')
        && (!bare.is_empty() && bare.chars().all(|c| c.is_ascii_digit())
            || matches!(bare, "#" | "?" | "@" | "*"))
}

/// Whether a `${...}` body is side-effect-free to evaluate during the
/// assignment pre-scan: no command substitution and no backticks, and
/// not a bad-substitution shape whose diagnostic must stay with the
/// real pass (rubash#1169 freeze admission). `$((...))` arithmetic is
/// admitted only when it plainly carries no side effect: no `++`/`--`
/// and no `=` anywhere (which also excludes assignment expressions;
/// comparison `==` is excluded too, conservatively).
fn fragment_is_pure(inner: &str) -> bool {
    if inner.contains('`') {
        return false;
    }
    if inner.contains("$(") {
        let comsubs = inner.matches("$(").count();
        let ariths = inner.matches("$((").count();
        if comsubs != ariths || inner.contains("++") || inner.contains("--") || inner.contains('=')
        {
            return false;
        }
        // An assignment operator in the body itself (`${v:=...}` as the
        // frozen candidate) is handled by the `:=` memo, not the freeze.
        if super::expand_braced_ops::split_once_outside_subscript_str(inner, ":=").is_some()
            || super::expand_braced_ops::split_once_outside_subscript(inner, '=').is_some()
        {
            return false;
        }
    }
    !super::expand_word::braced_name_is_bad_substitution(inner)
        && !super::expand_word::braced_name_ends_on_quote(inner)
}

/// Whether a `${...}` body reads variable `var`: as its subject
/// (`${var}`, `${var:-...}`, `${var[...]}`, `${!var...}`, `${#var}`), or
/// as a nested `$var` / `${var...}` expansion in its word part
/// (rubash#1169 freeze admission).
fn fragment_references_var(inner: &str, var: &str) -> bool {
    let is_name_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut subject = inner;
    if let Some(rest) = subject.strip_prefix('!') {
        subject = rest;
    } else if let Some(rest) = subject.strip_prefix('#') {
        // `${#var}` length form; `${#}`/`${#@}` are special parameters.
        if rest
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        {
            subject = rest;
        }
    }
    if let Some(rest) = subject.strip_prefix(var) {
        if rest.is_empty() || !rest.chars().next().is_some_and(is_name_char) {
            return true;
        }
    }
    // Nested reads anywhere in the body (`${x:-$var}`, `${x:-${var}}`).
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let mut j = i + 1;
            if bytes.get(j) == Some(&b'{') {
                j += 1;
            }
            if inner[j..].starts_with(var) {
                let after = inner[j + var.len()..].chars().next();
                if after.is_none() || !after.is_some_and(is_name_char) {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

/// Whether a `${...}` body's expansion consults IFS even though it does
/// not textually name it: positional/array list expansions. GNU evaluates
/// a word's fragments strictly left-to-right, so a mid-word `${IFS=}` /
/// `${IFS:=-}` bind only affects fragments AFTER it (subst.c:9777
/// parameter_brace_expand → `case '='`); the assignment pre-scan hoists
/// the bind ahead of the whole word, and the rubash#1169 freeze must
/// cover these fragments exactly like a textual `$IFS` read
/// (dollar-star7.sub: `${*}${IFS=}${*}${IFS:=-}"${*}"` — the first `${*}`
/// renders under the unset IFS, the second under the set-null IFS).
fn fragment_depends_on_ifs(inner: &str) -> bool {
    // `${*}`/`${@}` subjects (after a `!` indirection prefix) join and
    // protect elements on the live IFS. `${#*}`/`${#@}` are COUNTS — the
    // `#` subject arm does not consult IFS.
    let mut subject = inner;
    if let Some(rest) = subject.strip_prefix('!') {
        subject = rest;
    }
    if matches!(subject.chars().next(), Some('*' | '@')) {
        return true;
    }
    // `name[@]`/`name[*]` array-list subscripts anywhere in the body
    // (subject or nested expansion word) expand per IFS join/split.
    if inner.contains("[@]") || inner.contains("[*]") {
        return true;
    }
    // Nested bare `$*`/`$@`/`${*}`/`${@}` inside the body.
    let bytes = inner.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        if bytes[i] == b'$' {
            match bytes[i + 1] {
                b'*' | b'@' => return true,
                b'{' if matches!(bytes.get(i + 2), Some(b'*' | b'@')) => return true,
                _ => {}
            }
        }
    }
    false
}

impl Executor {
    pub(in crate::executor) fn expand_parameter_word(&self, word: &str) -> String {
        // TODO(subst.c/parse.y): The `word` half of ${parameter:-word},
        // ${parameter:=word}, and ${parameter+word} has quote-aware expansion
        // flags. This covers tilde2.tests while the lexer still discards most
        // quote state.
        //
        // GNU subst.c:4462 expand_string_for_rhs (quoted == 0) +
        // posixexp2 37: whitespace that was quoted inside the rhs keeps its
        // quoted status through field splitting. The protect-ifs walk is the
        // designated engine (it marks quoted whitespace with the \x1c
        // sentinel while bare spaces stay splittable); the plain walk lost
        // that distinction and made `a=(${v:-"a b"})` two elements where GNU
        // stores ONE (rubash#212; arrayfunc.c:610 expand_words_no_vars
        // splits only unquoted expansion whitespace).
        // rubash#3088: the walk also carries expansion-result and
        // single-quoted-span backslashes as U+E30D (see
        // expand_embedded_parameters_protect_ifs_and_data); the final
        // unescape below must not fold them as source escapes, so the
        // carrier is restored after it.
        let assign_rhs = self.inside_assignment_rhs.get()
            || super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
        let ifs_is_null = self
            .shell_state
            .env_vars
            .get("IFS")
            .is_some_and(|ifs| ifs.is_empty());
        let clear_nosplit = !assign_rhs
            && ifs_is_null
            && !crate::executor::expand_word::extquote_name_quoted_context();
        let expanded =
            crate::executor::expand_word::with_pending_diagnostic_raw(word, false, || {
                if clear_nosplit {
                    super::expand_braced_replacement::without_no_split_dollar_star(|| {
                        self.expand_embedded_parameters_protect_ifs_and_data(word)
                    })
                } else {
                    self.expand_embedded_parameters_protect_ifs_and_data(word)
                }
            });
        // GNU subst.c:4807 dequote_string: quote removal ran inside the
        // expansion pass, so `'`/`"` left in its output are
        // expansion-produced data, not syntax. Mark them \x17/\x18 before
        // decode_parameter_word_quotes, whose quote rules would otherwise
        // re-read a data `"` as an opener and drop it plus everything after
        // (array6.sub: `X${dbg-'x"'}Y` -> `Ax"Y`, not `AxY`).
        let expanded = expanded
            .replace('"', crate::executor::markers::DATA_DQUOTE_STR)
            .replace('\'', crate::executor::markers::DATA_SQUOTE_STR);
        // GNU subst.c:4462 expand_string_for_rhs with quoted == 0 runs the
        // rhs through expand_word_internal, whose unquoted backslash branch
        // (subst.c:11671-11674) consumes the backslash before ANY character
        // — CTLESC + c for the glob-metacharacter class, the plain char
        // otherwise (`${x:+a\qb}` is `aqb`; rubash#209). The former
        // admission-list unescape kept `\@`/`\q` pairs outside the
        // whole-word argument position.
        let expanded = unescape_unquoted_rhs_escapes(
            &decode_parameter_word_quotes(&expanded),
            self.current_ifs(),
        );
        let expanded = restore_deferred_operator_backslashes(&expanded);
        let expanded = self.expand_operand_tilde(word, expanded);
        // GNU subst.c:12123 + :12153 expand_word_internal end-of-word:
        // when the rhs word's expansion produced a $@-family word list
        // (has_dollar_at), the assembled istring is list_string'd over
        // the ambient IFS and the surviving words are rejoined through
        // string_list_dollar_star (subst.c:2902, ifs[0] separators,
        // each element's own protection kept). That is what lets an
        // empty "$@" contribute NOTHING (affixes glue together:
        // `Q${q- "$@" }W` -> `QW`), and glues edge text onto the
        // boundary elements (`A${q- "$@" }B` -> `Ap`,`q r`,`rB`).
        // subst.c:12074 W_ASSIGNRHS keeps the istring verbatim instead
        // (`x=${q- "$@" }` stores ` p q r `) — inside_assignment_rhs
        // is that flag here.
        if !self.inside_assignment_rhs.get() && rhs_expansion_has_dollar_at(word) {
            let ifs = self.shell_state.env_vars.get("IFS").map(String::as_str);
            let joiner: String = ifs
                .and_then(|ifs| ifs.chars().next())
                .unwrap_or(' ')
                .to_string();
            split_operator_rhs_fields(&expanded, ifs).join(&joiner)
        } else {
            expanded
        }
    }

    /// GNU expand_string_for_rhs (subst.c:4489): when unquoted, not `op == '='`,
    /// and IFS is set-but-null, `expand_no_split_dollar_star` is cleared so
    /// `${x:-$*}` takes the interp-888 `' '`-join instead of inheriting an
    /// enclosing conditional/pattern no-split flag.
    fn expand_unquoted_operator_rhs_mut(&mut self, word: &str) -> String {
        let assign_rhs = self.inside_assignment_rhs.get()
            || super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
        let ifs_is_null = self
            .shell_state
            .env_vars
            .get("IFS")
            .is_some_and(|ifs| ifs.is_empty());
        if !assign_rhs && ifs_is_null {
            super::expand_braced_replacement::without_no_split_dollar_star(|| {
                self.expand_embedded_parameters_alternate_mut(word)
            })
        } else {
            self.expand_embedded_parameters_alternate_mut(word)
        }
    }

    // Alternate word of the `-`/`+`/`:-`/`:+` operators. GNU expands the
    // rhs like an unquoted word (subst.c parameter_brace_expand_rhs with
    // quoted == 0) while keeping quoted/escaped whitespace out of field
    // splitting (posixexp2 37). The walk-time variant in
    // expand_embedded_parameters_alternate_mut applies Unquoted quote
    // removal, the whitespace sentinel, and unquoted backslash rules in
    // one pass, so expansions inside quoted regions see the quote state
    // and their own whitespace stays protected (more-exp ${B:-"$A"}).
    pub(in crate::executor) fn expand_alternate_parameter_word(&mut self, word: &str) -> String {
        let expanded =
            crate::executor::expand_word::with_pending_diagnostic_raw(word, false, || {
                self.expand_unquoted_operator_rhs_mut(word)
            });
        let expanded = self.expand_operand_tilde(word, expanded);
        // Same subst.c:12123/12153 has_dollar_at rejoin as
        // expand_parameter_word; W_ASSIGNRHS keeps the verbatim string.
        if !self.inside_assignment_rhs.get() && rhs_expansion_has_dollar_at(word) {
            let ifs = self.shell_state.env_vars.get("IFS").map(String::as_str);
            let joiner: String = ifs
                .and_then(|ifs| ifs.chars().next())
                .unwrap_or(' ')
                .to_string();
            split_operator_rhs_fields(&expanded, ifs).join(&joiner)
        } else {
            expanded
        }
    }

    pub(in crate::executor) fn expand_parameter_word_mut(&mut self, word: &str) -> String {
        // GNU subst.c:4462 expand_string_for_rhs with quoted == 0 (the
        // `=`/`:=` rhs on an assignment RHS is the same unquoted-rhs
        // expansion): the alternate-rhs walker resolves backslashes for ANY
        // character in one pass, CTLESC-quotes the glob-metachar class, and
        // IFS-glues escaped whitespace — a final text unescape cannot
        // distinguish a source `\X` from a `\` the generic walker already
        // collapsed out of `\\` (rubash#209: `${z=a\\b}` stores `a\b`,
        // `${z=a\@b}` stores `a@b`).
        let expanded =
            crate::executor::expand_word::with_pending_diagnostic_raw(word, false, || {
                self.expand_unquoted_operator_rhs_mut(word)
            });
        self.expand_operand_tilde(word, expanded)
    }

    /// GNU subst.c pos_params (3745) + string_list_pos_params (3030):
    // GNU subst.c:9050 parameter_brace_substring returns the raw
    // string_list_pos_params (:3030) join for unquoted assignment '*'
    // slices. remove_quoted_nulls (:4994) and dequote_string (:4807)
    // then consume CTLNUL and CTLESC. Quoted slices and '@' are already
    // protected, as are the unsliced parameters.
    fn dequote_star_slice(&self, name: &str, value: String) -> String {
        if !value.contains(['\x01', '\x7f'])
            || !(name == "*" || matches!(parse_array_subscript(name), Some((_, "*"))))
            || crate::executor::expand_word::extquote_name_quoted_context()
            || !(self.inside_assignment_rhs.get()
                || super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get())
                || super::expand_braced_replacement::NO_SPLIT_DOLLAR_STAR.with(|f| f.get()))
        {
            return value;
        }
        let mut out = String::with_capacity(value.len());
        let mut chars = value.chars();
        while let Some(c) = chars.next() {
            match c {
                '\x01' => out.push(chars.next().unwrap_or(c)),
                '\x7f' => {}
                _ => out.push(c),
            }
        }
        out
    }

    /// `${*:offset:length}` selects a range of positional parameters and
    /// joins them with IFS[0] (string_list_dollar_star, subst.c:2902),
    /// while `${@:offset:length}` joins with a space (string_list). The
    /// offset==0 case prepends $0 (dollar_vars[0]) per pos_params:3759.
    /// expand_braced_substring_parameter always joins with a space, so
    /// intercept `*`/`@` here to apply the correct separator.
    fn expand_star_at_substring(
        &self,
        var_name: &str,
        offset: isize,
        length: Option<isize>,
    ) -> String {
        let selected = positional_parameter_substring_with_zero(
            self.shell_state.positional_window(),
            &self.script_name_value(),
            offset,
            length,
        );
        if var_name == "*" {
            let ifs = self
                .shell_state
                .env_vars
                .get("IFS")
                .cloned()
                .unwrap_or_else(|| " \t\n".to_string());
            match ifs.chars().next() {
                Some(separator) => selected.join(&separator.to_string()),
                None => selected.concat(),
            }
        } else {
            selected.join(" ")
        }
    }

    /// GNU subst.c:9990-9993 + param_expand: for a list operand
    /// (`name[@]`, `name[*]`, `@`, `*`) the `-`/`:-`/`+`/`:+` set/null test
    /// applies to the operand's string form — string_list_dollar_at joins
    /// [@]/@ with " ", string_list_dollar_star joins [*]/* with IFS[0] — so
    /// `"<${A[*]:-X}>"` under IFS='' with A=('' '') joins to "" and yields
    /// `X`, while `"${A[@]:-Y}"` joins to " " and expands (array22.sub).
    /// Returns Some((joined_word, non_empty)) for list operands.
    fn list_operand_joined_word(&self, var_name: &str) -> Option<(String, bool)> {
        let (values, is_at) = self.braced_operator_list_values(var_name)?;
        let separator = if is_at {
            " ".to_string()
        } else {
            self.ifs_first_char_separator()
        };
        let non_empty = !values.is_empty();
        Some((values.join(&separator), non_empty))
    }

    /// Quoted-operator-word expansion with expansion-result backslash
    /// protection (rubash#3088): the `&self` quoted chain's operator arms
    /// (`:-`/`:+`/`-`/`+`, for regular and list-operand names alike)
    /// expand the alternate word with the data-protecting non-mut walk
    /// and restore the carrier after the double-quote unescape, so a
    /// `$y` result's backslashes survive it (GNU subst.c:4773
    /// quote_string CTLESC-protects expansion results; subst.c:4807
    /// dequote_string strips only CTLESC). Live source escapes still
    /// resolve in the pass — the walk's fall-through backslash arm stays
    /// unprotected, so source `\}` still folds to `}`.
    fn expand_quoted_operator_word_protected(&self, word: &str) -> String {
        restore_deferred_operator_backslashes(&unescape_parameter_operator_result(
            &self.expand_embedded_parameters_protect_data_double_quoted(
                &decode_double_quotes_in_quoted_parameter_word(
                    word,
                    self.posix_mode_enabled(),
                    false,
                ),
            ),
            SubstitutionQuoteContext::DoubleQuoted,
            self.shell_state.env_vars.get("IFS").map(String::as_str),
        ))
    }

    /// Embedded-parameter walk for a word the lexer marked fully
    /// double-quoted (STORAGE_WORD_PREFIX, lexer/word.rs): quote removal
    /// stripped every `"` delimiter, so the walker's own in_double tracker
    /// never engages even though every character sits inside the
    /// double-quoted region. GNU expand_word_internal tracks
    /// per-character quote flags instead (subst.c:11639-11673 CTLESC /
    /// Q_DOUBLE_QUOTES), so re-enter the walk inside a synthetic
    /// `"..."` span: fragments then dispatch with in_double set — the
    /// same quoted bit the mutable walker passes as
    /// SubstitutionQuoteContext::DoubleQuoted (embedded_mutations.rs
    /// fragment_context), which routes the `${var op word}` RHS through
    /// the double-quoted expansion (subst.c:7982-7993
    /// parameter_brace_expand_rhs). Without it `"a b${W:-'}'}"` lost the
    /// quotes in the default word and produced `a b}` where GNU produces
    //  `a b'}'` (rubash#4004).
    fn expand_embedded_parameters_fully_quoted(&self, word: &str) -> String {
        let quoted = format!("\"{word}\"");
        self.expand_embedded_parameters(&quoted)
    }

    /// Fallback walk for a word that is not one whole `${...}` span:
    /// the fully-quoted re-entry above, unless the word carries an
    /// assignment fragment — those words keep the plain walk so the
    /// rubash#1169 freeze/apply machinery sees the master's routing
    /// (see `word_has_assignment_fragment`).
    fn expand_embedded_parameters_quote_aware(&self, word: &str) -> String {
        if word_has_assignment_fragment(word) {
            self.expand_embedded_parameters(word)
        } else {
            self.expand_embedded_parameters_fully_quoted(word)
        }
    }

    pub(in crate::executor) fn expand_quoted_parameter_word(&self, word: &str) -> String {
        // TODO(subst.c/parse.y): Quoted parameter expansion should carry
        // CTLESC/CTLQUOTEMARK state from the parser. This preserves the
        // tilde2.tests distinction that quoted default/alternate words do not
        // perform tilde expansion.
        let Some(name) = word
            .strip_prefix("${")
            .and_then(|word| word.strip_suffix('}'))
        else {
            return self.expand_embedded_parameters_quote_aware(word);
        };
        if !braced_parameter_spans_whole_word(word) {
            return self.expand_embedded_parameters_quote_aware(word);
        }

        // Plain indirect forms (`"${!ref}"`, `"${!arr[sub]}"`, `"${!arr[@]}"`)
        // carry no operator tail, so dispatch before the quoted operator chain.
        if let Some(indirect_name) = name.strip_prefix('!') {
            if is_shell_name(indirect_name)
                || Self::is_valid_indirect_array_reference(indirect_name)
            {
                if let Some(value) = self.expand_braced_special_or_indirect_parameter(name, false) {
                    return value;
                }
            }
        }

        // GNU subst.c:9777-9917 `parameter_brace_expand` dispatches on
        // the ONE character that ends the parameter name: `/` routes to
        // pattern substitution (`want_patsub`), and no operator character
        // inside the pattern or replacement is ever an operator candidate.
        // The unquoted chain (expand_braced_parameter_word) already claims
        // the replacement arm first; this quoted chain ran its operator
        // arms first, so a patsub body whose replacement carries an
        // operator character (`${foo/[/]-}`: the `-` in `]-`) was
        // misclaimed by the `-` arm, which re-read `foo/[/]` as an array
        // element and evaluated the `/` subscript arithmetically
        // (rubash#3022). Claim the replacement arm here first — it only
        // fires when the name head is immediately followed by `/`, so no
        // `:`/`=`/`+`/`-`/`?` operator body can be stolen, and it returns
        // None for unrecognized names.
        if let Some(value) = self.expand_braced_replacement_parameter(name) {
            return value;
        }

        if let Some((var_name, default)) =
            super::expand_braced_ops::split_once_outside_subscript_str(name, ":-")
        {
            if is_parameter_error_name(var_name) {
                if let Some((joined, _)) = self.list_operand_joined_word(var_name) {
                    if !joined.is_empty() {
                        return joined;
                    }
                    return self.expand_quoted_operator_word_protected(default);
                }
                return self
                    .parameter_operator_value(var_name)
                    .filter(|value| !value.is_empty())
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| self.expand_quoted_operator_word_protected(default));
            }
        }

        if let Some((var_name, alternate)) =
            super::expand_braced_ops::split_once_outside_subscript_str(name, ":+")
        {
            if is_parameter_error_name(var_name) {
                if let Some((joined, _)) = self.list_operand_joined_word(var_name) {
                    if !joined.is_empty() {
                        return self.expand_quoted_operator_word_protected(alternate);
                    }
                    return String::new();
                }
                if self
                    .parameter_operator_value(var_name)
                    .is_some_and(|value| !value.is_empty())
                {
                    return self.expand_quoted_operator_word_protected(alternate);
                }
                return String::new();
            }
        }

        if let Some((var_name, error_word)) =
            super::expand_braced_ops::split_once_outside_subscript_str(name, ":?")
        {
            if is_parameter_error_name(var_name) {
                if let Some(value) = self
                    .parameter_operator_value(var_name)
                    .filter(|value| !value.is_empty())
                {
                    return shell_safe_value(&value);
                }
                return self.expand_embedded_parameters(error_word);
            }
        }

        if let Some((var_name, error_word)) =
            super::expand_braced_ops::split_once_outside_subscript(name, '?')
        {
            // GNU subst.c parameter_brace_expand: `${#?}` is the length of
            // `$?`, not `$#` with the `?` error operator. Only the bare `#?`
            // form (no error word) is the length-of-special case; `${#?word}`
            // stays the `?` operator.
            if is_parameter_error_name(var_name) && !(var_name == "#" && error_word.is_empty()) {
                return self
                    .parameter_operator_value(var_name)
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| self.expand_embedded_parameters(error_word));
            }
        }

        if let Some((var_name, word)) =
            super::expand_braced_ops::split_once_outside_subscript_str(name, ":=")
        {
            if is_parameter_error_name(var_name) {
                return self
                    .parameter_operator_value(var_name)
                    .filter(|value| !value.is_empty())
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| self.expand_embedded_parameters(word));
            }
        }

        if let Some((var_name, word)) =
            super::expand_braced_ops::split_once_outside_subscript(name, '=')
        {
            if is_parameter_error_name(var_name) {
                return self
                    .parameter_operator_value(var_name)
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| {
                        if let Some(key) =
                            crate::executor::expand_braced_indices::sub_site_key(name)
                        {
                            if let Some(resolved) =
                                crate::executor::expand_braced_indices::assign_applied_lookup(&key)
                            {
                                return resolved;
                            }
                        }
                        self.expand_embedded_parameters(word)
                    });
            }
        }

        if let Some(((var_name, offset, length), writes)) =
            self.parse_parameter_substring_with_writes(name)
        {
            // rubash#3649: this parse's result is the expansion, so commit
            // its offset/length arithmetic writes.
            self.queue_pending_subscript_writes(writes);
            // `${#:offset}` / `${#?:0}` slice the special parameter value,
            // not a length expansion. expand_braced_substring_parameter does
            // not resolve special-parameter names, so fetch the value here.
            if is_special_parameter_name(var_name) || var_name.parse::<usize>().is_ok() {
                let value = self.expand_parameter_named_value(var_name);
                return parameter_substring(&value, offset, length);
            }
            let value = if matches!(var_name, "*" | "@") {
                self.expand_star_at_substring(var_name, offset, length)
            } else {
                self.expand_braced_substring_parameter(var_name, offset, length)
            };
            return self.dequote_star_slice(var_name, value);
        }

        if name.starts_with('#') && !hash_is_special_param_with_operator(name) {
            if let Some(value) = self.expand_braced_indexed_parameter(name) {
                return value;
            }
        }

        if let Some((array_name, _)) = parse_array_subscript(name) {
            // GNU valid_array_reference only treats NAME[...] as a subscript
            // when NAME is a valid identifier; pattern words like `z//[^;]`
            // or `z/#[^;][^;]` must not produce a spurious bad-array-
            // subscript diagnostic here (new-exp8.sub).
            if is_shell_name(array_name) {
                if let Some(value) = self.array_element_parameter_value(name) {
                    return shell_safe_value(&value);
                }
            }
        }

        if let Some(array_name) = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"))
            .filter(|array_name| is_shell_name(array_name))
        {
            // rubash#375: dynamic stack arrays join from the live view
            // (GNU: real ARRAY objects, variables.c INIT_DYNAMIC_VAR).
            if let Some(joined) = self.dynamic_array_joined(name) {
                return joined;
            }
            return self
                .parameter_array_storage(array_name)
                .map(|value| {
                    // Scalar base: one element, the whole string, joined
                    // with itself — never list storage re-parsed
                    // (rubash#755).
                    if self.parameter_is_array_variable(array_name) {
                        self.join_array_parameter_values(&value, name)
                    } else {
                        shell_safe_value(&value)
                    }
                })
                .unwrap_or_default();
        }

        if let Some((var_name, alternate)) =
            super::expand_braced_ops::split_once_outside_subscript(name, '+')
        {
            if is_parameter_error_name(var_name) {
                if let Some((_, non_empty)) = self.list_operand_joined_word(var_name) {
                    if non_empty {
                        return self.expand_quoted_operator_word_protected(alternate);
                    }
                    return String::new();
                }
                if self.parameter_operator_value(var_name).is_some() {
                    return self.expand_quoted_operator_word_protected(alternate);
                }
                return String::new();
            }
        }

        if let Some((var_name, default)) =
            super::expand_braced_ops::split_once_outside_subscript(name, '-')
        {
            if is_parameter_error_name(var_name) {
                if let Some((joined, non_empty)) = self.list_operand_joined_word(var_name) {
                    if non_empty {
                        return joined;
                    }
                    return self.expand_quoted_operator_word_protected(default);
                }
                return self
                    .parameter_operator_value(var_name)
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| self.expand_quoted_operator_word_protected(default));
            }
        }

        if let Some(value) =
            crate::executor::expand_word::with_extquote_name_quoted_context(true, || {
                self.expand_braced_pattern_or_transform_parameter(name, true)
            })
        {
            return value;
        }

        if let Some(value) = self.expand_braced_special_or_indirect_parameter(name, false) {
            return value;
        }

        self.expand_word(word)
    }

    /// Tilde-expand an expanded operand whose SOURCE starts with a bare `~`.
    /// GNU tests the word text before quote removal (subst.c:11497
    /// expand_word_internal, case '~'), so a quoted, escaped or
    /// expansion-produced `~` stays literal.
    fn expand_operand_tilde(&self, word: &str, expanded: String) -> String {
        if !word.starts_with('~') {
            return expanded;
        }
        tilde_expand::expand_assignment_tilde_value(&expanded, &self.shell_state.env_vars, false)
    }

    // GNU param_expand: the word of ${var-word}/${var:=word}/${var+word}/...
    // undergoes tilde expansion only in an unquoted expansion context and only
    // when the word itself starts bare (an explicitly quoted `~` stays
    // literal). Tilde applies at the word start, not after colons.
    fn tilde_expand_operator_word(&self, word: &str, context: SubstitutionQuoteContext) -> String {
        if !matches!(context, SubstitutionQuoteContext::Unquoted) {
            return word.to_string();
        }
        if word.starts_with('"') || word.starts_with('\'') || word.starts_with('\\') {
            return word.to_string();
        }
        tilde_expand::expand_assignment_tilde_value(word, &self.shell_state.env_vars, false)
    }

    /// GNU parameter_brace_expand_word (subst.c:7663): the `word` half of
    /// `${var op word}` is expanded under the word's own quote context. The
    /// double-quote sentence decode (slashify_in_quotes port) applies inside
    /// "${...}" and in here-document bodies (Q_HERE_DOCUMENT behaves like a
    /// dq context for ${} words); for an unquoted ${...} the rhs keeps its
    /// original
    /// quote syntax so the walker's quote removal strips it (`o=${x-' '}`
    /// stores a space; `${f-'$HOME'}` keeps `$HOME` unexpanded).
    fn decode_operator_word_for_context(
        &self,
        word: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        if matches!(
            context,
            SubstitutionQuoteContext::DoubleQuoted | SubstitutionQuoteContext::HereDocument
        ) {
            decode_double_quotes_in_quoted_parameter_word(
                word,
                self.posix_mode_enabled(),
                matches!(context, SubstitutionQuoteContext::HereDocument),
            )
        } else {
            word.to_string()
        }
    }

    /// GNU subst.c:4462 expand_string_for_rhs / 7663
    /// parameter_brace_expand_word: the `word` half of `${var op word}`
    /// expands under the word's own quote context. The UNQUOTED case is the
    /// alternate-rhs walker — the expand_string_for_rhs quoted==0 port with
    /// unquoted backslash rules for ANY character (subst.c:11671-11674: the
    /// escaped char is added, CTLESC-quoted for the glob-metachar class),
    /// IFS_GLUE for quoted/escaped whitespace, and single-pass resolution so
    /// a source `\\` becomes one literal `\` exactly once. A final
    /// text-level unescape cannot reproduce that: the generic walker
    /// pre-collapses `\\` to a bare `\` that is then indistinguishable from
    /// a source escape (`${v-foo\\bar}` is `foo\bar` while `${v-foo\bar}`
    /// is `foobar`), which is what kept `\@`/`\q` alive in assignment and
    /// fragment positions (rubash#209).
    fn expand_operator_rhs_for_context(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        let outer_dq = matches!(context, SubstitutionQuoteContext::DoubleQuoted);
        crate::executor::expand_word::with_pending_diagnostic_raw(word, outer_dq, || {
            if !matches!(context, SubstitutionQuoteContext::Unquoted) {
                // rubash#3088: the walk must NOT restore expansion-result
                // backslashes before the operator-result unescape below — it
                // would fold them as source escapes (subst.c:4773
                // quote_string CTLESC-protects expansion results; subst.c:4807
                // dequote_string strips only CTLESC). The walk defers both
                // carriers; the helper restores them after the pass.
                let unescaped = unescape_parameter_operator_result(
                    &self.expand_embedded_parameters_mut_with_context_no_restore(
                        &self.decode_operator_word_for_context(word, context),
                        context,
                    ),
                    context,
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                );
                return restore_deferred_operator_backslashes(&unescaped);
            }
            self.expand_unquoted_operator_rhs_mut(word)
        })
    }

    /// Resolve one `${...}` fragment collected by the embedded walker
    /// WITHOUT re-entering the whole word-expansion pipeline (rubash#281).
    ///
    /// GNU anchor — subst.c:11229 `expand_word_internal()` is a single pass
    /// over the word: its `${` arm calls `parameter_brace_expand`
    /// (subst.c:9777) inline, and only the fragment's own machinery runs;
    /// GNU never re-enters a fresh expand_word_internal over a synthetic
    /// `${...}` word. The old rubash reconstruction
    /// (`expand_word_mut_with_context(&format!("${{{name}}}"))`) re-ran the
    /// pipeline preamble per fragment — a fresh SubXpassFrame scope, the
    /// `:=`/`=` assignment pre-scan, the funsub and whole-word routing
    /// scans — which was 2.5M allocations on expansion-heavy probes
    /// (perf2 profile: ~58 allocs per `${}` fragment).
    ///
    /// Equivalence admission (rubash#117 whitelist — each condition proves
    /// one preamble step of `expand_word_mut_with_context` is a no-op for
    /// the synthetic `${name}` word, so its routing lands on
    /// `expand_quoted_parameter_word_mut(synthetic, context)`, the exact
    /// call made here):
    ///
    /// - `name` contains no `=`: both splits of
    ///   `apply_parameter_assignment_expansions_in_word`
    ///   (`split_once_outside_subscript_str(inner, ":=")` and
    ///   `split_once_outside_subscript(inner, '=')`) fail, so the pre-scan
    ///   assigns nothing. (`split_assignment_word` also cannot match: the
    ///   word begins with `$`, not a legal variable starter.)
    /// - `name` does not start with a funsub introducer (whitespace/`|`):
    ///   the synthetic word's only top-level `${` is not a current-shell
    ///   command substitution, so the funsub routing branch is not taken; a
    ///   funsub NESTED in the name is not top-level (the outer `${` counts
    ///   as an open brace) and reaches the same braced expander either way.
    /// - `braced_parameter_spans_whole_word(synthetic)`: the re-entry's
    ///   whole-word `${...}` routing applies; without the span the old path
    ///   fell through to later arms, so those shapes keep the full
    ///   re-entry.
    ///
    /// SubXpassFrame memo semantics: the skipped frame is the point of the
    /// change. The nested fragment's cross-pass entries now land in the
    /// ENCLOSING word's frame instead of a private one dropped on return.
    /// Keys are (word-context id, fragment path, text) and the walker's
    /// site guard has already extended the path with this fragment's
    /// ordinal, so sibling fragments cannot false-hit; a fragment re-probed
    /// by a later pass over the same word now HITS the memo — the memo's
    /// documented purpose (one `${}` evaluation per GNU
    /// parameter_brace_expand, subscript side effects included). The
    /// WordCtxGuard is kept so a walker entered without an active word
    /// context still keys its fragments exactly as before.
    pub(in crate::executor) fn expand_braced_parameter_fragment_in_word(
        &mut self,
        name: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        // Fall-through shapes (a `=` assignment-operator candidate, or a
        // funsub introducer `|`/whitespace) need the full pipeline; they
        // keep the allocating form because they are the rare arm.
        if name.contains('=')
            || name
                .chars()
                .next()
                .is_some_and(|first| first == '|' || first.is_whitespace())
        {
            return self.expand_word_mut_with_context(&format!("${{{name}}}"), context);
        }
        // GNU subst.c:11229 expand_word_internal runs parameter_brace_expand
        // inline on the SAME word buffer; the fragment re-entry needs a
        // standalone `${...}` string, so reuse one from the depth pool
        // instead of allocating per fragment. The buffer is returned to the
        // pool after the expansion, so a nested fragment (which re-enters
        // this function) only allocates while an outer buffer is live.
        let mut synthetic = pop_synthetic_fragment_word();
        synthetic.clear();
        synthetic.push_str("${");
        synthetic.push_str(name);
        synthetic.push('}');
        let result = if braced_parameter_spans_whole_word(&synthetic) {
            let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new_if_absent();
            self.expand_quoted_parameter_word_mut_routed(&synthetic, context, true)
        } else {
            self.expand_word_mut_with_context(&synthetic, context)
        };
        recycle_synthetic_fragment_word(synthetic);
        result
    }

    pub(in crate::executor) fn expand_quoted_parameter_word_mut(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        // Non-POSIX whole-word span, computed once here and threaded into
        // the routed body so the per-`${}`-fragment re-entry below can skip
        // its own scan (same string, same value).
        let spans_nonposix = braced_parameter_spans_whole_word(word);
        // Bash 5.3 (parser.h FUNSUB_CHAR): a whitespace-led `${ command; }` /
        // `${|command;}` word is a nofork command substitution, not a
        // parameter form. The operator split_once parsing below would treat
        // the body's first `=` as ${name=word} assignment syntax and expand
        // the rest of the body as literal text (comsub22.sub: a multi-line
        // funsub in double quotes printed the body instead of executing it).
        // Route the whole word through the embedded walker, which collects
        // the funsub span and executes it in the current shell. Nested
        // funsubs inside an outer parameter form stay on the operator path.
        if crate::executor::parameter_core::word_contains_current_shell_command_substitution(word)
            && crate::executor::parameter_core::funsub_span_is_top_level(word)
        {
            // Frame placement mirrors the routed body below: the whole-word
            // gate value decides, so a funsub word keeps the exact memo
            // scope the pre-split code provided (push-if-empty shares nested
            // `${}`s with the outer scope either way).
            let _memo_frame =
                spans_nonposix.then(crate::executor::expand_braced_indices::AepvMemoFrame::new);
            return self.expand_embedded_parameters_mut_with_context(word, context);
        }
        self.expand_quoted_parameter_word_mut_routed(word, context, spans_nonposix)
    }

    /// Routed body of [`Executor::expand_quoted_parameter_word_mut`] after
    /// the funsub scan. `spans_nonposix` MUST be
    /// `braced_parameter_spans_whole_word(word)` for this exact `word` (the
    /// outer entry just computed it; the fragment entry re-proved it on its
    /// identical synthetic word) — it feeds both the memo-frame gate and the
    /// non-POSIX span verdict below, so neither is re-scanned. Callers that
    /// reach here have proven the word carries no TOP-LEVEL funsub span:
    /// the outer entry ran the scan; the fragment entry's whitelist (see
    /// `expand_braced_parameter_fragment_in_word`) admits only a synthetic
    /// word whose sole top-level `${` is not a funsub introducer, and any
    /// `${...}` nested inside its name is enclosed by that outer `${`, so
    /// `funsub_span_is_top_level` is false either way and the routed arm
    /// runs. GNU subst.c:11229 runs the same inline parameter_brace_expand
    /// with no re-scan.
    pub(in crate::executor) fn expand_quoted_parameter_word_mut_routed(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
        spans_nonposix: bool,
    ) -> String {
        // The fragment's pattern / replacement sub-words are expanded
        // by the context-free embedded walker; record this fragment's
        // quote context so a nested `$'name'` there is judged by the
        // enclosing word's quoting, as GNU's read-time translation
        // judges it (rubash#2650). Recorded HERE, at the routed entry,
        // because fragment entries (the mutable walker's per-`${}`
        // dispatch, heredoc bodies included) reach the routed body
        // directly without passing the whole-word entry above.
        crate::executor::expand_word::with_extquote_name_quoted_context(
            matches!(
                context,
                SubstitutionQuoteContext::DoubleQuoted | SubstitutionQuoteContext::HereDocument
            ),
            || self.expand_quoted_parameter_word_mut_routed_body(word, context, spans_nonposix),
        )
    }

    fn expand_quoted_parameter_word_mut_routed_body(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
        spans_nonposix: bool,
    ) -> String {
        // GNU param_expand resolves one `${}` expansion once: memoize
        // array-element fetches for the duration of this word so repeated
        // helper-layer reads (operator set-checks, error probes) do not
        // re-run subscript side effects (AEPV_MEMO). Whole-word `\x1d`-marked
        // `${}` forms reach here without passing a walker `${` arm, so a
        // frame is needed at this entry — but only when the word is one
        // `${}` span; a multi-`${}` word must keep per-`${}` scoping, which
        // the walker's `${` arms provide (push-if-empty shares nested `${}`s
        // with the outer scope).
        let needs_aepv_memo =
            spans_nonposix && (word.as_bytes().contains(&b'[') || word.as_bytes().contains(&b'!'));
        let _memo_frame =
            needs_aepv_memo.then(crate::executor::expand_braced_indices::AepvMemoFrame::new);
        // In POSIX mode, a double-quoted `${...}` may close at a `}` inside
        // the apparent word when a single quote is literal (Interp 221).
        // Expand that braced head separately, then continue with the suffix.
        // rubash#1109 item 2: above compat 42 only — at <= 42 the quote
        // quotes again and the whole-word span below governs.
        if matches!(context, SubstitutionQuoteContext::DoubleQuoted)
            && self.posix_mode_enabled()
            && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 42
        {
            if let Some(rest) = word.strip_prefix("${") {
                if let Some(close) = matching_parameter_brace_in_context(rest, true, true) {
                    if close + 1 < rest.len() {
                        let braced_end = 2 + close + 1;
                        let head =
                            self.expand_quoted_parameter_word_mut(&word[..braced_end], context);
                        let tail = self.expand_embedded_parameters_mut_with_context(
                            &word[braced_end..],
                            context,
                        );
                        return format!("{head}{tail}");
                    }
                }
            }
        }

        let Some(name) = word
            .strip_prefix("${")
            .and_then(|word| word.strip_suffix('}'))
        else {
            return self.expand_embedded_parameters_mut_with_context(word, context);
        };
        // rubash#1109: this extraction assumed the final `}` closes, but
        // under the subst.c:1954 span rules (no posix+compat>42 literal
        // gate) a body ending inside an unterminated single-quote span
        // has NO closing brace in GNU — the extraction fails there.
        if matches!(
            context,
            SubstitutionQuoteContext::DoubleQuoted | SubstitutionQuoteContext::HereDocument
        ) && name.as_bytes().contains(&b'\'')
            && self.no_closing_brace_verdict(name, false, true, &format!("\"{word}\""))
        {
            return String::new();
        }
        // The whole-word span check must use the same quote rules the lexer
        // used to build the word. In POSIX mode inside double quotes the
        // Interp 221 big hammer closes `${...}` at the first `}` (single
        // quotes are literal), so a body with an unbalanced `'` such as
        // `${IFS+"'"x ~ x'}` still closes at the final `}`; the non-POSIX
        // scan leaves that `}` quote-hidden and mis-routes the word to the
        // embedded walker (posixexp2 case 28).
        let spans_whole_word = if matches!(context, SubstitutionQuoteContext::DoubleQuoted)
            && self.posix_mode_enabled()
            && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 42
        {
            braced_parameter_spans_whole_word_in_context(word, true, true)
        } else {
            spans_nonposix
        };
        if !spans_whole_word {
            return self.expand_embedded_parameters_mut_with_context(word, context);
        }

        // The extquote decode (expand_brace_dollar / extract_dollar_brace_
        // string's quoted state) runs BEFORE the bad-name gates — the same
        // order expand_braced_parameter_word uses — but only where the
        // fragment's effective quote state is QUOTED: a double-quoted word,
        // a here-document body, or a command-substitution body (bash
        // decodes `$'…'`-names there even unquoted, huck#8). A top-level
        // or offset-position unquoted `${$'…'}` keeps the bad-substitution
        // verdict (rubash#539).
        let extquote_decodes_here = !matches!(context, SubstitutionQuoteContext::Unquoted)
            || self
                .shell_state
                .env_vars
                .contains_key("__RUBASH_COMSUB_BODY");
        if extquote_decodes_here {
            if let Some(resolved) =
                crate::executor::expand_word::resolve_dollar_quoted_parameter_name(name)
            {
                let resolved_word = format!("${{{resolved}}}");
                return crate::executor::expand_word::without_pending_diagnostic_raw(|| {
                    self.expand_quoted_parameter_word_mut(&resolved_word, context)
                });
            }
        }
        // The bad-substitution diagnostic names the ENCLOSING word GNU was
        // expanding (subst.c:10278), recorded by the mutable walker; consume
        // the one-shot record so a nested fragment keeps its own word
        // (rubash#758). A word with no record is this `${...}` fragment
        // itself; a here-document body is runtime text GNU never ran
        // parse_comsub on, so its `$(` spans cite raw (rubash#3543).
        let pending_diag = crate::executor::expand_word::take_pending_diagnostic_word_record();

        // Fast path for plain scalar length (`${#var}`): when `name` is `#`
        // followed by a plain set ASCII scalar identifier (non-dynamic,
        // non-nameref, non-array, non-assoc, non-declared-unset) whose stored
        // value is pure printable ASCII, byte length equals char count in every
        // locale and all bad-substitution/operator probes are provably inert.
        if let Some(len_var) = name.strip_prefix('#') {
            if ascii_shell_identifier_prefix_len(len_var) == Some(len_var.len()) {
                if let Some(frozen) =
                    crate::executor::expand_braced_indices::frozen_fragment_for(name)
                {
                    return frozen;
                }
                if let Some(val) = self.plain_ascii_scalar_var_value(len_var) {
                    return val.len().to_string();
                }
            }
        }

        // Fast path for plain identifiers (`${var}`), plain scalar pattern
        // removals (`${var#pat}`, `${var##pat}`, `${var%pat}`, `${var%%pat}`),
        // and plain literal ASCII replacements (`${var/pat/rep}`, `${var//pat/rep}`):
        // when `name` starts with an ASCII shell identifier followed by EOF or
        // `#`/`%`/`/`, all bad-substitution gates, `TopLevelOpIndex` (512B stack
        // table), and every other operator arm are provably inert.
        if let Some(ident_end) = ascii_shell_identifier_prefix_len(name) {
            if ident_end == name.len() {
                if let Some(frozen) =
                    crate::executor::expand_braced_indices::frozen_fragment_for(name)
                {
                    return frozen;
                }
                return self
                    .dynamic_parameter_value(name)
                    .or_else(|| {
                        self.shell_variable_value(name)
                            .map(|value| shell_safe_value(&value))
                    })
                    .unwrap_or_default();
            }
            let op_byte = name.as_bytes()[ident_end];
            if op_byte == b'#' || op_byte == b'%' {
                if let Some(frozen) =
                    crate::executor::expand_braced_indices::frozen_fragment_for(name)
                {
                    return frozen;
                }
                let repeated = name.as_bytes().get(ident_end + 1) == Some(&op_byte);
                let operation = match (op_byte, repeated) {
                    (b'#', true) => PatternRemoval::LongestPrefix,
                    (b'#', false) => PatternRemoval::ShortestPrefix,
                    (b'%', true) => PatternRemoval::LongestSuffix,
                    (b'%', false) => PatternRemoval::ShortestSuffix,
                    _ => unreachable!(),
                };
                let var_name = &name[..ident_end];
                let pattern = &name[ident_end + 1 + usize::from(repeated)..];
                return self.expand_braced_pattern_parts(
                    var_name,
                    pattern,
                    operation,
                    crate::executor::expand_word::extquote_name_quoted_context(),
                );
            }
            if op_byte == b'/' {
                if let Some(frozen) =
                    crate::executor::expand_braced_indices::frozen_fragment_for(name)
                {
                    return frozen;
                }
                let var_name = &name[..ident_end];
                let after_slash = &name[ident_end + 1..];
                let (replace_all, body) = match after_slash.strip_prefix('/') {
                    Some(rest) => (true, rest),
                    None => (false, after_slash),
                };
                if !body.starts_with('#') && !body.starts_with('%') {
                    let (pat, rep) = match body.find('/') {
                        Some(pos) => (&body[..pos], &body[pos + 1..]),
                        None => (body, ""),
                    };
                    if !pat.is_empty()
                        && is_plain_ascii_literal_pattern(pat)
                        && is_plain_ascii_literal_replacement(rep)
                        && !crate::builtins::shopt::option_enabled(
                            &self.shell_state.env_vars,
                            "nocasematch",
                        )
                    {
                        if let Some(val) = self.plain_ascii_scalar_var_value(var_name) {
                            return if replace_all {
                                val.replace(pat, rep)
                            } else {
                                val.replacen(pat, rep, 1)
                            };
                        }
                    }
                }
            }
        }

        // GNU subst.c:10272-10288 (parameter_brace_expand): a quote
        // terminating the parameter name matches no operator arm and lands
        // on the `bad substitution` default. Mirror of the same check in
        // expand_braced_parameter_word for the `\x1d`/whole-word entry.
        if crate::executor::expand_word::braced_name_ends_on_quote(name) {
            // rubash#3499: one diagnostic per latch lifetime (see
            // bad_substitution_report_first).
            if self.bad_substitution_report_first() {
                let diagnostic_word =
                    crate::executor::expand_word::format_taken_diagnostic_word_for_display(
                        pending_diag,
                        word,
                        matches!(context, SubstitutionQuoteContext::HereDocument),
                    );
                self.write_diagnostic_fd2(
                    format!(
                        "{}{}: bad substitution\n",
                        self.diagnostic_prefix(),
                        diagnostic_word
                    )
                    .as_bytes(),
                );
            }
            self.shell_state.parameter_bad_substitution.set(true);
            return String::new();
        }

        // GNU subst.c:10042-10046 `valid_brace_expansion_word` gate — the
        // mutable-path mirror of the check expand_braced_parameter_word
        // runs at its whole-word entry, for words that arrive here without
        // passing a walker `${` arm.
        if crate::executor::expand_word::braced_name_is_bad_substitution(name) {
            // rubash#3499: one diagnostic per latch lifetime (see
            // bad_substitution_report_first).
            if self.bad_substitution_report_first() {
                let diagnostic_word =
                    crate::executor::expand_word::format_taken_diagnostic_word_for_display(
                        pending_diag,
                        word,
                        matches!(context, SubstitutionQuoteContext::HereDocument),
                    );
                self.write_diagnostic_fd2(
                    format!(
                        "{}{}: bad substitution\n",
                        self.diagnostic_prefix(),
                        diagnostic_word
                    )
                    .as_bytes(),
                );
            }
            self.shell_state.parameter_bad_substitution.set(true);
            return String::new();
        }

        // This `\x1d`-quoted word IS one `${}` fragment: record site [0]
        // so the `:=`/`-=` operator set-checks dedup subscript side
        // effects against the pre-scan (SUB_RES_XPASS). An active site
        // means the enclosing fragment already named it — keep it.
        let _site_guard = (!crate::executor::expand_braced_indices::sub_site_active())
            .then(|| crate::executor::expand_braced_indices::SubSiteGuard::new(0));

        // rubash#1169: the assignment pre-scan may have frozen this
        // fragment at its pre-assignment value (it precedes a `:=`/`=`
        // fragment, in the same word, that assigns a variable it reads).
        // The live env already carries that assignment, so the dispatch
        // below must not re-derive the fragment from it.
        if let Some(frozen) = crate::executor::expand_braced_indices::frozen_fragment_for(name) {
            return frozen;
        }

        // Set-ness short-circuit fast path for the `-`/`+`/`=`/`?` operator
        // family on a plain identifier (`${v:-d}`, `${v-d}`, `${v:+d}`,
        // `${v+d}`, `${v:=d}`, `${v=d}`, `${v?d}`, `${v:?d}` — the
        // shellbench exp corpus's dominant shapes). Whenever the variable's
        // set-ness alone decides the operator, the matching arm below
        // answers from `parameter_operator_value` with
        // `shell_safe_value` (+ `dequote_stored_parameter_value` for the
        // `-`/`=` families) and never touches the alternate word — so the
        // whole ladder between the frozen consult and that arm (the
        // operator index, the replacement / substring / length / array /
        // `+`/`-`/`=`/`?` probes that decline before the answering arm,
        // and for quoted defaults never reached tails) is provably inert
        // for exactly these cases. Each admitted case below reuses the
        // SAME value fetch and the SAME transforms its arm applies; every
        // case where the arm WOULD expand the alternate (unset `-`/`:-`,
        // set `+`/`:+`, unset `=`/`:=`, unset `?`/`:?`) or run an
        // assignment falls through to the ladder unchanged, so no
        // observable step is skipped.
        // Admission exclusions keep the skipped probes provably inert: no
        // `/` anywhere (the replacement claim at the top of the chain
        // runs before the operator arms — parse_parameter_replacement
        // declines these names, but excluding it removes the parse too);
        // no `[` and no `!` (array-subscript, `[@]`/`[*]` and indirection
        // shapes are answered by other arms, and with neither byte in the
        // word the AEPV memo frame above is already skipped); the
        // `${v:off:len}` substring spelling (`:` not followed by an
        // operator byte) keeps the ladder because
        // parse_parameter_substring_mut answers it on this chain.
        // Byte-identity of the remaining skipped probes for an admitted
        // name: `split_colon_pair`/`split_byte` arms below are gated on
        // `is_parameter_error_name` — true for this identifier — but each
        // first asks for the SAME `parameter_operator_value` verdict this
        // fast path fetches, and only one arm's op byte can match the
        // name's first top-level operator, so the matched arm's answer is
        // reproduced exactly.
        if let Some(ident_end) = ascii_shell_identifier_prefix_len(name) {
            let bytes = name.as_bytes();
            // `(operator byte, colon-prefixed)`. A leading `:` followed by
            // one of the four operators is the `${v:-d}` spelling; a
            // leading `:` followed by anything else is the substring
            // operator and stays on the ladder.
            let op = match (bytes.get(ident_end), bytes.get(ident_end + 1)) {
                (Some(&b':'), Some(&op @ (b'-' | b'+' | b'=' | b'?'))) => Some((op, true)),
                (Some(&op @ (b'-' | b'+' | b'=' | b'?')), _) => Some((op, false)),
                _ => None,
            };
            if let Some((op, colon)) = op {
                let rest_clean = !bytes[ident_end..]
                    .iter()
                    .any(|byte| matches!(byte, b'/' | b'[' | b']' | b'!'));
                // Purity gate. A declined verdict (set `+`/`:+`, and every
                // Ladder arm) falls through to the matching arm below,
                // which performs ITS OWN `parameter_operator_value` fetch —
                // so this fast path must only fetch when a second fetch is
                // unobservable. Live-getter names (dynamic_parameter_value_
                // live's provider list) draw/update on every fetch —
                // `${RANDOM+ALT}` would draw twice where the ladder draws
                // once — and a nameref read can print the circular-name
                // warning, which a doubled fetch would print twice. Both
                // classes keep the ladder wholesale; plain storage names
                // re-read side-effect-free.
                let pure_fetch = !matches!(
                    &name[..ident_end],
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
                        | "GROUPS"
                        | "LINENO"
                        | "BASH_COMMAND"
                        | "SHELLOPTS"
                        | "BASHOPTS"
                        | "PIPESTATUS"
                        | "HISTCMD"
                ) && !self
                    .shell_state
                    .env_vars
                    .attr_of(&name[..ident_end])
                    .nameref;
                if rest_clean && pure_fetch && is_shell_name(&name[..ident_end]) {
                    let var_name = &name[..ident_end];
                    let value = self.parameter_operator_value(var_name);
                    // What the matching arm does with the fetched value.
                    // Answer(s) returns the arm's exact result; Ladder
                    // means the arm would expand the alternate / run the
                    // assignment / report the error — reproduce it there.
                    enum OpVerdict {
                        Answer(String),
                        Ladder,
                    }
                    let alt_word = &name[ident_end + 1 + usize::from(colon)..];
                    let plain_alt = is_plain_ascii_alt_literal(alt_word);
                    let verdict = match (op, colon) {
                        // `-` arm: set answers (set-but-empty included);
                        // unset expands the default.
                        (b'-', false) => match value {
                            Some(value) => OpVerdict::Answer(dequote_stored_parameter_value(
                                shell_safe_value(&value),
                            )),
                            None if plain_alt => OpVerdict::Answer(alt_word.to_string()),
                            None => OpVerdict::Ladder,
                        },
                        // `:-` arm: set-non-empty answers; set-empty and
                        // unset expand the default.
                        (b'-', true) => match value {
                            Some(value) if !value.is_empty() => OpVerdict::Answer(
                                dequote_stored_parameter_value(shell_safe_value(&value)),
                            ),
                            _ if plain_alt => OpVerdict::Answer(alt_word.to_string()),
                            _ => OpVerdict::Ladder,
                        },
                        // `+` arm: unset answers the empty string; set
                        // expands the alternate.
                        (b'+', false) => {
                            if value.is_some() {
                                if plain_alt {
                                    OpVerdict::Answer(alt_word.to_string())
                                } else {
                                    OpVerdict::Ladder
                                }
                            } else {
                                OpVerdict::Answer(String::new())
                            }
                        }
                        // `:+` arm: unset-or-empty answers the empty
                        // string; set-non-empty expands the alternate.
                        (b'+', true) => {
                            if value.as_deref().is_some_and(|value| !value.is_empty()) {
                                if plain_alt {
                                    OpVerdict::Answer(alt_word.to_string())
                                } else {
                                    OpVerdict::Ladder
                                }
                            } else {
                                OpVerdict::Answer(String::new())
                            }
                        }
                        // `=` arm: set answers (no assignment binds); unset
                        // assigns on the ladder.
                        (b'=', false) => match value {
                            Some(value) => OpVerdict::Answer(dequote_stored_parameter_value(
                                shell_safe_value(&value),
                            )),
                            None => OpVerdict::Ladder,
                        },
                        // `:=` arm: set-non-empty answers; set-empty and
                        // unset assign on the ladder.
                        (b'=', true) => match value {
                            Some(value) if !value.is_empty() => OpVerdict::Answer(
                                dequote_stored_parameter_value(shell_safe_value(&value)),
                            ),
                            _ => OpVerdict::Ladder,
                        },
                        // `?` arm: set answers the raw safe value (no
                        // dequote — subst.c reports the stored bytes);
                        // unset reports the error on the ladder.
                        (b'?', false) | (b'?', true) => match value {
                            Some(value) if !value.is_empty() => {
                                OpVerdict::Answer(shell_safe_value(&value))
                            }
                            // GNU `${v?}` with v set-but-empty: the `?`
                            // family tests set-ness, so a set-empty value
                            // answers too — the plain `?` arm's fetch has
                            // no emptiness filter; the `:?` spelling
                            // (check_nullness) does.
                            Some(_) if colon => OpVerdict::Ladder,
                            Some(value) => OpVerdict::Answer(shell_safe_value(&value)),
                            None => OpVerdict::Ladder,
                        },
                        _ => OpVerdict::Ladder,
                    };
                    if let OpVerdict::Answer(answer) = verdict {
                        return answer;
                    }
                }
            }
        }

        // One-pass operator-boundary index for the dispatch chain below:
        // GNU parameter_brace_expand (subst.c:9777) extracts the name up to
        // the FIRST operator character in a single string_extract pass and
        // dispatches on that character; this index answers the same
        // first-top-level-occurrence questions for every operator probe at
        // once (byte-identical to the per-operator splits it replaces —
        // see TopLevelOpIndex).
        let ops = super::expand_braced_ops::TopLevelOpIndex::new(name);

        // GNU subst.c:9777-9917 — same dispatch-order repair as the
        // `&self` quoted chain above (rubash#3022): claim the pattern
        // substitution arm before any operator arm, so a replacement
        // carrying an operator character (`${foo/[/]-}`) cannot be
        // misclaimed by the `-`/`+`/`=` arms.
        if name.as_bytes().contains(&b'/') {
            if let Some(value) = self.expand_braced_replacement_parameter(name) {
                return value;
            }
        }

        if let Some((var_name, default)) = ops.split_colon_pair(name, b'-') {
            if is_parameter_error_name(var_name) {
                if let Some((joined, _)) = self.list_operand_joined_word(var_name) {
                    if !joined.is_empty() {
                        return joined;
                    }
                    let default = self.tilde_expand_operator_word(default, context);
                    return self.expand_operator_rhs_for_context(&default, context);
                }
                return self
                    .parameter_operator_value(var_name)
                    .filter(|value| !value.is_empty())
                    .map(|value| shell_safe_value(&value))
                    .map(dequote_stored_parameter_value)
                    .unwrap_or_else(|| {
                        let default = self.tilde_expand_operator_word(default, context);
                        self.expand_operator_rhs_for_context(&default, context)
                    });
            }
        }

        if let Some((var_name, alternate)) = ops.split_colon_pair(name, b'+') {
            if is_parameter_error_name(var_name) {
                if let Some((joined, _)) = self.list_operand_joined_word(var_name) {
                    if !joined.is_empty() {
                        let alternate = self.tilde_expand_operator_word(alternate, context);
                        return self.expand_operator_rhs_for_context(&alternate, context);
                    }
                    return String::new();
                }
                if self
                    .parameter_operator_value(var_name)
                    .is_some_and(|value| !value.is_empty())
                {
                    let alternate = self.tilde_expand_operator_word(alternate, context);
                    return self.expand_operator_rhs_for_context(&alternate, context);
                }
                return String::new();
            }
        }

        if let Some((var_name, error_word)) = ops.split_colon_pair(name, b'?') {
            if is_parameter_error_name(var_name) {
                if let Some(value) = self
                    .parameter_operator_value(var_name)
                    .filter(|value| !value.is_empty())
                {
                    return shell_safe_value(&value);
                }
                let error_word = self.tilde_expand_operator_word(error_word, context);
                return self.expand_embedded_parameters_mut_with_context(&error_word, context);
            }
        }

        if let Some((var_name, error_word)) = ops.split_byte(name, b'?') {
            // GNU subst.c parameter_brace_expand: `${#?}` is the length of
            // `$?`, not `$#` with the `?` error operator. Only the bare `#?`
            // form (no error word) is the length-of-special case; `${#?word}`
            // stays the `?` operator.
            if is_parameter_error_name(var_name) && !(var_name == "#" && error_word.is_empty()) {
                return self
                    .parameter_operator_value(var_name)
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| {
                        let error_word = self.tilde_expand_operator_word(error_word, context);
                        self.expand_embedded_parameters_mut_with_context(&error_word, context)
                    });
            }
        }

        if let Some((var_name, word)) = ops.split_colon_pair(name, b'=') {
            if is_parameter_error_name(var_name) {
                let result = self
                    .parameter_operator_value(var_name)
                    .filter(|value| !value.is_empty())
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| {
                        // GNU evaluates the `:=` operator once per `{}`
                        // occurrence (subst.c:9777 parameter_brace_expand ->
                        // subst.c:10346 `case '='` with check_nullness ->
                        // parameter_brace_expand_rhs): the assigned value IS
                        // the expansion result. When a pre-scan pass already
                        // applied this fragment (site-keyed memo), reuse its
                        // resolved value instead of re-expanding the
                        // alternate — a `$(...)` alternate would otherwise
                        // re-execute (base: `v=${v:=$(echo HI >&2)}` ran the
                        // comsub 4x, GNU 1x).
                        if let Some(key) =
                            crate::executor::expand_braced_indices::sub_site_key(name)
                        {
                            if let Some(resolved) =
                                crate::executor::expand_braced_indices::assign_applied_lookup(&key)
                            {
                                return resolved;
                            }
                        }
                        let word = self.tilde_expand_operator_word(word, context);
                        // GNU parameter_brace_expand_word sets
                        // expand_no_split_dollar_star for op == '='
                        // (subst.c:4487), which includes `:=`. This makes
                        // unquoted $* with null IFS join with IFS[0] inside
                        // the value (exp11.sub ${c=${*/}}).
                        let old =
                            super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
                        super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(true));
                        let result =
                            self.expand_embedded_parameters_mut_with_context(&word, context);
                        super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(old));
                        result
                    });
                // Same GNU quote_escapes dequote as the `=` arm below —
                // `:=` shares subst.c:8096 parameter_brace_expand_rhs.
                return dequote_stored_parameter_value(result);
            }
        }

        if let Some((var_name, word)) = ops.split_byte(name, b'=') {
            if is_parameter_error_name(var_name) {
                let result = self
                    .parameter_operator_value(var_name)
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| {
                        // Mirror the `:=` arm above (GNU subst.c:9777 ->
                        // subst.c:10346 `case '='` -> parameter_brace_expand_rhs):
                        // reuse the pre-scan's memoized alternate value when
                        // AEPV_MEMO still holds the pre-assignment `None` for
                        // an array-element target (`"${a[0]= "$@" }"`,
                        // `"${a[0]=$(cmd)}"`).
                        if let Some(key) =
                            crate::executor::expand_braced_indices::sub_site_key(name)
                        {
                            if let Some(resolved) =
                                crate::executor::expand_braced_indices::assign_applied_lookup(&key)
                            {
                                return resolved;
                            }
                        }
                        let word = self.tilde_expand_operator_word(word, context);
                        // GNU parameter_brace_expand_word sets
                        // expand_no_split_dollar_star for op == '='
                        // (subst.c:4487). This makes unquoted $* with null
                        // IFS join with IFS[0] inside the value
                        // (exp11.sub ${c=${*/}}).
                        let old =
                            super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
                        super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(true));
                        let result =
                            self.expand_embedded_parameters_mut_with_context(&word, context);
                        super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(old));
                        result
                    });
                // GNU parameter_brace_expand_rhs (subst.c:8172): the `=`
                // result is quote_escapes'd — its CTLNUL is field-internal
                // data, never an empty-field anchor (see
                // dequote_stored_parameter_value).
                return dequote_stored_parameter_value(result);
            }
        }

        if let Some((var_name, offset, length)) = self.parse_parameter_substring_mut(name) {
            // `${#:offset}` / `${#?:0}` slice the special parameter value,
            // not a length expansion. expand_braced_substring_parameter does
            // not resolve special-parameter names, so fetch the value here.
            if is_special_parameter_name(var_name) || var_name.parse::<usize>().is_ok() {
                let value = self.expand_parameter_named_value(var_name);
                return parameter_substring(&value, offset, length);
            }
            let value = if matches!(var_name, "*" | "@") {
                self.expand_star_at_substring(var_name, offset, length)
            } else {
                self.expand_braced_substring_parameter(var_name, offset, length)
            };
            return self.dequote_star_slice(var_name, value);
        }

        if name.starts_with('#') && !hash_is_special_param_with_operator(name) {
            if let Some(value) = self.expand_braced_indexed_parameter(name) {
                return value;
            }
        }

        if let Some((array_name, _)) = parse_array_subscript(name) {
            // GNU valid_array_reference only treats NAME[...] as a subscript
            // when NAME is a valid identifier; pattern words like `z//[^;]`
            // or `z/#[^;][^;]` must not produce a spurious bad-array-
            // subscript diagnostic here (new-exp8.sub).
            if is_shell_name(array_name) {
                if let Some(value) = self.array_element_parameter_value(name) {
                    return shell_safe_value(&value);
                }
            }
        }

        if let Some(array_name) = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"))
            .filter(|array_name| is_shell_name(array_name))
        {
            // rubash#375: dynamic stack arrays join from the live view
            // (GNU: real ARRAY objects, variables.c INIT_DYNAMIC_VAR).
            if let Some(joined) = self.dynamic_array_joined(name) {
                return joined;
            }
            return self
                .parameter_array_storage(array_name)
                .map(|value| {
                    // Scalar base: one element, the whole string, joined
                    // with itself — never list storage re-parsed
                    // (rubash#755).
                    if self.parameter_is_array_variable(array_name) {
                        self.join_array_parameter_values(&value, name)
                    } else {
                        shell_safe_value(&value)
                    }
                })
                .unwrap_or_default();
        }

        if let Some((var_name, alternate)) = ops.split_byte(name, b'+') {
            if is_parameter_error_name(var_name) {
                if let Some((_, non_empty)) = self.list_operand_joined_word(var_name) {
                    if non_empty {
                        let alternate = self.tilde_expand_operator_word(alternate, context);
                        return self.expand_operator_rhs_for_context(&alternate, context);
                    }
                    return String::new();
                }
                if self.parameter_operator_value(var_name).is_some() {
                    let alternate = self.tilde_expand_operator_word(alternate, context);
                    return self.expand_operator_rhs_for_context(&alternate, context);
                }
                return String::new();
            }
        }

        if let Some((var_name, default)) = ops.split_byte(name, b'-') {
            if is_parameter_error_name(var_name) {
                if let Some((joined, non_empty)) = self.list_operand_joined_word(var_name) {
                    if non_empty {
                        return joined;
                    }
                    let default = self.tilde_expand_operator_word(default, context);
                    return self.expand_operator_rhs_for_context(&default, context);
                }
                return self
                    .parameter_operator_value(var_name)
                    .map(|value| shell_safe_value(&value))
                    .map(dequote_stored_parameter_value)
                    .unwrap_or_else(|| {
                        let default = self.tilde_expand_operator_word(default, context);
                        self.expand_operator_rhs_for_context(&default, context)
                    });
            }
        }

        // rubash#3581: the routed entry already records the quote context
        // (DoubleQuoted | HereDocument) in EXTQUOTE_NAME_QUOTED_CONTEXT —
        // the flag GNU `quoted` corresponds to for the `#`/`%` gate
        // (heredoc bodies count: GNU diagnoses `"${a[*]#bad}"` there too).
        if let Some(value) = self.expand_braced_pattern_or_transform_parameter(
            name,
            crate::executor::expand_word::extquote_name_quoted_context(),
        ) {
            if apfae_trace_enabled() {
                eprintln!("[EQPWM-tail-pattern] name={name:?}");
            }
            return value;
        }

        if let Some(value) = self.expand_braced_special_or_indirect_parameter(
            name,
            matches!(context, SubstitutionQuoteContext::Unquoted),
        ) {
            if apfae_trace_enabled() {
                eprintln!("[EQPWM-tail-special] name={name:?}");
            }
            return value;
        }

        if apfae_trace_enabled() {
            eprintln!("[EQPWM-tail-word] name={name:?}");
        }
        self.expand_word(word)
    }

    /// Expand a `=`/`:=` alternate for assignment. Outside double quotes the
    /// alternate is fully quote-removed (`a\ b` -> `a b`, posixexp2 case 35).
    /// Inside double quotes `\` only escapes $, `, ", \, and newline; any
    /// other `\X` is literal data and survives into the assigned value
    /// (`"${v=a\ b}"` assigns `a\ b`, posixexp2 case 36). Inside double
    /// quotes single quotes are data, not delimiters, so `$var` inside
    /// `'...'` is expanded (`"${fox='$foo'}"` assigns `'bar'`,
    /// more-exp.tests:112). Double quotes in the alternate are removed
    /// by `decode_double_quotes_in_quoted_parameter_word` (matching the
    /// `+`/`-` operator path), so `"${und="foo"}"` assigns `foo`
    /// (new-exp.tests:33).
    fn expand_assignment_alternate_mut(&mut self, value: &str, double_quoted: bool) -> String {
        // GNU parameter_brace_expand_word sets expand_no_split_dollar_star
        // for op == '=' (subst.c:4487), which includes `:=`. This makes
        // unquoted $* with null IFS join with IFS[0] inside the value
        // (exp11.sub ${c=${*/}}).
        let old = super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
        super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(true));
        let result = self.expand_assignment_alternate_mut_inner(value, double_quoted);
        super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(old));
        // The `=`/`:=` rhs never carries a quoted null. GNU emits CTLNUL
        // only when (W_NOSPLIT|W_EXPANDRHS|W_ASSIGNRHS) == W_EXPANDRHS
        // (subst.c:11843, subst.c:11905); the `=` word flags include
        // W_ASSIGNRHS (subst.c:4495), so the gate fails and the empty
        // ""'' span is discarded by the NOSPLIT2 branch (subst.c:11853,
        // subst.c:11921). A quoted null spliced in from a nested
        // `${x- ""}` dies in list_string's remove_quoted_nulls
        // (subst.c:3181-3192), and dequote_string runs on the remainder
        // (subst.c:8085). Net: the assigned and substituted value is
        // CTLNUL-free, so `${v= "$x" }` field-splits to zero words where
        // the `-`/`+` alternates anchor one empty field.
        // E400-aware (rubash#2882): a typed `$''` is user data.
        crate::executor::markers::restore_bare_sentinels(
            &result,
            &[(crate::executor::markers::QUOTED_NULL_MARKER, "")],
        )
    }

    fn expand_assignment_alternate_mut_inner(
        &mut self,
        value: &str,
        double_quoted: bool,
    ) -> String {
        if !double_quoted {
            // GNU subst.c:4807 dequote_word on the stored value: the CTLESC
            // carriers expand_parameter_word_mut puts in front of escaped
            // glob metacharacters are dropped (an assignment never undergoes
            // pathname expansion), and the IFS_GLUE sentinel is data-less
            // once the value no longer field-splits.
            return self.expand_parameter_word_mut(value).replace(
                [
                    crate::executor::markers::CTLESC,
                    crate::executor::markers::IFS_GLUE,
                ],
                "",
            );
        }
        // 0x0e is unused by every other sentinel layer (the lexer's
        // PARAM_NAME_END_MARKER is 0x13); protect/restore is local to this
        // function, so the two never interact.
        const PROTECTED_LITERAL_BACKSLASH: char =
            crate::executor::markers::PARAM_WORD_BACKSLASH_GUARD;
        let chars: Vec<char> = value.chars().collect();
        let mut protected = String::with_capacity(value.len());
        let mut index = 0usize;
        while index < chars.len() {
            if chars[index] == '\\' {
                if let Some(next) = chars.get(index + 1).copied() {
                    if !matches!(next, '$' | '`' | '"' | '\\' | '\n') {
                        protected.push(PROTECTED_LITERAL_BACKSLASH);
                        protected.push(next);
                        index += 2;
                        continue;
                    }
                }
            }
            protected.push(chars[index]);
            index += 1;
        }
        // Remove double quotes from the alternate (matching the `+`/`-`
        // operator path which calls decode_double_quotes_in_quoted_parameter_word).
        let decoded = decode_double_quotes_in_quoted_parameter_word(
            &protected,
            self.posix_mode_enabled(),
            false,
        );
        // Use DoubleQuoted context so single quotes are treated as data
        // (not quote delimiters), matching GNU's expand_string_for_rhs
        // behavior inside double quotes. Use unescape_parameter_operator_result
        // (not decode_parameter_word_quotes) so single quotes survive as data.
        // rubash#3088: the walk defers its backslash restores so the
        // unescape below cannot fold expansion data as source escapes;
        // restore after the pass (see expand_operator_rhs_for_context).
        let expanded = self.expand_embedded_parameters_mut_with_context_no_restore(
            &decoded,
            SubstitutionQuoteContext::DoubleQuoted,
        );
        let unescaped = unescape_parameter_operator_result(
            &expanded,
            SubstitutionQuoteContext::DoubleQuoted,
            self.shell_state.env_vars.get("IFS").map(String::as_str),
        );
        restore_deferred_operator_backslashes(&unescaped).replace(PROTECTED_LITERAL_BACKSLASH, "\\")
    }

    pub(in crate::executor) fn apply_parameter_assignment_expansions_in_word(
        &mut self,
        word: &str,
    ) {
        // Admission (rubash#117 whitelist discipline, same shape as the
        // parameter_errors perf6 gate): both applied arms below split their
        // `${...}` body on `=` / `:=`, so a word carrying no `=` anywhere
        // can never fire one — the early-out only skips provably-inert
        // work. Plain words (`payload line`, `-lt`, `2000`) and plain
        // parameter expansions (`${a#alpha}`, `${a%%:*}`) reach this scan
        // on EVERY command word / assignment RHS; one scan-and-quit beats
        // the per-fragment quote-state walk that finds nothing.
        let Some(last_equal) = word.rfind('=') else {
            return;
        };
        // Assignment alternates are quote-removed with the quote rules of
        // the region their `${...}` sits in: inside double quotes `\` only
        // escapes $, `, ", \, and newline, so `"${v=a\ b}"` assigns `a\ b`
        // (posixexp2 case 36), while an unquoted `${v=a\ b}` assigns `a b`
        // and then field-splits (case 35). Parameter bodies inside a
        // command substitution span do NOT inherit the surrounding word's
        // quote context — they are applied later, when the inner command's
        // own words expand (`"x $(printf '%s ' ${v=a\ b})"` assigns `a b`).
        let mut quotes = WordPrefixScanner::new(word.starts_with(STORAGE_WORD_PREFIX));
        // When this word IS the `${}` fragment currently being evaluated
        // (a `${name}` body re-entered through expand_word_mut), its single
        // `${` occurrence inherits the enclosing fragment's site rather
        // than re-keying on the synthetic string (SUB_RES_XPASS docs).
        let inherit_site = braced_parameter_spans_whole_word(word)
            && crate::executor::expand_braced_indices::sub_site_active();
        // The quote cursor is independent of consumed: even a skipped child
        // body must contribute to the next fragment's quoting context.
        let mut consumed = 0usize;
        // Top-level `${` ordinal — the same fragments in the same order as
        // the expansion walker's `${` arms see them (command-substitution
        // bodies do not reach either scan's arm).
        let mut frag_index = 0usize;
        // Earlier top-level fragments (body text, ordinal), for the
        // rubash#1169 freeze below.
        let mut earlier_fragments: Vec<(&str, usize)> = Vec::new();
        while let Some(rel) = word[consumed..].find("${") {
            let start = consumed + rel;
            let (in_double, inside_cs) = quotes.scan(&word[..start]);
            let body_start = start + 2;
            let Some(end) = matching_parameter_brace(&word[body_start..]) else {
                break;
            };
            if inside_cs {
                // Skip the whole body; the inner expansion applies it.
                consumed = body_start + end + 1;
                continue;
            }
            let inner = &word[body_start..body_start + end];
            let this_frag = frag_index;
            // Parse eager spans once. Freezing and binding must use the
            // same spans, but the first fragment has nothing to freeze.
            let secondary = secondary_assignment_texts(inner);
            if !inherit_site && !earlier_fragments.is_empty() && inner.contains('=') {
                // rubash#1169: GNU evaluates a word's fragments strictly
                // left-to-right, but this pre-scan applies a `:=`/`=`
                // fragment's assignment before the real pass evaluates
                // ANY fragment — so an earlier fragment reading the
                // assigned variable would see the new value. Freeze each
                // earlier pure fragment that reads the target at its
                // current (pre-assignment) value, keyed by its site; the
                // real pass consults the frozen map first.
                // rubash#1588: targets bound through the fragment's
                // eager secondary texts (subscript / substring / pattern
                // spans) are applied by this same pre-scan, so the
                // freeze covers them exactly like a top-level target.
                for target in parameter_assignment_target(inner)
                    .into_iter()
                    .chain(secondary_assignment_targets(&secondary))
                {
                    for (prev_inner, prev_index) in &earlier_fragments {
                        if !fragment_is_pure(prev_inner)
                            || !(fragment_references_var(prev_inner, target)
                                || (target == "IFS" && fragment_depends_on_ifs(prev_inner)))
                        {
                            continue;
                        }
                        let _freeze_guard =
                            crate::executor::expand_braced_indices::SubSiteGuard::new(*prev_index);
                        if let Some(key) =
                            crate::executor::expand_braced_indices::sub_site_key(prev_inner)
                        {
                            if crate::executor::expand_braced_indices::frozen_fragment_lookup(&key)
                                .is_none()
                            {
                                let synthetic = format!("${{{prev_inner}}}");
                                let value =
                                    self.expand_braced_parameter_word(&synthetic, prev_inner);
                                crate::executor::expand_braced_indices::frozen_fragment_store(
                                    key, value,
                                );
                            }
                        }
                    }
                }
            }
            let _site_guard = (!inherit_site).then(|| {
                let guard = crate::executor::expand_braced_indices::SubSiteGuard::new(frag_index);
                frag_index += 1;
                guard
            });
            // rubash#1588: the fragment's eager secondary texts
            // (subscript, substring offset/length, pattern spans)
            // evaluate before its own operator — apply any
            // `${name:=word}` nested in them first.
            for text in secondary {
                self.apply_assignment_expansions_in_text(text, in_double);
            }
            self.apply_parameter_assignment_expansion_with_context(inner, in_double);
            consumed = body_start + end + 1;
            // A later freeze needs another '=' inside a subsequent body.
            // Avoid allocating a history for a single bind with a suffix.
            if !inherit_site && consumed < last_equal {
                earlier_fragments.push((inner, this_frag));
            }
        }
    }

    /// rubash#2676: apply ONE top-level `${...}` fragment's assignment
    /// operators at the moment an in-order walk reaches the fragment —
    /// the same per-fragment sequence the whole-word pre-scan above
    /// performs (the fragment's eager secondary texts first, then its
    /// own operator), but scheduled by document position instead of
    /// hoisted ahead of the whole word.
    ///
    /// GNU anchor: redir.c:374 heredoc_expand expands a heredoc body
    /// through subst.c's expand_string_internal — the same single
    /// left-to-right pass as ordinary words — so in
    /// `${a:-X} ${a:=1} ${a:-Y}` the `:-` fragments render against the
    /// environment as it stands when the pass reaches them (`X 1 1`),
    /// and only the fragments after the `:=` see the binding. The
    /// pre-scan's hoisting made every fragment see the final value
    /// (`1 1 1`). The caller (the ordered pass's `${` arm) has already
    /// installed this fragment's SubSiteGuard, so the applied-value
    /// memo the render arm consults (assign_applied_lookup) keys
    /// exactly as it did for the pre-scan's application.
    ///
    /// `frag_start` is the fragment's `$` offset in `word`; the quote
    /// state is derived from the word prefix with the same scanner the
    /// pre-scan uses, so the application sees identical inputs.
    pub(in crate::executor) fn apply_fragment_assignment_in_order(
        &mut self,
        inner: &str,
        word: &str,
        frag_start: usize,
    ) {
        let quoted_word = word.starts_with(STORAGE_WORD_PREFIX);
        let (in_double, inside_cs) = scan_word_prefix_quote_state(&word[..frag_start], quoted_word);
        if inside_cs {
            // The fragment sits inside a command substitution span of
            // the walked word; the inner expansion applies it (the
            // pre-scan skips these for the same reason).
            return;
        }
        self.apply_secondary_assignment_expansions(inner, in_double);
        self.apply_parameter_assignment_expansion_with_context(inner, in_double);
    }

    /// Latch a failed `${var:=word}`/`${var=word}` bind (subst.c
    /// parameter_brace_expand_rhs: bind_variable fails, then EX_BADUSAGE
    /// is written and bash_variable_assignment_error jumps DISCARD).
    /// `prev_status` is `$?` as it stood before the bind attempts — GNU
    /// prints the diagnostic from inside bind_variable (err_readonly ->
    /// error.c report_error) BEFORE the EX_BADUSAGE write, and
    /// report_error's errexit branch exit_shells with that earlier value
    /// (rubash#1542), so the consumer needs it snapshotted here.
    fn latch_parameter_assignment_failure(&self, prev_status: i32) {
        if !self.parameter_assignment_failure.replace(true) {
            self.parameter_assignment_failure_prev_status
                .set(Some(prev_status));
        }
    }

    /// rubash#1597: a triggered `=`/`:=` bind through the all-elements
    /// spelling (`name[@]` / `name[*]`) on a non-associative base has
    /// no element to bind — GNU parameter_brace_expand's `case '='`
    /// (subst.c:10346) routes the still-subscripted name to
    /// parameter_brace_expand_rhs (subst.c:8096) and the bind fails
    /// with `name[@]: bad array subscript`, EX_BADUSAGE. An associative
    /// base is the one legal case (the literal "@" / "*" text is a
    /// key); apply_array_element_parameter_assignment has already
    /// claimed it by the time this runs. Contexts the textual pre-scan
    /// (parameter_assignment_error_in_word) covers never reach the
    /// apply path — the command is discarded first — so reporting here
    /// cannot double-print.
    fn reject_bad_array_subscript_assignment(&mut self, name: &str, prev_status: i32) -> bool {
        let Some(base) = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"))
        else {
            return false;
        };
        let resolved_base = self
            .nameref_target_name(base)
            .unwrap_or_else(|| base.to_string());
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved_base) {
            return false;
        }
        eprintln!("{}{}: bad array subscript", self.error_prefix(), name);
        self.latch_parameter_assignment_failure(prev_status);
        true
    }

    /// rubash#1588: apply the `${name:=word}` / `${name=word}` binds
    /// nested in a fragment's EAGER secondary texts (see
    /// secondary_assignment_texts). GNU parameter_brace_expand
    /// (subst.c:9777) evaluates the operand — subscript, substring
    /// arithmetic, pattern texts — through the regular expansion
    /// machinery, so a nested assignment operator binds exactly as if
    /// it stood alone; rubash's value paths read those texts through
    /// &self expanders (expand_subscript_string,
    /// eval_parameter_substring_offset, the pattern expanders), which
    /// produced the right VALUE but silently dropped the bind. The
    /// pre-scan is the one &mut pass over the word, so it applies the
    /// nested binds here, in textual order, before the fragment's own
    /// operator. Operator WORDS are not descended into (rubash#1564).
    fn apply_secondary_assignment_expansions(&mut self, inner: &str, double_quoted: bool) {
        for text in secondary_assignment_texts(inner) {
            self.apply_assignment_expansions_in_text(text, double_quoted);
        }
    }

    /// Apply every top-level `${...}` fragment found in an eager
    /// secondary text, recursively (a fragment's own secondary texts
    /// before its own operator, matching evaluation order).
    fn apply_assignment_expansions_in_text(&mut self, text: &str, double_quoted: bool) {
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            let after = &rest[start + 2..];
            let Some(end) = matching_parameter_brace(after) else {
                break;
            };
            let nested = &after[..end];
            self.apply_secondary_assignment_expansions(nested, double_quoted);
            self.apply_parameter_assignment_expansion_with_context(nested, double_quoted);
            rest = &after[end + 1..];
        }
    }

    fn apply_parameter_assignment_expansion_with_context(
        &mut self,
        inner: &str,
        double_quoted: bool,
    ) {
        // GNU subst.c: a failed := assignment is an expand_word_error that
        // aborts the whole word expansion (DISCARD at top level), so once a
        // failure is latched the remaining expansions are skipped — this also
        // prevents the duplicate diagnostic when the word is re-expanded.
        if self.parameter_assignment_failure.get() {
            return;
        }
        // GNU subst.c param_expand: `=`/`:=` are parameter operators only at
        // the top level of the `${...}` body; inside `[...]` they belong to
        // the array subscript's arithmetic (nameref10.sub:
        // `${x[i=0$(...)]}` expands element i=0 -- it does not assign
        // through `x[i` and does not expand the subscript text as the
        // operator word, which would run the embedded $(...) twice).
        // rubash#1953: the `:=` split names an assignment only when its
        // left-hand side is an assignment target; otherwise the `:=`
        // sits inside another operator's word and the split's "value"
        // is that word's text, which must not be expanded here (see
        // parameter_assignment_target_form). rubash#1960: a rejected
        // `:=` split must not swallow the fragment either — GNU
        // parameter_brace_expand (subst.c:9777) extracts the parameter
        // name first and dispatches on the FIRST operator character,
        // so in `${v=x:=y}` the operator is the earlier `=` and the
        // `:=` is word text. The filter leaves such a body unclaimed
        // here so the `=` arm below binds `v` to `x:=y`.
        if let Some((name, value)) =
            super::expand_braced_ops::split_once_outside_subscript_str(inner, ":=")
                .filter(|(name, _)| parameter_assignment_target_form(name))
        {
            if self
                .parameter_operator_value(name)
                .is_some_and(|value| !value.is_empty())
            {
                return;
            }
            // GNU evaluates the `:=` operator once per `${}` occurrence
            // (subst.c:9777 parameter_brace_expand -> subst.c:10346
            // `case '='` with check_nullness -> parameter_brace_expand_rhs).
            // A NULL-resolving alternate fails the non-empty set-check in
            // every layered pass, re-executing the alternate each time; the
            // applied fragment is memoized under the cross-pass site key so
            // later passes (walker pre-scan, real operator arm) reuse the
            // resolved value instead of re-expanding.
            let assign_site = crate::executor::expand_braced_indices::sub_site_key(inner);
            if let Some(key) = &assign_site {
                if crate::executor::expand_braced_indices::assign_applied_lookup(key).is_some() {
                    return;
                }
            }
            let value = self.expand_assignment_alternate_mut(value, double_quoted);
            if let Some(key) = &assign_site {
                crate::executor::expand_braced_indices::assign_applied_store(
                    key.clone(),
                    value.clone(),
                );
            }
            // GNU subst.c:8096 parameter_brace_expand_rhs: for op '=' (and
            // ':=', which only adds check_nullness) the value BOUND to the
            // parameter is `t1 = dequote_string (temp)` (subst.c:8151
            // bind_variable, subst.c:8145 assign_array_element) — fully
            // dequoted. The CTLESC protection expand_string_for_rhs gave the
            // quoted whitespace (posixexp2 37) belongs to the CURRENT word's
            // field splitting only; the expansion result is re-derived from
            // the quote context (subst.c:8196 quote_string(t1)). The IFS_GLUE
            // pairs unescape_parameter_operator_result added for the
            // double-quoted context are that CTLESC port, so they must be
            // decoded out of the stored value — otherwise the variable's
            // whitespace stays un-splittable forever (rubash#428: after
            // `: "${W:=u s p}"`, `set -- $W` yielded one word where GNU
            // yields three). dequote_string also removes the CTLNUL a
            // quoted-empty rhs span left behind (subst.c:11853 NOSPLIT2
            // keeps it out of ASSIGNRHS results entirely), so a variable
            // cell never holds the marker — `recho $v` after
            // `recho ${v= ''}` must print nothing, not the raw sentinel
            // (dollar-star10 family).
            let bound = dequote_stored_parameter_value(
                crate::executor::command_substitution_values::decode_protected_ifs_chars(&value),
            );
            // GNU parameter_brace_assign resolves the subscript AGAIN for
            // the assignment target (array_expand_index on the
            // assign_array_element path), distinct from the set-test's
            // array_variable_part evaluation — so `${b[i++]:=z}` stores
            // at the SECOND index. The marker path keeps this evaluation
            // out of the set-test's cross-pass memo.
            let _assign_site =
                crate::executor::expand_braced_indices::SubSiteGuard::new(usize::MAX);
            // rubash#1542: `$?` before the bind attempts — the value
            // error.c report_error would exit_shell with under errexit
            // (the diagnostic prints inside the bind, before subst.c
            // writes EX_BADUSAGE over it).
            let prev_status = self.exit_code;
            if let Some(stored) = self.apply_array_element_parameter_assignment(name, bound.clone())
            {
                // subst.c:8172 parameter_brace_expand_rhs substitutes the
                // transformed element without evaluating its subscript again.
                if stored != bound
                    && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 51
                {
                    if let Some(key) = assign_site {
                        crate::executor::expand_braced_indices::assign_applied_store(key, stored);
                    }
                }
                return;
            }
            if self.reject_bad_array_subscript_assignment(name, prev_status) {
                return;
            }
            if self.apply_indirect_parameter_assignment(name, bound.clone(), prev_status) {
                return;
            }
            // GNU subst.c:8153 (parameter_brace_expand_rhs): the bind
            // was attempted (the set-test above failed) and the target
            // is att_noassign — ASSIGN_DISALLOWED refuses it with no
            // diagnostic and the expansion fails (EX_BADUSAGE DISCARD),
            // unlike the plain-statement bind, which the funnel
            // swallows silently with status 0 (rubash#2369).
            if self.assignment_target_is_noassign(name) {
                self.latch_parameter_assignment_failure(prev_status);
                return;
            }
            if !is_shell_name(name) {
                return;
            }
            if !self.apply_shell_assignment(name, bound, None) {
                self.latch_parameter_assignment_failure(prev_status);
            }
            return;
        }

        if let Some((name, value)) =
            super::expand_braced_ops::split_once_outside_subscript(inner, '=')
        {
            // rubash#1953: same target-form gate as the `:=` arm above —
            // an `=` inside another operator's word (`${a:-x=...}`) is
            // word text, not this fragment's assignment operator.
            if !parameter_assignment_target_form(name) {
                return;
            }
            if self.parameter_operator_value(name).is_some() {
                return;
            }
            // Mirror the `:=` arm above (GNU subst.c:9777 -> subst.c:10346
            // `case '='` -> parameter_brace_expand_rhs): memoize the resolved
            // alternate under the cross-pass site key so later passes reuse it
            // instead of re-expanding when AEPV_MEMO still holds pre-bind None
            // for an array-element target.
            let assign_site = crate::executor::expand_braced_indices::sub_site_key(inner);
            if let Some(key) = &assign_site {
                if crate::executor::expand_braced_indices::assign_applied_lookup(key).is_some() {
                    return;
                }
            }
            let value = self.expand_assignment_alternate_mut(value, double_quoted);
            if let Some(key) = &assign_site {
                crate::executor::expand_braced_indices::assign_applied_store(
                    key.clone(),
                    value.clone(),
                );
            }
            // Same bind-side dequote as the `:=` arm above (GNU subst.c:8096
            // dequote_string -> subst.c:8151 bind_variable): the double-quoted
            // context's IFS_GLUE whitespace protection is word-local and must
            // not be baked into the stored value (rubash#428); the quoted-null
            // sentinel comes out of the stored cell the same way
            // (dollar-star10 `recho $v` family).
            let bound = dequote_stored_parameter_value(
                crate::executor::command_substitution_values::decode_protected_ifs_chars(&value),
            );
            // Same assign-target re-evaluation as `:=` above.
            let _assign_site =
                crate::executor::expand_braced_indices::SubSiteGuard::new(usize::MAX);
            // rubash#1542: same pre-bind `$?` snapshot as the `:=` arm.
            let prev_status = self.exit_code;
            if let Some(stored) = self.apply_array_element_parameter_assignment(name, bound.clone())
            {
                // subst.c:8172 parameter_brace_expand_rhs substitutes the
                // transformed element without evaluating its subscript again.
                if stored != bound
                    && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 51
                {
                    if let Some(key) = assign_site {
                        crate::executor::expand_braced_indices::assign_applied_store(key, stored);
                    }
                }
                return;
            }
            if self.reject_bad_array_subscript_assignment(name, prev_status) {
                return;
            }
            if self.apply_indirect_parameter_assignment(name, bound.clone(), prev_status) {
                return;
            }
            // GNU subst.c:8153: same att_noassign refusal as the `:=`
            // arm above (rubash#2369).
            if self.assignment_target_is_noassign(name) {
                self.latch_parameter_assignment_failure(prev_status);
                return;
            }
            if !is_shell_name(name) {
                return;
            }
            if !self.apply_shell_assignment(name, bound, None) {
                self.latch_parameter_assignment_failure(prev_status);
            }
        }
    }

    fn apply_indirect_parameter_assignment(
        &mut self,
        name: &str,
        value: String,
        prev_status: i32,
    ) -> bool {
        let Some(indirect_name) = name.strip_prefix('!') else {
            return false;
        };
        if self.nameref_target_name(indirect_name).is_some() {
            return false;
        }
        let Some(target_name) = (match self.shell_state.env_vars.get(indirect_name) {
            Some(target_name) => Some(target_name.clone()),
            // GNU parameter_brace_find_indir (subst.c:7839-7881): a
            // positional/special source resolves to the parameter NAME
            // its value holds, so `${!0:=d}` binds $0's target
            // (rubash#3784).
            None if !is_shell_name(indirect_name) => {
                self.indirect_holder_target_name(indirect_name)
            }
            None => None,
        }) else {
            return false;
        };
        if self
            .apply_array_element_parameter_assignment(&target_name, value.clone())
            .is_some()
        {
            return true;
        }
        if !is_shell_name(&target_name) {
            return false;
        }
        // GNU subst.c:8153: an indirect target carrying att_noassign
        // refuses the bind the same way (rubash#2369).
        if self.assignment_target_is_noassign(&target_name) {
            self.latch_parameter_assignment_failure(prev_status);
            return true;
        }
        self.apply_shell_assignment(&target_name, value, None);
        true
    }
}

#[cfg(test)]
mod scanner_tests {
    use super::{scan_word_prefix_quote_state, word_has_assignment_fragment, WordPrefixScanner};

    #[test]
    fn successive_prefixes_match_fresh_walks_at_every_character_boundary() {
        for word in [
            r#"π\中\"'$(ignored)'$(cat <(echo "${a=x}"))${b=y}"#,
            r#"`ignored $( "${a=x}`"$(f ${c=z})"${b=y}"#,
            r#">('(') <(echo \) "${d}") "<(literal)"\"#,
        ] {
            for quoted in [false, true] {
                let mut scanner = WordPrefixScanner::new(quoted);
                for end in (0..=word.len()).filter(|&i| word.is_char_boundary(i)) {
                    let prefix = &word[..end];
                    assert_eq!(
                        scanner.scan(prefix),
                        scan_word_prefix_quote_state(prefix, quoted),
                        "prefix={prefix:?}, quoted={quoted}"
                    );
                }
            }
        }
    }

    #[test]
    fn skipped_child_fragments_restore_the_outer_assignment_context() {
        let word = r#"$(cat <(echo "${a=x}") ${b=y})"${c=z}"${d=w}"#;
        let mut scanner = WordPrefixScanner::new(false);
        for (fragment, expected) in [
            ("${a", (true, true)),
            ("${b", (false, true)),
            ("${c", (true, false)),
            ("${d", (false, false)),
        ] {
            let start = word.find(fragment).unwrap();
            assert_eq!(scanner.scan(&word[..start]), expected);
        }
        assert!(!word_has_assignment_fragment(
            r#"$(cat <(echo "${a=x}") ${b=y})"#
        ));
        assert!(word_has_assignment_fragment(word));
    }

    #[test]
    fn final_assignment_freezes_only_earlier_reads_with_a_literal_suffix() {
        let mut executor = crate::executor::Executor::new();
        executor.set_env("NIU_PREFIX", "");
        assert_eq!(
            executor.expand_case_word("${NIU_PREFIX:-d}/${NIU_PREFIX:=x}/${NIU_PREFIX:-d}-tail"),
            "d/x/x-tail"
        );
    }

    #[test]
    fn cs_span_in_plain_word() {
        let word = "A: $(printf '<%s> ' ${w=a\\ b}) | x";
        let start = word.find("${").unwrap();
        let (dq, cs) = scan_word_prefix_quote_state(&word[..start], false);
        assert!(cs, "plain-word CS body must be inside_cs, dq={dq}");
        assert!(!dq);
    }

    // rubash#3045: the in-double `"` arm used to clear in_double
    // without consuming the quote, so a `"..."` span inside a
    // `$(...)` body left in_double stuck true and its closing `)`
    // was swallowed — a fragment after the comsub read as inside_cs.
    #[test]
    fn cs_closes_after_quoted_span_in_comsub() {
        let word = "$(echo \"${v=x}\") ${w=y}";
        let after = word.find("${w").unwrap();
        let (dq, cs) = scan_word_prefix_quote_state(&word[..after], false);
        assert!(!cs, "body after a comsub with a quoted span is outer");
        assert!(!dq);
    }

    #[test]
    fn cs_span_in_quoted_word() {
        let word = format!(
            "{}{}",
            crate::executor::markers::STORAGE_WORD_PREFIX_STR,
            "A: $(printf '<%s> ' ${w=a\\ b}) | x"
        );
        let start = word.find("${").unwrap();
        let (dq, cs) = scan_word_prefix_quote_state(&word[..start], true);
        assert!(cs);
        assert!(!dq, "CS-local quoting, not the outer dquote");
    }

    #[test]
    fn direct_dquote_body() {
        let word = format!(
            "{}{}",
            crate::executor::markers::STORAGE_WORD_PREFIX_STR,
            "${v=a\\ b}"
        );
        let start = word.find("${").unwrap();
        let (dq, cs) = scan_word_prefix_quote_state(&word[..start], true);
        assert!(dq);
        assert!(!cs);
    }

    #[test]
    fn cs_closes_and_next_body_is_outer() {
        let word = format!(
            "{}{}",
            crate::executor::markers::STORAGE_WORD_PREFIX_STR,
            "A: $(f) ${v=a\\ b}"
        );
        let start = word.find("${").unwrap();
        let (dq, cs) = scan_word_prefix_quote_state(&word[..start], true);
        assert!(!cs, "body after the CS span is outer");
        assert!(dq);
    }

    // rubash#3045: `<(...)` / `>(...)` bodies run in a forked child
    // (GNU subst.c:6362 process_substitute, subst.c:6412 make_child
    // FORK_PROCSUB), so a `${v=...}` inside one is not a top-level
    // fragment of the enclosing word — same as `$(...)`.
    #[test]
    fn procsub_span_in_plain_word() {
        let word = "<(echo \"${v=leak}\" >/dev/null) ${w=x}";
        let leak = word.find("${v").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..leak], false);
        assert!(cs, "procsub body must be inside_cs");
        let after = word.find("${w").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..after], false);
        assert!(!cs, "body after the procsub span is outer");
    }

    #[test]
    fn procsub_output_span_in_plain_word() {
        let word = ">(tee \"${v=leak}\" >/dev/null) ${w=x}";
        let leak = word.find("${v").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..leak], false);
        assert!(cs, "output procsub body must be inside_cs");
        let after = word.find("${w").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..after], false);
        assert!(!cs, "body after the output procsub span is outer");
    }

    #[test]
    fn procsub_nested_in_comsub() {
        let word = "$(cat <(echo \"${v=leak}\")) ${w=x}";
        let leak = word.find("${v").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..leak], false);
        assert!(cs, "procsub nested in comsub must be inside_cs");
        let after = word.find("${w").unwrap();
        let (_, cs) = scan_word_prefix_quote_state(&word[..after], false);
        assert!(!cs, "body after the nested spans is outer");
    }
}

#[cfg(test)]
mod secondary_assignment_tests {
    use super::*;

    #[test]
    fn only_eager_nested_targets_are_collected() {
        // GNU subst.c:10346-10438 expands a default word only if selected.
        for text in [
            "a",
            "x:=literal",
            "v:=${other:=later}",
            "a[${i}]",
            "x:-${n:=1}",
        ] {
            assert!(secondary_assignment_targets(&secondary_assignment_texts(text)).is_empty());
        }
        let eager = secondary_assignment_texts("a[${i:=1}]");
        assert_eq!(secondary_assignment_targets(&eager), ["i"]);
        assert_eq!(parameter_assignment_target("v=x:=y"), Some("v"));
    }
}

fn is_plain_ascii_literal_pattern(pat: &str) -> bool {
    pat.bytes().all(|b| {
        (0x20..0x7f).contains(&b)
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
                    | b'#'
            )
    })
}

fn is_plain_ascii_literal_replacement(rep: &str) -> bool {
    rep.bytes().all(|b| {
        (0x20..0x7f).contains(&b) && !matches!(b, b'\\' | b'$' | b'`' | b'\'' | b'"' | b'~' | b'&')
    })
}

fn is_plain_ascii_alt_literal(alt: &str) -> bool {
    alt.bytes().all(|b| {
        (0x21..0x7f).contains(&b)
            && !matches!(
                b,
                b'$' | b'`' | b'\\' | b'\'' | b'"' | b'~' | b'*' | b'?' | b'[' | b']' | b'{' | b'}'
            )
    })
}

impl Executor {
    /// Returns the borrowed value of a plain set scalar ASCII variable (excluding
    /// dynamic getters, namerefs, arrays, associative arrays, and declared-unset
    /// variables) when its stored bytes are pure printable ASCII.
    fn plain_ascii_scalar_var_value(&self, name: &str) -> Option<&str> {
        if matches!(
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
                | "GROUPS"
                | "LINENO"
                | "BASH_COMMAND"
                | "SHELLOPTS"
                | "BASHOPTS"
                | "PIPESTATUS"
                | "HISTCMD"
                | "BASH_LINENO"
                | "BASH_ARGC"
                | "BASH_ARGV"
                | "BASH_REMATCH"
                | "DIRSTACK"
                | "UID"
                | "EUID"
                | "PPID"
                | "SHLVL"
                | "PWD"
                | "OLDPWD"
                | "IFS"
                | "OPTIND"
                | "OPTARG"
        ) {
            return None;
        }
        let env = &self.shell_state.env_vars;
        let attrs = env.attr_of(name);
        if attrs.nameref || attrs.array || attrs.assoc || attrs.declared_unset {
            return None;
        }
        let value = env.get(name)?;
        if value.bytes().all(|b| (0x20..0x7f).contains(&b)) {
            Some(value)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod expw_default_subst_fastpath_tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::parser::parse;

    /// Compare `expand_braced_parameter_fragment_in_word` (new fast paths) against
    /// `expand_braced_parameter_word` (unmodified read-only reference path) on
    /// pure `${...}` expressions to guarantee byte-for-byte equivalence.
    fn assert_expw_equiv(setup: &str, exprs: &[&str]) {
        let mut ex = Executor::new();
        if !setup.is_empty() {
            let ast = parse(&tokenize(setup));
            ex.execute_ast(&ast).expect("setup");
        }
        for expr in exprs {
            let name = expr
                .strip_prefix("${")
                .and_then(|s| s.strip_suffix('}'))
                .expect("expr must be ${...}");
            let fast = ex
                .expand_braced_parameter_fragment_in_word(name, SubstitutionQuoteContext::Unquoted);
            let reference = ex.expand_braced_parameter_word(expr, name);
            assert_eq!(fast, reference, "mismatch on {expr} with setup={setup:?}");
        }
    }

    #[test]
    fn expw_len_subst_and_default_alt_fastpaths_match_reference() {
        let setup = r#"x="hello_world_foo_bar"; empty=""; slash="a/b/c""#;
        assert_expw_equiv(
            setup,
            &[
                "${#x}",
                "${#empty}",
                "${#unset_var}",
                "${x/world/WORLD}",
                "${x//_/--}",
                "${x/missing/X}",
                "${x/hello_}",
                "${x//_}",
                "${slash/b/X/Y}",
                "${x/world/a&b}",
                "${x/#hello/HI}",
                "${x/%bar/BAR}",
                "${x:-fallback}",
                "${empty:-fallback}",
                "${unset_var:-fallback}",
                "${empty-fallback}",
                "${unset_var-fallback}",
                "${x:+alt}",
                "${empty:+alt}",
                "${unset_var:+alt}",
                "${empty+alt}",
                "${unset_var+alt}",
            ],
        );
    }

    #[test]
    fn expw_fastpaths_respect_nocasematch_and_special_vars() {
        assert_expw_equiv(
            r#"shopt -s nocasematch; x="Hello_World""#,
            &["${x/hello/HI}", "${x//o/O}"],
        );
        assert_expw_equiv(
            r#"arr=(one two); declare -n ref=x; x="hello_world"; declare u"#,
            &["${#arr}", "${#ref}", "${#u}", "${ref/world/W}", "${u:-fb}"],
        );
    }
}
