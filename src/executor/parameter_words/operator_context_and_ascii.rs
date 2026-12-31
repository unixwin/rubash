use super::*;

impl Executor {
    /// Tilde-expand an expanded operand whose SOURCE starts with a bare `~`.
    /// GNU tests the word text before quote removal (subst.c:11497
    /// expand_word_internal, case '~'), so a quoted, escaped or
    /// expansion-produced `~` stays literal.
    pub(super) fn expand_operand_tilde(&self, word: &str, expanded: String) -> String {
        if !word.starts_with('~') {
            return expanded;
        }
        tilde_expand::expand_assignment_tilde_value(&expanded, &self.shell_state.env_vars, false)
    }

    // GNU param_expand: the word of ${var-word}/${var:=word}/${var+word}/...
    // undergoes tilde expansion only in an unquoted expansion context and only
    // when the word itself starts bare (an explicitly quoted `~` stays
    // literal). Tilde applies at the word start, not after colons.
    pub(super) fn tilde_expand_operator_word(
        &self,
        word: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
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
    pub(in crate::executor) fn decode_operator_word_for_context(
        &self,
        word: &str,
        context: SubstitutionQuoteContext,
        operator: char,
    ) -> String {
        if matches!(
            context,
            SubstitutionQuoteContext::DoubleQuoted | SubstitutionQuoteContext::HereDocument
        ) {
            let heredoc = matches!(context, SubstitutionQuoteContext::HereDocument);
            let preserve_names = operator == '-'
                && !heredoc
                && word.contains('"')
                && crate::builtins::shopt::explicit_compatibility_level(&self.shell_state.env_vars)
                    .is_none_or(|level| level > 53);
            decode_double_quotes_in_quoted_parameter_word(
                word,
                self.posix_mode_enabled(),
                heredoc,
                preserve_names,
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
    pub(super) fn expand_operator_rhs_for_context(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
        operator: char,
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
                        &self.decode_operator_word_for_context(word, context, operator),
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
}

pub(super) fn is_plain_ascii_literal_pattern(pat: &str) -> bool {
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

pub(super) fn is_plain_ascii_literal_replacement(rep: &str) -> bool {
    rep.bytes().all(|b| {
        (0x20..0x7f).contains(&b) && !matches!(b, b'\\' | b'$' | b'`' | b'\'' | b'"' | b'~' | b'&')
    })
}

pub(super) fn is_plain_ascii_alt_literal(alt: &str) -> bool {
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
    pub(super) fn plain_ascii_scalar_var_value(&self, name: &str) -> Option<&str> {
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
