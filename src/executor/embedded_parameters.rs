use super::*;
use crate::executor::embedded_mutations::mark_expansion_whitespace;
use crate::executor::markers::DATA_DOLLAR;

/// rubash#2216 expansion-result protection for the plain walk (the
/// `expand_word` entry): a result's backslashes ride as
/// ASSIGN_EXPANSION_BACKSLASH — the same registry carrier the #218
/// assignment-RHS port uses — so `expand_word`'s trailing unescape
/// pass cannot read them as source escape syntax. Mirrors the mut
/// walker's protect_rhs_value (embedded_mutations.rs, rubash#2210);
/// GNU's invariant is subst.c:4773 quote_string (CTLESC-prefix every
/// character of a merged result) with subst.c:4807 dequote_string
/// stripping only the protection bytes.
fn protect_result_backslashes(value: &str, protect: bool) -> std::borrow::Cow<'_, str> {
    if protect && value.contains('\\') {
        std::borrow::Cow::Owned(value.replace(
            '\\',
            crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH_STR,
        ))
    } else {
        std::borrow::Cow::Borrowed(value)
    }
}

/// Expansion-result protection for the preserve-quotes compound walker.
/// GNU subst.c:11862 `add_quoted_string:` -> `quote_string`
/// (subst.c:4773) CTLESC-protects every parameter/command-substitution
/// result merged into a word, so no later pass — the declaration builtin's
/// operand re-lex (`expand_compound_assignment_rhs`), the storage
/// tokenizer's quote removal — can read expansion bytes as source-word
/// escape/expansion syntax. This is the non-mut walker's port: data
/// backslashes ride as ASSIGN_EXPANSION_BACKSLASH (the same registry
/// carrier the #218 assignment-RHS walker uses), `$`/backtick data as the
/// hoisted-span content carriers E30A/E30B, and quote data as
/// E30E/E30F; command-substitution payload carriers (\x15/\x1f/\x1a/
/// \x18/\x17) normalize to the same family. Every consumer boundary
/// (compound_element_expansion_text wrap sites,
/// dequote_compound_element_rhs, unquote_storage_value,
/// expand_compound_assignment_rhs) decodes them after its final unescape.
fn push_preserved_expansion_output(output: &mut String, value: &str, in_double: bool) {
    let tagged = value
        .replace(
            '\\',
            crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH_STR,
        )
        .replace('$', crate::executor::markers::ASSIGN_SQ_DOLLAR_STR)
        .replace('`', crate::executor::markers::ASSIGN_SQ_BACKTICK_STR)
        .replace('"', crate::executor::markers::ASSIGN_EXPANSION_DQUOTE_STR)
        .replace('\'', crate::executor::markers::ASSIGN_EXPANSION_SQUOTE_STR)
        .replace(
            crate::executor::markers::PROTECTED_BACKSLASH_STR,
            crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH_STR,
        )
        .replace(DATA_DOLLAR, crate::executor::markers::ASSIGN_SQ_DOLLAR_STR)
        .replace(
            crate::executor::markers::DATA_BACKTICK_STR,
            crate::executor::markers::ASSIGN_SQ_BACKTICK_STR,
        )
        .replace(
            crate::executor::markers::DATA_DQUOTE,
            crate::executor::markers::ASSIGN_EXPANSION_DQUOTE_STR,
        )
        .replace(
            crate::executor::markers::DATA_SQUOTE,
            crate::executor::markers::ASSIGN_EXPANSION_SQUOTE_STR,
        );
    if in_double {
        // Inside a `"` span the result never field-splits, so only the
        // syntax protection applies (mark_expansion_whitespace is the
        // !in_double split-boundary tag).
        output.push_str(&tagged);
    } else {
        output.push_str(&mark_expansion_whitespace(&tagged, true));
    }
}

thread_local! {
    static EXPAND_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// Expansion-depth fuse (rubash#2685): the walker recurses once per nested
// `$((` / `${` / `$(` level, so this cap bounds input-nesting depth, not
// value-driven recursion (values are spliced, never re-walked). GNU bash
// 5.3 has no fixed cap and is correct to 12000 levels (SIGSEGV at 16000);
// the old value 50 failed real input at 52 levels, so it was recalibrated
// from measurement, not raised blindly. Debug peak RSS of the shell on
// nested `$((` input (Simular box, guard raised, 2026-11-10): ~42MiB at
// 1000 levels, ~337MiB at 5000, ~1.17GiB at 10000, ~2.5GiB at 15000, and
// OOM-killed (SIGKILL) at 20000 — the cost grows roughly quadratically
// with depth, so the binding constraint is machine RAM, not the 512MiB
// `rubash-main` thread stack. 1000 keeps worst-case debug memory in the
// tens of MiB while giving 2x headroom over the 500 levels GNU parity
// requires, 10x below the lowest measured-safe depth (10000) and 20x
// below the kill boundary.
const MAX_EXPAND_DEPTH: usize = 1000;

/// Whether the embedded-parameter walker is past its recursion limit: at the
/// limit it returns the (masked) word unchanged, so fast paths that bypass
/// the walker must reproduce that instead of expanding.
pub(in crate::executor) fn expand_depth_limit_reached() -> bool {
    EXPAND_DEPTH.with(|depth| depth.get() >= MAX_EXPAND_DEPTH)
}

impl Executor {
    pub(in crate::executor) fn expand_embedded_parameters(&self, word: &str) -> String {
        self.expand_embedded_parameters_with_context(word, false)
    }

    /// rubash#2216: the `expand_word` entry — the same walk as
    /// `expand_embedded_parameters`, but with expansion-result
    /// protection on: parameter-expansion results are backslash-carried
    /// (ASSIGN_EXPANSION_BACKSLASH) at their splice sites and data
    /// backslashes the walk itself emits ride as the same carrier,
    /// because `expand_word` finishes with a `$(`-gated trailing
    /// unescape pass over the ASSEMBLED string that cannot tell those
    /// bytes from deferred source escape pairs (the non-mut sibling of
    /// the #2210 mut-walker fix). GNU never re-scans assembled data:
    /// subst.c:4773 quote_string CTLESC-protects every expansion result
    /// merged into a word (subst.c:11862 add_quoted_string), and
    /// subst.c:4807 dequote_string strips only CTLESC bytes.
    /// `expand_word` restores the carrier right after its pass; this is
    /// the only entry that sets the flag, so every other consumer of
    /// this walker observes byte-identical behavior.
    pub(in crate::executor) fn expand_embedded_parameters_protecting_results(
        &self,
        word: &str,
    ) -> String {
        let depth = EXPAND_DEPTH.with(|d| d.get());
        if depth >= MAX_EXPAND_DEPTH {
            return word.to_string();
        }
        EXPAND_DEPTH.with(|d| d.set(depth + 1));
        let result =
            self.expand_embedded_parameters_inner(word, false, false, false, false, true, false);
        EXPAND_DEPTH.with(|d| d.set(depth));
        result
    }

    // Compound array assignment RHS (`a=( ... )`): the same preserve-quotes
    // contract as expand_compound_assignment_parameters_mut — GNU
    // arrayfunc.c:581 parse_string_to_word_list tokenizes the raw body
    // first, so element quote syntax must survive expansion for the
    // storage tokenizer, and expansion-produced whitespace in an unquoted
    // region is \x1c-tagged (assoc keeps it glued, indexed re-splits).
    pub(in crate::executor) fn expand_embedded_parameters_compound(&self, word: &str) -> String {
        self.expand_embedded_parameters_compound_inner(word)
    }

    fn expand_embedded_parameters_compound_inner(&self, word: &str) -> String {
        let depth = EXPAND_DEPTH.with(|d| d.get());
        if depth >= MAX_EXPAND_DEPTH {
            return word.to_string();
        }
        EXPAND_DEPTH.with(|d| d.set(depth + 1));
        let result =
            self.expand_embedded_parameters_inner(word, false, false, true, false, false, false);
        EXPAND_DEPTH.with(|d| d.set(depth));
        result
    }

    /// Prompt-string second pass (GNU parse.y:6689 expand_prompt_string
    /// hands the decoded prompt to word expansion with Q_DOUBLE_QUOTES):
    /// the whole word behaves as if inside double quotes — quote characters
    /// in it are DATA, `\$`/`\``/`\"`/`\\` are escaped literals, and
    /// parameter/command/arithmetic/backtick expansion still runs (issue
    /// #757: bare special parameters must expand, `shopt -u promptvars`
    /// must gate the pass itself).
    ///
    /// Containment (subst.c:4392-4418): expand_prompt_string runs the
    /// expansion with `no_longjmp_on_fatal_error = 1` and RETURNS THE
    /// PASSED STRING when the expansion verdicts — the diagnostic stands
    /// (printed at the verdict site), the prompt value falls back to the
    /// decoded input, and the enclosing command's status is untouched
    /// (`PS1='a${1x}b'; p=${PS1@P}` keeps rc 0 with p literal; WSL GNU
    /// 5.3.0 probes probe-f1/probe-f1b/probe-f1c).
    ///
    /// Status transparency (parse.y:6684-6697): decode_prompt_string
    /// snapshots last_command_exit_value and last_command_subst_status
    /// around the promptvars pass (expand_prompt_string, parse.y:6689) and
    /// restores both after it — the pass is a read-side render, and subst.c
    /// string_transform 'P' routes through the same decode_prompt_string,
    /// so `${var@P}` is covered by the same restore. The engine's
    /// command-substitution boundary leaves each body's reaped status in
    /// last_command_substitution_status (the cell the assignment/word
    /// boundaries read to publish substitution exit rules); the prompt pass
    /// therefore restores that cell to its pre-pass value so `PS1='x
    /// $(false)y'; p=${PS1@P}` keeps the reader's `$?` (rubash#813: printed
    /// 1 before the restore; WSL GNU 5.3.0 prints 0). Exit code and
    /// PIPESTATUS are unreachable from this `&self` walk.
    pub(in crate::executor) fn expand_embedded_parameters_double_quoted(
        &self,
        word: &str,
    ) -> String {
        let depth = EXPAND_DEPTH.with(|d| d.get());
        if depth >= MAX_EXPAND_DEPTH {
            return word.to_string();
        }
        EXPAND_DEPTH.with(|d| d.set(depth + 1));
        // Snapshot the expansion-verdict latches; a false→true transition
        // inside the walk is the walk's own failure verdict.
        let bad_sub_before = self.shell_state.parameter_bad_substitution.replace(false);
        let bad_sub_discard_before = self
            .shell_state
            .bad_substitution_discard_only
            .replace(false);
        // rubash#3499: the print budget rides with the verdict — the walk
        // is a read-side render, so a diagnostic it prints must not spend
        // the enclosing command's one report, and a report the enclosing
        // command already spent must not be re-printed here.
        let bad_sub_reported_before = self.shell_state.bad_substitution_reported.replace(false);
        let arith_err_before = self.shell_state.arithmetic_expansion_error.replace(false);
        let arith_fatal_before = self.shell_state.arithmetic_fatal_error.replace(false);
        let arith_nonfatal_before = self.shell_state.arithmetic_nonfatal_error.replace(false);
        // The parse.y:6684-6697 status bracket (see the doc comment).
        let comsub_status_before = self.last_command_substitution_status.replace(None);
        // rubash#858: the `$?` read side consults word_expansion_comsub_exit
        // FIRST (parameter_core.rs dollar_question_status — issue #485's
        // word-internal comsub overlay). Restoring only the subst-status
        // cell leaves an @P pass whose embedded `$(exit N)` latched onto
        // the overlay visible to a later `$?` in the SAME command line:
        // `echo ${PS1@P} $?` printed N under rubash where GNU prints the
        // prior command's status. Snapshot and restore the overlay too so
        // the prompt pass is transparent to both read paths.
        let word_comsub_exit_before = self.word_expansion_comsub_exit.replace(None);
        // The prompt pass is a double-quoted context (Q_DOUBLE_QUOTES):
        // record it so pattern sub-words of fragments walked here judge
        // a nested `$'name'` by that quoting (rubash#2650).
        let result = crate::executor::expand_word::with_extquote_name_quoted_context(true, || {
            self.expand_embedded_parameters_inner(word, false, false, false, true, false, false)
        });
        self.last_command_substitution_status
            .set(comsub_status_before);
        self.word_expansion_comsub_exit.set(word_comsub_exit_before);
        let failed = self
            .shell_state
            .parameter_bad_substitution
            .replace(bad_sub_before)
            | self
                .shell_state
                .arithmetic_expansion_error
                .replace(arith_err_before)
            | self
                .shell_state
                .arithmetic_fatal_error
                .replace(arith_fatal_before)
            | self
                .shell_state
                .arithmetic_nonfatal_error
                .replace(arith_nonfatal_before);
        // rubash#3499: restore the print budget with the verdict (see
        // the snapshot above).
        self.shell_state
            .bad_substitution_reported
            .set(bad_sub_reported_before);
        self.shell_state
            .bad_substitution_discard_only
            .set(bad_sub_discard_before);
        EXPAND_DEPTH.with(|d| d.set(depth));
        if failed {
            return word.to_string();
        }
        result
    }

    /// Alternate-word-half variant on the non-mut path (rubash#3088):
    /// like `expand_embedded_parameters_protect_ifs`, but expansion-result
    /// backslashes and single-quoted-span backslashes ride as the U+E30D
    /// carrier through the caller's final unescape pass, which would
    /// otherwise fold them as source escapes (GNU subst.c:4773/4807:
    /// assembled data is never re-scanned as escape syntax). Live source
    /// escapes still resolve in that pass — the fall-through backslash
    /// arm stays unprotected, so source `\\` still collapses to one `\`
    /// and `\q` still drops its backslash. The caller restores the
    /// carrier after its pass.
    pub(in crate::executor) fn expand_embedded_parameters_protect_ifs_and_data(
        &self,
        word: &str,
    ) -> String {
        self.expand_embedded_parameters_with_context_inner(word, false, true, true)
    }

    /// Non-mut double-quoted data-protecting walk without IFS marking
    /// (rubash#3088, rubash#4276): keeps expansion-result and single-quoted
    /// backslashes as U+E30D across `unescape_parameter_operator_result`, while
    /// preserving `double_quoted = true` so `$*`/`$@` inside quoted `${var op word}`
    /// operator bodies keep their `DoubleQuoted` dispatch (subst.c:3040-3056).
    pub(in crate::executor) fn expand_embedded_parameters_protect_data_double_quoted(
        &self,
        word: &str,
    ) -> String {
        let depth = EXPAND_DEPTH.with(|d| d.get());
        if depth >= MAX_EXPAND_DEPTH {
            return word.to_string();
        }
        EXPAND_DEPTH.with(|d| d.set(depth + 1));
        let result =
            self.expand_embedded_parameters_inner(word, false, false, false, true, false, true);
        EXPAND_DEPTH.with(|d| d.set(depth));
        result
    }

    pub(in crate::executor) fn expand_embedded_parameters_for_heredoc(&self, word: &str) -> String {
        self.expand_embedded_parameters_with_context(word, true)
    }

    fn expand_embedded_parameters_with_context(&self, word: &str, heredoc: bool) -> String {
        self.expand_embedded_parameters_with_context_inner(word, heredoc, false, false)
    }

    fn expand_embedded_parameters_with_context_inner(
        &self,
        word: &str,
        heredoc: bool,
        protect_ifs: bool,
        protect_data: bool,
    ) -> String {
        let depth = EXPAND_DEPTH.with(|d| d.get());
        if depth >= MAX_EXPAND_DEPTH {
            return word.to_string();
        }
        EXPAND_DEPTH.with(|d| d.set(depth + 1));
        let result = self.expand_embedded_parameters_inner(
            word,
            heredoc,
            protect_ifs,
            false,
            false,
            false,
            protect_data,
        );
        EXPAND_DEPTH.with(|d| d.set(depth));
        result
    }

    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn expand_embedded_parameters_inner(
        &self,
        word: &str,
        heredoc: bool,
        protect_ifs: bool,
        preserve_quotes: bool,
        double_quoted: bool,
        protect_results: bool,
        protect_data: bool,
    ) -> String {
        // TODO(subst.c/subst.h): This is a narrow parameter-expansion subset.
        // GNU Bash handles quoting state, operators like ${name:-word},
        // positional/special parameters, arrays, command substitution, and IFS
        // word splitting here. Keep extending this toward subst.c semantics.
        if word
            .bytes()
            .all(|b| (0x20..0x7f).contains(&b) && !matches!(b, b'$' | b'`' | b'\\' | b'\'' | b'"'))
        {
            return word.to_string();
        }
        let mut output = String::with_capacity(word.len());
        let mut chars = word.chars().peekable();
        let mut in_double = false;
        // Hoisted-carrier quote state (expand_assignment_value_hoisting):
        // E307 spans are inert — the hoist already carried their expansion
        // triggers as E30A/E30B/E30C — while an E302 OUTSIDE a hoisted
        // single-quote span is a live `"` delimiter: expansion inside it
        // takes double-quote semantics (no E309 whitespace marking, GNU
        // Q_DOUBLE_QUOTES at subst.c:12177 set_word_flags), and an E302
        // INSIDE the span is a data `"` (hoist order: dq first, sq wraps).
        let mut in_hoisted_single = false;
        // Top-level `${` ordinal for the cross-pass subscript-eval memo —
        // matches the pre-scan counter (SUB_RES_XPASS).
        let mut frag_index = 0usize;
        // rubash#4190: top-level command-substitution ordinal within
        // this word walk, twin of the embedded_mutations.rs walker's
        // counter — the two walkers enumerate the same spans in the
        // same order, so one occurrence's two entry faces mint the
        // same occurrence-site mark.
        let mut comsub_ordinal = 0u32;
        // rubash#2706: QUOTED_EXPANSION_SITE consumption, the &self
        // twin of the embedded_mutations.rs walker's (see its comment):
        // the flagged arm's result span is IFS-protected lazily at the
        // next iteration / after the loop.
        let mut quoted_site = false;
        let mut quoted_span_start: Option<usize> = None;
        let mut prev_literal_escape = false;

        while let Some(ch) = chars.next() {
            if let Some(span_start) = quoted_span_start.take() {
                if output.len() == span_start {
                    // rubash#4682: an empty quoted expansion anchors its own
                    // empty field when adjacent to an unquoted expansion.
                    output.push(crate::executor::markers::QUOTED_NULL_MARKER);
                } else {
                    let ifs = self.current_ifs();
                    // subst.c:11535/12103-12107 — a word carrying W_SPLITSPACE
                    // (the sentinel an unquoted $*/${*} piece emitted under a
                    // set-null IFS) splits on " ": a quoted-site span's ' ' is
                    // CTLESC-protected data in GNU, so it joins the protected
                    // set exactly like a literal IFS char.
                    let splitspace = crate::executor::markers::contains_split_on_spaces_sentinel(
                        &output[..span_start.min(output.len())],
                    );
                    let ifs = if splitspace {
                        format!("{ifs} ")
                    } else {
                        ifs.to_string()
                    };
                    crate::executor::markers::protect_ifs_chars_in_span(
                        &mut output,
                        span_start,
                        &ifs,
                    );
                    // rubash#4444 follow-up: mirror of the mut walker —
                    // the quoted span's glob metacharacters take CTLESC
                    // protection too.
                    crate::executor::markers::protect_glob_chars_in_span(&mut output, span_start);
                }
            }
            let was_literal_escape = prev_literal_escape;
            prev_literal_escape = ch == crate::executor::markers::LITERAL_CHAR_ESCAPE;
            if ch == crate::executor::markers::QUOTED_EXPANSION_SITE && !was_literal_escape {
                quoted_site = true;
                continue;
            }
            // GNU expand_word_internal's quoted-character path
            // (subst.c:11639-11673) CTLESC-protects EVERY character of a
            // quoted span, not only whitespace: a non-blank IFS char
            // inside "..." of an unquoted rhs (`${w:-"a:b"}` under
            // IFS=': ') is quoted data and must not field-split
            // (rubash#4003). `$ ` " \ stay live syntax — the arms below
            // must still see them, so they are excluded here.
            if protect_ifs
                && in_double
                && (matches!(ch, ' ' | '\t' | '\n')
                    || (self.current_ifs().contains(ch) && !matches!(ch, '$' | '`' | '\\' | '"')))
            {
                output.push(crate::executor::markers::IFS_GLUE);
                output.push(ch);
                continue;
            }
            // GNU subst.c:11939-11949 (case ' ' of expand_word_internal):
            // a LITERAL ' ' in the word text is CTLESC-protected whenever
            // IFS is set-but-null or the word already carries
            // W_SPLITSPACE, so the deferred split on " "
            // (subst.c:12103-12107) fires only at the $* join bytes and
            // affix/rhs spaces stay glued (`a${0+ $* }b` -> `a X Y` `Z b`).
            if protect_ifs
                && !in_double
                && ch == ' '
                && (self
                    .shell_state
                    .env_vars
                    .get("IFS")
                    .is_some_and(|ifs| ifs.is_empty())
                    || crate::executor::markers::contains_split_on_spaces_sentinel(&output))
            {
                output.push(crate::executor::markers::IFS_GLUE);
                output.push(ch);
                continue;
            }
            if ch == crate::lexer::PARAM_NAME_END_MARKER {
                // Lexer quote removal emits this where a quote boundary
                // terminates an unbraced $name; the name already stopped
                // (the marker is a non-name character) and must not leak
                // into the expansion output.
                continue;
            }
            if ch == crate::executor::markers::DATA_BACKTICK {
                output.push('`');
                continue;
            }

            if ch == DATA_DOLLAR {
                output.push('$');
                continue;
            }

            if ch == crate::executor::markers::DATA_SQUOTE {
                // In preserve_quotes (compound RHS) the \x17 carrier is the
                // CTLESC port for a data quote: it must survive into the
                // storage word so split_storage_words does not re-read it as
                // quote syntax (array6.sub: ("${a[@]/#/-iname \'}") stores
                // `-iname 'abc`). unquote_storage_value decodes it.
                output.push(if preserve_quotes {
                    crate::executor::markers::DATA_SQUOTE
                } else {
                    '\''
                });
                continue;
            }

            if ch == crate::executor::markers::DATA_DQUOTE {
                output.push(if preserve_quotes {
                    crate::executor::markers::DATA_DQUOTE
                } else {
                    '"'
                });
                continue;
            }

            // Assignment-hoist quote carriers (preserve-quotes mode only —
            // the non-preserve paths never see them): pass the carrier
            // through for the boundary decoders while maintaining the
            // walker's quote state (see the in_hoisted_single comment).
            if preserve_quotes
                && ch == crate::executor::markers::ASSIGN_HOISTED_SQUOTE
                && !in_double
            {
                in_hoisted_single = !in_hoisted_single;
                output.push(ch);
                continue;
            }
            if preserve_quotes && ch == crate::executor::markers::ASSIGN_DATA_DQUOTE {
                output.push(ch);
                if !in_hoisted_single {
                    in_double = !in_double;
                }
                continue;
            }
            if ch == crate::lexer::ANSI_C_QUOTE_MARKER {
                output.push('\'');
                continue;
            }
            if ch == crate::lexer::ANSI_C_DQUOTE_MARKER {
                output.push('"');
                continue;
            }

            // GNU parse.y word scanner: outside double quotes a backslash
            // escapes the following quote, producing a quoted literal that
            // survives as data (`echo a\'b` -> a'b, `echo a\"b` -> a"b).
            // Inside double quotes `\"` is an escape for `"`; a backslash
            // before a single quote stays literal (both characters), so that
            // case falls through to the default push below. Heredoc text
            // treats quotes as data.
            if ch == '\\' && !heredoc {
                if double_quoted {
                    // Double-quoted word context (subst.c:12177 set_word_flags
                    // Q_DOUBLE_QUOTES): the backslash stays meaningful only
                    // before $ ` " \ and newline (dq-escape set); anything
                    // else keeps both characters (`"\p"` -> `\p`).
                    match chars.peek().copied() {
                        Some(escaped @ ('$' | '`' | '"' | '\\')) => {
                            chars.next();
                            output.push(escaped);
                        }
                        Some('\n') => {
                            chars.next();
                        }
                        Some(other) => {
                            chars.next();
                            output.push('\\');
                            output.push(other);
                        }
                        None => output.push('\\'),
                    }
                    continue;
                }
                if preserve_quotes {
                    // Compound RHS: keep the escape pair verbatim so the
                    // storage tokenizer + unquote pass apply GNU's
                    // tokenize-then-dequote order (parse.y:5368-5397,
                    // subst.c:4807). Newline joins are dropped at read time.
                    match chars.peek().copied() {
                        Some('\n') | Some('\r') => {
                            chars.next();
                        }
                        Some(next) => {
                            chars.next();
                            output.push('\\');
                            output.push(next);
                        }
                        None => output.push('\\'),
                    }
                    continue;
                }
                if protect_ifs && protect_data {
                    // rubash#3116 — GNU subst.c:11614-11678
                    // expand_word_internal's backslash branch, resolved at
                    // walk time where quote state is still known (the
                    // `${var:-word}` alternate rhs rides
                    // expand_string_for_rhs with quoted == 0 →
                    // parameter_brace_expand_rhs subst.c:7966). An
                    // unquoted `\` escapes ANY character, and the escaped
                    // char is CTLESC-quoted data (subst.c:11671-11674) —
                    // `\$` is a literal `$` that can never re-trigger an
                    // expansion. The fall-through below would push the
                    // raw `\` and let the next iteration re-scan `$` as a
                    // live trigger, so live triggers are emitted as their
                    // carriers here; pairs GNU also resolves only in the
                    // trailing pass (`\q`, `\}`, escaped whitespace) keep
                    // falling through to that pass byte-for-byte.
                    match chars.peek().copied() {
                        Some('\n') => {
                            chars.next();
                            continue;
                        }
                        Some('$') => {
                            chars.next();
                            output.push(crate::executor::markers::DATA_DOLLAR);
                            continue;
                        }
                        Some('\\') => {
                            chars.next();
                            output.push(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH);
                            continue;
                        }
                        Some('"') => {
                            chars.next();
                            if self.current_ifs().contains('"') {
                                output.push(crate::executor::markers::IFS_GLUE);
                            }
                            output.push('"');
                            continue;
                        }
                        Some('`') => {
                            chars.next();
                            output.push(crate::executor::markers::DATA_BACKTICK);
                            continue;
                        }
                        Some('\'') if !in_double => {
                            chars.next();
                            if self.current_ifs().contains('\'') {
                                output.push(crate::executor::markers::IFS_GLUE);
                            }
                            output.push('\'');
                            continue;
                        }
                        // rubash#3117 — the dq half of the same GNU branch
                        // (syntax.h:58 CBSDQUOTE): inside a "..." span of
                        // the rhs a backslash is an escape only before
                        // $ ` " \ and newline (resolved by the arms
                        // above); before any other char BOTH bytes are
                        // literal data (subst.c:11661-11665 copies `\`+c).
                        // The pair rides the backslash carrier so the
                        // caller's trailing UNQUOTED unescape — which no
                        // longer sees the span boundary — cannot refold
                        // it; restore_deferred_operator_backslashes
                        // restores the `\` after that pass. Escaped
                        // whitespace stays glued exactly like the walk's
                        // own in-double whitespace marking above.
                        Some(other) if in_double => {
                            chars.next();
                            output.push(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH);
                            // `\`+c inside "..." is literal data in GNU
                            // (both bytes CTLESC-protected), so a non-
                            // blank IFS char keeps its split protection
                            // exactly like the quoted-span chars above.
                            if matches!(other, ' ' | '\t') || self.current_ifs().contains(other) {
                                output.push(crate::executor::markers::IFS_GLUE);
                            }
                            output.push(other);
                            continue;
                        }
                        _ => {}
                    }
                }
                match chars.peek() {
                    Some('\'') if !in_double => {
                        chars.next();
                        output.push('\'');
                        continue;
                    }
                    Some('"') => {
                        chars.next();
                        output.push('"');
                        continue;
                    }
                    _ => {}
                }
            }

            // Quotes that survive to expansion belong to parameter-expansion
            // bodies (the lexer keeps `${...}` verbatim): GNU removes them
            // here, with single-quoted content staying literal. Heredoc text
            // treats quotes as data. In the double-quoted word context both
            // quote characters are data (parse.y:6689 passes the decoded
            // prompt with Q_DOUBLE_QUOTES; an embedded `"` never opens a
            // span — subst.c only re-enters quote state on the CTLESC-marked
            // spans the word scanner produced, and a prompt word has none).
            if !heredoc && ch == '"' && !double_quoted {
                in_double = !in_double;
                if preserve_quotes {
                    output.push('"');
                }
                continue;
            }

            if !heredoc && ch == '\'' && !in_double && !double_quoted {
                if preserve_quotes {
                    // A single-quoted element is literal text in GNU's raw
                    // token stream; keep the quote characters so the
                    // storage tokenizer sees the same word boundaries.
                    output.push('\'');
                    for quoted_ch in chars.by_ref() {
                        output.push(quoted_ch);
                        if quoted_ch == '\'' {
                            break;
                        }
                    }
                    continue;
                }
                for quoted_ch in chars.by_ref() {
                    if quoted_ch == '\'' {
                        break;
                    }
                    // Every char of a '...' span is CTLESC-protected
                    // literal data in GNU (subst.c:11882-11886
                    // add_quoted_string), so ANY IFS char — not only
                    // whitespace — keeps its split protection
                    // (rubash#4003: `${w:-'a:b'}` under IFS=': ' splits
                    // to `a` `b` in redirect position without it).
                    if protect_ifs
                        && (matches!(quoted_ch, ' ' | '\t' | '\n')
                            || self.current_ifs().contains(quoted_ch))
                    {
                        output.push(crate::executor::markers::IFS_GLUE);
                    }
                    // rubash#2216: single-quoted content is data (GNU
                    // read_token_word hands it to add_quoted_string
                    // CTLESC-protected); in the protecting walk its
                    // backslashes ride as the carrier like any other
                    // data backslash. rubash#3088: the alternate-word
                    // walk also protects them (`protect_data`) — a
                    // literal span's `\\` is data, not a source escape
                    // to be collapsed by the caller's final unescape.
                    if (protect_results || protect_data) && quoted_ch == '\\' {
                        output.push(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH);
                    } else {
                        output.push(quoted_ch);
                    }
                }
                continue;
            }

            if ch == '\\' && chars.peek() == Some(&'`') {
                chars.next();
                if preserve_quotes {
                    output.push('\\');
                    output.push('`');
                } else {
                    output.push(crate::executor::markers::DATA_BACKTICK);
                }
                continue;
            }

            if ch == '`' {
                // rubash#4190: this backquote span's occurrence identity
                // within the word (header line offset + comsub ordinal);
                // the mark is set at the dispatch below.
                let site_prefix_newlines = word
                    [..word.len() - chars.clone().map(char::len_utf8).sum::<usize>()]
                    .matches('\n')
                    .count();
                let site_ordinal = comsub_ordinal;
                comsub_ordinal += 1;
                if quoted_site {
                    quoted_span_start = Some(output.len());
                    quoted_site = false;
                }
                let mut source = String::new();
                let mut escaped = false;
                let mut closed = false;
                while let Some(source_ch) = chars.next() {
                    if escaped {
                        push_backtick_escaped_source_char(&mut source, source_ch, &mut chars);
                        escaped = false;
                        continue;
                    }
                    // \x11 is a glob-marker introduced by
                    // decode_parameter_pattern_quotes (via
                    // push_quoted_pattern_char) to mark literal glob
                    // metacharacters that were inside quotes.  When the
                    // pattern contains a backtick command substitution,
                    // decode_parameter_pattern_quotes does not recognise
                    // the backtick structure and may collapse `\\` inside
                    // double quotes to `\x11\` (a single literal backslash
                    // with a glob marker).  Without this guard the `\`
                    // is treated as an escape for the closing backtick,
                    // consuming it and leaving the substitution unclosed.
                    // Push both the marker and the next character as
                    // literal data so the closing backtick is recognised.
                    if source_ch == crate::executor::markers::CTLESC {
                        source.push(source_ch);
                        if let Some(next) = chars.next() {
                            source.push(next);
                        }
                        continue;
                    }
                    if source_ch == '\\' {
                        escaped = true;
                        continue;
                    }
                    if source_ch == '`' {
                        closed = true;
                        break;
                    }
                    source.push(source_ch);
                }
                if closed {
                    // rubash#1184 f6, layer 2: this arm cuts and dispatches
                    // an old-style backquote body itself, so it opens the
                    // same ambient backtick window the whole-word entries
                    // open (command_substitution_values.rs, issue #515).
                    // Without the window the body parsed outside it — no
                    // newline termination, and the typed funnel's
                    // unclosed-body pre-check stayed dark — so an unclosed
                    // body executed leniently instead of taking the
                    // body-parse `command substitution:` diagnostic GNU's
                    // parse_and_execute child reports (subst.c:7413).
                    let saved_backtick_context = self.backtick_body_diagnostic.replace(true);
                    self.comsub_site_mark
                        .set(Some(crate::executor::ComsubSiteMark {
                            ordinal: site_ordinal,
                            line_offset: site_prefix_newlines,
                        }));
                    let expanded = self
                        .expand_command_substitution(&decode_backtick_substitution_source(&source));
                    self.backtick_body_diagnostic.set(saved_backtick_context);
                    let value = protect_command_substitution_output(
                        &substitution_result_visible_text(&expanded),
                    );
                    if preserve_quotes {
                        push_preserved_expansion_output(&mut output, &value, in_double);
                    } else {
                        output.push_str(&value);
                    }
                } else {
                    output.push('`');
                    output
                        .push_str(&self.expand_embedded_parameters_with_context(&source, heredoc));
                }
                continue;
            }

            if ch != '$' {
                // A site marker is only ever emitted immediately before
                // an expansion introducer; a literal char here means the
                // flag has nothing to attach to — drop it.
                quoted_site = false;
                // rubash#2216: a backslash that reaches this fall-through
                // was not consumed as an escape by the arms above — it is
                // data (a double-quoted span's literal `\X` for X outside
                // the CBSDQUOTE set, a trailing backslash, quoted-span
                // residue). In the protecting walk it rides as the
                // carrier so `expand_word`'s trailing pass cannot eat
                // it; `expand_word` restores it after that pass.
                if protect_results && ch == '\\' {
                    output.push(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH);
                } else {
                    output.push(ch);
                }
                continue;
            }

            // QUOTED_EXPANSION_SITE marks a `$` expansion the lexer saw
            // inside `"..."` (or `'...'` groupings) — for a `${}`
            // fragment that is GNU's `quoted` bit (subst.c `quoted` from
            // Q_DOUBLE_QUOTES on the word), which the #3581 `#`/`%` gate
            // consults via EXTQUOTE_NAME_QUOTED_CONTEXT. Capture it here
            // so the `${}` dispatch below can record it.
            let fragment_site_quoted = quoted_site;
            if quoted_site {
                quoted_span_start = Some(output.len());
                quoted_site = false;
            }
            match chars.peek().copied() {
                Some('\'') if heredoc => {
                    chars.next();
                    output.push('$');
                    output.push('\'');
                    let mut escaped = false;
                    for quoted_ch in chars.by_ref() {
                        if escaped {
                            output.push('\\');
                            output.push(quoted_ch);
                            escaped = false;
                            continue;
                        }
                        if quoted_ch == '\\' {
                            escaped = true;
                            continue;
                        }
                        if quoted_ch == '\'' {
                            output.push('\'');
                            break;
                        }
                        output.push(quoted_ch);
                    }
                    if escaped {
                        output.push('\\');
                    }
                }
                Some('\'') if !in_double && !double_quoted => {
                    chars.next();
                    let mut quoted = String::new();
                    let mut escaped = false;
                    let mut closed = false;
                    for quoted_ch in chars.by_ref() {
                        if escaped {
                            quoted.push('\\');
                            quoted.push(quoted_ch);
                            escaped = false;
                            continue;
                        }
                        if quoted_ch == '\\' {
                            escaped = true;
                            continue;
                        }
                        if quoted_ch == '\'' {
                            closed = true;
                            break;
                        }
                        quoted.push(quoted_ch);
                    }
                    if escaped {
                        quoted.push('\\');
                    }
                    if closed {
                        let decoded = crate::lexer::decode_ansi_c_quoted(&quoted);
                        if decoded.is_empty() {
                            output.push_str("\"\"");
                        } else if preserve_quotes {
                            // A decoded `'` leaves the span (`'\''`): its data
                            // marker turns back into a bare `'` before the
                            // storage tokenizer runs and would close the span.
                            output.push('\'');
                            output.push_str(&crate::executor::markers::restore_bare_sentinels(
                                &crate::lexer::escape_decoded_ansi_c_quotes_unprotected(&decoded),
                                &[(crate::lexer::ANSI_C_QUOTE_MARKER, "'\\''")],
                            ));
                            output.push('\'');
                        } else {
                            let encoded = crate::lexer::escape_decoded_ansi_c_quotes(&decoded);
                            if protect_results || protect_data {
                                let protected = encoded.replace(
                                    '\\',
                                    crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH_STR,
                                );
                                output.push_str(&crate::executor::markers::restore_bare_sentinels(
                                    &protected,
                                    &[
                                        (
                                            crate::lexer::ANSI_C_QUOTE_MARKER,
                                            crate::executor::markers::ASSIGN_EXPANSION_SQUOTE_STR,
                                        ),
                                        (
                                            crate::lexer::ANSI_C_DQUOTE_MARKER,
                                            crate::executor::markers::ASSIGN_EXPANSION_DQUOTE_STR,
                                        ),
                                    ],
                                ));
                            } else {
                                output.push_str(&encoded);
                            }
                        }
                    } else {
                        output.push('$');
                        output.push('\'');
                        output.push_str(&quoted);
                    }
                }
                Some('?') => {
                    chars.next();
                    output.push_str(&self.dollar_question_status().to_string());
                }
                Some('$') => {
                    chars.next();
                    output.push_str(&self.shell_pid_value().to_string());
                }
                Some('!') => {
                    chars.next();
                    output.push_str(&self.last_background_pid_value());
                }
                Some('@') => {
                    chars.next();
                    // GNU subst.c:12054-12153 `@` case: `$@` contributes one
                    // word-list element per positional parameter — each
                    // element's own whitespace stays protected while the
                    // element boundaries remain real separators. Marking
                    // the joined value wholesale glued the elements into
                    // one field; leaving them bare split `q r`
                    // (dollar-at-star9 family). The boundary byte is the
                    // first IFS character — string_list_dollar_at separates
                    // positional parameters with $IFS[0] (subst.c:12097).
                    // Under PF_ASSIGNRHS the separator is always ' ', and a
                    // set-but-empty IFS also yields ' ' (subst.c:2975-3000).
                    let assign_rhs = self.inside_assignment_rhs.get()
                        || super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
                    let no_split =
                        super::expand_braced_replacement::NO_SPLIT_DOLLAR_STAR.with(|f| f.get());
                    let quoted_at = in_double || double_quoted || heredoc || fragment_site_quoted;
                    let ifs_value = self.shell_state.env_vars.get("IFS");
                    let ifs_is_null = ifs_value.is_some_and(|ifs| ifs.is_empty());
                    let ifs_first = if assign_rhs || no_split {
                        ' '.to_string()
                    } else {
                        ifs_value
                            .and_then(|ifs| ifs.chars().next())
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| " ".to_string())
                    };
                    if preserve_quotes {
                        let mut first = true;
                        for element in self.shell_state.positional_window() {
                            if !first {
                                output.push_str(&ifs_first);
                            }
                            first = false;
                            push_preserved_expansion_output(&mut output, element, in_double);
                        }
                    } else {
                        // GNU string_list_dollar_at (subst.c:2957-3010):
                        // each element goes through list_quote_escapes →
                        // quote_escapes_internal (subst.c:4620-4650), which
                        // CTLESC-protects a ' ' inside an element ONLY when
                        // IFS is set-but-null (quote_spaces = ifs set && *ifs
                        // == 0); under an unset or non-null IFS the element's
                        // whitespace stays split-eligible (`X$@Y` with unset
                        // IFS fields `b`,`c`, not `b c`).
                        let value = self
                            .shell_state
                            .positional_window()
                            .iter()
                            .map(|element| {
                                let element = protect_result_backslashes(
                                    element,
                                    protect_results || protect_data,
                                );
                                // rubash#4441: here-document text is
                                // final — never mark element whitespace
                                // (see the mut walker note).
                                if (quoted_at || (ifs_is_null && !no_split)) && !heredoc {
                                    std::borrow::Cow::Owned(
                                        crate::executor::embedded_mutations::mark_alternate_whitespace(&element),
                                    )
                                } else {
                                    element
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(&ifs_first);
                        // GNU splits the assembled word on " " when a piece
                        // carried W_SPLITSPACE (subst.c:11535 → 12103-12107),
                        // independent of any later mid-word IFS bind. `$@`
                        // reaches the same fields through the W_DOLLARAT
                        // word list, so the sentinel is emitted for both
                        // producers — but never on the assignment-RHS or
                        // quoted paths — those never split.
                        if ifs_is_null && !assign_rhs && !no_split && !quoted_at {
                            output.push(crate::executor::markers::SPLIT_ON_SPACES_SENTINEL);
                        }
                        output.push_str(&value);
                    }
                }
                Some('*') => {
                    chars.next();
                    // Same element model as `@`. Unquoted `$*` outside an
                    // assignment RHS dispatches to string_list_dollar_at
                    // (Posix interp 888, subst.c:10662-10670): the separator
                    // is ' ' when IFS is unset OR set-but-null, ifs[0]
                    // otherwise. On the assignment-RHS path GNU takes
                    // string_list_dollar_star (subst.c:10612-10660), where a
                    // set-but-empty IFS joins with ifs_firstc == '\0' — no
                    // separator at all. A QUOTED `$*` (double quotes or a
                    // here-document) always takes string_list_dollar_star:
                    // string_list_pos_params (subst.c:3040-3056) checks the
                    // quoted context BEFORE the interp-888 dollar_at
                    // fall-through, which is unquoted-only (rubash#4273).
                    let assign_rhs = self.inside_assignment_rhs.get()
                        || super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
                    // expand_no_split_dollar_star (subst.c:237): a no-split
                    // context (pattern word, expand_string_for_pat at
                    // subst.c:4518) takes string_list_dollar_star — the
                    // same concatenating join as the assignment-RHS arm.
                    let no_split =
                        super::expand_braced_replacement::NO_SPLIT_DOLLAR_STAR.with(|f| f.get());
                    // The quoted signal is the same one the rest of this
                    // walk uses (cf. the fragment site's site_quoted).
                    let quoted_star = in_double || double_quoted || heredoc || fragment_site_quoted;
                    let dollar_star = assign_rhs || no_split || quoted_star;
                    let ifs_value = self.shell_state.env_vars.get("IFS");
                    let ifs_is_null = ifs_value.is_some_and(|ifs| ifs.is_empty());
                    let ifs_first = match ifs_value {
                        Some(ifs) => {
                            ifs.chars()
                                .next()
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| {
                                    if dollar_star {
                                        String::new()
                                    } else {
                                        " ".to_string()
                                    }
                                })
                        }
                        None => " ".to_string(),
                    };
                    if preserve_quotes {
                        let mut first = true;
                        for element in self.shell_state.positional_window() {
                            if !first {
                                output.push_str(&ifs_first);
                            }
                            first = false;
                            push_preserved_expansion_output(&mut output, element, in_double);
                        }
                    } else {
                        let value = self
                            .shell_state
                            .positional_window()
                            .iter()
                            .map(|element| {
                                let element = protect_result_backslashes(
                                    element,
                                    protect_results || protect_data,
                                );
                                // quote_spaces (subst.c:4636): element ' '
                                // is protected only under a set-null IFS on
                                // the dollar_at path; dollar_star returns
                                // the elements verbatim.
                                // rubash#4441: here-document exemption
                                // as in the `@` arm above.
                                if ifs_is_null && !no_split && !heredoc {
                                    std::borrow::Cow::Owned(
                                        crate::executor::embedded_mutations::mark_alternate_whitespace(&element),
                                    )
                                } else {
                                    element
                                }
                            })
                            .collect::<Vec<_>>()
                            .join(&ifs_first);
                        // W_SPLITSPACE (subst.c:10665-10668 → 11535 →
                        // 12103-12107): an unquoted `$*` produced under a
                        // set-null IFS splits the assembled word on " " —
                        // never on the assignment-RHS, no-split pattern or
                        // quoted path, which take the dollar_star join above.
                        if ifs_is_null && !dollar_star {
                            output.push(crate::executor::markers::SPLIT_ON_SPACES_SENTINEL);
                        }
                        output.push_str(&value);
                    }
                }
                Some('#') => {
                    chars.next();
                    output.push_str(&self.shell_state.positional_window().len().to_string());
                }
                Some('-') => {
                    chars.next();
                    output.push_str(&self.shell_option_flags());
                }
                Some('{') => {
                    chars.next();
                    // GNU parser.h:85 FUNSUB_CHAR + parse.y:4475-4516: a
                    // `${` followed by a blank, newline or `|` introduces a
                    // bash-5.3 nofork command substitution (`${ cmd; }` /
                    // valsub `${| cmd; }`), handled by function_substitute
                    // (subst.c:6917). Extract the balanced body before the
                    // parameter-name collector sees it.
                    if let Some(&introducer) = chars.peek() {
                        if crate::executor::command_substitution::funsub_introducer(introducer)
                            .is_some()
                        {
                            if let Some((body, valsub)) =
                                crate::executor::command_substitution::extract_funsub_body(
                                    &mut chars,
                                )
                            {
                                if crate::executor::command_substitution::funsub_body_is_terminated(
                                    &body,
                                ) {
                                    let value = protect_command_substitution_output(
                                        &substitution_result_visible_text(
                                            &self.function_substitute(&body, valsub),
                                        ),
                                    );
                                    if preserve_quotes {
                                        push_preserved_expansion_output(
                                            &mut output,
                                            &value,
                                            in_double,
                                        );
                                    } else {
                                        output.push_str(&value);
                                    }
                                    continue;
                                }
                            }
                        }
                    }
                    // POSIX mode, compat level > 42 (subst.c Interp 221):
                    // inside double quotes a single quote inside ${...} is
                    // literal data, so the first unquoted } closes the
                    // expansion and the rest of the word is literal text.
                    // Heredoc bodies expand under the same double-quote-like
                    // rules. Without this, the body collector below pairs
                    // the quote and swallows the tail into the default word.
                    if self.posix_mode_enabled()
                        && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars)
                            > 42
                        && (in_double
                            || double_quoted
                            || heredoc
                            // Lexer-marked early close (see the mutable
                            // walker's matching branch): the tail quote was
                            // encoded as DATA_SQUOTE when the enclosing
                            // quote context was stripped.
                            || {
                                let remainder: String = chars.clone().collect();
                                crate::executor::parameter_ops::matching_parameter_brace_in_context(
                                    &remainder, true, true,
                                )
                                .is_some_and(|close| {
                                    remainder.chars().nth(close + 1)
                                        == Some(crate::executor::markers::DATA_SQUOTE)
                                })
                            })
                    {
                        let remainder: String = chars.clone().collect();
                        if let Some(close) =
                            crate::executor::parameter_ops::matching_parameter_brace_in_context(
                                &remainder, true, true,
                            )
                        {
                            let body: String = remainder.chars().take(close).collect();
                            for _ in 0..=close {
                                chars.next();
                            }
                            // This arm only fires for a fragment in a
                            // quoted region (see the condition above):
                            // record that context for the fragment's
                            // pattern sub-words (rubash#2650). The prompt
                            // pass (`double_quoted`) and here-document
                            // bodies are runtime text GNU never ran
                            // parse_comsub on — their bad-substitution
                            // citations keep `$(` spans raw (rubash#3543).
                            // When a raw source word is recorded, the
                            // citation is rebuilt from it instead
                            // (rubash#4029).
                            let this_frag = frag_index;
                            frag_index += 1;
                            let raw_diag =
                                crate::executor::expand_word::diagnostic_word_for_fragment(
                                    this_frag,
                                );
                            let diag_word = raw_diag.as_deref().unwrap_or(word);
                            crate::executor::expand_word::with_pending_diagnostic_word(
                                diag_word,
                                double_quoted || heredoc,
                                || {
                                    let value =
                                        crate::executor::expand_word::with_extquote_name_quoted_context(
                                            true,
                                            || self.expand_word(&format!("${{{body}}}")),
                                        );
                                    if preserve_quotes {
                                        push_preserved_expansion_output(
                                            &mut output,
                                            &value,
                                            in_double,
                                        );
                                    } else {
                                        output.push_str(&protect_result_backslashes(
                                            &value,
                                            protect_results || protect_data,
                                        ));
                                    }
                                },
                            );
                            continue;
                        }
                    }
                    // GNU param_expand resolves one `${}` expansion once:
                    // memoize array-element fetches for this fragment so a
                    // subscript's side effects run once (AEPV_MEMO).
                    let _memo_frame = crate::executor::expand_braced_indices::AepvMemoFrame::new();
                    // Same fragment-site record as the mutable walker —
                    // subscript side effects dedup across layered passes
                    // (SUB_RES_XPASS). A walked word that IS the `${}`
                    // fragment being evaluated inherits the enclosing site
                    // instead of re-keying on the synthetic string.
                    let whole_braced =
                        crate::executor::parameter_ops::braced_parameter_spans_whole_word(word)
                            && crate::executor::expand_braced_indices::sub_site_active();
                    let this_frag = frag_index;
                    frag_index += 1;
                    let _site_guard = (!whole_braced).then(|| {
                        crate::executor::expand_braced_indices::SubSiteGuard::new(this_frag)
                    });
                    // Collect straight into a pooled synthetic `${...}` word:
                    // GNU subst.c:9777 parameter_brace_expand scans the body
                    // inline with no intermediate; the historical `(name,
                    // format!)` pair staged two `String`s per fragment.
                    // Byte-identical content: `${` + body + `}`.
                    let mut synthetic =
                        crate::executor::parameter_words::pop_synthetic_fragment_word();
                    synthetic.clear();
                    synthetic.push_str("${");
                    let terminated =
                        crate::executor::command_subst_helpers::collect_braced_parameter_body_into(
                            &mut chars,
                            &mut synthetic,
                        );
                    synthetic.push('}');
                    let name = synthetic[2..synthetic.len() - 1].to_string();
                    if !terminated
                        && self.no_closing_brace_verdict(
                            &name,
                            terminated,
                            in_double || double_quoted || heredoc,
                            &format!("\"{word}\""),
                        )
                    {
                        continue;
                    }
                    if double_quoted {
                        // Prompt-pass verdicts (GNU expand_prompt_string runs
                        // under no_longjmp_on_fatal_error, subst.c:4407, and
                        // falls back to the original string on any verdict,
                        // subst.c:4413-4418) — raise them HERE so the pass
                        // containment can act:
                        //
                        // - an unterminated `${body` is the bad-substitution
                        //   default naming the whole word (GNU 5.3.0 probe:
                        //   `PS1='a${bad'` prints `a${bad: bad
                        //   substitution` and the value stays literal);
                        // - the `?`/`:?` error operator REPORTS
                        //   (subst.c:10403-10418) instead of substituting
                        //   the message into the value — the value falls
                        //   back with the enclosing command still at 0.
                        if !terminated {
                            // rubash#3499: one diagnostic per latch
                            // lifetime (see bad_substitution_report_first).
                            // This arm only runs under the prompt pass
                            // (`double_quoted`): runtime text, cited raw
                            // (rubash#3543).
                            if self.bad_substitution_report_first() {
                                let diag =
                                    crate::executor::expand_word::diagnostic_word_for_fragment(
                                        this_frag,
                                    )
                                    .map(|rendered| {
                                        crate::executor::expand_word::bad_substitution_display(
                                            &rendered, true,
                                        )
                                    })
                                    .unwrap_or_else(|| {
                                        crate::executor::expand_word::bad_substitution_display(
                                            word, true,
                                        )
                                    });
                                self.write_diagnostic_fd2(
                                    format!(
                                        "{}{}: bad substitution\n",
                                        self.diagnostic_prefix(),
                                        diag
                                    )
                                    .as_bytes(),
                                );
                            }
                            self.shell_state.parameter_bad_substitution.set(true);
                            break;
                        }
                        if let Some((error_name, message, require_non_empty)) =
                            crate::executor::parameter_ops::parse_parameter_error_operator(
                                &name,
                                self.posix_mode_enabled(),
                            )
                        {
                            let value = self.parameter_error_value(error_name);
                            let is_error = if require_non_empty {
                                value.as_deref().map(str::is_empty).unwrap_or(true)
                            } else {
                                value.is_none()
                            };
                            if is_error {
                                let message = if message.is_empty() {
                                    if require_non_empty {
                                        "parameter null or not set".to_string()
                                    } else {
                                        "parameter not set".to_string()
                                    }
                                } else {
                                    // rubash#3260: same display-text decode
                                    // as the pre-scan arm — the `:?` message
                                    // word keeps quoted whitespace behind the
                                    // IFS_GLUE carrier for field splitting
                                    // (GNU subst.c:8216 parameter_brace_expand_error
                                    // reports the expanded plain text), so
                                    // decode it through the sanctioned
                                    // visible-text face before printing.
                                    crate::locale::decode_to_visible_text(
                                        &self.expand_parameter_word(message),
                                    )
                                };
                                // rubash#3499: one diagnostic per latch
                                // lifetime (see
                                // bad_substitution_report_first) — the
                                // first expansion failure of the word list
                                // owns the report, whatever its class.
                                if self.bad_substitution_report_first() {
                                    self.write_diagnostic_fd2(
                                        format!(
                                            "{}{}: {}\n",
                                            self.diagnostic_prefix(),
                                            error_name,
                                            message
                                        )
                                        .as_bytes(),
                                    );
                                }
                                self.shell_state.parameter_bad_substitution.set(true);
                                break;
                            }
                        }
                    }
                    // GNU subst.c parameter_brace_expand: the extquote
                    // decode of a `$'...'` parameter name applies only in
                    // a quoted context (double quotes, heredoc body,
                    // command-substitution body — the gate
                    // parameter_words.rs applies to whole-word fragments).
                    // In an unquoted segment the form hits the
                    // bad-substitution default (rubash#1483:
                    // `pre${$'x'}post` used to decode silently). Only a
                    // name the decoder would ACCEPT needs the verdict
                    // here; undecodable forms fall through to the
                    // bad-name gates inside the fragment expansion.
                    if !double_quoted
                        && !in_double
                        && !heredoc
                        && !crate::executor::expand_word::extquote_name_quoted_context()
                        && !self
                            .shell_state
                            .env_vars
                            .contains_key("__RUBASH_COMSUB_BODY")
                        && crate::executor::expand_word::resolve_dollar_quoted_parameter_name(&name)
                            .is_some()
                    {
                        // rubash#3499: one diagnostic per latch lifetime
                        // (see bad_substitution_report_first). The arm's
                        // guards already exclude the runtime-text
                        // contexts (prompt pass, here-document, quoted
                        // segments), so the word is parser text and its
                        // `$(` spans cite canonical (rubash#3543).
                        if self.bad_substitution_report_first() {
                            let diag = crate::executor::expand_word::diagnostic_word_for_fragment(
                                this_frag,
                            )
                            .map(|rendered| {
                                crate::executor::expand_word::bad_substitution_display(
                                    &rendered, false,
                                )
                            })
                            .unwrap_or_else(|| {
                                crate::executor::expand_word::bad_substitution_display(word, false)
                            });
                            self.write_diagnostic_fd2(
                                format!("{}{}: bad substitution\n", self.diagnostic_prefix(), diag)
                                    .as_bytes(),
                            );
                        }
                        self.shell_state.parameter_bad_substitution.set(true);
                        break;
                    }
                    // A bad-substitution diagnostic inside this fragment must
                    // name the whole enclosing word (GNU subst.c:10278),
                    // not just the `${...}` span (rubash#758).
                    // The fragment's pattern sub-words inherit this
                    // walker's quote context for the extquote-name gate
                    // (rubash#2650): record it for the dispatch. Prompt
                    // strings and here-document bodies are runtime text —
                    // GNU cites their `$(` spans raw (rubash#3543). When
                    // a raw source word is recorded, the citation is
                    // rebuilt from it instead (rubash#4029).
                    let raw_diag =
                        crate::executor::expand_word::diagnostic_word_for_fragment(this_frag);
                    let diag_word = raw_diag.as_deref().unwrap_or(word);
                    // GNU subst.c:9777 parameter_brace_expand receives the
                    // word's `quoted` flags: inside a double-quoted span
                    // (or a here-document body, expanded under the same
                    // rules) the `${var op word}` RHS is itself a
                    // double-quoted string — subst.c:7982-7993
                    // parameter_brace_expand_rhs runs
                    // string_extract_double_quoted + expand_string_for_rhs
                    // with the quoted flag — so the quotes in
                    // `"${W:-'}'}"` stay literal data (rubash#4004). The
                    // mutable walker carries that bit as
                    // SubstitutionQuoteContext::DoubleQuoted
                    // (embedded_mutations.rs fragment_context); this walk
                    // routes the fragment through the quoted whole-word
                    // expander, the &self port of the same context.
                    let site_quoted = in_double || double_quoted || heredoc || fragment_site_quoted;
                    let break_walk = crate::executor::expand_word::with_pending_diagnostic_word(
                        diag_word,
                        double_quoted || heredoc,
                        || {
                            let value =
                                crate::executor::expand_word::with_extquote_name_quoted_context(
                                    site_quoted,
                                    || {
                                        // Only a synthetic that IS one whole
                                        // `${...}` fragment takes the quoted
                                        // entry — expand_quoted_parameter_word
                                        // delegates non-spanning forms back to
                                        // the embedded walk, which would
                                        // re-dispatch the same fragment. A
                                        // word carrying an assignment fragment
                                        // is excluded: the rubash#1169
                                        // freeze/apply machinery keys on the
                                        // master's route, and a quoted-entry
                                        // render bypasses the frozen-fragment
                                        // consult, so an earlier fragment
                                        // would read the post-assignment value
                                        // (issue3045's case-subject freeze).
                                        if site_quoted
                                            && crate::executor::parameter_ops::braced_parameter_spans_whole_word(
                                                synthetic.as_str(),
                                            )
                                            && !crate::executor::parameter_words::word_has_assignment_fragment(
                                                word,
                                            )
                                        {
                                            self.expand_quoted_parameter_word(synthetic.as_str())
                                        } else {
                                            self.expand_word(synthetic.as_str())
                                        }
                                    },
                                );
                            if self.shell_state.parameter_bad_substitution.get() {
                                return true;
                            }
                            if preserve_quotes {
                                push_preserved_expansion_output(&mut output, &value, in_double);
                            } else {
                                output.push_str(&protect_result_backslashes(
                                    &value,
                                    protect_results || protect_data,
                                ));
                            }
                            false
                        },
                    );
                    if break_walk {
                        break;
                    }
                }
                Some('(') => {
                    // rubash#4190: this span's occurrence identity within
                    // the word — one ordinal per `$(` span, arithmetic
                    // resolutions included, matching the mutable walker.
                    let site_prefix_newlines = word
                        [..word.len() - chars.clone().map(char::len_utf8).sum::<usize>()]
                        .matches('\n')
                        .count();
                    let site_ordinal = comsub_ordinal;
                    comsub_ordinal += 1;
                    chars.next();
                    if chars.peek().copied() == Some('(') {
                        chars.next();
                        let mut expression = String::new();
                        let mut paren_depth: usize = 0;
                        while let Some(expression_ch) = chars.next() {
                            match expression_ch {
                                '(' => {
                                    paren_depth += 1;
                                    expression.push(expression_ch);
                                }
                                ')' if paren_depth == 0 && chars.peek().copied() == Some(')') => {
                                    chars.next();
                                    break;
                                }
                                ')' => {
                                    paren_depth = paren_depth.saturating_sub(1);
                                    expression.push(expression_ch);
                                }
                                _ => expression.push(expression_ch),
                            }
                        }
                        let expression = self.expand_arithmetic_special_parameters(&expression);
                        // GNU expands the arithmetic string as a parameter
                        // expression before evalexp (subst.c param_expand):
                        // an unterminated `${` inside it is the
                        // bad_substitution verdict — `<string>: bad
                        // substitution`, status 1, the command discarded
                        // (expand_wdesc_error) while the script continues.
                        if crate::executor::arithmetic::expression_has_unterminated_parameter_brace(
                            &expression,
                        ) {
                            self.shell_state.arithmetic_nonfatal_error.set(true);
                            if !self.shell_state.arithmetic_expansion_error.replace(true) {
                                eprintln!(
                                    "{}{expression}: bad substitution",
                                    self.diagnostic_prefix()
                                );
                            }
                            continue;
                        }
                        // rubash#4768: GNU expand_arith_string expands nested
                        // parameter/command/arithmetic substitutions inside
                        // `$((...))` before evalexp (matching parameter_core.rs).
                        // `expand_arithmetic_special_parameters` above already
                        // protected arithmetic-level quotes/escapes for this pass.
                        let expression = self.expand_embedded_parameters(&expression);
                        if self.shell_state.parameter_bad_substitution.get() {
                            continue;
                        }
                        // GNU evalexp applies the writes of an arithmetic
                        // expansion against the live environment; this
                        // `&self` walk captures them into the deferred
                        // queue (overlaid so earlier queued writes are
                        // visible) for the mutable caller to apply.
                        let overlaid = crate::executor::expand_braced_indices::env_vars_with_pending_subscript_writes(&self.shell_state.env_vars);
                        // GNU subst.c:10873-10878 arithsub clears
                        // this_command_name around evalexp
                        // (rubash#3295).
                        let (value, writes, actual_category) = {
                            let _arith_label =
                                crate::executor::arithmetic::arith_eval_label_scope(None);
                            eval_conditional_arith_value_categorized_with_writes(
                                &expression,
                                &overlaid,
                            )
                        };
                        if !writes.is_empty() {
                            crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
                                .with(|pending| pending.borrow_mut().extend(writes));
                        }
                        if let Some(value) = value {
                            let value = value.to_string();
                            if preserve_quotes && !in_double {
                                output
                                    .push_str(&mark_expansion_whitespace(&value, preserve_quotes));
                            } else {
                                output.push_str(&value);
                            }
                        } else {
                            self.shell_state
                                .arithmetic_last_error_category
                                .set(actual_category);
                            // Bash reports arithmetic expansion errors
                            // (floating point, negative exponent, division
                            // by zero, ...) on stderr and sets rc=1; Rubash
                            // was silently dropping them. Classify fatality
                            // unconditionally: a readonly diagnostic may have
                            // consumed the print gate, but the evaluation
                            // error still decides list abandonment.
                            let actual_fatal = self
                                .shell_state
                                .arithmetic_last_error_category
                                .take()
                                .is_some();
                            if !actual_fatal
                                && !crate::executor::arithmetic::arithmetic_expansion_is_fatal(
                                    &expression,
                                )
                            {
                                self.shell_state.arithmetic_nonfatal_error.set(true);
                            } else {
                                self.shell_state.arithmetic_fatal_error.set(true);
                            }
                            if !self.shell_state.arithmetic_expansion_error.replace(true) {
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
                                eprintln!("{}{message}", self.error_prefix());
                            }
                        }
                        continue;
                    }
                    let mut depth = 1;
                    let mut source = String::new();
                    let mut single = false;
                    let mut double = false;
                    let mut escaped = false;
                    let mut case_depth = 0usize;
                    let mut word = String::new();
                    // GNU read_token (parse.y:3630-3643): `#` opens a comment
                    // only at a token boundary — after whitespace, a
                    // separator, or the body start. The comment runs to end
                    // of line and its text never reaches token recognition,
                    // so a `)` inside it does not close the substitution
                    // (issue #513); the body copy still carries the bytes.
                    let mut token_boundary = true;
                    while let Some(source_ch) = chars.next() {
                        if escaped {
                            source.push(source_ch);
                            escaped = false;
                            token_boundary = false;
                            continue;
                        }
                        if source_ch == '\\' && !single {
                            source.push(source_ch);
                            escaped = true;
                            token_boundary = false;
                            continue;
                        }
                        if source_ch == '#' && !single && !double && token_boundary {
                            source.push(source_ch);
                            while let Some(comment_ch) = chars.peek().copied() {
                                if comment_ch == '\n' {
                                    break;
                                }
                                source.push(comment_ch);
                                chars.next();
                            }
                            word.clear();
                            token_boundary = true;
                            continue;
                        }
                        update_command_substitution_case_depth(
                            source_ch,
                            single,
                            double,
                            &mut word,
                            &mut case_depth,
                        );
                        // GNU parse.y:4463-4470 (parse_comsub peeks `$((`
                        // and hands the whole construct to the P_ARITH
                        // matched-pair scan) + parse.y:4970
                        // (parse_arith_cmd): a `$((...))` the gate
                        // classifies as arithmetic is ONE opaque unit for
                        // this collector — copy it verbatim so a shift
                        // `<<` inside it never reaches the heredoc arm
                        // below (rubash#2930). A subshell-or-list verdict
                        // falls through to the per-char walk. `rest`
                        // begins at the `((` opener itself — exactly the
                        // gate's documented contract — so it is passed
                        // unchanged.
                        if source_ch == '$'
                            && !single
                            && !double
                            && chars.peek().copied() == Some('(')
                        {
                            let rest: String = chars.clone().collect();
                            if rest.starts_with('(')
                                && crate::lexer::dollar_double_paren_is_arithmetic(&rest)
                            {
                                source.push(source_ch);
                                if let Some(first_paren) = chars.next() {
                                    source.push(first_paren);
                                }
                                if let Some(second_paren) = chars.next() {
                                    source.push(second_paren);
                                }
                                let mut arith_depth = 0usize;
                                let mut arith_single = false;
                                let mut arith_double = false;
                                let mut arith_escaped = false;
                                while let Some(arith_ch) = chars.next() {
                                    source.push(arith_ch);
                                    if arith_escaped {
                                        arith_escaped = false;
                                        continue;
                                    }
                                    if arith_single {
                                        if arith_ch == '\'' {
                                            arith_single = false;
                                        }
                                        continue;
                                    }
                                    if arith_double {
                                        if arith_ch == '\\' {
                                            arith_escaped = true;
                                        } else if arith_ch == '"' {
                                            arith_double = false;
                                        }
                                        continue;
                                    }
                                    match arith_ch {
                                        '\\' => arith_escaped = true,
                                        '\'' => arith_single = true,
                                        '"' => arith_double = true,
                                        '(' => arith_depth += 1,
                                        ')' if arith_depth > 0 => arith_depth -= 1,
                                        ')' if chars.peek().copied() == Some(')') => {
                                            if let Some(close_paren) = chars.next() {
                                                source.push(close_paren);
                                            }
                                            break;
                                        }
                                        _ => {}
                                    }
                                }
                                token_boundary = false;
                                continue;
                            }
                        }
                        match source_ch {
                            '$' if !single && !double && chars.peek().copied() == Some('{') => {
                                // rubash#4031 graft: bounded lookahead for the
                                // FUNSUB_CHAR predicate — collecting the whole
                                // remaining input here made every ordinary
                                // `${...}` pay O(remaining) in this hot scan.
                                let mut lookahead = chars.clone();
                                let funsub_open = lookahead.next() == Some('{')
                                    && lookahead
                                        .next()
                                        .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|'));
                                if funsub_open {
                                    let rest: String = chars.clone().collect();
                                    if let Some(len) =
                                        crate::lexer::skip_funsub_body_byte_len(&rest)
                                    {
                                        source.push(source_ch);
                                        source.push_str(&rest[..len]);
                                        for _ in rest[..len].chars() {
                                            chars.next();
                                        }
                                        word.push('\u{1}');
                                        token_boundary = false;
                                        continue;
                                    }
                                }
                                source.push(source_ch);
                            }
                            '\'' if !double => {
                                single = !single;
                                source.push(source_ch);
                            }
                            '"' if !single => {
                                double = !double;
                                source.push(source_ch);
                            }
                            '<' if !single && !double && chars.peek().copied() == Some('<') => {
                                copy_command_substitution_heredoc(&mut chars, &mut source);
                            }
                            '(' if !single && !double && case_depth == 0 => {
                                depth += 1;
                                source.push(source_ch);
                            }
                            ')' if !single && !double && case_depth == 0 => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                                source.push(source_ch);
                            }
                            _ => source.push(source_ch),
                        }
                        if !single && !double {
                            token_boundary = source_ch.is_whitespace()
                                || matches!(source_ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
                        }
                    }
                    self.comsub_site_mark
                        .set(Some(crate::executor::ComsubSiteMark {
                            ordinal: site_ordinal,
                            line_offset: site_prefix_newlines,
                        }));
                    let value =
                        protect_command_substitution_output(&substitution_result_visible_text(
                            &self.expand_command_substitution(&source),
                        ));
                    if preserve_quotes {
                        push_preserved_expansion_output(&mut output, &value, in_double);
                    } else {
                        output.push_str(&value);
                    }
                }
                Some('[') => {
                    chars.next();
                    // GNU subst.c:1301 extract_arithmetic_subst extraction
                    // (quote-unit aware, backslash-passed) — the shared
                    // collector in embedded_mutations (rubash#2374).
                    // rubash#2441: in_double marks a raw-text walk inside
                    // a double-quoted segment — the collector then runs
                    // segment-bounded (a raw `"` truncates the string the
                    // extraction sees, subst.c:1014 skip_double_quoted).
                    let (expression, closed) =
                        crate::executor::embedded_mutations::collect_dollar_bracket_arithmetic_expansion(
                            &mut chars,
                            in_double,
                        );
                    if closed {
                        // GNU expand_arith_string (subst.c:3981) picks
                        // its route on the extracted string: an
                        // expansion character (ARITH_EXP_CHAR,
                        // subst.c:3802) sends it through word expansion
                        // + dequote, and string_quote_removal runs only
                        // in the no-expansion-character branch
                        // (rubash#2375).
                        let route_has_expansion_char =
                            crate::executor::arithmetic::arith_expansion_char_present(&expression);
                        let expression = self.expand_arithmetic_special_parameters(&expression);
                        // Same unterminated-`${` verdict as the `$((` arm
                        // above: the arithmetic string is parameter-expanded
                        // before evaluation, and GNU's param_expand reports
                        // `<string>: bad substitution` with status 1.
                        if crate::executor::arithmetic::expression_has_unterminated_parameter_brace(
                            &expression,
                        ) {
                            self.shell_state.arithmetic_nonfatal_error.set(true);
                            if !self.shell_state.arithmetic_expansion_error.replace(true) {
                                eprintln!(
                                    "{}{expression}: bad substitution",
                                    self.diagnostic_prefix()
                                );
                            }
                            continue;
                        }
                        // GNU expand_arith_string's quote-removal branch
                        // (subst.c:3981/12199) runs on the expanded string
                        // before evalexp — only on the route the gate
                        // above selected (rubash#2374/#2375).
                        let expression = if route_has_expansion_char {
                            let expanded = self.expand_embedded_parameters(&expression);
                            if self.shell_state.parameter_bad_substitution.get() {
                                continue;
                            }
                            std::borrow::Cow::Owned(expanded)
                        } else {
                            crate::executor::arithmetic::arith_string_quote_removal(&expression)
                        };
                        // GNU subst.c arithsub clears this_command_name
                        // around evalexp for the legacy `$[...]` spelling
                        // too (rubash#3295).
                        let arith_value = {
                            let _arith_label =
                                crate::executor::arithmetic::arith_eval_label_scope(None);
                            eval_conditional_arith_value(&expression, &self.shell_state.env_vars)
                        };
                        if let Some(value) = arith_value {
                            let value = value.to_string();
                            if preserve_quotes && !in_double {
                                output
                                    .push_str(&mark_expansion_whitespace(&value, preserve_quotes));
                            } else {
                                output.push_str(&value);
                            }
                        }
                    } else if double_quoted {
                        // @P containment: GNU subst.c:4407 runs prompt
                        // expansion under no_longjmp_on_fatal_error, so a
                        // failed extraction falls back to the passed
                        // string with no diagnostic (subst.c:4413-4418).
                        output.push_str("$[");
                        output.push_str(&expression);
                    } else {
                        // rubash#2441/#2227: extraction found no closing
                        // `]` in the string handed to this expansion
                        // level — GNU reports `bad substitution: no
                        // closing `]'` and discards the command (subst.c
                        // extract_delimited_string failure site,
                        // subst.c:1505). A heredoc walk names the whole
                        // body; any other walk names its double-quoted
                        // segment through the failing span.
                        let string = if heredoc {
                            word.to_string()
                        } else {
                            let tail: String = chars.clone().collect();
                            dollar_bracket_no_closing_string(word, &expression, &tail)
                        };
                        self.no_closing_bracket_verdict(&string);
                    }
                }
                Some(first) if first.is_ascii_digit() => {
                    chars.next();
                    let index = first.to_digit(10).unwrap_or(0) as usize;
                    if index == 0 {
                        output.push_str(&self.script_name_value());
                    } else {
                        let value = self
                            .shell_state
                            .positional_window()
                            .get(index - 1)
                            .map(String::as_str)
                            .unwrap_or("");
                        if preserve_quotes {
                            push_preserved_expansion_output(&mut output, value, in_double);
                        } else {
                            output.push_str(&protect_result_backslashes(
                                value,
                                protect_results || protect_data,
                            ));
                        }
                    }
                }
                Some(first) if is_shell_name_start(first) => {
                    let mut name = String::new();
                    while let Some(name_ch) = chars.peek().copied() {
                        if !is_shell_name_char(name_ch) {
                            break;
                        }
                        chars.next();
                        name.push(name_ch);
                    }
                    if let Some(value) = self.dynamic_parameter_value(&name).or_else(|| {
                        self.shell_variable_value(&name)
                            .or_else(|| self.session_env_var_exact(&name))
                    }) {
                        let value = shell_safe_value(&value);
                        if heredoc {
                            output.push_str(&protect_command_substitution_output(&value));
                        } else if preserve_quotes {
                            push_preserved_expansion_output(&mut output, &value, in_double);
                        } else {
                            output.push_str(&protect_result_backslashes(
                                &value,
                                protect_results || protect_data,
                            ));
                        }
                    }
                }
                Some('"') if !heredoc && !in_double && !double_quoted => {
                    chars.next();
                    // rubash#3086: `$"..."` is a locale string — in the C
                    // locale it expands exactly like `"..."` in every word
                    // context (GNU subst.c:4133 expand_string_dollar_quote
                    // `$"` arm; subst.c:1639 sh_mkdoublequoted), so the
                    // dollar is quote syntax, not an expansion introducer
                    // glued onto the span content. Consume it and open a
                    // double-quoted span exactly like the bare `"` arm
                    // above; the span body and its closing quote are then
                    // scanned by the same loop (in_double semantics,
                    // IFS protection and quote removal included). The arm
                    // must not fire inside an open double-quoted span —
                    // there `$` before `"` is literal data and the `"`
                    // closes the span (GNU: "a$"b"c" -> a$bc) — nor in
                    // heredoc / double-quoted word contexts, where quote
                    // characters are data; those shapes keep the literal
                    // fall-through below.
                    in_double = true;
                    if preserve_quotes {
                        output.push('"');
                    }
                }
                Some(other) => {
                    chars.next();
                    output.push('$');
                    output.push(other);
                }
                None => output.push('$'),
            }
        }

        // rubash#2706: close out a quoted-site span that ran to the
        // end of the word (the loop-top close only fires when another
        // character follows the expansion).
        if let Some(span_start) = quoted_span_start.take() {
            if output.len() == span_start {
                output.push(crate::executor::markers::QUOTED_NULL_MARKER);
            } else {
                let ifs = self.current_ifs();
                // subst.c:11535/12103-12107 — a word carrying W_SPLITSPACE
                // (the sentinel an unquoted $*/${*} piece emitted under a
                // set-null IFS) splits on " ": a quoted-site span's ' ' is
                // CTLESC-protected data in GNU, so it joins the protected
                // set exactly like a literal IFS char.
                let splitspace = crate::executor::markers::contains_split_on_spaces_sentinel(
                    &output[..span_start.min(output.len())],
                );
                let ifs = if splitspace {
                    format!("{ifs} ")
                } else {
                    ifs.to_string()
                };
                crate::executor::markers::protect_ifs_chars_in_span(&mut output, span_start, &ifs);
                // rubash#4444 follow-up: glob half, as at the loop-top
                // close above.
                crate::executor::markers::protect_glob_chars_in_span(&mut output, span_start);
            }
        }

        // rubash#2216: DATA_BACKSLASH bytes in the output are data
        // backslashes (lexer-carried span data). Every other walk
        // restores them to `\` here; the protecting walk must NOT —
        // `expand_word`'s trailing unescape pass runs after this
        // function returns and would eat them — so they leave as the
        // protection carrier and `expand_word` restores them after
        // its pass.
        if protect_results {
            output
                .replace(
                    crate::executor::markers::DATA_BACKSLASH,
                    crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH_STR,
                )
                .replace(crate::lexer::PARAM_NAME_END_MARKER, "")
        } else {
            output
                .replace(crate::executor::markers::DATA_BACKSLASH, "\\")
                .replace(crate::lexer::PARAM_NAME_END_MARKER, "")
        }
    }

    pub(in crate::executor) fn expand_embedded_parameters_preserving_escaped_single_quotes(
        &self,
        word: &str,
    ) -> String {
        const PROTECTED_ESCAPED_SINGLE_QUOTE: char =
            crate::executor::markers::PROTECTED_ESCAPED_SQUOTE;
        const PROTECTED_LITERAL_BACKSLASH: char =
            crate::executor::markers::PROTECTED_LITERAL_BACKSLASH;
        const PROTECTED_LITERAL_DOLLAR: char = crate::executor::markers::PROTECTED_LITERAL_DOLLAR;
        let mut escaped_dollar_protected = String::with_capacity(word.len());
        let chars: Vec<char> = word.chars().collect();
        let mut idx = 0usize;
        while idx < chars.len() {
            let ch = chars[idx];
            // rubash#4653: `\$` inside a nested `$(...)`, `${...}`, or `` `...` ``
            // belongs to that inner substitution's own quoting context and must
            // not be rewritten by the outer pattern-level backslash pass.
            if ch == '$' && chars.get(idx + 1) == Some(&'(') {
                if let Some(end) = crate::lexer::skip_parenthesized_unit_corrected(&chars, idx + 1)
                {
                    escaped_dollar_protected.extend(chars[idx..end].iter());
                    idx = end;
                    continue;
                }
            }
            if ch == '$' && chars.get(idx + 1) == Some(&'{') {
                let after: String = chars[idx + 2..].iter().collect();
                if let Some(end_chars) =
                    crate::executor::parameter_ops::matching_parameter_brace(&after)
                        .and_then(|end| after.get(..end))
                        .map(|prefix| prefix.chars().count())
                {
                    escaped_dollar_protected.extend(chars[idx..idx + 2 + end_chars + 1].iter());
                    idx += 2 + end_chars + 1;
                    continue;
                }
            }
            if ch == '`' {
                escaped_dollar_protected.push(ch);
                idx += 1;
                while idx < chars.len() {
                    let bt = chars[idx];
                    escaped_dollar_protected.push(bt);
                    idx += 1;
                    if bt == '\\' && idx < chars.len() {
                        escaped_dollar_protected.push(chars[idx]);
                        idx += 1;
                        continue;
                    }
                    if bt == '`' {
                        break;
                    }
                }
                continue;
            }
            if ch == '\\' {
                let mut slash_count = 1usize;
                idx += 1;
                while idx < chars.len() && chars[idx] == '\\' {
                    idx += 1;
                    slash_count += 1;
                }
                if chars.get(idx) == Some(&'$') {
                    if matches!(slash_count % 4, 1 | 2) {
                        idx += 1;
                        // subst.c:5683 getpattern keeps expansion data
                        // distinct from source quoting. A variable can supply
                        // a literal DC2, but never a NUL-prefixed marker.
                        escaped_dollar_protected.push('\0');
                        escaped_dollar_protected.push(PROTECTED_LITERAL_DOLLAR);
                    } else {
                        // Three or four source slashes leave one quoting
                        // slash before an expanding dollar after shell quote
                        // removal; larger groups repeat this pattern.
                        for _ in 0..(slash_count / 4).max(1) {
                            escaped_dollar_protected.push('\\');
                        }
                    }
                } else {
                    for _ in 0..slash_count {
                        escaped_dollar_protected.push('\\');
                    }
                }
            } else {
                escaped_dollar_protected.push(ch);
                idx += 1;
            }
        }
        let protected = escaped_dollar_protected
            .replace(
                crate::executor::markers::DATA_SQUOTE,
                crate::executor::markers::PROTECTED_ESCAPED_SQUOTE_STR,
            )
            .replace(
                crate::executor::markers::DATA_BACKSLASH,
                &PROTECTED_LITERAL_BACKSLASH.to_string(),
            );
        self.expand_embedded_parameters(&protected)
            .replace(
                PROTECTED_ESCAPED_SINGLE_QUOTE,
                crate::executor::markers::DATA_SQUOTE_STR,
            )
            .replace(
                PROTECTED_LITERAL_BACKSLASH,
                crate::executor::markers::DATA_BACKSLASH_STR,
            )
            .replace(&format!("\0{PROTECTED_LITERAL_DOLLAR}"), "$")
            // Decode protected backslash from command substitution output.
            // protect_command_substitution_output converts `\` to `\x15`;
            // expand_embedded_parameters_inner does not decode it, so it
            // survives expansion.  In a pattern context the `\x15` must be
            // restored to `\` so the pattern matcher sees a literal
            // backslash (comsub2.sub: `${qpath//"`printf '%s' \\`"/}`).
            .replace(crate::executor::markers::PROTECTED_BACKSLASH, "\\")
    }
}

fn decode_backtick_substitution_source(source: &str) -> String {
    source
        .replace(crate::executor::markers::DATA_BACKTICK, "`")
        .replace(
            [
                crate::executor::markers::CTLESC,
                crate::lexer::PARAM_NAME_END_MARKER,
            ],
            "",
        )
        .replace(DATA_DOLLAR, "$")
        .replace(crate::executor::markers::PROTECTED_BACKSLASH, "\\")
}

fn push_backtick_escaped_source_char(
    source: &mut String,
    ch: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    match ch {
        '$' | '`' | '\\' => source.push(ch),
        '\n' => {}
        '\r' if chars.peek().copied() == Some('\n') => {
            chars.next();
        }
        _ => {
            source.push('\\');
            source.push(ch);
        }
    }
}

fn update_command_substitution_case_depth(
    ch: char,
    single: bool,
    double: bool,
    word: &mut String,
    case_depth: &mut usize,
) {
    if single || double {
        word.clear();
        return;
    }

    // rubash#4442: `$`, `{` and `}` are word-internal punctuation:
    // a case subject such as `${A}${B}` or `$x$y` is ONE word in
    // GNU grammar, however many expansion segments it contains.
    // Feeding these chars through the completion path below
    // completes one "word" per segment, and the second completion
    // (stage already 2) zeroes the stage before `in` arrives --
    // `in` is then never recognized, the pattern region never
    // arms, and the pattern's `)` is misread as the end of the
    // command substitution, leaving the clause's `;;` outside it
    // (syntax error near unexpected token `;;').
    if matches!(ch, '$' | '{' | '}') {
        word.push('\u{1}');
        return;
    }

    if ch == '_' || ch.is_ascii_alphanumeric() {
        word.push(ch);
        return;
    }

    match word.as_str() {
        "case" => *case_depth += 1,
        "esac" => *case_depth = case_depth.saturating_sub(1),
        _ => {}
    }
    word.clear();
}
