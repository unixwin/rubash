use super::super::*;

enum CompletionHookOutcome {
    Candidates(Vec<String>),
    RetryExhausted,
}

impl Executor {
    /// rubash#4686: the readline quoting facts (lib/readline/complete.c:1137
    /// `_rl_find_completion_word`; published by complete.c:1270
    /// `gen_completion_matches`) of the word the enclosing completion
    /// attempt is completing, for a `compgen` its completion function
    /// runs — GNU's `RL_ISSTATE (RL_STATE_COMPLETING)` test in
    /// pcomplete.c:716. The attempt's line and point are the COMP_LINE /
    /// COMP_POINT `bind_compfunc_variables_live` bound; outside an
    /// attempt (depth 0) or without them there is no such state.
    pub(super) fn live_completion_quote_context(
        &self,
    ) -> Option<crate::builtins::complete::CompletionQuoteContext> {
        if self.shell_state.line_completion_depth == 0 {
            return None;
        }
        let line = self.shell_state.env_vars.get("COMP_LINE")?;
        let point: usize = self
            .shell_state
            .env_vars
            .get("COMP_POINT")
            .and_then(|point| point.trim().parse().ok())?;
        let token_word = crate::builtins::complete::split_for_completion(
            line,
            point,
            &crate::builtins::complete::comp_wordbreaks(&self.shell_state.env_vars),
        )
        .cur_word;
        Some(crate::builtins::complete::completion_quote_context(
            line,
            point,
            &token_word,
        ))
    }

    /// pcomplete.c:1046 gen_shell_function_matches specialized to compgen:
    /// bind the COMP_* variables the completion function expects
    /// (pcomplete.c:929 bind_compfunc_variables — compgen passes an empty
    /// line and `pcomp_ind - start == 0`, so `command_line_to_word_list`
    /// yields nw=cw=0 and COMP_CWORD is bound to cw-1 = -1), run the
    /// function with build_arg_list's argument shape (pcomplete.c:1004:
    /// $1 = command name, $2 = word being completed, $3 = previous word —
    /// empty here because the word list is empty), then return COMPREPLY
    /// and unbind COMP_* and COMPREPLY (pcomplete.c:985, 976-989
    /// unbind_compfunc_variables + unbind_variable_noref("COMPREPLY")).
    pub(super) fn run_compgen_completion_function(
        &mut self,
        funcname: &str,
        cmd: &str,
        word: &str,
        error_prefix: &str,
        stderr: &mut Vec<u8>,
    ) -> Vec<String> {
        if !self.has_function(funcname) {
            // pcomplete.c:1058-1066: internal_error, no candidates. Route
            // through the caller's stderr buffer (not eprintln!): GNU runs
            // the compgen builtin under its redirects, so the diagnostic
            // lands in `2>file` with the warning, in order (rubash#1041).
            let _ = writeln!(
                stderr,
                "{error_prefix}completion: function `{funcname}' not found",
            );
            return Vec::new();
        }
        self.bind_compfunc_variables("", 0, &[], -1, false);
        let args = [cmd.to_string(), word.to_string(), String::new()];
        let _ = self.call_function(funcname, args);
        let reply = self
            .array_at_word_values("${COMPREPLY[@]}")
            .unwrap_or_default();
        self.unbind_compfunc_variables();
        reply
    }

    /// pcomplete.c:1140 gen_command_matches: the -C command string runs
    /// with $0 = the command itself and $1/$2/$3 = command name, word being
    /// completed, previous word (all sh_single_quoted and appended), under
    /// command substitution with the COMP_* variables exported
    /// (bind_compfunc_variables' exported=1 arm); the output splits at
    /// newlines with backslash-newline continuation (pcomplete.c:1226-1234).
    pub(super) fn run_compgen_completion_command(
        &mut self,
        command: &str,
        cmd: &str,
        word: &str,
    ) -> Vec<String> {
        self.bind_compfunc_variables("", 0, &[], 0, true);
        let result = self.run_completion_command_line(command, cmd, word, "");
        self.unbind_compfunc_variables();
        result
    }

    /// The -C execution core shared by the compgen shape above and the
    /// live-completion shape below: the caller owns the COMP_* binding.
    fn run_completion_command_line(
        &mut self,
        command: &str,
        cmd: &str,
        word: &str,
        prev: &str,
    ) -> Vec<String> {
        let quoted = [cmd, word, prev]
            .iter()
            .map(|arg| {
                // lib/sh/shquote.c sh_single_quote: wrap in single quotes,
                // rendering each embedded quote as '\''.
                let mut quoted = String::with_capacity(arg.len() + 2);
                quoted.push('\'');
                for ch in arg.chars() {
                    if ch == '\'' {
                        quoted.push_str("'\\''");
                    } else {
                        quoted.push(ch);
                    }
                }
                quoted.push('\'');
                quoted
            })
            .collect::<Vec<_>>()
            .join(" ");
        let command_line = format!("{command} {quoted}");
        let output = self
            .expand_command_substitution_mut_typed_with_context(
                command_line.as_str(),
                crate::executor::substitution_metadata::SubstitutionQuoteContext::Unquoted,
            )
            .assignment_text();
        if output.is_empty() {
            return Vec::new();
        }
        let mut words = Vec::new();
        let mut current = String::new();
        let mut chars = output.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\\' && chars.peek() == Some(&'\n') {
                chars.next();
                continue;
            }
            if ch == '\n' {
                words.push(std::mem::take(&mut current));
            } else {
                current.push(ch);
            }
        }
        words.push(current);
        words
    }

    /// niubash#520: resolve the dynamic inputs for a LIVE completion
    /// (`Executor::complete_line`). The compspec governing the line
    /// (bashline.c attempt_shell_completion: the command's own, else the
    /// `-D` default; on an empty line the `-E` compspec, else `-D`) runs
    /// its -F function / -C command with the real completion context
    /// bound, and its -W wordlist is expanded, mirroring the compgen
    /// resolution in `execute_compgen` but over the actual word list.
    /// Returns None when no compspec governs or it carries no dynamic
    /// action. For the empty line GNU passes the placeholder command name
    /// `_EmptycmD_` with an empty COMP_WORDS and COMP_CWORD -1 (probed on
    /// GNU bash 5.3.20).
    pub(in crate::executor) fn completion_dynamic_for_line(
        &mut self,
        line: &str,
        cursor: usize,
    ) -> Option<crate::builtins::complete::CompgenDynamic> {
        let split = crate::builtins::complete::split_for_completion(
            line,
            cursor,
            &crate::builtins::complete::comp_wordbreaks(&self.shell_state.env_vars),
        );
        let (words, cur_idx, cur_word) =
            (split.words.clone(), split.cur_idx, split.cur_word.clone());
        let wordbreaks = crate::builtins::complete::comp_wordbreaks(&self.shell_state.env_vars);
        let (spec, rebuilt) = crate::builtins::complete::resolve_compspec_with_rebuild(
            &self.shell_state.completion_specs,
            &words,
            cur_idx,
            &self.shell_state.aliases,
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "progcomp_alias"),
            &split.segment_line,
            split.segment_point,
            &wordbreaks,
        )?;
        let spec = spec.clone();
        if spec.funcname.is_none() && spec.command.is_none() && spec.words.is_none() {
            return None;
        }
        // rubash#2610: when an alias hop governed, GNU restarts the
        // lookup on the rebuilt line, so the generators bind the
        // REBUILT word list (build_arg_list's $1/$3 come from it) and
        // the rebuilt line text/point (bind_compfunc_variables).
        let (cmd_name, prev_word, bind_words, cword, bind_line, bind_point): (
            String,
            String,
            Vec<String>,
            i64,
            String,
            usize,
        ) = if words.is_empty() {
            (
                "_EmptycmD_".to_string(),
                String::new(),
                Vec::new(),
                -1,
                split.segment_line.clone(),
                split.segment_point,
            )
        } else if let Some(rebuilt) = rebuilt {
            let new_cword = cur_idx + (rebuilt.words.len() - words.len());
            let prev = if new_cword >= 1 {
                rebuilt
                    .words
                    .get(new_cword - 1)
                    .cloned()
                    .unwrap_or_default()
            } else {
                String::new()
            };
            (
                rebuilt.words.first().cloned().unwrap_or_default(),
                prev,
                rebuilt.words,
                new_cword as i64,
                rebuilt.line,
                rebuilt.point,
            )
        } else {
            let prev = if cur_idx >= 1 {
                words.get(cur_idx - 1).cloned().unwrap_or_default()
            } else {
                String::new()
            };
            (
                words.first().cloned().unwrap_or_default(),
                prev,
                words.clone(),
                cur_idx as i64,
                split.segment_line.clone(),
                split.segment_point,
            )
        };
        let mut dynamic = crate::builtins::complete::CompgenDynamic::default();
        // pcomplete.c:1520-1531 gen_progcomp_completions: the governing
        // compspec's COPY becomes `pcomp_curcs` (with `pcomp_curcmd` =
        // the original command name) for the duration of
        // gen_compspec_completions — the window in which the -F function,
        // -C command, and -W expansion run — and the previous values are
        // restored afterwards (nesting-safe). A `compopt` executed by the
        // completion function reads and mutates this copy
        // (complete.def:866-886).
        let saved_curcs = self.shell_state.pcomp_curcs.borrow_mut().take();
        let saved_curcmd = self.shell_state.pcomp_curcmd.borrow_mut().take();
        *self.shell_state.pcomp_curcs.borrow_mut() = Some(spec.clone());
        *self.shell_state.pcomp_curcmd.borrow_mut() = Some(cmd_name.clone());
        // rubash#1799: same PIPESTATUS cell rule as the compgen arm.
        dynamic.pipestatus = self.pipestatus_listing();
        // niubash#1147: same fd feed as the compgen arm.
        dynamic.open_fds = self.open_fds();
        if let Some(funcname) = spec.funcname.as_deref() {
            dynamic.function_candidates = match self.run_completion_function_live(
                funcname,
                &bind_line,
                bind_point,
                &bind_words,
                cword,
                &cmd_name,
                &cur_word,
                &prev_word,
            ) {
                CompletionHookOutcome::Candidates(candidates) => candidates,
                CompletionHookOutcome::RetryExhausted => Vec::new(),
            };
        }
        if let Some(command) = spec.command.as_deref() {
            dynamic.command_candidates = self.run_completion_command_live(
                command,
                &bind_line,
                bind_point,
                &bind_words,
                cword,
                &cmd_name,
                &cur_word,
                &prev_word,
            );
        }
        if let Some(wordlist) = spec.words.as_deref() {
            match self.expand_compgen_wordlist(wordlist) {
                Ok(expanded) => dynamic.expanded_wordlist = Some(expanded),
                Err(_) => {
                    // rubash#2587: GNU aborts this spec's whole
                    // generation when the wordlist expansion fails
                    // (gen_wordlist_matches jumps out) — the -F/-C
                    // results gathered above are discarded with it.
                    // The host channel carries no diagnostic; the
                    // failure surfaces as no candidates from this
                    // spec. Some(vec![]) (not None): None would fall
                    // back to literal splitting and leak the unexpanded
                    // wordlist text as candidates.
                    dynamic.expanded_wordlist = Some(Vec::new());
                    dynamic.function_candidates = Vec::new();
                    dynamic.command_candidates = Vec::new();
                }
            }
        }
        // rubash#2572: read the (possibly compopt-mutated) governing
        // copy's options back into the dynamic result BEFORE the
        // restore discards it — GNU's `*foundp |= cs->options` fold.
        // The registry spec itself is never mutated by a live
        // completion (the mutation lives on the per-attempt copy).
        if let Some(current) = self.shell_state.pcomp_curcs.borrow().as_ref() {
            dynamic.options_override = Some(current.options);
        }
        // pcomplete.c:1530-1531: restore the enclosing completion context.
        *self.shell_state.pcomp_curcs.borrow_mut() = saved_curcs;
        *self.shell_state.pcomp_curcmd.borrow_mut() = saved_curcmd;
        Some(dynamic)
    }

    /// pcomplete.c:1046 gen_shell_function_matches for a live completion:
    /// the same COMP_* binding and COMPREPLY capture as the compgen shape
    /// (`run_compgen_completion_function`), but over the real line and
    /// word list, with build_arg_list's arguments (pcomplete.c:1004:
    /// $1 = command name, $2 = word being completed, $3 = previous word).
    #[allow(clippy::too_many_arguments)]
    fn run_completion_function_live(
        &mut self,
        funcname: &str,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
        cmd_name: &str,
        cur_word: &str,
        prev_word: &str,
    ) -> CompletionHookOutcome {
        if !self.has_function(funcname) {
            // GNU writes internal_error to the completion's stderr; the
            // host completion channel carries no stderr — no candidates.
            return CompletionHookOutcome::Candidates(Vec::new());
        }
        for attempt in 0..=1 {
            self.bind_compfunc_variables_live(line, point, words, cword);
            let args = [
                cmd_name.to_string(),
                cur_word.to_string(),
                prev_word.to_string(),
            ];
            let status = self.call_function(funcname, args).ok();
            let reply = self
                .array_at_word_values("${COMPREPLY[@]}")
                .unwrap_or_default();
            self.unbind_compfunc_variables();

            // pcomplete.c:1506 and 1520-1531 retry a completion function
            // once when it returns EX_RETRYFAIL (124). COMPREPLY from the
            // first attempt is discarded, and a second 124 is an explicit
            // exhausted outcome rather than an unbounded retry loop.
            if status == Some(124) {
                if attempt == 0 {
                    continue;
                }
                return CompletionHookOutcome::RetryExhausted;
            }
            return CompletionHookOutcome::Candidates(reply);
        }
        CompletionHookOutcome::RetryExhausted
    }

    /// pcomplete.c:1140 gen_command_matches for a live completion: the -C
    /// command runs under command substitution with the live COMP_*
    /// context bound and build_arg_list's arguments appended.
    #[allow(clippy::too_many_arguments)]
    fn run_completion_command_live(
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
    pub(super) fn expand_compgen_wordlist(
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
        for (word, quoted) in super::wordlist_scan::split_compgen_wordlist(wordlist, &ifs) {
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
    pub(super) fn pipestatus_listing(&self) -> crate::builtins::complete::PipestatusListing {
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
    fn bind_compfunc_variables(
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
    fn unbind_compfunc_variables(&mut self) {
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
