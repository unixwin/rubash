use super::super::super::*;

impl Executor {
    /// pcomplete.c:1046 gen_shell_function_matches for a live completion:
    /// the same COMP_* binding and COMPREPLY capture as the compgen shape
    /// (`run_compgen_completion_function`), but over the real line and
    /// word list, with build_arg_list's arguments (pcomplete.c:1004:
    /// $1 = command name, $2 = word being completed, $3 = previous word).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_completion_function_live(
        &mut self,
        funcname: &str,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
        cmd_name: &str,
        cur_word: &str,
        prev_word: &str,
    ) -> (Vec<String>, bool) {
        if !self.has_function(funcname) {
            // GNU writes internal_error to the completion's stderr; the
            // host completion channel carries no stderr — no candidates.
            return (Vec::new(), false);
        }
        self.bind_compfunc_variables_live(line, point, words, cword);
        let args = [
            cmd_name.to_string(),
            cur_word.to_string(),
            prev_word.to_string(),
        ];
        // pcomplete.c:1108 gen_shell_function_matches, shell.h:61 EX_RETRYFAIL.
        let retry = matches!(self.call_function(funcname, args), Ok(124));
        let reply = self
            .array_at_word_values("${COMPREPLY[@]}")
            .unwrap_or_default();
        self.unbind_compfunc_variables();
        (reply, retry)
    }

    /// pcomplete.c:1140 gen_command_matches for a live completion: the -C
    /// command runs under command substitution with the live COMP_*
    /// context bound and build_arg_list's arguments appended.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_completion_command_live(
        &mut self,
        command: &str,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
        cmd_name: &str,
        cur_word: &str,
        prev_word: &str,
    ) -> Vec<String> {
        self.bind_compfunc_variables_live(line, point, words, cword);
        let result = self.run_completion_command_line(command, cmd_name, cur_word, prev_word);
        self.unbind_compfunc_variables();
        result
    }

    /// pcomplete.c:929 bind_compfunc_variables with the live completion's
    /// own line and word list: unlike the compgen shape, COMP_WORDS is the
    /// actual list being completed — GNU rebuilds it from the readline
    /// word list on every completion attempt, so a caller-set COMP_WORDS
    /// is overwritten here rather than inherited (the rubash#1088
    /// pass-through applies only outside a live completion).
    fn bind_compfunc_variables_live(
        &mut self,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
    ) {
        self.set_env("COMP_LINE", line);
        self.set_env("COMP_POINT", &point.to_string());
        self.set_env("COMP_TYPE", "0");
        self.set_env("COMP_KEY", "0");
        store_indexed_array_state(&mut self.shell_state, "COMP_WORDS", words.to_vec());
        self.shell_state.variables.remove("COMP_WORDS");
        self.set_env("COMP_CWORD", &cword.to_string());
    }

    /// pcomplete.c:863 gen_wordlist_matches: split the -W wordlist with
    /// split_at_delims (subst.c:2616) at the CURRENT $IFS (quotes group
    /// and are retained in the pieces), then expand each word with the
    /// shellexp rules: a quoted word keeps one field per array element
    /// and never glob-splits; an unquoted word goes through the
    /// shellexp expander (brace/tilde/parameter expansion and field
    /// splitting — WEXP_SHELLEXP has no WEXP_PATHEXP, subst.c:12575,
    /// so pathname expansion NEVER runs on wordlist elements; the
    /// for-list expander this used to call globbed them and, under
    /// failglob, failed the element into an `Err` that
    /// `unwrap_or_default` silently swallowed — rubash#2587). An
    /// expansion failure aborts the whole wordlist generation, like
    /// the jump out of gen_wordlist_matches in GNU, instead of
    /// dropping one element and returning a truncated success.
    pub(in crate::executor::job_builtins::completion) fn expand_compgen_wordlist(
        &mut self,
        wordlist: &str,
    ) -> Result<Vec<String>, String> {
        // subst.c:2630: with delims == NULL the splitter reads
        // ifs_value — the shell's current IFS (this command's tempenv
        // frame included), or the default " \t\n" while IFS is unset.
        // An empty IFS splits nowhere.
        let ifs = self
            .shell_state
            .env_vars
            .get("IFS")
            .cloned()
            .unwrap_or_else(|| " \t\n".to_string());
        let mut values = Vec::new();
        for (word, quoted) in super::super::wordlist_scan::split_compgen_wordlist(wordlist, &ifs) {
            if quoted {
                // expand_words_shellexp keeps W_QUOTED words whole; a word
                // that IS an array reference yields one field per element
                // ("${toks[@]}" — pcomplete.c:877-880 comment).
                if let Some(elements) = self.array_at_word_values(&word) {
                    values.extend(elements);
                } else {
                    values.push(self.expand_word(&word));
                }
            } else {
                values.extend(self.expand_shellexp_word_values_result(&word)?);
                // rubash#3969: a brace product's unclosed backquote is the
                // same expand_word_error that abandons
                // gen_wordlist_matches' expansion in GNU — the diagnostic
                // already printed and the rest of the command list is
                // DISCARDed (`compgen -W "{a..A}x"; echo after` never
                // runs `echo`), not a truncated success. Consume the
                // latch and arm the reader-level abort so it cannot leak
                // into the next command.
                if self.shell_state.parameter_bad_substitution.replace(false) {
                    self.shell_state.bad_substitution_reported.set(false);
                    self.shell_state.bad_substitution_discard_only.set(false);
                    self.raise_evalerror_abort();
                    self.command_expansion_failed.set(true);
                    self.exit_code = 1;
                    return Ok(Vec::new());
                }
            }
        }
        Ok(values)
    }

    /// rubash#1799: the PIPESTATUS cell facts for the -A variable /
    /// -A arrayvar listings, read from the cell shape the status writer
    /// maintains: a completed pipeline (or array bind) leaves a
    /// LiveArray cell, a scalar bind a Scalar cell — both visible
    /// variables in GNU's table; the valueless declare shapes are
    /// att_invisible and an Absent shape is no cell at all.
    pub(in crate::executor::job_builtins::completion) fn pipestatus_listing(
        &self,
    ) -> crate::builtins::complete::PipestatusListing {
        use crate::shell::state::PipestatusShape;
        crate::builtins::complete::PipestatusListing {
            cell_visible: matches!(
                self.shell_state.pipestatus_shape,
                PipestatusShape::LiveArray | PipestatusShape::Scalar
            ),
            live_array: self.shell_state.pipestatus_shape == PipestatusShape::LiveArray,
        }
    }

    /// pcomplete.c:929 bind_compfunc_variables with the compgen shape: an
    /// empty line and a zero index (COMP_LINE "", COMP_POINT 0,
    /// COMP_TYPE 0, COMP_KEY 0 — readline is not completing here), the
    /// COMP_WORDS array, and COMP_CWORD (cw - 1 for functions,
    /// pcomplete.c:1073-1074).
    ///
    /// The `exported` arm is the -C shape (pcomplete.c:1156
    /// gen_command_matches passes exported=1): only the four scalar
    /// variables are bound — COMP_WORDS and COMP_CWORD are bound solely
    /// in the exported==0 (function) arm, so a -C command observes them
    /// exactly as the caller left them (unset in a fresh shell,
    /// rubash#1796). unbind_compfunc_variables removes all six either
    /// way (pcomplete.c:976), matching GNU.
    pub(super) fn bind_compfunc_variables(
        &mut self,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
        exported: bool,
    ) {
        self.set_env("COMP_LINE", line);
        self.set_env("COMP_POINT", &point.to_string());
        self.set_env("COMP_TYPE", "0");
        self.set_env("COMP_KEY", "0");
        if exported {
            return;
        }
        // GNU compgen passes the caller's COMP_WORDS through to the -F
        // function: outside a live completion there is no word list to
        // bind, so a COMP_WORDS the script already set stays visible
        // (only an unset one is bound, to the empty list) (rubash#1088).
        if !self.shell_state.env_vars.contains_key("COMP_WORDS")
            && self.shell_state.variables.get("COMP_WORDS").is_none()
        {
            store_indexed_array_state(&mut self.shell_state, "COMP_WORDS", words.to_vec());
            self.shell_state.variables.remove("COMP_WORDS");
        }
        self.set_env("COMP_CWORD", &cword.to_string());
    }

    /// pcomplete.c:976-989 unbind_compfunc_variables + the COMPREPLY
    /// unbind at pcomplete.c:1133-1136: all six COMP_* variables and
    /// COMPREPLY are removed outright.
    pub(super) fn unbind_compfunc_variables(&mut self) {
        for name in [
            "COMP_WORDS",
            "COMP_CWORD",
            "COMP_LINE",
            "COMP_POINT",
            "COMP_TYPE",
            "COMP_KEY",
            "COMPREPLY",
        ] {
            self.shell_state.env_vars.remove(name);
            self.shell_state.variables.remove(name);
            // G-03: journal the completion-state cleanup removal.
            crate::executor::local_helpers::remove_session_env(name);
        }
    }
}
