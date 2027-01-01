//! Regex matching, `BASH_REMATCH` updates, and RHS quote-aware decoding for
//! `[[ left =~ right ]]` conditional expressions.

use std::collections::BTreeMap;

use super::super::{
    mark_env_name, parse_helpers::decode_ansi_c_escapes, ExecuteError, Executor, ARRAY_VARS,
};
use super::args::restore_numeric_decimal_regex_escapes;
use super::regex::*;
use crate::executor::arrays::{format_indexed_array_storage, sync_typed_indexed_array};
use crate::parser::QuoteKind;

impl Executor {
    pub(super) fn conditional_regex_match(&mut self, left: &str, right: &str) -> bool {
        // Both operands are byte strings in GNU (sh_regmatch regexec's the
        // expanded text); decode both transport spellings on the subject
        // side too, symmetric with the pattern decode inside
        // compile_conditional_regex (rubash#3545).
        let left_bytes = regex_subject_bytes(left);
        let left = decode_regex_operand(left);
        let right = restore_numeric_decimal_regex_escapes(right);
        let Ok(regex) = self.compile_conditional_regex(&right) else {
            return false;
        };
        let Some(captures) = regex.captures(&left, &left_bytes) else {
            self.clear_bash_rematch();
            return false;
        };

        self.store_bash_rematch(captures);
        true
    }

    pub(super) fn store_bash_rematch(&mut self, captures: Vec<Option<String>>) {
        // GNU execute_cmd.c:4144-4150 (sh_regmatch -> store: every group in
        // 0..nmatch gets an element): a group that did not participate is
        // bound to the EMPTY string, not left unset — `${#BASH_REMATCH[@]}`
        // counts it and `${BASH_REMATCH[i]+x}` reports it set (rubash#1059,
        // optional groups and the untaken side of an alternation alike).
        //
        // rubash#1365: if BASH_REMATCH is readonly, GNU refuses the store
        // (variables.c: bind_variable), emits "BASH_REMATCH: readonly
        // variable" on stderr, and keeps the stale value. The match itself
        // still succeeds.
        if self
            .shell_state
            .env_vars
            .is_marked(crate::executor::READONLY_VARS, "BASH_REMATCH")
        {
            eprintln!("{}BASH_REMATCH: readonly variable", self.error_prefix());
            return;
        }
        let entries: BTreeMap<usize, String> = captures
            .into_iter()
            .enumerate()
            .map(|(index, capture)| (index, capture.unwrap_or_default()))
            .collect();
        sync_typed_indexed_array(&mut self.shell_state.variables, "BASH_REMATCH", &entries);
        self.shell_state.env_vars.insert(
            "BASH_REMATCH".to_string(),
            format_indexed_array_storage(entries),
        );
        mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, "BASH_REMATCH");
    }

    pub(super) fn clear_bash_rematch(&mut self) {
        sync_typed_indexed_array(
            &mut self.shell_state.variables,
            "BASH_REMATCH",
            &BTreeMap::new(),
        );
        self.shell_state.env_vars.insert(
            "BASH_REMATCH".to_string(),
            format_indexed_array_storage(BTreeMap::new()),
        );
        mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, "BASH_REMATCH");
    }

    /// GNU cond.c cond_expand_word -> subst.c expand_word: the `=~`
    /// operands are expanded like any other `[[ ]]` word, so an unbound
    /// parameter under `set -u` raises err_unboundvar (subst.c:11027)
    /// BEFORE the match is attempted. The regex paths expand through
    /// expand_conditional_word, whose plain-reference arm carries no
    /// nounset verdict, so `[[ x =~ $u ]]` silently matched (rubash#1177).
    /// Scan both raw operands with the shared nounset scan, subject
    /// first (GNU expands left-to-right); on a hit, run the comsubs that
    /// precede it in the word (GNU forks each as the walk reaches it),
    /// print the diagnostic, and latch the fatal for the dispatch sites
    /// to convert via take_conditional_nounset_fatal.
    fn regex_operands_nounset_fatal(&mut self, left: &str, right: &str) -> bool {
        if !self.shell_state.env_vars.shell_option_enabled("nounset") {
            return false;
        }
        // niubash#993 §1: the operand walks below record `:=`/`=` binds
        // as they pass them — start from a fresh table so a previous
        // command's scan records never adjudicate this `[[ =~ ]]`.
        crate::executor::expand_braced_indices::scan_ctx_begin();
        let mut prefix_comsubs: Vec<String> = Vec::new();
        for word in [left, right] {
            // rubash#1915: same recorded-span masking as the operand
            // expansion scan — a procsub body's `$` is the child's,
            // never a parent reference for the `=~` nounset verdict.
            let masked = self.mask_conditional_procsub_spans(word);
            let (unbound, bodies) = self.nounset_unbound_parameter_with_comsubs(&masked);
            prefix_comsubs.extend(bodies);
            if let Some(name) = unbound {
                for body in &prefix_comsubs {
                    self.expand_command_substitution(body);
                }
                let line = format!("{}{}: unbound variable\n", self.diagnostic_prefix(), name);
                let _ = self.write_default_stderr(line.as_bytes());
                self.shell_state.conditional_nounset_error.set(true);
                return true;
            }
        }
        false
    }

    /// Convert a latched `[[ =~ ]]` nounset fatal (rubash#1177) into the
    /// exit the simple-command pre-scan produces for the same hit
    /// (command_prepare.rs parameter_expansion_error FATAL arm):
    /// interactive shells DISCARD the command with status 1; elsewhere
    /// the FORCE_EOF status is context-owned (expansion_fatal_status).
    pub(in crate::executor) fn take_conditional_nounset_fatal(
        &mut self,
    ) -> Option<Result<(), ExecuteError>> {
        if !self.shell_state.conditional_nounset_error.replace(false) {
            return None;
        }
        if self.expansion_error_is_interactive_discard() {
            self.note_unit_expansion_error_discard();
            self.exit_code = 1;
            self.command_expansion_failed.set(true);
            return Some(Err(ExecuteError::ExpansionFailure(1)));
        }
        let code = self.expansion_fatal_status();
        self.exit_code = code;
        Some(Err(ExecuteError::ExitCode(code)))
    }

    pub(super) fn conditional_regex_match_status(&mut self, left: &str, right: &str) -> i32 {
        if self.regex_operands_nounset_fatal(left, right) {
            return 1;
        }
        let left_exp = self.expand_conditional_word(left);
        let right_exp = self.expand_conditional_word(right);
        let right_f = restore_numeric_decimal_regex_escapes(&right_exp);
        let left_bytes = regex_subject_bytes(&left_exp);
        let left = decode_regex_operand(&left_exp);
        let right = right_f;
        // GNU xtrace prints arg2 as cond_expand_word returned it —
        // expanded but not yet glob-quoted (execute_cmd.c:4074).
        self.xtrace_conditional_term("=~", &left, Some(&right));
        let Ok(regex) = self.compile_conditional_regex(&right) else {
            self.report_invalid_regex(&right);
            return 2;
        };
        let Some(captures) = regex.captures(&left, &left_bytes) else {
            self.clear_bash_rematch();
            return 1;
        };

        self.store_bash_rematch(captures);
        0
    }

    pub(super) fn conditional_quoted_regex_match_status(
        &mut self,
        left: &str,
        right: &str,
        metadata: &crate::parser::WordMetadata,
    ) -> i32 {
        // GNU execute_cmd.c:4048-4057 (execute_cond_node): `rmatch &&
        // shell_compatibility_level > 31` selects mode 2 (cond_expand_word
        // QGLOB_REGEXP: quoted characters literalize regex metacharacters).
        // The level is the derived compat level (shopt compatNN flags win,
        // else BASH_COMPAT): under `shopt -s compat31` OR `BASH_COMPAT=31`
        // the mode stays 0 — plain dequote_list — and sh_regmatch still
        // compiles the result as a REGEX (rubash#346).
        // The unquoted-RHS path (conditional_regex_match_status) already has
        // exactly those mode-0 semantics.
        if crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) <= 31 {
            return self.conditional_regex_match_status(left, right);
        }
        if self.regex_operands_nounset_fatal(left, right) {
            return 1;
        }
        let left_exp = self.expand_conditional_word(left);
        let left_bytes = regex_subject_bytes(&left_exp);
        let left = decode_regex_operand(&left_exp);
        let right = self.quote_aware_regex_rhs(right, metadata);
        let right = restore_numeric_decimal_regex_escapes(&right);
        self.xtrace_conditional_term("=~", &left, Some(&right));
        let Ok(regex) = self.compile_conditional_regex(&right) else {
            self.report_invalid_regex(&right);
            return 2;
        };
        let Some(captures) = regex.captures(&left, &left_bytes) else {
            self.clear_bash_rematch();
            return 1;
        };

        self.store_bash_rematch(captures);
        0
    }

    /// GNU execute_cmd.c:4137-4148 / lib/sh/shmatch.c:58 sh_regmatch: a
    /// failed regcomp is status 2 plus `invalid regular expression
    /// `<pat>': <regerror>` on stderr (pat is the post-
    /// quote_string_for_globbing pattern). glibc regerror texts differ
    /// from the regex crate's, so map the recognizable POSIX ERE shape
    /// failures onto the glibc wording.
    fn report_invalid_regex(&mut self, pattern: &str) {
        let reason = regexp_error_reason(pattern);
        self.report_conditional_error(&format!("invalid regular expression `{pattern}': {reason}"));
    }

    pub(super) fn compile_conditional_regex(&self, pattern: &str) -> ConditionalRegexCompileResult {
        // perf (rubash#1119/#4211): compilation is a pure function of
        // the expanded pattern text, the nocasematch flag and the
        // locale granularity (rubash#1061 byte mode) — the decode,
        // POSIX bracket translation, class-name validation and the
        // regex build are all deterministic in those inputs — but a
        // full regex-crate build costs tens of microseconds where
        // glibc regcomp costs a few, so a `[[ =~ ]]` in a loop paid it
        // every iteration (233ms vs GNU 42ms for 2000 matches). GNU
        // execute_cmd.c:4096 unconditionally reaches lib/sh/shmatch.c
        // sh_regmatch, whose regcomp inputs are only the expanded
        // pattern and REG_ICASE. Key audit: compat31 has already
        // selected the caller-side RHS quoting mode
        // (execute_cmd.c:4054-4068), so any semantic difference is
        // part of `pattern` itself; posix mode is not an sh_regmatch
        // input; and the locale reaches this pipeline only through the
        // byte-mode verdict. The (pattern, byte_mode, nocasematch) key
        // is therefore complete. Hits clone only the Rc handle — never
        // the compiled regex program.
        let case_insensitive =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "nocasematch");
        let byte_mode = conditional_regex_byte_mode();
        if let Some(cached) = conditional_regex_cache_lookup(pattern, byte_mode, case_insensitive) {
            return cached;
        }
        let compiled = self
            .compile_conditional_regex_uncached(pattern, case_insensitive, byte_mode)
            .map(std::rc::Rc::new);
        conditional_regex_cache_store(
            ConditionalRegexCacheKey::new(pattern, byte_mode, case_insensitive),
            compiled.clone(),
        );
        compiled
    }

    pub(super) fn compile_conditional_regex_uncached(
        &self,
        pattern: &str,
        case_insensitive: bool,
        byte_mode: bool,
    ) -> Result<CompiledConditionalRegex, ConditionalRegexCompileError> {
        // The comsub payload spelling is transport text, not regex syntax:
        // decode it to the carried byte so `[[ $v =~ a$(printf '\001')c ]]`
        // compiles the pattern GNU's cond_expand_word produced — the raw
        // byte 0x01 (execute_cmd.c:4137 sh_regmatch regcomps the expanded
        // operand). rubash#729 widened the protected byte set, so this
        // decode boundary is what keeps the sentinel out of regcomp.
        // rubash#3545: the same boundary must also fold the U+E000
        // raw-byte pairs, or a carrier byte the quoted path already
        // decoded to a raw byte never matches a pair-encoded subject —
        // decode_regex_operand covers both spellings, symmetric with
        // the subject decode at the three match entry points.
        // rubash#4133: in byte mode, pairs carrying a byte >= 0x80 are
        // rendered to `\xHH` escapes BEFORE the fold — after the fold
        // they are byte-chars, indistinguishable from genuine chars,
        // and expand_non_ascii_to_byte_escapes would UTF-8-encode them
        // into two-byte sequences glibc never compiles (it reads the
        // single raw byte).
        let pattern = if byte_mode {
            decode_regex_operand(&render_regex_pattern_raw_byte_escapes(pattern))
        } else {
            decode_regex_operand(pattern)
        };
        // In a UTF-8 locale the bracket classes expand to Unicode
        // tables (glibc regcomp resolves them through wctype); in byte
        // mode they pass through to the regex crate's ASCII classes,
        // which are exactly the single-byte tables (rubash#1621).
        let pattern = move_empty_ere_branches_last(&pattern);
        let pattern = translate_posix_bracket_classes(&pattern, !byte_mode);
        // GNU regcomp rejects an unknown `[:name:]` with REG_ECTYPE
        // ("Invalid character class name"); the regex crate parses the
        // span as a nested class instead, so validate names before
        // handing the pattern over (cond-regexp2.sub `[[:invalid:]`).
        if !posix_bracket_class_names_valid(&pattern)
            || posix_ere_has_extended_group(&pattern)
            || posix_ere_has_dangling_quantifier(&pattern)
            || posix_ere_has_empty_min_interval(&pattern)
        {
            return Err(ConditionalRegexCompileError);
        }
        // POSIX ERE quantifier spellings the regex crate reads
        // differently (nested `?`, empty-minimum intervals): rewrite
        // to the nested form before compiling (rubash#1058).
        let pattern = translate_posix_ere_quantifiers(&pattern);
        // Byte mode (rubash#3791): expand non-ASCII chars to their
        // `\xHH` byte escapes — see expand_non_ascii_to_byte_escapes.
        let pattern = if byte_mode {
            Self::expand_non_ascii_to_byte_escapes(&pattern)
        } else {
            pattern
        };
        // GNU regcomp is called WITHOUT REG_NEWLINE (lib/sh/shmatch.c
        // sh_regmatch), so `.` matches a newline (rubash#1058).
        // Granularity follows the locale model (rubash#1061): glibc
        // regexec matches one multibyte CHARACTER in a UTF-8 locale and
        // one BYTE otherwise; rubash's locale model (locale.rs is_utf8)
        // names the active case — an unset locale resolves to C there
        // (rubash#1622), so only an actually active UTF-8 locale keeps
        // the char engine.
        if byte_mode {
            ::regex::bytes::RegexBuilder::new(&pattern)
                .case_insensitive(case_insensitive)
                .dot_matches_new_line(true)
                .unicode(false)
                .build()
                .map(CompiledConditionalRegex::Bytes)
                .map_err(|_| ConditionalRegexCompileError)
        } else {
            ::regex::RegexBuilder::new(&pattern)
                .case_insensitive(case_insensitive)
                .dot_matches_new_line(true)
                .build()
                .map(CompiledConditionalRegex::Text)
                .map_err(|_| ConditionalRegexCompileError)
        }
    }

    /// Byte-mode only (rubash#3791): glibc regcomp in the C locale
    /// reads the pattern as bytes — a non-ASCII char inside a bracket
    /// expression is the set of its UTF-8 bytes (`[é]` is {0xC3,
    /// 0xA9}, `[é-ÿ]` is the byte range 0xA9-0xC3 plus 0xC3/0xBF;
    /// lib/sh/shmatch.c:79-86 sh_regmatch regcomps with REG_EXTENDED
    /// and no multibyte decoding). The regex crate in bytes mode
    /// (unicode(false)) rejects every non-ASCII char inside a class
    /// with "Unicode not allowed here", so expand each one to its
    /// `\xHH` byte escapes before compiling: ranges then resolve on
    /// bytes exactly as glibc resolves them, and a literal non-ASCII
    /// char outside brackets keeps the byte-sequence meaning it
    /// already had. A backslash before a non-ASCII char is dropped —
    /// glibc reads `\` + byte as the literal byte, while the crate
    /// rejects `\é` as an unrecognized escape. Runs after the bracket
    /// translation (which doubles bare backslashes inside brackets,
    /// so a `\` + non-ASCII pair can only be an outside-bracket
    /// escape here) and after the quantifier rewrite (which copies
    /// bracket spans verbatim). Every non-ASCII char reaching this
    /// function is a genuine char (or a sub-0x80 carrier folded to
    /// its ASCII/control char): raw-byte marker pairs carrying a
    /// byte >= 0x80 were already rendered to single-byte escapes by
    /// render_regex_pattern_raw_byte_escapes (rubash#4133) —
    /// expanding those as UTF-8 was the old both-sides-wrong
    /// spelling, consistent only because the subject was re-encoded
    /// the same way.
    fn expand_non_ascii_to_byte_escapes(pattern: &str) -> String {
        let chars: Vec<char> = pattern.chars().collect();
        let mut out = String::with_capacity(pattern.len());
        let mut index = 0usize;
        while index < chars.len() {
            let c = chars[index];
            if c == '\\' && index + 1 < chars.len() {
                let next = chars[index + 1];
                if next == '\\' {
                    out.push('\\');
                    out.push('\\');
                    index += 2;
                    continue;
                }
                if !next.is_ascii() {
                    Self::push_char_as_byte_escapes(&mut out, next);
                    index += 2;
                    continue;
                }
                out.push('\\');
                index += 1;
                continue;
            }
            if c.is_ascii() {
                out.push(c);
            } else {
                Self::push_char_as_byte_escapes(&mut out, c);
            }
            index += 1;
        }
        out
    }

    fn push_char_as_byte_escapes(out: &mut String, c: char) {
        let mut buf = [0u8; 4];
        for byte in c.encode_utf8(&mut buf).as_bytes() {
            out.push_str(&format!("\\x{byte:02X}"));
        }
    }

    /// GNU execute_cmd.c:4077 cond_expand_word(w, 2) -> subst.c:11229
    /// expand_word_internal keeps the quoting marks, then
    /// pathexp.c:212 quote_string_for_globbing(QGLOB_REGEXP|QGLOB_CTLESC)
    /// renders them as ERE quoting: a quoted ere_char gets a backslash,
    /// any other quoted char drops its mark, an unquoted `[` opens a
    /// bracket expression scanned with its own member rules, and a bare
    /// backslash in expanded text passes through untouched.
    fn quote_aware_regex_rhs(
        &mut self,
        right: &str,
        metadata: &crate::parser::WordMetadata,
    ) -> String {
        let marked = self.regex_rhs_marked_chars(right, metadata);
        quote_marked_chars_for_regexp(&marked)
    }

    /// Phase 1 of cond_expand_word(w, 2): expand the RHS word while
    /// retaining, per character, whether it was quoted (GNU's CTLESC).
    /// The parser's raw token (`metadata.raw`) supplies the quoting
    /// boundaries that the cooked arg already lost.
    fn regex_rhs_marked_chars(
        &mut self,
        right: &str,
        metadata: &crate::parser::WordMetadata,
    ) -> Vec<(char, bool)> {
        if metadata.raw.is_empty() {
            return self
                .expand_word_mut(right)
                .chars()
                .map(|c| (c, false))
                .collect();
        }

        let chars: Vec<char> = metadata.raw.chars().collect();
        let mut marked = Vec::new();
        let mut index = 0usize;
        while index < chars.len() {
            if chars[index] == '\\' {
                if let Some(&c) = chars.get(index + 1) {
                    marked.push((c, true));
                    index += 2;
                } else {
                    index += 1;
                }
                continue;
            }

            if let Some((kind, opener_len, end)) = raw_quote_at(&chars, index) {
                let body = chars[index + opener_len..end].iter().collect::<String>();
                let quoted = match kind {
                    QuoteKind::Single | QuoteKind::Backslash => body,
                    QuoteKind::AnsiC => decode_ansi_c_escapes(&body),
                    // Same DQ-context rule as quote_aware_glob_rhs
                    // (rubash#2981): cook the body to the lexer's carrier
                    // spelling before expanding, so `\$`/`\\`/`` \` ``
                    // resolve as double-quote escapes and `'` travels as
                    // DATA_SQUOTE data instead of being re-read from the
                    // raw fragment.
                    QuoteKind::Double | QuoteKind::Locale => {
                        let cooked = crate::lexer::quotes::cook_double_quoted_segment(&body);
                        self.expand_conditional_double_quoted_segment(&cooked)
                    }
                };
                let quoted =
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(&quoted);
                // The bytes are the UTF-8 encoding of the expanded text (the
                // carrier markers decoded); widening each byte to a char
                // Latin-1-encodes multi-byte payload, and the reassembled
                // regex RHS arrived mojibaked (中文 -> ä¸­). Decode back to
                // characters so the marked stream carries the same chars the
                // no-raw-token path above does. Byte products that are not
                // valid UTF-8 degrade to U+FFFD instead of distinct Latin-1
                // chars — they could never match a char-mode subject either
                // way.
                let quoted = String::from_utf8_lossy(&quoted);
                marked.extend(quoted.chars().map(|c| (c, true)));
                index = end + 1;
                continue;
            }

            let start = index;
            while index < chars.len() {
                // Nested `$(...)`/`${...}`/`` `...` `` bodies keep their own
                // quote state (GNU xparse_dolparen): `\` and quotes inside
                // them do not terminate the outer unquoted run.
                if let Some(next) =
                    crate::parser::pathname_pattern::skip_nested_expansion(&chars, index)
                {
                    index = next;
                    continue;
                }
                if chars[index] == '\\' || raw_quote_at(&chars, index).is_some() {
                    break;
                }
                index += 1;
            }
            let segment = chars[start..index].iter().collect::<String>();
            let expanded = self.expand_conditional_word(&segment);
            let expanded =
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(&expanded);
            let expanded = String::from_utf8_lossy(&expanded);
            marked.extend(expanded.chars().map(|c| (c, false)));
        }

        marked
    }
}
