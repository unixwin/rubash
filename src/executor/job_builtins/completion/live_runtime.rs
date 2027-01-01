#[path = "live_helpers.rs"]
mod live_helpers;

use super::super::*;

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
        // pcomplete.c:1156 gen_command_matches skips an escaped newline
        // while scanning for a separator, then copies the original slice
        // (including both bytes). Consecutive separators count as one.
        let mut words = Vec::new();
        let mut start = 0;
        let bytes = output.as_bytes();
        while start < bytes.len() {
            let mut end = start;
            while end < bytes.len() && bytes[end] != b'\n' {
                if bytes[end] == b'\\' && bytes.get(end + 1) == Some(&b'\n') {
                    end += 1;
                }
                end += 1;
            }
            words.push(output[start..end].to_string());
            start = end;
            while bytes.get(start) == Some(&b'\n') {
                start += 1;
            }
        }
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
        // pcomplete.c:1492 gen_progcomp_completions and :1553
        // programmable_completions retry a loader on status 124, but
        // never call the very same spec twice in succession.
        let mut last = None;
        for _ in 0..=32 {
            match self.completion_dynamic_attempt(line, cursor, last.as_ref()) {
                Ok(result) => return result,
                Err(identity) => last = Some(identity),
            }
        }
        None
    }

    fn completion_dynamic_attempt(
        &mut self,
        line: &str,
        cursor: usize,
        last: Option<&std::sync::Arc<()>>,
    ) -> Result<Option<crate::builtins::complete::CompgenDynamic>, std::sync::Arc<()>> {
        let split = crate::builtins::complete::split_for_completion(
            line,
            cursor,
            &crate::builtins::complete::comp_wordbreaks(&self.shell_state.env_vars),
        );
        let (words, cur_idx, cur_word) =
            (split.words.clone(), split.cur_idx, split.cur_word.clone());
        let wordbreaks = crate::builtins::complete::comp_wordbreaks(&self.shell_state.env_vars);
        let Some((spec, rebuilt)) = crate::builtins::complete::resolve_compspec_with_rebuild(
            &self.shell_state.completion_specs,
            &words,
            cur_idx,
            &self.shell_state.aliases,
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "progcomp_alias"),
            &split.segment_line,
            split.segment_point,
            &wordbreaks,
        ) else {
            return Ok(None);
        };
        if last.is_some_and(|prev| std::sync::Arc::ptr_eq(prev, &spec.identity)) {
            return Ok(None);
        }
        let spec = spec.clone();
        if spec.funcname.is_none() && spec.command.is_none() && spec.words.is_none() {
            return Ok(None);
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
            let Some(candidates) = self.run_completion_function_live(
                funcname,
                &bind_line,
                bind_point,
                &bind_words,
                cword,
                &cmd_name,
                &cur_word,
                &prev_word,
            ) else {
                *self.shell_state.pcomp_curcs.borrow_mut() = saved_curcs;
                *self.shell_state.pcomp_curcmd.borrow_mut() = saved_curcmd;
                return Err(spec.identity);
            };
            dynamic.function_candidates = candidates;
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
        Ok(Some(dynamic))
    }
}
