mod redirect_target;

pub(in crate::executor) use redirect_target::{
    redirect_operand_literal, redirect_operand_pre_fold_dequoted,
};

use super::*;
use crate::executor::markers::STORAGE_WORD_PREFIX;

thread_local! {
    /// Whether the fragment currently being dispatched sits inside a
    /// quoted word context (double quotes or a here-document body) for
    /// the extquote `$'name'` decode gate in the embedded walker.
    ///
    /// GNU translates a `$'...'` parameter name while READING the word
    /// (parse.y parse_matched_pair), so the verdict is a property of
    /// the enclosing word's quoting, and it reaches fragments nested
    /// inside that word's pattern / replacement sub-words (the
    /// DOLBRACE_QUOTE / DOLBRACE_QUOTE2 regions). The pattern pipeline
    /// expands those sub-words through the context-free embedded
    /// walker, which would otherwise re-judge the nested fragment as
    /// unquoted and reject a name the enclosing word's quoting admits
    /// (rubash#2650: `"${x#${$'x1'%$'t'}}"` was a bad substitution while
    /// the same fragment in a default word expanded). The whole-word
    /// dispatchers and the walker's own `${` arm record the context
    /// here for the duration of one fragment dispatch; the scope is
    /// always restored, so an unquoted fragment nested inside a quoted
    /// one (a command-substitution body runs its own dispatches, which
    /// record their own context) is judged on its own quoting.
    static EXTQUOTE_NAME_QUOTED_CONTEXT: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Run `f` with the extquote-name quoted-context record set to
/// `quoted` (see [`EXTQUOTE_NAME_QUOTED_CONTEXT`]); the previous value
/// is restored on return.
pub(in crate::executor) fn with_extquote_name_quoted_context<T>(
    quoted: bool,
    f: impl FnOnce() -> T,
) -> T {
    let previous = EXTQUOTE_NAME_QUOTED_CONTEXT.with(|slot| slot.replace(quoted));
    let result = f();
    EXTQUOTE_NAME_QUOTED_CONTEXT.with(|slot| slot.set(previous));
    result
}

/// The recorded extquote-name quoted context for the fragment being
/// dispatched (see [`EXTQUOTE_NAME_QUOTED_CONTEXT`]).
pub(in crate::executor) fn extquote_name_quoted_context() -> bool {
    EXTQUOTE_NAME_QUOTED_CONTEXT.with(|slot| slot.get())
}

/// GNU bash accepts an ANSI-C quoted span as the parameter name (the extquote
/// feature: subst.c expand_brace_dollar decodes the name word and re-dispatches
/// the expansion). Only $'...' is accepted; single-quoted, double-quoted, and
/// nested-braced names are bad substitutions, so they are deliberately not tried
/// here. The span may be the whole name (${$'x1'}) or the leading part of an
/// operator form (${$'x1'%t}, ${$'x1'-fallback}). Returns the rewritten
/// body, or None when the name is not a decodable dollar-quoted span.
pub(in crate::executor) fn resolve_dollar_quoted_parameter_name(name: &str) -> Option<String> {
    if !name.starts_with("$'") {
        return None;
    }
    let chars: Vec<char> = name.chars().collect();
    if chars.len() < 3 || chars[0] != '$' || chars[1] != '\'' {
        return None;
    }
    let mut body = String::new();
    let mut index = 2usize;
    while index < chars.len() {
        if chars[index] == '\'' {
            break;
        }
        if chars[index] == '\\' && index + 1 < chars.len() {
            body.push(chars[index]);
            body.push(chars[index + 1]);
            index += 2;
            continue;
        }
        body.push(chars[index]);
        index += 1;
    }
    if index >= chars.len() {
        return None;
    }
    let decoded = crate::lexer::ansi::decode_ansi_c_quoted(&body);
    // The decoded word re-dispatches parameter_brace_expand, whose
    // valid_brace_expansion_word accepts shell names, positional digits and
    // the special parameters (`${$'1'}` reads $1, `${$'#'}` reads $#) —
    // the same class parameter_ops::is_parameter_error_name covers
    // (rubash#539: `"${x:${$'1'}}"` offsets through $1).
    if !crate::executor::parameter_ops::is_parameter_error_name(&decoded) {
        return None;
    }
    let rest: String = chars[index + 1..].iter().collect();
    let resolved = if rest.is_empty() {
        decoded
    } else {
        format!("{}{}", decoded, rest)
    };
    (resolved != name).then_some(resolved)
}

/// Skip a bracketed expansion span in a raw word, starting at the
/// opening bracket: depth-counted, and an escaped bracket neither nests
/// nor closes. Returns the index just past the matching close, or the
/// end of input for an unterminated span.
fn skip_raw_expansion_span(chars: &[char], mut index: usize, open: char, close: char) -> usize {
    let mut depth = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 1,
            ch if ch == open => depth += 1,
            ch if ch == close => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            _ => {}
        }
        index += 1;
    }
    index
}

/// rubash#3089: does the raw word carry anything whose IFS protection
/// depends on mark_quoted_ifs_from_raw's raw simulation? That pass
/// protects exactly two things, and only when its simulation reproduces
/// the cooked word (a mismatch returns the word with no quoted marks
/// applied): IFS characters inside quoted spans, recorded per character
/// (its push_quoted_char), and expansion results at quoted sites,
/// recorded per introducer. Everything else is protected without it:
/// literal non-whitespace IFS characters are glued by
/// mark_literal_ifs_chars unconditionally, and `$'...'`-decoded or
/// backslash-escaped blanks ride their ANSI_C_IFS_GUARD pairs from the
/// decode itself. So when the raw word contains neither a quoted IFS
/// character nor a quoted expansion introducer, a simulation bail
/// cannot leave an IFS character unprotected in the marked expansion,
/// and the field splitter's count on it is trustworthy even when no
/// protection carrier survives into the expansion (a quoted character
/// that is not an IFS character at all — IFS=`:` and a quoted space —
/// needs no carrier).
///
/// Conservative by construction (a hit only ever withholds trust):
/// expansion spans outside quotes are skipped whole (quotes inside
/// them are the expansion's own syntax, not word quoting), and an IFS
/// character inside a `$'...'` / `$"..."` span counts as dependent —
/// its decoded form is word data, and only the span's blanks are
/// self-guarded.
fn raw_word_has_simulation_dependent_ifs(raw: &str, ifs: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            // Single-quoted span: every char is data (a backslash does
            // not escape here); an IFS char is simulation-recorded.
            if ch == '\'' {
                in_single = false;
            } else if ifs.contains(ch) {
                return true;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            // Outside single quotes a backslash escapes the next char —
            // inside double quotes only before $ ` " \ or newline; before
            // anything else there the backslash itself is span data and
            // the next char keeps its normal reading (the marking walk's
            // double-quote backslash arm).
            if in_double {
                match chars.get(index + 1).copied() {
                    Some('$' | '`' | '"' | '\\' | '\n') => index += 2,
                    _ => {
                        if ifs.contains(ch) {
                            return true;
                        }
                        index += 1;
                    }
                }
            } else {
                index += 2;
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                // A quoted expansion site: its result's protection is
                // one of the simulation's recordings.
                '$' | '`' => return true,
                _ if ifs.contains(ch) => return true,
                _ => {}
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '`' => {
                // Command substitution outside quotes: command text,
                // not word data — skip to the closing backquote.
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
            }
            '$' => match chars.get(index + 1).copied() {
                Some(quote @ ('\'' | '"')) => {
                    // $'...' / $"..." span: skip it, counting any IFS
                    // character in the span as dependent (see the doc).
                    index += 2;
                    while index < chars.len() && chars[index] != quote {
                        if chars[index] == '\\' {
                            index += 1;
                        } else if ifs.contains(chars[index]) {
                            return true;
                        }
                        index += 1;
                    }
                }
                Some('{') => {
                    index = skip_raw_expansion_span(&chars, index + 1, '{', '}');
                    continue;
                }
                Some('(') => {
                    index = skip_raw_expansion_span(&chars, index + 1, '(', ')');
                    continue;
                }
                _ => {}
            },
            _ => {}
        }
        index += 1;
    }
    false
}

impl Executor {
    /// One-shot gate for the `bad substitution` diagnostic (rubash#3499):
    /// returns true only for the first report in the current latch
    /// lifetime. GNU subst.c:10277-10288 reports the FIRST expansion
    /// failure of a word list and abandons the rest, so a word (or
    /// pipeline element) expanded on several paths — the stage scan
    /// plus the dispatch arms, a speculative concurrent attempt plus
    /// the sequential re-expansion, the compound stage's assignment
    /// pre-pass plus its subshell execution — must print the
    /// diagnostic exactly once. The verdict latch
    /// (`parameter_bad_substitution`) still sets at every site; only
    /// the print is deduplicated. The budget clears wherever the
    /// verdict is consumed (abort_on_expansion_errors, the assignment
    /// loop, the pipeline stage harvest, command-substitution
    /// boundaries) and rides the save/restore brackets that keep a
    /// read-side walk transparent, so a spent budget can neither
    /// suppress a later command's diagnostic nor re-print inside one
    /// command's expansion. Same shape as the arithmetic print latch
    /// (`arithmetic_expansion_error.replace(true)`).
    pub(in crate::executor) fn bad_substitution_report_first(&self) -> bool {
        !self.shell_state.bad_substitution_reported.replace(true)
    }

    /// rubash#3969: report and latch one brace product's expansion-layer
    /// failure — GNU subst.c:11568-11593 (expand_word_internal's `` ` ``
    /// case, SX_REQMATCH string_extract). brace_expand_word_list hands
    /// each product to expansion as a fresh word, so a sequence element
    /// that is a raw backquote glued to further text (`` `x ``, `` `1 ``,
    /// `` `$x `` — `{a..A}x`, `{a..A}{1..2}`, `{a..A}$x`) reads as an
    /// unclosed command substitution and fails the WHOLE word list:
    /// expand_word_error -> exp_jump_to_top_level(DISCARD)
    /// (subst.c:13093-13110). `tail` is the product's raw text from the
    /// backquote to the end of the word (string+t_index), matching
    /// report_error's `bad substitution: no closing "`" in %s`. The
    /// command-list consumers of parameter_bad_substitution own the
    /// abort; the diagnostic print joins the report-once budget like
    /// every `bad substitution` site. The verdict latches with the
    /// discard-only class marker (`bad_substitution_discard_only`):
    /// GNU's `` ` `` case returns &expand_wdesc_error, never the fatal
    /// sentinel, so no consumer may promote this class to FORCE_EOF
    /// under posixly_correct.
    pub(in crate::executor) fn report_brace_product_backquote_failure(&self, tail: &str) {
        if self.bad_substitution_report_first() {
            let line = self
                .shell_state
                .env_vars
                .get("__RUBASH_CURRENT_LINE")
                .and_then(|line| line.parse::<usize>().ok())
                .unwrap_or(1);
            self.write_diagnostic_fd2(
                format!(
                    "{}bad substitution: no closing \"`\" in {}\n",
                    self.error_prefix_at_line(line),
                    tail
                )
                .as_bytes(),
            );
        }
        // First verdict wins (GNU abandons the word list at its first
        // expansion failure): only a latch this report actually raises
        // takes the discard-only class — a verdict already latched by
        // the `${...}` class keeps that class.
        if !self.shell_state.parameter_bad_substitution.replace(true) {
            self.shell_state.bad_substitution_discard_only.set(true);
        }
    }

    pub(crate) fn expand_word(&self, word: &str) -> String {
        let _xpass = crate::executor::expand_braced_indices::SubXpassFrame::new();
        let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new_if_absent();
        if let Some(value) = self.expand_marked_or_special_word(word) {
            return value;
        }

        if let Some(value) = self.expand_assignment_word(word) {
            return value;
        }

        if let Some(value) = self.expand_substitution_word(word) {
            return value;
        }

        // rubash#3045: take the whole-word `${...}` arm only when the word
        // IS one `${...}` fragment. The naive strip_prefix/strip_suffix
        // below pairs the first `${` with the LAST `}` — for a
        // multi-fragment word ending in `}` (`${a:-d}/${a:=x}`) it
        // mis-extracts the body as `a:-d}/${a:=x` and, worse, installs a
        // spurious fragment site (word, 0) before delegating to the
        // embedded walker, which then keys the same fragments one level
        // deeper ([0, 0] / [0, 1]). The cross-pass memos the apply pass
        // keys at [0] / [1] — the rubash#1169 frozen-fragment map and the
        // `:=` applied-value memo — then miss on the render, so an
        // earlier fragment re-derives against the post-assignment value
        // and a `$(...)` alternate can re-execute. The same
        // strip-prefix/strip-suffix pitfall is documented at
        // parameter_ops.rs:345-351; use the brace-matching whole-word
        // check here, so multi-fragment words fall through to the
        // embedded walker (which is also the arm's own delegation for
        // them, via expand_braced_parameter_word) with no spurious
        // site. Genuine whole-word fragments — including the `${ cmd; }`
        // / `${| cmd; }` nofork forms above, whose braces match at the
        // word end — still take this arm unchanged.
        if braced_parameter_spans_whole_word(word) {
            if let Some(name) = word
                .strip_prefix("${")
                .and_then(|rest| rest.strip_suffix('}'))
            {
                // GNU parser.h:85 FUNSUB_CHAR + parse.y:4475-4516: `${` +
                // blank/newline/`|` is a bash-5.3 nofork command substitution
                // (`${ cmd; }` / `${| cmd; }`), executed by function_substitute
                // (subst.c:6917) rather than the parameter machinery. The body
                // must be a terminated command list (`;`/newline before `}`).
                if let Some(introducer) = name.chars().next() {
                    if crate::executor::command_substitution::funsub_introducer(introducer)
                        .is_some()
                    {
                        let body = &name[1..];
                        if crate::executor::command_substitution::funsub_body_is_terminated(body) {
                            let valsub = introducer == '|';
                            return protect_command_substitution_output(
                                &substitution_result_visible_text(
                                    &self.function_substitute(body, valsub),
                                ),
                            );
                        }
                    }
                }
                // When the word IS the `${}` fragment being expanded (no
                // enclosing fragment site), record site (word, 0) so the
                // `:=`/`-=` layered re-checks dedup subscript side effects
                // (SUB_RES_XPASS). An active site means the `${` walker arm
                // already named this fragment — keep it.
                let _site_guard = (!crate::executor::expand_braced_indices::sub_site_active())
                    .then(|| crate::executor::expand_braced_indices::SubSiteGuard::new(0));
                return self.expand_braced_parameter_word(word, name);
            }
        }

        if let Some(name) = word.strip_prefix('$') {
            if is_shell_name(name) {
                return self
                    .dynamic_parameter_value(name)
                    .or_else(|| self.shell_variable_value(name))
                    .unwrap_or_default();
            }
        }

        // rubash#2216: the walk runs with expansion-result protection
        // (see expand_embedded_parameters_protecting_results) because
        // the trailing unescape pass below — gated on the source word
        // containing `$(` or a backtick, exactly like the mut walker's
        // — runs over the assembled string and would otherwise eat
        // backslashes that arrived as expansion DATA (a sibling
        // variable's value in a redirect operand is the filed shape).
        let expanded = self.expand_embedded_parameters_protecting_results(word);
        let expanded = if word.contains("$(") || word.contains('`') {
            restore_command_substitution_output(
                &restore_protected_replacement_quotes(&unescape_remaining_shell_escapes(&expanded))
                    .replace("\\\\'", "'")
                    .replace("\\'", "'"),
            )
        } else {
            restore_protected_replacement_quotes(&expanded)
        };
        // Restore the protection carrier now that the unescape pass has
        // run (it could not see the carried backslashes, which is the
        // point). GNU subst.c:4807 dequote_string strips only CTLESC
        // bytes; the carrier is this boundary's CTLESC port.
        crate::executor::markers::restore_bare_sentinels(
            &expanded,
            &[(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\")],
        )
    }

    /// GNU `expand_word` + `string_list` over one command line — the
    /// expansion tail of bashline.c:2982 `shell_expand_line`, after
    /// the host's history/alias legs. The line is split into shell
    /// words with quote information preserved
    /// (`parse.y`/`quotes.rs` quote removal), each word expands
    /// through the engine (`expand_word`), unquoted results
    /// field-split on IFS (subst.c `expand_word` → `word_list_split`),
    /// and the fields rejoin with single spaces (`string_list`).
    ///
    /// Filename globbing is deliberately NOT performed: GNU's
    /// `expand_string`/`expand_word` comment says globbing belongs to
    /// command expansion, never to word or string expansion, and
    /// `shell_expand_line` calls `expand_word` (bashline.c:3031).
    /// A quoted expansion keeps its spacing (`"$v"` with `a  b`
    /// stays one word); an unquoted one splits (`echo $v` → `echo
    /// a b`).
    pub(crate) fn expand_shell_words(&self, line: &str) -> String {
        let ifs = self.shell_state.env_vars.get("IFS").map(String::as_str);
        let mut fields: Vec<String> = Vec::new();
        for (word, quoted) in
            crate::executor::alias_helpers::split_shell_words_with_quote_info(line)
        {
            let expanded = self.expand_word(&word);
            if quoted {
                fields.push(expanded);
            } else {
                fields.extend(crate::executor::arrays::field_split_values_with_ifs(
                    &expanded, ifs,
                ));
            }
        }
        fields.join(" ")
    }

    pub(in crate::executor) fn expand_braced_parameter_word(
        &self,
        word: &str,
        name: &str,
    ) -> String {
        if !braced_parameter_spans_whole_word(word) {
            return self.expand_embedded_parameters(word);
        }
        if let Some(resolved) = resolve_dollar_quoted_parameter_name(name) {
            return without_pending_diagnostic_raw(|| {
                self.expand_braced_parameter_word(word, &resolved)
            });
        }

        // rubash#1169: a pure fragment that precedes a `:=`/`=` assignment
        // to a variable it reads was frozen by the assignment pre-scan at
        // its pre-assignment value (GNU evaluates a word's fragments
        // strictly left-to-right); the live env already carries the
        // assignment, so re-deriving here would leak it backwards.
        if let Some(frozen) = crate::executor::expand_braced_indices::frozen_fragment_for(name) {
            return frozen;
        }

        // The bad-substitution diagnostic reports the word GNU was expanding
        // (subst.c:10278), which for a walked fragment is the ENCLOSING word
        // the walker recorded. Consume the one-shot record here so a nested
        // fragment cannot inherit it (rubash#758). A word with no record —
        // a `${...}` fragment handed to expand_word directly — is parser
        // text by construction (runtime strings always arrive through a
        // walker that records), so it cites canonical comsub spans.
        let pending_diag = take_pending_diagnostic_word_record();

        // Plain identifier fast path (`${var}`): a valid shell identifier
        // contains no quote, operator, subscript, or indirection, so all
        // bad-substitution gates and operator arms below are provably inert.
        if is_shell_name(name) {
            return self
                .dynamic_parameter_value(name)
                .or_else(|| {
                    self.shell_variable_value(name)
                        .map(|value| shell_safe_value(&value))
                })
                .unwrap_or_default();
        }

        // Plain indirect identifier fast path (`${!ref}`): `!` followed by a
        // valid shell identifier contains no quotes, bad-substitution syntax,
        // or prefix-list suffix, so dispatch straight to indirect expansion.
        if let Some(indirect_name) = name.strip_prefix('!') {
            if is_shell_name(indirect_name) {
                if let Some(value) = self.expand_braced_special_or_indirect_parameter(
                    name,
                    !extquote_name_quoted_context(),
                ) {
                    return value;
                }
            }
        }

        // GNU subst.c:10272-10288 (parameter_brace_expand): the parameter
        // name is terminated by the first character that cannot be part of
        // it; when that character starts no operator the switch default
        // raises "bad substitution". A quote at name position
        // (`${'x1'%'t'}`, `${x'y'}`) hits it — quotes are only legal in the
        // word part, after a real operator. Detected here (not in the
        // command pre-scan) because a nested `${}` inside a pattern or
        // alternate word reaches expansion only when that word is actually
        // evaluated (`${x-${'x1'%'t'}}` with x set is silent in GNU).
        if braced_name_ends_on_quote(name) {
            // rubash#3499: one diagnostic per latch lifetime — a word
            // re-expanded on the stage scan, the dispatch arms, or a
            // speculative attempt must not print again.
            if self.bad_substitution_report_first() {
                let diagnostic_word =
                    format_taken_diagnostic_word_for_display(pending_diag, word, false);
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

        // GNU subst.c:10042-10046: `valid_brace_expansion_word` gates the
        // extracted parameter name BEFORE any operator arm; every failure is
        // the subst.c:10276-10288 `bad substitution` default. Detected here
        // (like the quote check above) rather than in a command pre-scan so
        // a bad name nested in an unevaluated word (`${x:-${(M)y}}` with x
        // set) stays silent, matching GNU's lazy expansion.
        if braced_name_is_bad_substitution(name) {
            // rubash#3499: one diagnostic per latch lifetime (see
            // bad_substitution_report_first).
            if self.bad_substitution_report_first() {
                let diagnostic_word =
                    format_taken_diagnostic_word_for_display(pending_diag, word, false);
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

        // GNU subst.c:9978-10007 parameter_brace_expand: `${!PREFIX@}` /
        // `${!PREFIX*}` with a valid-name prefix lists every variable name
        // beginning with PREFIX (all_variables_matching_prefix, strcmp
        // order) — `@` joins with spaces (one field per name after field
        // splitting, "$@" semantics), `*` joins with IFS[0] ("$*"
        // semantics). Detected before valid_brace_expansion_word so the
        // trailing `@`/`*` is the list marker, never an operator tail
        // (rubash#338: `${!v@}` listed as bad substitution).
        if let Some(rest) = name.strip_prefix('!') {
            if let Some(prefix) = rest.strip_suffix(['@', '*']) {
                if !prefix.is_empty() && is_shell_name(prefix) {
                    let mut names: Vec<String> = self
                        .shell_state
                        .env_vars
                        .keys()
                        .filter(|candidate| {
                            is_shell_name(candidate) && candidate.starts_with(prefix)
                        })
                        .cloned()
                        .collect();
                    names.sort_unstable();
                    let separator = if rest.ends_with('*') {
                        self.ifs_first_char_separator()
                    } else {
                        " ".to_string()
                    };
                    return names.join(&separator);
                }
            }
        }

        if let Some(value) =
            self.expand_braced_special_or_indirect_parameter(name, !extquote_name_quoted_context())
        {
            return value;
        }

        if let Some(value) = self.expand_braced_indexed_parameter(name) {
            return value;
        }

        if name.as_bytes().contains(&b'/') {
            if let Some(value) = self.expand_braced_replacement_parameter(name) {
                return value;
            }
        }

        // rubash#3581: the `${}` fragment's recorded quote context
        // (EXTQUOTE_NAME_QUOTED_CONTEXT: `in_double || double_quoted ||
        // heredoc` at the embedded-walker dispatch sites) is what GNU's
        // `quoted` flag means for the `#`/`%` silent gate — a quoted or
        // heredoc-context list subject keeps QUOTED_NULL and diagnoses
        // where the unquoted joined "" stays silent.
        if let Some(value) =
            self.expand_braced_pattern_or_transform_parameter(name, extquote_name_quoted_context())
        {
            return value;
        }

        if let Some(value) = self.expand_braced_operator_or_array_parameter(name) {
            return value;
        }

        self.dynamic_parameter_value(name)
            .or_else(|| {
                self.shell_variable_value(name)
                    .map(|value| shell_safe_value(&value))
            })
            .unwrap_or_default()
    }

    fn expand_marked_or_special_word(&self, word: &str) -> Option<String> {
        if let Some(word) = word.strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX) {
            return Some(self.expand_embedded_parameters(word));
        }

        if let Some(word) = word.strip_prefix(STORAGE_WORD_PREFIX) {
            return Some(self.expand_quoted_parameter_word(word));
        }

        match word {
            "$?" => Some(self.dollar_question_status().to_string()),
            "$$" => Some(self.shell_pid_value().to_string()),
            "$!" => Some(self.last_background_pid_value()),
            "$@" => Some(self.shell_state.positional_window().join(" ")),
            // Bash joins `$*` with the first character of IFS, not a space.
            "$*" => Some(
                self.shell_state
                    .positional_window()
                    .join(&self.ifs_first_char_separator()),
            ),
            "$#" => Some(self.shell_state.positional_window().len().to_string()),
            "$-" => Some(self.shell_option_flags()),
            _ => {
                if let Some(expanded) = self.expand_tilde_prefix_word(word) {
                    return Some(expanded);
                }
                tilde_expand::expand_word_prefix(word, &self.shell_state.env_vars)
            }
        }
    }

    /// GNU subst.c:11497-11512 (expand_word_internal, case '~'): the
    /// tilde pass inside the word walk. The resolved prefix joins the
    /// word as a quoted string (add_quoted_string, subst.c:11862 —
    /// [`tilde_expand::protect_tilde_prefix`]) and the walk CONTINUES
    /// with the remainder: expansions in the remainder run, split and
    /// quote exactly as if the prefix were literal text in front of
    /// them. The recursion into expand_word is the continuation — the
    /// remainder always starts at the `/` that ended the prefix, so it
    /// re-enters every stage below this one and can never re-trigger
    /// the tilde pass itself.
    ///
    /// Falls back (None) when there is nothing to continue with: a
    /// word that is exactly a tilde prefix, or a prefix that does not
    /// resolve — the historical whole-word
    /// [`tilde_expand::expand_word_prefix`] owns those shapes verbatim
    /// (including its `:`-glued user tails).
    fn expand_tilde_prefix_word(&self, word: &str) -> Option<String> {
        let (prefix, remainder) =
            tilde_expand::tilde_prefix_split(word, &self.shell_state.env_vars)?;
        if remainder.is_empty() {
            return None;
        }
        let protected = tilde_expand::protect_tilde_prefix(&prefix, self.current_ifs());
        Some(format!("{protected}{}", self.expand_word(remainder)))
    }

    /// The IFS value field splitting will use for a word expanded
    /// right now: the live variable, or the default whitespace when
    /// unset (field_split_values_with_ifs's contract in arrays.rs).
    pub(in crate::executor) fn current_ifs(&self) -> &str {
        self.shell_state
            .env_vars
            .get("IFS")
            .map(String::as_str)
            .unwrap_or(" \t\n")
    }

    fn expand_assignment_word(&self, word: &str) -> Option<String> {
        // GNU general.c:480 assignment(): assignment-ness is decided on the
        // raw token before expansion (see the matching removal in
        // expand_word_mut_with_context); expanding the name portion here
        // applied side effects for words that are not assignments at all.
        let (name, value) = split_assignment_word(word)?;
        // rubash#3441 (F1): mirror the mut path's split arm
        // (parameter_core.rs): this arm splits the word at `=` and expands
        // the RHS as its own word, so record the whole word for the RHS
        // expansion — GNU subst.c:10278 names the whole word
        // expand_word_internal was expanding, and the walker's `${` arm
        // keeps an already-recorded enclosing word (install-if-absent).
        // Compound values are excluded, as there: GNU names the ELEMENT
        // word there (`[0]=${-x}` for `a=([0]=${-x})`), which needs
        // element-boundary tracking of its own. Quoted values are excluded
        // too, as there: the word carries the QUOTED_ASSIGNMENT_VALUE
        // transport byte after `=`, which must never reach a diagnostic.
        if value.starts_with(COMPOUND_ASSIGNMENT_MARKER)
            || value.starts_with(tilde_expand::QUOTED_ASSIGNMENT_VALUE)
        {
            return Some(self.expand_plain_assignment_word(name, value));
        }
        // `expand_word` only ever sees parser-read text (here-document
        // bodies and prompt strings expand through the embedded walkers,
        // never this entry), so the record is never runtime text
        // (rubash#3543). When a raw record is active the citation is
        // rebuilt from the raw word instead, so no cooked record is
        // installed (rubash#4029).
        with_pending_diagnostic_word_if(!pending_diagnostic_raw_active(), word, false, || {
            Some(self.expand_plain_assignment_word(name, value))
        })
    }

    fn expand_plain_assignment_word(&self, name: &str, value: &str) -> String {
        let quoted = value.starts_with(tilde_expand::QUOTED_ASSIGNMENT_VALUE);
        let value = tilde_expand::strip_assignment_quote_marker(value);
        if quoted {
            if let Some(expanded) = self.expand_quoted_array_assignment_value(value) {
                return format!("{name}={expanded}");
            }
        }
        let compound_assignment = value.starts_with(COMPOUND_ASSIGNMENT_MARKER);
        let raw_value = value
            .strip_prefix(COMPOUND_ASSIGNMENT_MARKER)
            .unwrap_or(value);
        // GNU subst.c:4357 expand_string_assignment (W_ASSIGNMENT,
        // subst.c:11432): unquoted element values of a compound assignment
        // undergo the assignment tilde pass on the RAW word, before
        // parameter expansion, so tilde text produced by $params is never
        // re-expanded (array.tests: aa=([0]=~/a:~/b) expands both segments
        // while w=([0]=~/a [1]=$p) keeps $p's result literal). Quoted
        // elements stay literal; quoted whole-RHS values skip the pass.
        let tilde_raw_owned;
        let raw_value = if !quoted && raw_value.starts_with('(') && raw_value.ends_with(')') {
            tilde_raw_owned = self.expand_tilde_in_compound_assignment(name, raw_value);
            &tilde_raw_owned
        } else {
            raw_value
        };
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
        // leak into scalar storage (`y="($x)"` stored `(\x10"v1.0")`).
        if compound_assignment {
            if let Some(expanded) = self.expand_unquoted_parameter_compound_assignment(raw_value) {
                let marker = COMPOUND_ASSIGNMENT_MARKER.to_string();
                return format!("{name}={marker}{expanded}");
            }
            if let Some(expanded) = self.expand_compound_positional_at_assignment(
                raw_value,
                quoted,
                self.compound_assignment_is_assoc(name),
            ) {
                let marker = COMPOUND_ASSIGNMENT_MARKER.to_string();
                return format!("{name}={marker}{expanded}");
            }
        }
        // GNU arrayfunc.c:557 expand_compound_array_assignment tokenizes the
        // raw parenthesized text first; the preserve variant keeps element
        // quote syntax so the storage tokenizer sees GNU's raw words
        // (assoc11.sub quote elements, d=(x $(echo 'y z') w) assoc glue).
        // GNU subst.c: expand_word_internal applies tilde expansion to the
        // RAW word BEFORE parameter expansion. A tilde that comes from
        // ${param} expansion is never re-expanded (unicode1.sub: EChar=${Array[0x7e]}
        // where the value is "~" must stay literal), and a glued `~$u` is
        // judged on its raw text: the would-be user name `$u` fails the
        // passwd lookup, so the segment stays literal and the parameter is
        // expanded afterwards into the unexpanded text (rubash#1417:
        // `u=/x; v=~$u` is `~/x`, not `$HOME/x`). GNU expands `~` at the
        // start of the RHS and after every `:` in an assignment value
        // (subst.c:11410-11460 internal_tilde + assignoff tracking).
        // A compound `( ... )` RHS already took its per-element tilde pass
        // (assign_assoc_from_kvlist key/value split, arrayfunc.c:630) — a
        // whole-text `:`-tilde would wrongly expand `~` inside key-position
        // elements like `p:~/r` that GNU leaves literal.
        let tilde_first = !quoted
            && !compound_assignment
            && tilde_expand::assignment_value_needs_tilde_expansion(value, true)
            && (self
                .shell_state
                .env_vars
                .get("__RUBASH_POSIX_MODE")
                .map(String::as_str)
                != Some("1")
                || value.starts_with("~/"));
        let expanded = if compound_assignment {
            self.expand_embedded_parameters_compound(value)
        } else if tilde_first {
            // rubash#2651: the tilde pass result is data for the rest
            // of the walk (GNU subst.c:11862 add_quoted_string); the
            // protected form carrier-encodes the resolved prefixes so
            // this second walk cannot rescan them.
            self.expand_embedded_parameters(&self.expand_assignment_tilde_protected(value))
        } else {
            self.expand_embedded_parameters(value)
        };
        let expanded = if quoted {
            expanded.replace(crate::executor::markers::CTLESC, "")
        } else {
            expanded
        };

        format!("{name}={expanded}")
    }

    fn expand_substitution_word(&self, word: &str) -> Option<String> {
        if let Some(expanded) = self.expand_backtick_substitution(word) {
            return Some(restore_command_substitution_output(
                &command_substitution_word_split(&expanded),
            ));
        }

        if let Some(value) = self.expand_dirstack_tilde(word) {
            return Some(value);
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
            let expression = self.expand_arithmetic_special_parameters(expression);
            // rubash#4689: a non-fatal or fatal expansion error inside the
            // arithmetic body (e.g. `${#UNDEF[@]}` under `set -u`) abandons
            // the arithmetic expansion before evaluating side effects like
            // `(x=7)` or synthesizing a bogus syntax error.
            if self.shell_state.arithmetic_nonfatal_error.get()
                || self.shell_state.arithmetic_fatal_error.get()
            {
                return Some(String::new());
            }
            // Pending deferred arithmetic writes are part of the effective
            // environment for this expansion (GNU applies redirect-side-effect
            // assignments immediately, so a later `$((` in the same command
            // sees them).
            let overlaid =
                crate::executor::expand_braced_indices::env_vars_with_pending_subscript_writes(
                    &self.shell_state.env_vars,
                );
            // rubash#2701 — a `${x:?word}` inside `$((...))` text is a
            // parameter-expansion error in the same class as anywhere
            // else (subst.c:10347 case '?' -> 10414/10418
            // parameter_brace_expand_error -> expand_wdesc_fatal ->
            // FORCE_EOF). The word pre-scan skips `$((` units as
            // arith-owned (rubash#533), so scan the arith text at its
            // own expansion boundary; the nounset latch carries the
            // same fatal class as the unbound-variable arm below.
            if let Some((name, message, _)) =
                self.parameter_expansion_error_in_word_isolated(&expression)
            {
                if !self.shell_state.arithmetic_expansion_error.replace(true) {
                    self.write_diagnostic_fd2(
                        format!("{}{}: {}\n", self.error_prefix(), name, message).as_bytes(),
                    );
                }
                self.shell_state.arithmetic_nounset_error.set(true);
                return Some(String::new());
            }
            if self.shell_state.env_vars.shell_option_enabled("nounset") {
                // GNU expr.c:1190-1216 expr_streval traps only a name the
                // evaluator actually reads — never under a noeval
                // short-circuit (`0 && u`), never an assignment target
                // (rubash#3496/#3563 row 1). Judge the body with the real
                // evaluator on a scratch copy (arith_body_nounset_trap),
                // never with the expression-text scan it replaces: the
                // scan trapped `u` in `$(( 0 && u ))` on for-list words
                // and redirect targets, where GNU expands to 0.
                if let Some(name) =
                    crate::executor::arithmetic::arith_body_nounset_trap(&expression, &overlaid)
                {
                    if !self.shell_state.arithmetic_expansion_error.replace(true) {
                        self.write_diagnostic_fd2(
                            format!("{}{}: unbound variable\n", self.error_prefix(), name)
                                .as_bytes(),
                        );
                    }
                    // GNU expr.c expr_streval: an unbound variable under `set
                    // -u` raises FORCE_EOF and exits the shell (127 in -c
                    // mode), regardless of the other words in the command.
                    self.shell_state.arithmetic_nounset_error.set(true);
                    return Some(String::new());
                }
            }
            // GNU redir.c:298 redirection_expand / subst.c word expansion run
            // in the live shell context, so `$((n+=1))` side effects commit.
            // This `&self` path cannot write env_vars; capture the eval deltas
            // into the deferred-write queue (same channel as the embedded
            // parameter walker's arithmetic arm) for the mutable caller to
            // apply.
            // GNU subst.c:10873-10878 arithsub clears
            // this_command_name around evalexp (rubash#3295).
            let (value, writes, actual_category) = {
                let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
                eval_conditional_arith_value_categorized_with_writes(&expression, &overlaid)
            };
            if !writes.is_empty() {
                crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
                    .with(|pending| pending.borrow_mut().extend(writes));
            }
            if let Some(value) = value {
                return Some(value.to_string());
            }
            self.shell_state
                .arithmetic_last_error_category
                .set(actual_category);
            // GNU expr.c:1190-1216 expr_streval: a body the verdict-only
            // scan above could not judge (it holds an expansion
            // character, so arith_body_nounset_trap yields no verdict)
            // still traps at this real evaluation — report the
            // evaluator's name and take the nounset fatal class instead
            // of synthesizing a syntax error from the expression text
            // (rubash#3563 row 1: the `di=undef+1` face of the same gap
            // is fixed at eval_integer_assignment_checked).
            if actual_category
                == Some(crate::executor::arithmetic::ArithmeticErrorCategory::UnboundVariable)
            {
                if let Some(name) = crate::executor::arithmetic::take_arith_unbound_name() {
                    if !self.shell_state.arithmetic_expansion_error.replace(true) {
                        self.write_diagnostic_fd2(
                            format!("{}{}: unbound variable\n", self.error_prefix(), name)
                                .as_bytes(),
                        );
                    }
                    self.shell_state.arithmetic_nounset_error.set(true);
                    return Some(String::new());
                }
            }
            // Bash reports arithmetic expansion errors (floating point,
            // negative exponent, division by zero, ...) on stderr instead of
            // silently producing nothing, and abandons the enclosing command
            // list (status 1; GNU probe d2: `echo $((1/0)); echo after` never
            // prints "after").
            let message = crate::executor::arithmetic::arithmetic_error_message(
                &expression,
                true,
                &self.shell_state.env_vars,
            )
            .unwrap_or_else(|| {
                format!(
                    "{expression}: arithmetic syntax error in expression (error token is \"{expression}\")"
                )
            });
            let actual_fatal = self
                .shell_state
                .arithmetic_last_error_category
                .take()
                .is_some();
            if !actual_fatal
                && !crate::executor::arithmetic::arithmetic_expansion_is_fatal(&expression)
            {
                self.shell_state.arithmetic_nonfatal_error.set(true);
            } else {
                self.shell_state.arithmetic_fatal_error.set(true);
            }
            if !self.shell_state.arithmetic_expansion_error.replace(true) {
                self.write_diagnostic_fd2(
                    format!("{}{}\n", self.error_prefix(), message).as_bytes(),
                );
            }
            // The word WAS admitted as a whole-word arithmetic expansion
            // above, so its failure is final: never fall through to the
            // `$(` command-substitution arm below, which re-reads
            // `$((1/0))` as `$(` + `(1/0)` + `)` and executes `1/0` as a
            // command — rubash#1241's phantom `1/0: No such file or
            // directory` printed after the real diagnostic in for-loop
            // and case word lists. GNU decides `$((` vs `$(` at parse
            // time (parse.y parse_comsub / parse_matched_pair); an
            // arithmetic word can never become a command substitution.
            return Some(String::new());
        }

        if let Some(source) = word
            .strip_prefix("$(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            if command_substitution_spans_whole_word(word) {
                // rubash#4190: the word is exactly this one substitution
                // — occurrence ordinal 0 at offset 0 of the site frame
                // (no frame outside command-word expansion; the mark
                // then never resolves).
                self.comsub_site_mark
                    .set(Some(crate::executor::ComsubSiteMark {
                        ordinal: 0,
                        line_offset: 0,
                    }));
                return Some(self.expand_command_substitution(source));
            }
        }

        None
    }
}

/// GNU subst.c:10272-10288 — parameter_brace_expand extracts the parameter
/// name and switches on the character that terminated it; a `'`/`"` there
/// matches no operator arm and lands on the `bad substitution` default.
/// The name head is an identifier run or a leading special-parameter char,
/// followed by an optional `[...]` subscript (quotes inside a subscript are
/// legal — `a[' ']` is an associative-style key, not a name terminator).
pub(in crate::executor) fn braced_name_ends_on_quote(name: &str) -> bool {
    let bytes = name.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if i == 0
        && matches!(
            bytes.first(),
            Some(b'!' | b'@' | b'*' | b'#' | b'?' | b'$' | b'-')
        )
    {
        i = 1;
    }
    if i < bytes.len() && bytes[i] == b'[' {
        // The name extraction this verdict mirrors is string_extract
        // (subst.c:791), whose subscript skip is skipsubscript
        // (subst.c:816, flags 0): quoted spans, backquote spans and
        // `$(...)` / `${...}` constructs are units, so a `]` inside
        // one of them does not terminate the subscript — the shared
        // scan (arrays/storage.rs `skipsubscript_close`). An
        // unterminated subscript leaves no terminator to judge, the
        // same end-of-name state the previous depth scan reached.
        match brace_subscript_end(bytes, i) {
            Some(end) => i = end + 1,
            None => i = bytes.len(),
        }
    }
    // \x17/\x18 are the SQ/DQ data sentinels: an operator word quote-
    // decoded before re-expansion (decode_double_quotes_in_quoted_
    // parameter_word, "${x-${'u'%'v'}}") reaches here with quote evidence
    // erased; a sentinel at name position can only come from a source
    // quote, which lands on the same bad-substitution default.
    i < bytes.len() && matches!(bytes[i], b'\'' | b'"' | 0x17 | 0x18)
}

/// Owned thread-local citation for a parser word. The record is immutable
/// and shareable inside one thread, so installing a nested scope never
/// copies the word again and restoring an outer scope is an `Rc` clone.
/// Owning the text (rather than caching a borrowed pointer) is the
/// rubash#4211 soundness contract: a caller-controlled lifetime can never
/// leave a dangling referent in the diagnostic slot.
#[derive(Clone)]
pub(in crate::executor) struct PendingDiagnosticWordRecord {
    word: std::rc::Rc<str>,
    runtime_text: bool,
}

/// Owned thread-local citation for a raw source word; the bool is the
/// outer-double-quoted state at the record site.
#[derive(Clone)]
struct PendingDiagnosticRawRecord {
    raw: std::rc::Rc<str>,
    outer_double_quoted: bool,
}

thread_local! {
    /// One-shot display word for the next bad-substitution diagnostic: the
    /// ENCLOSING word a walked `${}` fragment belongs to. GNU's
    /// `report_error (_("%s: bad substitution"), string)` names the whole
    /// word `expand_word_internal` was expanding (subst.c:10278), so
    /// `echo A${x[0]y}B` reports `A${x[0]y}B`, not the braced span
    /// (rubash#758). Consumed by the first gate evaluation so a NESTED
    /// fragment (`${x-${y[0]z}}`) keeps its own word.
    ///
    /// Owned immutable text rather than a borrowed pointer: the guard is
    /// created once per walked `${}` fragment, while nested inert frames
    /// share the same `Rc` and pay no additional allocation. The one
    /// copy at frame entry is the price of making the dynamic-extent
    /// thread-local representation memory-safe (rubash#4211); the value
    /// itself is read only on the bad-substitution path. `runtime_text` marks
    /// words GNU never ran parse_comsub on (here-document bodies,
    /// prompt strings — redir.c:348 heredoc_expand /
    /// parse.y:6689 expand_prompt_string expand runtime text), whose
    /// `$(` spans GNU cites raw (rubash#3543).
    static PENDING_DIAGNOSTIC_WORD: std::cell::RefCell<Option<PendingDiagnosticWordRecord>> =
        const { std::cell::RefCell::new(None) };
    /// The raw source word of the enclosing expansion level, recorded by
    /// `PendingDiagnosticRawGuard`: the citation for a fragment is
    /// rebuilt from it by `bad_substitution_diagnostic_word_from_raw`, so
    /// quote delimiters and backslashes survive into the diagnostic
    /// (rubash#4029). The bool is the outer-double-quoted state at the
    /// record site.
    static PENDING_DIAGNOSTIC_RAW: std::cell::RefCell<Option<PendingDiagnosticRawRecord>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `f` with `word` recorded as the enclosing word for a walked `${}`
/// fragment's bad-substitution diagnostic. `runtime_text` marks words GNU
/// expands without parse_comsub (here-document bodies, prompt strings) —
/// their `$(` spans are cited raw (rubash#3543). The record is one-shot
/// (see [`take_pending_diagnostic_word`]); on return the previous record
/// (if any) is restored, so the frame's record can never leak past the
/// fragment.
///
/// The record is install-if-absent, like `PendingDiagnosticWordGuard`:
/// an outer record belongs to a word the caller is already expanding
/// (rubash#3441: the assignment split in `expand_word` expands the RHS
/// as a fresh word, so without this the `${` arm would re-root the
/// diagnostic at the RHS — GNU subst.c:10278 names the whole word
/// `expand_word_internal` was expanding). A nested fragment still keeps
/// its own word: the outer fragment's gate evaluation consumes the record
/// (take) before any nested operator word expands, so the slot is empty
/// again by then.
pub(in crate::executor) fn with_pending_diagnostic_word<T>(
    word: &str,
    runtime_text: bool,
    f: impl FnOnce() -> T,
) -> T {
    let _guard = PendingDiagnosticWordGuard::new(word, runtime_text);
    f()
}

/// Run `f` with `word` recorded only when `install` is true. This is the
/// closure-scoped form of the conditional diagnostic-record installation used
/// where a raw diagnostic record already owns the citation; it keeps the guard
/// unavailable to callers while preserving the no-op path exactly.
///
/// There is intentionally no separate rendered-word helper: the historical
/// `new` and `new_rendered` constructors had identical install semantics. A
/// word rebuilt from the raw source is passed through this same helper.
pub(in crate::executor) fn with_pending_diagnostic_word_if<T>(
    install: bool,
    word: &str,
    runtime_text: bool,
    f: impl FnOnce() -> T,
) -> T {
    if install {
        with_pending_diagnostic_word(word, runtime_text, f)
    } else {
        f()
    }
}

// Names the current command is declaring as associative arrays
// (`declare -A` / `typeset -A` / `local -A` operands, rubash#3500): GNU
// declare.def creates the variable — with its assoc attribute — BEFORE
// expanding the operand value (arrayfunc.c:594-599 defers assoc elements
// and expands key/value separately), but rubash expands command words
// before the builtin runs, so a fresh `declare -A h=(...)` operand would
// otherwise look indexed at expansion time. `expand_command_words`
// installs the operand names for the duration of the command's word
// expansion; the assoc computation consults this set alongside
// ASSOC_VARS. Nest-safe: a nested expansion restores the outer set.
thread_local! {
    static DECLARE_ASSOC_HINT: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// RAII guard installing `names` as the declare-assoc hint for the
/// duration of a command's word expansion; the previous set is restored on
/// drop, so nested expansions cannot leak the hint.
pub(in crate::executor) struct DeclareAssocHintGuard {
    previous: Vec<String>,
}

impl DeclareAssocHintGuard {
    pub(in crate::executor) fn new(names: Vec<String>) -> Self {
        let previous =
            DECLARE_ASSOC_HINT.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), names));
        DeclareAssocHintGuard { previous }
    }
}

impl Drop for DeclareAssocHintGuard {
    fn drop(&mut self) {
        DECLARE_ASSOC_HINT.with(|slot| {
            *slot.borrow_mut() = std::mem::take(&mut self.previous);
        });
    }
}

/// Whether `name` is among the current command's declare-assoc hint names.
pub(in crate::executor) fn declare_assoc_hint_contains(name: &str) -> bool {
    DECLARE_ASSOC_HINT.with(|slot| slot.borrow().iter().any(|hint| hint == name))
}

/// Consume the pending enclosing word, if any. Evaluating a fragment that is
/// itself valid consumes the record so a nested fragment cannot inherit the
/// outer word.
///
/// The thread-local record owns its text, so consuming it needs no lifetime
/// or pointer invariant beyond the scope restoration documented above.
#[cfg(test)]
pub(in crate::executor) fn take_pending_diagnostic_word() -> Option<(String, bool)> {
    PENDING_DIAGNOSTIC_WORD.with(|slot| {
        slot.take()
            .map(|record| (record.word.to_string(), record.runtime_text))
    })
}

/// Consume the pending diagnostic word (or fall back to the active raw word /
/// `fallback_word`) and return it ready for `bad substitution` display.
///
/// Captain graft synthesis (rubash#4029 × rubash#3543): the raw channel
/// names WHICH word is cited — a word rebuilt from the raw source keeps
/// its quote delimiters and backslashes — and `bad_substitution_display`
/// decides how a parser word's comsub spans print (canonicalized,
/// rubash#3543), with runtime text cited raw. A rebuilt word therefore
/// goes through the same display as a cooked parser word.
/// `fallback_runtime_text` is the caller's own runtime classification of
/// `fallback_word` for the no-record case (a record, when present, carries
/// its own flag; a rebuilt word is a parser word by construction).
/// Consume the raw one-shot pending diagnostic record without formatting it.
/// Hot braced-parameter paths call this to preserve the one-shot consumption
/// contract while deferring `bad_substitution_display` and raw-word rebuilds
/// to the error branches.
pub(in crate::executor) fn take_pending_diagnostic_word_record(
) -> Option<PendingDiagnosticWordRecord> {
    PENDING_DIAGNOSTIC_WORD.with(|slot| slot.take())
}

/// Format a previously consumed pending diagnostic record for `bad substitution`
/// display, falling back to `PENDING_DIAGNOSTIC_RAW` or `fallback_word`.
pub(in crate::executor) fn format_taken_diagnostic_word_for_display(
    taken: Option<PendingDiagnosticWordRecord>,
    fallback_word: &str,
    fallback_runtime_text: bool,
) -> String {
    if let Some(record) = taken {
        return bad_substitution_display(&record.word, record.runtime_text);
    }
    if let Some(rendered) = diagnostic_word_for_fragment(0) {
        return bad_substitution_display(&rendered, false);
    }
    bad_substitution_display(fallback_word, fallback_runtime_text)
}

#[cfg(test)]
pub(in crate::executor) fn take_pending_diagnostic_word_for_display(
    fallback_word: &str,
    fallback_runtime_text: bool,
) -> String {
    format_taken_diagnostic_word_for_display(
        take_pending_diagnostic_word_record(),
        fallback_word,
        fallback_runtime_text,
    )
}

/// Compute the GNU-accurate diagnostic word for fragment `frag_index` from the
/// active `PENDING_DIAGNOSTIC_RAW` slot, if any (without consuming the slot,
/// because sibling fragments in the same outer word share it).
pub(in crate::executor) fn diagnostic_word_for_fragment(frag_index: usize) -> Option<String> {
    if PENDING_DIAGNOSTIC_WORD.with(|slot| slot.borrow().is_some()) {
        return None;
    }
    let record = PENDING_DIAGNOSTIC_RAW.with(|slot| slot.borrow().clone());
    record.as_ref().map(|record| {
        let raw = record.raw.as_ref();
        let outer_dq = record.outer_double_quoted;
        let offset = nth_quoted_parameter_expansion_start(raw, frag_index, outer_dq).unwrap_or(0);
        bad_substitution_diagnostic_word_from_raw(raw, offset, outer_dq)
    })
}

pub(in crate::executor) fn pending_diagnostic_raw_active() -> bool {
    PENDING_DIAGNOSTIC_RAW.with(|slot| slot.borrow().is_some())
}

/// RAII scope arm: records `raw` as the raw source word for the enclosing
/// expansion level, restoring the previous record on drop. Unlike
/// `PendingDiagnosticWordGuard`, an inner raw guard overrides any outer one
/// (e.g. expanding an operator RHS word `${v:-...}` replaces the outer word).
///
/// The guard is private and is never returned from its closure-scoped helpers.
/// The thread-local record owns the cited text, so even a panic-safe scope
/// boundary cannot leave a dangling reference behind.
struct PendingDiagnosticRawGuard {
    previous: Option<PendingDiagnosticRawRecord>,
}

impl PendingDiagnosticRawGuard {
    fn new(raw: &str, outer_double_quoted: bool) -> Self {
        let record = PendingDiagnosticRawRecord {
            raw: std::rc::Rc::from(raw),
            outer_double_quoted,
        };
        let previous = PENDING_DIAGNOSTIC_RAW.with(|slot| slot.replace(Some(record)));
        Self { previous }
    }

    fn suppressed() -> Self {
        let previous = PENDING_DIAGNOSTIC_RAW.with(|slot| slot.replace(None));
        Self { previous }
    }
}

impl Drop for PendingDiagnosticRawGuard {
    fn drop(&mut self) {
        PENDING_DIAGNOSTIC_RAW.with(|slot| slot.replace(self.previous.take()));
    }
}

pub(in crate::executor) fn with_pending_diagnostic_raw<T>(
    raw: &str,
    outer_double_quoted: bool,
    f: impl FnOnce() -> T,
) -> T {
    let _guard = PendingDiagnosticRawGuard::new(raw, outer_double_quoted);
    f()
}

pub(in crate::executor) fn without_pending_diagnostic_raw<T>(f: impl FnOnce() -> T) -> T {
    let _guard = PendingDiagnosticRawGuard::suppressed();
    f()
}

/// RAII scope arm: records `word` as the enclosing word for the duration of
/// one `${}` fragment in a walker, restoring the previous record on drop.
/// The record is install-if-absent: an outer record belongs to a word the
/// caller is already expanding (rubash#3441: the assignment split in
/// `expand_word_mut_with_context` expands the RHS as a fresh word, so
/// without this the RHS walker's `${` arm would re-root the diagnostic at
/// the RHS — GNU subst.c:10278 names the whole word `expand_word_internal`
/// was expanding). A nested fragment still keeps its own word: the outer
/// fragment's gate evaluation consumes the record (take) before any nested
/// operator word expands, so the slot is empty again by then.
///
/// The guard is private and is never returned from its closure-scoped helpers.
/// The thread-local record owns the cited text, so even a panic-safe scope
/// boundary cannot leave a dangling reference behind.
struct PendingDiagnosticWordGuard {
    previous: Option<PendingDiagnosticWordRecord>,
}

impl PendingDiagnosticWordGuard {
    /// `runtime_text` marks a word GNU expands without parse_comsub —
    /// a here-document body (redir.c:348 heredoc_expand -> expand_string)
    /// or a prompt string (parse.y:6689 expand_prompt_string) — whose
    /// `$(` spans the diagnostic cites raw (rubash#3543).
    fn new(word: &str, runtime_text: bool) -> Self {
        let previous = PENDING_DIAGNOSTIC_WORD.with(|slot| {
            let mut slot = slot.borrow_mut();
            let previous = slot.clone();
            if previous.is_none() {
                *slot = Some(PendingDiagnosticWordRecord {
                    word: std::rc::Rc::from(word),
                    runtime_text,
                });
            }
            previous
        });
        Self { previous }
    }
}

impl Drop for PendingDiagnosticWordGuard {
    fn drop(&mut self) {
        PENDING_DIAGNOSTIC_WORD.with(|slot| slot.replace(self.previous.take()));
    }
}

#[cfg(test)]
mod diagnostic_guard_tests {
    use super::{
        take_pending_diagnostic_word, with_pending_diagnostic_raw, with_pending_diagnostic_word,
        without_pending_diagnostic_raw, PENDING_DIAGNOSTIC_RAW, PENDING_DIAGNOSTIC_WORD,
    };

    fn pending_word_snapshot() -> Option<(String, bool)> {
        PENDING_DIAGNOSTIC_WORD.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|record| (record.word.to_string(), record.runtime_text))
        })
    }

    fn pending_raw_snapshot() -> Option<(String, bool)> {
        PENDING_DIAGNOSTIC_RAW.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|record| (record.raw.to_string(), record.outer_double_quoted))
        })
    }

    #[test]
    fn diagnostic_records_own_their_text_after_the_source_drops() {
        // rubash#4211: this test intentionally uses the record's owned
        // `Rc<str>` face. A regression to a borrowed `(ptr, len)` tuple
        // fails to compile here rather than relying on Miri/ASan to catch
        // a use-after-free at runtime.
        let word_record = {
            let source = String::from("owned ${word}");
            with_pending_diagnostic_word(&source, false, || {
                PENDING_DIAGNOSTIC_WORD.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .map(|record| (std::rc::Rc::clone(&record.word), record.runtime_text))
                })
            })
        }
        .expect("word record installed");
        assert_eq!(word_record.0.as_ref(), "owned ${word}");
        assert!(!word_record.1);

        let raw_record = {
            let source = String::from("owned raw ${word}");
            with_pending_diagnostic_raw(&source, true, || {
                PENDING_DIAGNOSTIC_RAW.with(|slot| {
                    slot.borrow()
                        .as_ref()
                        .map(|record| (std::rc::Rc::clone(&record.raw), record.outer_double_quoted))
                })
            })
        }
        .expect("raw record installed");
        assert_eq!(raw_record.0.as_ref(), "owned raw ${word}");
        assert!(raw_record.1);
    }

    #[test]
    fn nested_word_scopes_restore_on_return_and_unwind() {
        let outer = String::from("outer${bad}");
        let inner = String::from("inner${bad}");

        with_pending_diagnostic_word(&outer, false, || {
            assert_eq!(
                pending_word_snapshot(),
                Some((outer.clone(), false)),
                "outer word is installed"
            );
            with_pending_diagnostic_word(&inner, true, || {
                assert_eq!(
                    pending_word_snapshot(),
                    Some((outer.clone(), false)),
                    "word installation is install-if-absent"
                );
            });
            assert_eq!(
                pending_word_snapshot(),
                Some((outer.clone(), false)),
                "the inert nested guard restores the outer record"
            );

            assert_eq!(
                take_pending_diagnostic_word(),
                Some((outer.clone(), false)),
                "consume the outer one-shot record"
            );
            with_pending_diagnostic_word(&inner, true, || {
                assert_eq!(
                    pending_word_snapshot(),
                    Some((inner.clone(), true)),
                    "inner word installs once the outer record was consumed"
                );
            });
            assert_eq!(
                pending_word_snapshot(),
                None,
                "the active nested guard restores the empty slot"
            );
        });
        assert_eq!(pending_word_snapshot(), None);

        let unwound = std::panic::catch_unwind(|| {
            with_pending_diagnostic_word(&outer, false, || {
                assert_eq!(take_pending_diagnostic_word(), Some((outer.clone(), false)));
                with_pending_diagnostic_word(&inner, true, || {
                    panic!("forced diagnostic-guard unwind");
                });
            });
        });
        assert!(unwound.is_err());
        assert_eq!(
            pending_word_snapshot(),
            None,
            "unwinding restores the thread-local word slot"
        );
    }

    #[test]
    fn nested_raw_scopes_restore_on_return_and_unwind() {
        let outer = String::from("outer raw ${bad}");
        let inner = String::from("inner raw ${bad}");

        with_pending_diagnostic_raw(&outer, false, || {
            assert_eq!(
                pending_raw_snapshot(),
                Some((outer.clone(), false)),
                "outer raw word is installed"
            );
            with_pending_diagnostic_raw(&inner, true, || {
                assert_eq!(
                    pending_raw_snapshot(),
                    Some((inner.clone(), true)),
                    "raw installation overrides the outer record"
                );
            });
            assert_eq!(
                pending_raw_snapshot(),
                Some((outer.clone(), false)),
                "the nested raw guard restores the outer record"
            );
            without_pending_diagnostic_raw(|| {
                assert_eq!(pending_raw_snapshot(), None);
            });
            assert_eq!(
                pending_raw_snapshot(),
                Some((outer.clone(), false)),
                "suppression restores the outer record"
            );
        });
        assert_eq!(pending_raw_snapshot(), None);

        let unwound = std::panic::catch_unwind(|| {
            with_pending_diagnostic_raw(&outer, false, || {
                with_pending_diagnostic_raw(&inner, true, || {
                    panic!("forced diagnostic-guard unwind");
                });
            });
        });
        assert!(unwound.is_err());
        assert_eq!(
            pending_raw_snapshot(),
            None,
            "unwinding restores the thread-local raw slot"
        );
    }
}

/// Renders a `${...}` word for the bad-substitution diagnostic: operator
/// words quote-decoded before re-expansion carry data sentinels that
/// must read back as the source characters like GNU's diagnostic.
///
/// `runtime_text` marks words GNU expands without parse_comsub —
/// here-document bodies and prompt strings (redir.c:348 heredoc_expand,
/// parse.y:6689 expand_prompt_string). For every other (parser-read)
/// word, each `$(` span was replaced at read time by its print_comsub
/// serialization (parse.y:4451 parse_comsub -> parse.y:4632), so the
/// citation goes through `canonicalize_comsub_spans` first —
/// `${-x$(echo hi >&2)}` is reported as `${-x$(echo hi 1>&2)}`
/// (rubash#3543, residual of rubash#3404).
pub(in crate::executor) fn bad_substitution_display(word: &str, runtime_text: bool) -> String {
    // GNU cites the word as the lexer stored it (subst.c:10278): the
    // `$` of a `$'...'` / `$"..."` parameter-name sigil is consumed by
    // the lexer, so a fragment cited at its `${` start keeps the quote
    // but drops the dollar — `${$'x'}` is reported as `${'x'}`
    // (rubash#1483). A `$'` that is literal data elsewhere in the word
    // (e.g. inside double quotes) keeps its dollar, so the replacement
    // is anchored at the fragment start.
    let display = if runtime_text {
        word.to_string()
    } else {
        super::print_comsub::canonicalize_comsub_spans(word)
    };
    crate::locale::decode_to_visible_text(&display)
        .replace("${$'", "${'")
        .replace("${$\"", "${\"")
}

/// GNU `sh_single_quote` (`parse.y:5572`): wrap `text` in single quotes,
/// escaping each embedded `'` as `'\''`.
fn sh_single_quote_for_diag(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn next_char_at(text: &str, index: usize) -> Option<char> {
    text.get(index..)?.chars().next()
}

fn skip_diag_backtick(text: &str, start_after_tick: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start_after_tick;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if let Some(ch) = next_char_at(text, i + 1) {
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'`' {
            return i + 1;
        }
        let Some(ch) = next_char_at(text, i) else {
            break;
        };
        i += ch.len_utf8();
    }
    bytes.len()
}

fn skip_diag_ansi_c(text: &str, start_after_quote: usize) -> (usize, bool) {
    let bytes = text.as_bytes();
    let mut i = start_after_quote;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if let Some(ch) = next_char_at(text, i + 1) {
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i] == b'\'' {
            return (i, true);
        }
        let Some(ch) = next_char_at(text, i) else {
            break;
        };
        i += ch.len_utf8();
    }
    (bytes.len(), false)
}

fn skip_diag_dollar_paren(text: &str, start_after_open: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start_after_open;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !single {
            if let Some(ch) = next_char_at(text, i + 1) {
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'\'') && !single && !double {
            let (end, closed) = skip_diag_ansi_c(text, i + 2);
            i = if closed { end + 1 } else { end };
            continue;
        }
        match b {
            b'\'' if !double => {
                single = !single;
                i += 1;
            }
            b'"' if !single => {
                double = !double;
                i += 1;
            }
            b'(' if !single && !double => {
                depth += 1;
                i += 1;
            }
            b')' if !single && !double => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {
                let Some(ch) = next_char_at(text, i) else {
                    break;
                };
                i += ch.len_utf8();
            }
        }
    }
    bytes.len()
}

fn skip_diag_dollar_bracket(text: &str, start_after_open: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start_after_open;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !single {
            if let Some(ch) = next_char_at(text, i + 1) {
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        match b {
            b'\'' if !double => {
                single = !single;
                i += 1;
            }
            b'"' if !single => {
                double = !double;
                i += 1;
            }
            b'[' if !single && !double => {
                depth += 1;
                i += 1;
            }
            b']' if !single && !double => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {
                let Some(ch) = next_char_at(text, i) else {
                    break;
                };
                i += ch.len_utf8();
            }
        }
    }
    bytes.len()
}

fn skip_diag_dollar_brace(text: &str, start_after_open: usize, outer_double: bool) -> usize {
    let bytes = text.as_bytes();
    let mut i = start_after_open;
    let mut quote_stack: Vec<(bool, bool)> = Vec::new();
    let mut single = false;
    let mut double = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !single {
            if let Some(ch) = next_char_at(text, i + 1) {
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'\'') && !single && !double {
            let (end, closed) = skip_diag_ansi_c(text, i + 2);
            i = if closed { end + 1 } else { end };
            continue;
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'{') && !single {
            quote_stack.push((single, double));
            single = false;
            double = false;
            i += 2;
            continue;
        }
        let effective_outer_double = outer_double && quote_stack.is_empty();
        if b == b'\'' && !double && !effective_outer_double {
            single = !single;
            i += 1;
            continue;
        }
        if b == b'"' && !single {
            double = !double;
            i += 1;
            continue;
        }
        if b == b'}' && !single && !double {
            i += 1;
            match quote_stack.pop() {
                Some((prev_single, prev_double)) => {
                    single = prev_single;
                    double = prev_double;
                }
                None => return i,
            }
            continue;
        }
        let Some(ch) = next_char_at(text, i) else {
            break;
        };
        i += ch.len_utf8();
    }
    bytes.len()
}

/// Find the end of a double-quoted segment starting at `seg_start` (byte after
/// the opening `"`). Returns `(seg_end, closed)` where `seg_end` is the byte
/// index of the closing `"` (or `text.len()` if unterminated). Mirrors
/// `subst.c:852 string_extract_double_quoted`.
fn find_diag_double_quote_end(text: &str, seg_start: usize) -> (usize, bool) {
    let bytes = text.as_bytes();
    let mut i = seg_start;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                if let Some(ch) = next_char_at(text, i + 1) {
                    i += 1 + ch.len_utf8();
                } else {
                    i += 1;
                }
            }
            b'`' => {
                i = skip_diag_backtick(text, i + 1);
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                i = skip_diag_dollar_paren(text, i + 2);
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                i = skip_diag_dollar_brace(text, i + 2, false);
            }
            b'"' => return (i, true),
            _ => {
                let Some(ch) = next_char_at(text, i) else {
                    break;
                };
                i += ch.len_utf8();
            }
        }
    }
    (bytes.len(), false)
}

/// GNU `subst.c:852 string_extract_double_quoted` for diagnostic formatting:
/// extracts the text inside a double-quoted segment, removing `\<newline>` and
/// (when `stripdq == false`) removing `\` only before `"` (`subst.c:901`),
/// while preserving `\$`, `\\`, `` \` ``, and `\other`. When `stripdq == true`
/// (`subst.c:7985 parameter_brace_expand_rhs` under `Q_DOUBLE_QUOTES`),
/// unescaped `"` delimiters are stripped and `dquote` governs backslash
/// retention (`subst.c:901-902`).
pub(in crate::executor) fn extract_double_quoted_diagnostic_segment(
    segment: &str,
    stripdq: bool,
) -> String {
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut i = 0usize;
    let mut dquote = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                let Some(next_ch) = next_char_at(segment, i + 1) else {
                    out.push('\\');
                    break;
                };
                if next_ch == '\n' {
                    i += 2;
                    continue;
                }
                let keep_bs = if stripdq {
                    !dquote || matches!(next_ch, '$' | '`' | '"' | '\\' | '\n')
                } else {
                    next_ch != '"'
                };
                if keep_bs {
                    out.push('\\');
                }
                out.push(next_ch);
                i += 1 + next_ch.len_utf8();
            }
            b'`' => {
                let end = skip_diag_backtick(segment, i + 1);
                out.push_str(&segment[i..end]);
                i = end;
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                let end = skip_diag_dollar_paren(segment, i + 2);
                out.push_str(&segment[i..end]);
                i = end;
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                let end = skip_diag_dollar_brace(segment, i + 2, true);
                out.push_str(&segment[i..end]);
                i = end;
            }
            b'"' if stripdq => {
                dquote = !dquote;
                i += 1;
            }
            _ => {
                let Some(ch) = next_char_at(segment, i) else {
                    break;
                };
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

fn normalize_top_level_dollar_brace_for_diag(span: &str) -> String {
    let bytes = span.as_bytes();
    let mut out = String::with_capacity(span.len());
    let mut i = 0usize;
    let mut single = false;
    let mut double = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && !single {
            if bytes.get(i + 1) == Some(&b'\n') {
                i += 2;
                continue;
            }
            out.push('\\');
            if let Some(ch) = next_char_at(span, i + 1) {
                out.push(ch);
                i += 1 + ch.len_utf8();
            } else {
                i += 1;
            }
            continue;
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'\'') && !single && !double {
            let (end, closed) = skip_diag_ansi_c(span, i + 2);
            if closed {
                let decoded = crate::locale::decode_to_visible_text(
                    &crate::lexer::ansi::decode_ansi_c_quoted(&span[i + 2..end]),
                );
                out.push_str(&sh_single_quote_for_diag(&decoded));
                i = end + 1;
                continue;
            }
        }
        if b == b'$' && bytes.get(i + 1) == Some(&b'"') && !single && !double {
            out.push('"');
            double = true;
            i += 2;
            continue;
        }
        if b == b'\'' && !double {
            single = !single;
            out.push('\'');
            i += 1;
            continue;
        }
        if b == b'"' && !single {
            double = !double;
            out.push('"');
            i += 1;
            continue;
        }
        let Some(ch) = next_char_at(span, i) else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Find the byte offset of the `ordinal`-th top-level `${` in `raw` using the
/// same quote/escape/arithmetic/command-substitution skipping rules as
/// `parameter_errors.rs:next_quoted_parameter_expansion_start`.
pub(in crate::executor) fn nth_quoted_parameter_expansion_start(
    raw: &str,
    ordinal: usize,
    outer_double_quoted: bool,
) -> Option<usize> {
    nth_quoted_parameter_expansion_start_and_quote_state(raw, ordinal, outer_double_quoted)
        .map(|(offset, _)| offset)
}

pub(in crate::executor) fn nth_quoted_parameter_expansion_start_and_quote_state(
    raw: &str,
    ordinal: usize,
    outer_double_quoted: bool,
) -> Option<(usize, bool)> {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut in_double = outer_double_quoted;
    let mut seen = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                if let Some(ch) = next_char_at(raw, i + 1) {
                    i += 1 + ch.len_utf8();
                } else {
                    i += 1;
                }
            }
            b'\'' if !in_double => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'\'' {
                    let Some(ch) = next_char_at(raw, i) else {
                        break;
                    };
                    i += ch.len_utf8();
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'') && !in_double => {
                let (end, closed) = skip_diag_ansi_c(raw, i + 2);
                i = if closed { end + 1 } else { end };
            }
            b'$' if bytes.get(i + 1) == Some(&b'"') && !in_double => {
                in_double = true;
                i += 2;
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                if seen == ordinal {
                    return Some((i, in_double));
                }
                seen += 1;
                i = skip_diag_dollar_brace(raw, i + 2, in_double);
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') && bytes.get(i + 2) == Some(&b'(') => {
                i = skip_diag_dollar_paren(raw, i + 2);
            }
            b'$' if bytes.get(i + 1) == Some(&b'[') => {
                i = skip_diag_dollar_bracket(raw, i + 2);
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                i = skip_diag_dollar_paren(raw, i + 2);
            }
            b'`' => {
                i = skip_diag_backtick(raw, i + 1);
            }
            b'"' if !outer_double_quoted => {
                in_double = !in_double;
                i += 1;
            }
            _ => {
                let Some(ch) = next_char_at(raw, i) else {
                    break;
                };
                i += ch.len_utf8();
            }
        }
    }
    None
}

pub(in crate::executor) fn raw_dollar_brace_body_slice(
    raw: &str,
    dollar_offset: usize,
    in_double: bool,
) -> Option<&str> {
    let body_start = dollar_offset.checked_add(2)?;
    if raw.as_bytes().get(dollar_offset..body_start) != Some(b"${") {
        return None;
    }
    let end = skip_diag_dollar_brace(raw, body_start, in_double);
    if end > body_start && raw.as_bytes().get(end - 1) == Some(&b'}') {
        Some(&raw[body_start..end - 1])
    } else {
        None
    }
}

/// Compute the GNU `subst.c:10278` `report_error(_("%s: bad substitution"), string)`
/// word from the raw word token `raw` and the byte offset `dollar_offset` of
/// the failing `${` in `raw`.
///
/// GNU anchors:
/// - `parse.y:5305 read_token_word()`: preserves `'...'`, `"..."`, and `\x`
///   escapes (dropping only `\<newline>`), converts `$'...'` via `ansiexpand` +
///   `sh_single_quote`, and converts `$"..."` via `locale_expand` + `sh_mkdoublequoted`.
/// - `subst.c:11229 expand_word_internal()`: at top level passes `word->word`
///   to `param_expand` (`10464`) -> `parameter_brace_expand` (`9777`); when
///   entering `"..."` (`11687`), calls `string_extract_double_quoted` (`852`,
///   stripping outer `"` and `\"` -> `"`, keeping `\$`/`\\`/`\`/`\other`) and
///   expands that extracted segment as its own word.
pub(in crate::executor) fn bad_substitution_diagnostic_word_from_raw(
    raw: &str,
    dollar_offset: usize,
    outer_double_quoted: bool,
) -> String {
    if outer_double_quoted {
        return extract_double_quoted_diagnostic_segment(raw, true);
    }
    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                    continue;
                }
                out.push('\\');
                if let Some(ch) = next_char_at(raw, i + 1) {
                    out.push(ch);
                    i += 1 + ch.len_utf8();
                } else {
                    i += 1;
                }
            }
            b'\'' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'\'' {
                    let Some(ch) = next_char_at(raw, i) else {
                        break;
                    };
                    i += ch.len_utf8();
                }
                if i < bytes.len() {
                    i += 1;
                }
                out.push_str(&raw[start..i]);
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'') => {
                let (end, closed) = skip_diag_ansi_c(raw, i + 2);
                if closed {
                    let decoded = crate::locale::decode_to_visible_text(
                        &crate::lexer::ansi::decode_ansi_c_quoted(&raw[i + 2..end]),
                    );
                    out.push_str(&sh_single_quote_for_diag(&decoded));
                    i = end + 1;
                } else {
                    out.push_str(&raw[i..]);
                    break;
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'"') => {
                let seg_start = i + 2;
                let (seg_end, closed) = find_diag_double_quote_end(raw, seg_start);
                if dollar_offset >= seg_start && dollar_offset < seg_end {
                    return extract_double_quoted_diagnostic_segment(
                        &raw[seg_start..seg_end],
                        false,
                    );
                }
                out.push('"');
                for ch in raw[seg_start..seg_end].chars() {
                    out.push(ch);
                }
                if closed {
                    out.push('"');
                }
                i = if closed { seg_end + 1 } else { seg_end };
            }
            b'"' => {
                let seg_start = i + 1;
                let (seg_end, closed) = find_diag_double_quote_end(raw, seg_start);
                if dollar_offset >= seg_start && dollar_offset < seg_end {
                    return extract_double_quoted_diagnostic_segment(
                        &raw[seg_start..seg_end],
                        false,
                    );
                }
                out.push('"');
                let mut k = seg_start;
                while k < seg_end {
                    if bytes[k] == b'\\' && k + 1 < seg_end && bytes[k + 1] == b'\n' {
                        k += 2;
                        continue;
                    }
                    let Some(ch) = next_char_at(raw, k) else {
                        break;
                    };
                    out.push(ch);
                    k += ch.len_utf8();
                }
                if closed {
                    out.push('"');
                }
                i = if closed { seg_end + 1 } else { seg_end };
            }
            b'`' => {
                let end = skip_diag_backtick(raw, i + 1);
                out.push_str(&raw[i..end]);
                i = end;
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                let end = skip_diag_dollar_paren(raw, i + 2);
                out.push_str(&raw[i..end]);
                i = end;
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                let end = skip_diag_dollar_brace(raw, i + 2, false);
                out.push_str(&normalize_top_level_dollar_brace_for_diag(&raw[i..end]));
                i = end;
            }
            _ => {
                let Some(ch) = next_char_at(raw, i) else {
                    break;
                };
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

/// The parameter-name terminator set GNU scans for in
/// `parameter_brace_expand` (subst.c:9808, the CASEMOD_TOGGLECASE spelling
/// `#%^,~:-=?+/@}` — config-top.h:113 enables the `~` arm in this build).
/// `}` ends the scan the same way in GNU's charlist.
const BRACE_NAME_TERMINATORS: &[u8] = b"#%^,~:-=?+/@}";

fn brace_name_terminator(byte: u8) -> bool {
    BRACE_NAME_TERMINATORS.contains(&byte)
}

fn is_variable_starter(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

/// general.c:288 `valid_identifier`: `legal_variable_starter` then
/// `legal_variable_name` (ASCII letters, digits, `_`).
fn valid_brace_identifier(bytes: &[u8]) -> bool {
    !bytes.is_empty()
        && is_variable_starter(bytes[0])
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

/// CSPECVAR — the single-character special parameters (mksyntax.c:232,
/// `@*#?-$!`; digits are covered by the all-digits arm).
fn brace_special_single(byte: u8) -> bool {
    matches!(byte, b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!')
}

/// VALID_INDIR_PARAM (subst.c:122): `@`/`*` always; `#`/`?` only outside
/// POSIX mode (rubash matches GNU's default build here).
fn brace_valid_indir_param(byte: u8) -> bool {
    matches!(byte, b'@' | b'*' | b'#' | b'?')
}

/// subst.c:791 `string_extract` with SX_VARNAME: `\X` pairs stay in the
/// name, a `[...]` subscript with a matching `]` is skipped whole, and the
/// scan stops at the first terminator (an unmatched `[` is an ordinary
/// character). Returns the extracted head slice.
pub(in crate::executor) fn brace_name_head(bytes: &[u8]) -> &[u8] {
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'[' => match brace_subscript_end(bytes, index) {
                Some(end) => index = end + 1,
                None => index += 1,
            },
            b if brace_name_terminator(b) => return &bytes[..index],
            _ => index += 1,
        }
    }
    &bytes[..index.min(bytes.len())]
}

/// GNU skipsubscript (subst.c:2186 -> skip_matched_pair, subst.c:2086)
/// with flags 0, the one scan behind both call sites here:
/// string_extract's SX_VARNAME subscript skip (subst.c:816) and
/// tokenize_array_reference's validity scan (arrayfunc.c:1318, via
/// valid_array_reference from valid_brace_expansion_word,
/// subst.c:7595). Brackets nest and `\X` pairs are units — and so are
/// quoted spans, backquote spans and `$(...)` / `${...}` constructs:
/// a `]` inside one of them is data, never the closer. (The previous
/// private scan here counted only backslash pairs and bracket depth,
/// so the quoted `]` of `m['x]y']` closed the subscript early and
/// every `${m['x]y']}` read died at this gate as a bad substitution —
/// rubash#2605 round 3. The scan itself is the shared port in
/// arrays/storage.rs, `skipsubscript_close`.)
fn brace_subscript_end(bytes: &[u8], open: usize) -> Option<usize> {
    skipsubscript_close(bytes, open)
}

/// GNU arrayfunc.c:1290 `valid_array_reference` on a name HEAD: an
/// identifier base followed by a well-formed `[subscript]` whose closing
/// `]` is the FINAL byte and whose subscript is non-empty. Quote-aware
/// through [`brace_subscript_end`] (skipsubscript). Junk after a
/// well-formed subscript (`v[0]x`) is not an array reference, so the caller
/// lands on the `bad substitution` default (rubash#758); the subscript
/// CONTENT is still validated by the indexed arms (`v[a` keeps its own
/// reporting).
fn valid_brace_array_reference(head: &[u8]) -> bool {
    let Some(open) = head.iter().position(|b| *b == b'[') else {
        return false;
    };
    if !valid_brace_identifier(&head[..open]) {
        return false;
    }
    match brace_subscript_end(head, open) {
        Some(end) => end + 1 == head.len() && end > open + 1,
        None => false,
    }
}

/// If `bytes` begins with a complete ANSI-C quoted literal `$'...'`,
/// return the index of its closing quote within `bytes` (backslash
/// escapes the next byte). rubash#1287.
pub(in crate::executor) fn ansi_c_literal_end(bytes: &[u8]) -> Option<usize> {
    if bytes.first() != Some(&b'$') || bytes.get(1) != Some(&b'\'') {
        return None;
    }
    let mut index = 2;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'\'' => return Some(index),
            _ => index += 1,
        }
    }
    None
}

/// subst.c:7583 `valid_brace_expansion_word` minus its length arm: an array
/// reference is validated as `identifier[non-empty-subscript]` ending at the
/// `]` (subst.c:10042-10046 -> arrayfunc.c valid_array_reference), so
/// `v[0]x` fails the gate and takes the subst.c:10276 bad-substitution
/// default. Subscript CONTENT errors keep their current reporting in the
/// indexed-parameter arms (`x[a` stays deferred there).
fn valid_brace_gate_word(head: &[u8]) -> bool {
    if !head.is_empty() && head.iter().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if head.len() == 1 && brace_special_single(head[0]) {
        return true;
    }
    if head.contains(&b'[') {
        return valid_brace_array_reference(head);
    }
    valid_brace_identifier(head)
}

/// subst.c:8244 `valid_length_expression` on the operand after `#`: empty
/// (`${#}`), a single special parameter (`${#!}`), all digits (`${#10}`),
/// an array reference (`${#a[7]}`), or an identifier (`${#PS1}`).
fn valid_length_operand(operand: &[u8]) -> bool {
    if operand.is_empty() {
        return true;
    }
    if operand.len() == 1 && brace_special_single(operand[0]) {
        return true;
    }
    if operand.iter().all(|b| b.is_ascii_digit()) {
        return true;
    }
    if operand.contains(&b'[') {
        return valid_brace_array_reference(operand);
    }
    valid_brace_identifier(operand)
}

/// GNU parameter_brace_expand subst.c:9777 `case ':'`: the substring operand
/// text handed to `verify_substring_values` must be non-empty. A body that
/// is exactly `<param>:` — `${v:}`, `${@:}`, `${v2:}`, `${!v:}` — is the
/// subst.c:10276 bad-substitution default, while `${v::}` (empty
/// offset/length pair), `${v: }` (space offset) and `${v:0:}` stay valid
/// (rubash#758). The check is anchored on the extracted name head, so a `:`
/// inside an operator word (`${v+a:}`) is never mistaken for the substring
/// separator.
fn braced_name_has_empty_substring_operand(name: &str) -> bool {
    let bytes = name.as_bytes();
    let head = brace_name_head(bytes);
    if !head.is_empty() {
        return head.len() + 1 == bytes.len() && bytes[head.len()] == b':';
    }
    // A single special-parameter lead (`${@:}`, `${*:}`) extracts an empty
    // head; the body is exactly `<special>:`.
    bytes.len() == 2 && brace_special_single(bytes[0]) && bytes[1] == b':'
}

/// GNU subst.c:9777 `parameter_brace_expand` name gate, mapped 1:1:
///
/// - subst.c:9800-9806: a `#` followed by an identifier starter extracts to
///   the closing `}` (terminators do not stop it), and subst.c:9929-9950
///   routes it to the length arm only when
///   `valid_length_expression` (subst.c:8244) accepts the operand —
///   `${#x:-y}` keeps its bad substitution.
/// - subst.c:9843-9853: when the scan stops at the first body character,
///   only the VALID_SPECIAL_LENGTH_PARAM leads (`-?#@`) are rebuilt from
///   that character plus the terminator-bounded remainder; any other lead
///   (`${}`, `${:-x}`, `${%x}`) keeps the empty name and fails the gate.
///   A rebuilt single character is the special parameter itself
///   (`${-}`, `${-?x}`); growth past it (`${-x}`, `${@x}`) is invalid.
/// - subst.c:9914: `!`-led names take the indirect path only when the next
///   byte is an identifier starter, a digit, or VALID_INDIR_PARAM; the
///   subst.c:9960-10021 early returns (`${!P*}` ending `*`/`@`, `${!A[@]}`
///   ending `]`) stay with their own arms, and everything else is gated on
///   the name after `!`.
/// - subst.c:10042-10046: the gate itself is `valid_brace_expansion_word`
///   (subst.c:7583) — all digits, a single special parameter, an array
///   reference, or an identifier. Everything else lands on the
///   subst.c:10276-10288 `bad substitution` default: `${(M)x}` (the zsh
///   form git-completion.bash guards behind `[[ -n $ZSH_VERSION ]]`),
///   `${x(M)}`, `${1a}`, `${x!}`, `${a\b}`, `${${x}}`, `${日本}`.
pub(in crate::executor) fn braced_name_is_bad_substitution(name: &str) -> bool {
    let bytes = name.as_bytes();

    // rubash#1287: `${#$'...'}` — a complete ANSI-C quoted literal as the
    // length operand. GNU subst.c parameter_brace_expand accepts it and
    // expands the length of the (unset) parameter, printing 0; the
    // sibling forms `${#$v}`, `${#$1}`, `${#$"..."}` and `${#'...'}`
    // stay bad substitutions in GNU too, so only the $'...' literal is
    // admitted here.
    if bytes.len() >= 2
        && bytes.first() == Some(&b'#')
        && ansi_c_literal_end(&bytes[1..]) == Some(bytes.len() - 2)
    {
        return false;
    }

    // `${#name}` with an identifier starter: whole-body length form.
    if bytes.first() == Some(&b'#') && bytes.get(1).is_some_and(|b| is_variable_starter(*b)) {
        return !valid_length_operand(&bytes[1..]);
    }

    // GNU parameter_brace_expand subst.c:9777 `case ':'`: a body that is
    // exactly `<param>:` has an empty substring operand — the subst.c:10276
    // bad-substitution default (`${v:}`, `${@:}`, `${v2:}`), while `${v::}`
    // and `${v: }` stay valid (rubash#758).
    if braced_name_has_empty_substring_operand(name) {
        return true;
    }

    let head = brace_name_head(bytes);
    if head.is_empty() {
        let Some(&lead) = bytes.first() else {
            return true; // `${}`
        };
        if !matches!(lead, b'-' | b'?' | b'#' | b'@') {
            return true; // `${%x}`, `${:=x}`: no fixup rebuilds these
        }
        let rest = brace_name_head(&bytes[1..]);
        let mut rebuilt = Vec::with_capacity(1 + rest.len());
        rebuilt.push(lead);
        rebuilt.extend_from_slice(rest);
        if rebuilt.len() == 1 {
            return false; // `${-}`, `${?}`, `${#}`, `${@}`
        }
        if rebuilt[0] == b'#' {
            return !valid_length_operand(&rebuilt[1..]); // `${#-}`, `${#10}`
        }
        return true; // `${-x}`, `${@x}`: invalid grown name
    }

    if head[0] == b'!' && head.len() >= 2 {
        let want_indir = is_variable_starter(head[1])
            || head[1].is_ascii_digit()
            || brace_valid_indir_param(head[1]);
        if !want_indir {
            return true; // `${!(M)x}`: gate sees the whole name
        }
        // `${!P*}` / `${!A[@]}` early returns: the terminator-bounded head
        // must run to the end of the body for the list/key forms.
        if head.len() == bytes.len() {
            let last = head[head.len() - 1];
            if matches!(last, b'*' | b'@') && is_variable_starter(head[1]) {
                return false;
            }
            if last == b']' {
                return false;
            }
        }
        return !valid_brace_gate_word(&head[1..]);
    }

    !valid_brace_gate_word(head)
}

#[cfg(test)]
mod braced_name_gate_tests {
    use super::braced_name_is_bad_substitution;

    // Every row verified against WSL GNU Bash 5.3.0 (probe scripts under
    // target/issue-suites/results/eco-param-paren/): `bad substitution`
    // reports the word and abandons the command with status 1.
    #[test]
    fn invalid_names_are_gated() {
        for name in [
            "(M)x",      // zsh-ism (git-completion.bash:403)
            "(M)x:-def", // ...with an operator tail
            "x(M)",
            "x (y)", // a blank is not a terminator
            "",      // ${}
            ":-x",   // empty name before the operator
            "%x",    // no VALID_SPECIAL_LENGTH_PARAM lead
            ":=x",
            "1a", // not all digits, not an identifier
            "x!",
            r"a\b", // the escape pair stays in the name
            "${x}", // nested ${ is name text
            "-x",   // -x: rebuilt from `-`, grows invalid
            "@x",
            "!(M)x", // `!` without an indirect lead
            "#(M)x", // length of an invalid operand
            "#x:-y", // length scan runs to `}` (subst.c:9800-9806)
            "!P*-x", // `${!P*}` early return needs the `*` last
            "日本",  // names are ASCII
        ] {
            assert!(
                braced_name_is_bad_substitution(name),
                "expected bad substitution: {name:?}"
            );
        }
    }

    #[test]
    fn valid_names_pass_the_gate() {
        for name in [
            "x",
            "PATH",
            "_v1",
            "10",
            "1",
            "", // placeholder; "" is invalid (tested above)
            "-",
            "?",
            "#",
            "@",
            "*",
            "$",
            "!",   // single specials
            "-?x", // `-` then operator
            "#x",
            "#10",
            "#-",
            "#!",
            "#a[7]",
            "#BASH_REMATCH",
            "!ref",
            "!1",
            "!@",
            "!P*",
            "!P@",
            "!arr[@]",
            "!x[a]",
            "x:-def",
            "x:-",
            "x:=$(cmd)",
            "x:- (y)",
            "x-y",
            "x+word",
            "x[0]",
            "x[$((1+1))]",
            "x[(1)]",
            "arr[@]",
            "arr[*]",
            "x:1:2",
            "x//a/b",
            "x^^",
            "x~U",
            "x@Q",
            "x#a",
            "x%pat",
            "x:-$(echo sub)",
        ] {
            if name.is_empty() {
                continue;
            }
            assert!(
                !braced_name_is_bad_substitution(name),
                "unexpected bad substitution: {name:?}"
            );
        }
    }
}

#[cfg(test)]
mod expand_shell_words_tests {
    use crate::executor::Executor;

    // bashline.c:2982 shell_expand_line's expansion tail: expand_word
    // (which field-splits) + string_list. GNU oracle pins (`bash
    // 5.3.20`, M-C-e followed by C-x C-e to dump the buffer):
    //   VAR='a  b'; echo $VAR        -> "echo a b"
    //   VAR='a  b'; echo "$VAR"      -> "echo a  b"  (quotes removed)
    //   echo *                       -> "echo *"     (no globbing)
    //   echo $'x\ty'                 -> "echo x<TAB>y"
    #[test]
    fn unquoted_expansions_field_split_and_rejoin_with_one_space() {
        let mut executor = Executor::new();
        executor.set_env("NIU_T", "a  b");
        assert_eq!(executor.expand_shell_words("echo $NIU_T"), "echo a b");
    }

    #[test]
    fn quoted_expansions_keep_their_spacing() {
        let mut executor = Executor::new();
        executor.set_env("NIU_T", "a  b");
        assert_eq!(executor.expand_shell_words("echo \"$NIU_T\""), "echo a  b");
        assert_eq!(executor.expand_shell_words("echo '$NIU_T'"), "echo $NIU_T");
    }

    #[test]
    fn filename_globbing_is_not_part_of_word_expansion() {
        let executor = Executor::new();
        assert_eq!(executor.expand_shell_words("echo *"), "echo *");
        assert_eq!(
            executor.expand_shell_words("echo /definitely-no-such-dir-zzz/*"),
            "echo /definitely-no-such-dir-zzz/*"
        );
    }

    #[test]
    fn ansi_c_quoted_words_stay_one_field() {
        let executor = Executor::new();
        assert_eq!(executor.expand_shell_words("echo $'x\\ty'"), "echo x\ty");
    }

    #[test]
    fn ifs_controls_the_split_set() {
        let mut executor = Executor::new();
        executor.set_env("IFS", ":");
        executor.set_env("NIU_T", "a:b");
        assert_eq!(executor.expand_shell_words("echo $NIU_T"), "echo a b");
    }

    #[test]
    fn empty_line_stays_empty() {
        let executor = Executor::new();
        assert_eq!(executor.expand_shell_words(""), "");
    }
}

#[cfg(test)]
mod expw_fastpath_equiv_tests {
    use super::*;

    #[test]
    fn lazy_diagnostic_record_matches_eager_display() {
        let cases = [
            ("A${x[0]y}B", false, "${x[0]y}", false),
            ("${x:-$(echo hi)}", true, "${x:-$(echo hi)}", true),
            ("plain", false, "${bad'quote}", false),
        ];
        for (pending, runtime_text, fallback, fallback_rt) in cases {
            let legacy = with_pending_diagnostic_word(pending, runtime_text, || {
                take_pending_diagnostic_word_for_display(fallback, fallback_rt)
            });
            let lazy = with_pending_diagnostic_word(pending, runtime_text, || {
                let taken = take_pending_diagnostic_word_record();
                format_taken_diagnostic_word_for_display(taken, fallback, fallback_rt)
            });
            assert_eq!(lazy, legacy, "mismatch for pending={pending:?}");
        }
        // Fallback when no pending word is installed
        let legacy = take_pending_diagnostic_word_for_display("${bad'q}", false);
        let taken = take_pending_diagnostic_word_record();
        let lazy = format_taken_diagnostic_word_for_display(taken, "${bad'q}", false);
        assert_eq!(lazy, legacy);
    }
}
