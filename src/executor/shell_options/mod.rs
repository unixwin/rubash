mod capture_io;
mod fd_facts;
mod input_open;
mod output_io;

use capture_io::*;
pub(in crate::executor) use capture_io::{
    active_capture_stream, background_capture_write_end, begin_capture_timing,
    begin_stdout_capture, capture_stdout, capture_stdout_streamed, capture_timing_note_field,
    capture_timing_set_prefix, drain_background_capture_available, end_capture_timing,
    feed_child_stdin, is_broken_pipe_error, output_fifo_validation_via_anchor,
    probe_input_redirect_gate, probe_output_redirect, probe_output_redirect_append_file,
    probe_output_redirect_file, redirect_fifo_access_error, redirect_path_is_fifo,
    register_background_capture_writer, restore_stdout_capture, retire_background_capture_writer,
    set_capture_stream, set_stdout_capture_budget, stdout_capture_active,
    stdout_capture_budget_armed, stdout_capture_generation, stdout_capture_write,
    stdout_capture_write_mapped, take_stdout_capture, write_pipeline_stream,
    write_stdout_capture_at_generation, DEAD_PIPE_CAPACITY,
};
pub(crate) use capture_io::{
    flush_process_stdout, write_global_stdout, write_real_stdout_uncaptured, write_stderr_bytes,
    write_stdout_bytes, GlobalStdout,
};
pub(in crate::executor) use fd_facts::{
    fd0_mirror_binding_keeps_pipe_fact, fd0_stdin_redirect_winner,
    fd0_stdin_redirect_winner_redirect,
};
pub(in crate::executor) use input_open::enxio_error;
use input_open::open_redirect_input_file;

use super::types::FUNCTION_STDIN;
use super::*;
use crate::executor::glob::{pathname_expand_word, PathnameExpansion};

impl Executor {
    pub(in crate::executor) fn apply_simple_set_flags(&mut self, args: &[String]) -> bool {
        if args.is_empty() {
            return false;
        }

        // GNU set.def:671-691 validates every flag word (internal_getopt
        // pre-scan) before applying any flag: `set -e -Z` reports the error
        // with errexit untouched. Bail BEFORE applying anything when any
        // word is not a pure supported-short-flag word, so the slow path
        // (set_with_io, which reproduces the pre-scan) reports the failure
        // with nothing applied (rubash#358).
        for arg in args {
            let Some(_prefix) = arg.chars().next().filter(|ch| matches!(ch, '-' | '+')) else {
                return false;
            };
            let flags = &arg[1..];
            if flags.is_empty()
                || flags
                    .chars()
                    .any(|flag| !self.is_supported_short_set_flag(flag))
            {
                return false;
            }
        }

        // GNU set_builtin (builtins/set.def:716-788): change_flag per
        // letter, then ONE set_shellopts after the word list.
        let mut rebind = false;
        for arg in args {
            let enabled = arg.starts_with('-');
            for flag in arg[1..].chars() {
                rebind |= crate::builtins::set::apply_short_set_flag_deferred(
                    &mut self.shell_state.env_vars,
                    flag,
                    enabled,
                );
            }
        }
        if rebind {
            crate::builtins::set::rebind_shellopts(&mut self.shell_state.env_vars);
        }

        true
    }

    pub(in crate::executor) fn apply_set_positional_operands(&mut self, args: &[String]) -> bool {
        if args.is_empty() {
            return false;
        }

        let mut flag_updates = Vec::new();
        let mut index = 0;
        while index < args.len() {
            let arg = &args[index];
            if arg == "--" {
                self.apply_set_flag_updates(&flag_updates);
                self.shell_state.dollar_vars_changed_by_set = true;
                self.set_positional_params(args[index + 1..].to_vec());
                return true;
            }

            if arg == "-" {
                self.apply_set_flag_updates(&flag_updates);
                crate::builtins::set::set_shell_option(
                    &mut self.shell_state.env_vars,
                    "xtrace",
                    false,
                );
                if index + 1 < args.len() {
                    self.shell_state.dollar_vars_changed_by_set = true;
                    self.set_positional_params(args[index + 1..].to_vec());
                }
                return true;
            }

            let Some(prefix) = arg.chars().next().filter(|ch| matches!(ch, '-' | '+')) else {
                self.apply_set_flag_updates(&flag_updates);
                self.shell_state.dollar_vars_changed_by_set = true;
                self.set_positional_params(args[index..].to_vec());
                return true;
            };

            let flags = &arg[1..];
            if flags.is_empty() {
                self.apply_set_flag_updates(&flag_updates);
                self.shell_state.dollar_vars_changed_by_set = true;
                self.set_positional_params(args[index + 1..].to_vec());
                return true;
            }

            if flags == "o" {
                let Some(option_name) = args.get(index + 1) else {
                    return false;
                };
                if !crate::builtins::set::is_shell_option(option_name) {
                    return false;
                }
                // GNU flags.c change_flag (flags.c:227-235) refuses
                // "set +o restricted" in a restricted shell with FLAG_ERROR,
                // and set.def:493-497 turns that into sh_invalidoptname
                // ("invalid option name", EX_USAGE) without changing the
                // restriction. Bail to the full set parser so the refusal is
                // reported instead of being silently applied here.
                if option_name == "restricted"
                    && prefix == '+'
                    && crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "restricted",
                    )
                {
                    return false;
                }
                let enabled = prefix == '-';
                crate::builtins::set::set_shell_option(
                    &mut self.shell_state.env_vars,
                    option_name,
                    enabled,
                );
                if option_name == "history" && enabled {
                    // builtins/set.def:210 routes the `history` option through
                    // bash_set_history; the FLAG_ON arm re-arms recording and
                    // loads $HISTFILE when nothing has been recorded this
                    // session (niubash#660 resume semantics).
                    self.reload_history_file_on_rearm();
                }
                if enabled && (option_name == "vi" || option_name == "emacs") {
                    // builtins/set.def:200,235: the vi/emacs entries'
                    // setter IS set_edit_mode (set.def:424-447) — a
                    // FLAG_ON runs rl_variable_bind("editing-mode",
                    // name), and sv_editmode (lib/readline/bind.c:
                    // 2092-2110) moves the one current-keymap cell
                    // (_rl_keymap) the bind builtin reads
                    // (bind.def:205-216). Every -o write funnels
                    // through set_minus_o_option (set.def:476-491) into
                    // that setter, so the bind belongs at this
                    // application site too: when this path completes
                    // the command, execute_set never runs; when it
                    // bails after applying, the slow path replays the
                    // writes set_with_io reports (rubash#2448) and the
                    // registry write is idempotent, so both doors land
                    // the same bind (rubash#2386).
                    self.bind_registry()
                        .borrow_mut()
                        .set_readline_variable("editing-mode", option_name);
                }
                if option_name == "ignoreeof" {
                    // set.def:388-399 set_ignoreeof binds/unbinds IGNOREEOF —
                    // mirror the env write into the typed owner expansion
                    // reads first.
                    if enabled {
                        let _ = self
                            .shell_state
                            .variables
                            .set_scalar("IGNOREEOF", "10".to_string());
                    } else {
                        self.shell_state.variables.remove("IGNOREEOF");
                    }
                }
                // The posix derived-option walk (set_posix_mode ->
                // posix_initialize) lives in set::set_shell_option, the
                // single funnel every posix setter uses.
                index += 2;
                continue;
            }

            if flags
                .chars()
                .any(|flag| !self.is_supported_short_set_flag(flag))
            {
                return false;
            }

            flag_updates.push((prefix, flags.to_string()));
            index += 1;
        }

        false
    }

    pub(in crate::executor) fn apply_set_flag_updates(&mut self, flag_updates: &[(char, String)]) {
        let mut rebind = false;
        for (prefix, flags) in flag_updates {
            let enabled = *prefix == '-';
            for flag in flags.chars() {
                rebind |= crate::builtins::set::apply_short_set_flag_deferred(
                    &mut self.shell_state.env_vars,
                    flag,
                    enabled,
                );
            }
        }
        if rebind {
            crate::builtins::set::rebind_shellopts(&mut self.shell_state.env_vars);
        }
    }

    pub(in crate::executor) fn is_supported_short_set_flag(&self, flag: char) -> bool {
        matches!(flag, 'e' | 'x' | 'u' | 'C' | 'f' | 'n') || short_set_flag_option(flag).is_some()
    }

    pub(in crate::executor) fn expand_case_word(&mut self, word: &str) -> String {
        // rubash#3045: a `${var=word}` assignment is a side effect of the
        // expansion wherever it occurs (GNU subst.c:9777
        // parameter_brace_expand -> subst.c:10346 `case '='` ->
        // subst.c:7966 parameter_brace_expand_rhs -> bind_variable; the
        // case subject reaches that path via execute_cmd.c:3686
        // expand_word_leave_quoted). The bind lives in the `&mut` apply
        // pass below, not in the `&self` value render that follows — run
        // it here, mirroring expand_command_word (command_prepare.rs),
        // under the same one-word cross-pass scope so the applied-value
        // memo and the rubash#1169 freeze key exactly as they do for a
        // plain argument. Without this the subject renders correctly
        // while the assignment is silently lost.
        let _xpass = crate::executor::expand_braced_indices::SubXpassFrame::new();
        let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new(
            crate::executor::expand_braced_indices::next_word_ctx(),
        );
        self.apply_parameter_assignment_expansions_in_word(word);
        // rubash#4007: no post-expansion `<(`/`>(` rescan here. GNU
        // expand_word_internal (subst.c:11365-11391) recognizes process
        // substitution only while scanning the parser WORD, never inside
        // an expansion result — text a variable's value contributes is
        // data. The case word's own source-level substitutions are
        // already materialized by execute_case_command from the parser's
        // quote-aware scan (word_metadata.process_substitutions) before
        // this runs; re-scanning the cooked output executed
        // `v='x >(touch PWNED) y'; case "$v" in ...` and materialized
        // source-quoted `"<(...)"` spans.
        if let Some(value) = tilde_expand::expand_word_prefix(word, &self.shell_state.env_vars) {
            value
        } else {
            self.expand_word(word)
        }
    }

    /// Fingerprint of a FUNCTION_STDIN buffer so a deferred command-
    /// substitution cursor write-back can verify it still applies to the
    /// buffer it was recorded against.
    pub(in crate::executor) fn function_stdin_fingerprint(text: &str) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut hasher);
        hasher.finish()
    }

    /// Apply a deferred command-substitution stdin consumption: the comsub
    /// child ran on `&self` and could not write env back, so the next
    /// `&mut` consumer folds the child's cursor into FUNCTION_STDIN_OFFSET
    /// (GNU subst.c:7143 — the forked body shares fd 0).
    pub(in crate::executor) fn apply_comsub_stdin_writeback(&mut self) {
        let Some((offset, fingerprint)) = self.comsub_stdin_writeback.take() else {
            return;
        };
        let same_buffer = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN)
            .map(|text| Self::function_stdin_fingerprint(text) == fingerprint)
            .unwrap_or(false);
        if same_buffer {
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), offset.to_string());
        }
    }

    /// GNU builtins/read.def: `read` and an external command in the same
    /// `{ ...; }` group share one fd 0 cursor — after `read -d '|'` stops at
    /// the delimiter, `cat` sees only the remainder. FUNCTION_STDIN keeps a
    /// FUNCTION_STDIN_OFFSET cursor for shell reads; feeding a child process
    /// must hand over only the unread tail.
    ///
    /// rubash#2111: PRESENCE of the mirror is the binding, not non-emptiness.
    /// Every staging site inserts the pair only to bind a stage's / call's
    /// fd 0 (and the live-handle faces — streaming tail, live stage 0 —
    /// REMOVE it, rubash#761/#1873), so a present-but-empty mirror is a
    /// bound input at EOF, never an unbound fd 0. GNU execute_cmd.c
    /// execute_pipeline + do_piping (execute_cmd.c:6373) replaces every
    /// element's fd 0 with the inter-stage pipe; an element whose producer
    /// wrote nothing reads EOF from that pipe, not the shell's own stdin.
    /// Judging by emptiness let empty-payload stages fall through to the
    /// inherited process handle (the INHERIT_PROCESS_STDIN arms, the
    /// comsub / function-call / exec-image stdin ladders): `true | command
    /// cat` with the shell's stdin on a file printed the file, and on a
    /// terminal it blocked. This is the FUNCTION_STDIN twin of rubash#2103,
    /// which applied the same presence ruling to fd-table slot 0; the one
    /// consumer that had already patched around the emptiness judge
    /// (read_inherited_process_stdin_to_string, rubash#436) states this
    /// invariant verbatim.
    /// rubash#4924: current `FUNCTION_STDIN` transport offset including any
    /// pending `comsub_stdin_writeback` from an earlier `$(...)` within the
    /// same word expansion (e.g. `echo $(cat) $(cat)`).
    pub(in crate::executor) fn effective_function_stdin_offset(&self) -> Option<usize> {
        let input = self.shell_state.env_vars.get(FUNCTION_STDIN)?;
        let mut offset = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0)
            .min(input.len());
        if let Some((wb_offset, wb_fp)) = self.comsub_stdin_writeback.get() {
            if wb_fp == Self::function_stdin_fingerprint(input) {
                offset = offset.max(wb_offset.min(input.len()));
            }
        }
        Some(offset)
    }

    pub(in crate::executor) fn function_stdin_remaining(&self) -> Option<String> {
        let input = self.shell_state.env_vars.get(FUNCTION_STDIN)?;
        let offset = self.effective_function_stdin_offset()?;
        Some(input[offset..].to_string())
    }

    /// rubash#1651: the winning fd-0 stdin body for a coproc child,
    /// if the winning redirect is memory-backed (here-string or
    /// heredoc). Same ordering as stdin_string_for_command_mut
    /// (GNU redir.c do_redirections: the last fd-0 input redirect
    /// wins); file and dup winners return None so their existing
    /// paths stay untouched. The mut variant matters: its
    /// here-string expansion strips quotes segment-wise
    /// (expand_here_string_mut), while the read-only fallback
    /// leaves them (`coproc cat <<< "hello"` fed `"hello"`
    /// with quotes). For a well-formed body the mut variant
    /// returns from the body branches before its FUNCTION_STDIN
    /// drain tail, so the drain never fires here.
    pub(crate) fn coproc_stdin_body(&mut self, cmd: &CommandNode) -> Option<String> {
        match fd0_stdin_redirect_winner(cmd) {
            Some(crate::parser::RedirectKind::HereDoc)
            | Some(crate::parser::RedirectKind::HereString) => {
                self.stdin_string_for_command_mut(cmd)
            }
            _ => None,
        }
    }

    pub(in crate::executor) fn stdin_string_for_command_mut(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<String> {
        // rubash#2238: a pull that resolves the carrier redirect
        // apply_default_external_stdin_file rewrote for a pending
        // stdin fold is an in-process consumer taking the endpoint's
        // text through the pull — mark the fold so its settle applies
        // this face's pull-and-drain accounting instead of the
        // measured one (the spawn that would have measured it never
        // happens on that path).
        if let Some(fold) = self.pending_stdin_fold.as_mut() {
            if let Some(target) = fold.target.as_deref() {
                if cmd.redirect_in.as_ref().is_some_and(|redirect| {
                    redirect.fd.unwrap_or(0) == 0 && redirect.target == target
                }) {
                    fold.pulled = true;
                }
            }
        }
        self.apply_comsub_stdin_writeback();
        // fd-0 stdin source: GNU redir.c do_redirections applies
        // redirections left to right, so the LAST fd-0 input redirect in
        // cmd.redirects decides — `<<`, `0<<`, `<<<`, `0<<<`, `< file` and
        // `<&N` all compete for fd 0 (`cat <<A 0<<B` reads B's body, `cat
        // <<A <file` reads the file). When no ordered redirect info exists
        // (synthesized commands), fall back to the legacy field checks.
        let last_fd0 = fd0_stdin_redirect_winner(cmd);
        let stdin_body_kind = match last_fd0 {
            Some(kind) => match kind {
                crate::parser::RedirectKind::HereDoc => Some(crate::parser::RedirectKind::HereDoc),
                crate::parser::RedirectKind::HereString => {
                    Some(crate::parser::RedirectKind::HereString)
                }
                // A later `<`/`<&`/`<>`/`<&-` outranks the stdin bodies.
                _ => return self.stdin_string_for_command(cmd),
            },
            None if cmd.heredoc.is_some()
                || cmd.here_string.is_some()
                || cmd.heredoc_redirects.iter().any(|r| r.fd == Some(0)) =>
            {
                None
            }
            None => None,
        };
        let wants_here_string = stdin_body_kind == Some(crate::parser::RedirectKind::HereString)
            || (stdin_body_kind.is_none()
                && cmd.heredoc.is_none()
                && !cmd.heredoc_redirects.iter().any(|r| {
                    !r.here_string && r.fd_var.is_none() && (r.fd.is_none() || r.fd == Some(0))
                }));
        if !wants_here_string {
            if let Some(redirect) = cmd.heredoc_redirects.iter().rev().find(|redirect| {
                // rubash#3894: a `{var}<<` twin binds an allocated fd,
                // never fd 0 — it is not an fd-0 stdin body.
                !redirect.here_string
                    && redirect.fd_var.is_none()
                    && (redirect.fd.is_none() || redirect.fd == Some(0))
            }) {
                if redirect.body_carrier.is_some() {
                    return Some(self.expand_heredoc_body_mut_from_carrier(&redirect.body_carrier));
                }
                if let Some(body) = redirect.body.clone() {
                    return Some(self.expand_heredoc_body_mut(&body));
                }
            }
            if cmd.heredoc_body.is_some() {
                return Some(self.expand_heredoc_body_mut_from_carrier(&cmd.heredoc_body));
            }
            if let Some(body) = cmd.heredoc.clone() {
                return Some(self.expand_heredoc_body_mut(&body));
            }
        }
        // Here-string content already had quote removal applied by the parser
        // (single quotes stripped); a literal " that lived inside them is now
        // bare data. Expand only substitutions with quotes-as-data semantics so
        // that literal survives (cat <<< 'double"quote' => double"quote).
        // Numbered `0<<<` carries its word in heredoc_redirects instead.
        if stdin_body_kind != Some(crate::parser::RedirectKind::HereDoc) && cmd.heredoc.is_none()
            || wants_here_string
        {
            if let Some(redirect) = cmd
                .heredoc_redirects
                .iter()
                .rev()
                .find(|redirect| redirect.here_string && redirect.fd == Some(0))
            {
                if redirect.body_carrier.is_some() {
                    let mut input =
                        self.expand_here_string_mut_from_carrier(&redirect.body_carrier);
                    input.push('\n');
                    return Some(input);
                }
                if let Some(body) = redirect.body.clone() {
                    if let Some(word) =
                        body.strip_prefix(crate::executor::markers::STORAGE_WORD_PREFIX)
                    {
                        // rubash#1965: a STORAGE_WORD_PREFIX here-string body
                        // is already-decoded text whose $'...' blanks carry
                        // the ANSI_C_IFS_GUARD carrier. The canonical funnel
                        // (expand_stored_here_string_word, the
                        // expand_heredoc_redirect_text ladder) strips the
                        // guard at this value boundary; decoding/expanding
                        // here without the strip leaked U+E401 into the
                        // delivered stream on the pipeline staging route.
                        // Route through the funnel function itself.
                        let mut input = self.expand_stored_here_string_word(word);
                        input.push('\n');
                        return Some(input);
                    }
                    return Some(self.expand_heredoc_body_mut(&body));
                }
            }
            if cmd.here_string_carrier.is_some() {
                let mut input = self.expand_here_string_mut_from_carrier(&cmd.here_string_carrier);
                input.push('\n');
                return Some(input);
            }
            if let Some(word) = cmd.here_string.clone() {
                let decoded = decode_ansi_c_quoted_word(&word);
                let mut input = decoded.unwrap_or_else(|| self.expand_here_string_mut(&word));
                input.push('\n');
                return Some(input);
            }
        }
        let function_stdin_is_source = self.function_stdin_is_command_source(cmd);
        let result = self.stdin_string_for_command(cmd);
        if result.is_some() && function_stdin_is_source {
            // The child drains the stream from the cursor onward; GNU's
            // shared fd 0 means a subsequent `read` sees EOF.
            let end = self
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN)
                .map(|input| input.len())
                .unwrap_or(0);
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), end.to_string());
        }
        result
    }

    /// True when the command's effective fd 0 resolves to the shared
    /// FUNCTION_STDIN buffer: no explicit `<` redirect wins and no virtual
    /// fd-0 endpoint shadows it (same predicate the drain above applies).
    pub(in crate::executor) fn function_stdin_is_command_source(&self, cmd: &CommandNode) -> bool {
        cmd.redirect_in.is_none()
            && self.virtual_fd_stdin_remaining(0).is_none()
            // rubash#1102/#1103: an exec-rebound fd 0 (file endpoint or
            // closed entry) is the command's source, not FUNCTION_STDIN.
            && !self.fd_table.is_closed(0)
            && !matches!(self.fd_table.read_endpoint(0), Some(FdReadEndpoint::File(_)))
            && self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
    }

    /// rubash#3792: the fd-0 winner is a `<&N` dup (the `&N` spelling —
    /// the `/dev/fd/N` path spelling is an alias OPEN, #1963, and stays
    /// on the open serve) of a descriptor that is open WRITE-only: no
    /// read endpoint, but a live write endpoint (`exec 3>f`). GNU's
    /// dup2 (redir.c:1193 do_redirection_internal) hands the consumer
    /// that write-only description itself, so the consumer's own reads
    /// fail EBADF and the consumer reports it. A text serve cannot
    /// model the description — stdin_string_for_command's dup arm
    /// declines it by design (#2101: the caller's descriptor path must
    /// surface the failure) — so a caller that can only consume text
    /// must stand down for a descriptor path whenever this returns
    /// Some. Returns the dup's source fd.
    pub(in crate::executor) fn fd0_write_only_dup_source(&self, cmd: &CommandNode) -> Option<u32> {
        let redirect = fd0_stdin_redirect_winner_redirect(cmd)?;
        if !matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput) {
            return None;
        }
        let target = self.expand_redirect_target(redirect);
        if !target.starts_with('&') {
            return None;
        }
        let (source, _) = super::execution_misc::redirect_target_fd_and_move(&target)?;
        if self.fd_table.read_endpoint(source).is_some() {
            return None;
        }
        if self.fd_table.write_endpoint(source).is_some() {
            return Some(source);
        }
        None
    }

    pub(in crate::executor) fn stdin_string_for_command(
        &self,
        cmd: &CommandNode,
    ) -> Option<String> {
        // Same fd-0 ordering as the mut variant (GNU redir.c
        // do_redirections): the last fd-0 input redirect in cmd.redirects
        // decides stdin; a `<`/`<&` after `<<`/`<<<` outranks the bodies.
        let last_fd0 = fd0_stdin_redirect_winner(cmd);
        match last_fd0.as_ref() {
            Some(crate::parser::RedirectKind::HereDoc) => {
                if let Some(redirect) = cmd.heredoc_redirects.iter().rev().find(|redirect| {
                    // rubash#3894: a `{var}<<` twin binds an allocated fd,
                    // never fd 0 — it is not an fd-0 stdin body.
                    !redirect.here_string
                        && redirect.fd_var.is_none()
                        && (redirect.fd.is_none() || redirect.fd == Some(0))
                }) {
                    if redirect.body_carrier.is_some() {
                        return Some(
                            self.expand_heredoc_body_readback_from_carrier(
                                &redirect.body_carrier,
                                redirect.body.as_deref(),
                            )
                            .text_lossy(),
                        );
                    }
                    if let Some(body) = redirect.body.as_deref() {
                        return Some(self.expand_heredoc_body_readback(body).text_lossy());
                    }
                }
            }
            Some(crate::parser::RedirectKind::HereString) => {
                if let Some(redirect) = cmd
                    .heredoc_redirects
                    .iter()
                    .rev()
                    .find(|redirect| redirect.here_string && redirect.fd == Some(0))
                {
                    if redirect.body_carrier.is_some() {
                        let mut input = self
                            .expand_heredoc_body_readback_from_carrier(
                                &redirect.body_carrier,
                                redirect.body.as_deref(),
                            )
                            .text_lossy();
                        input.push('\n');
                        return Some(input);
                    }
                    if let Some(body) = redirect.body.as_deref() {
                        if let Some(word) =
                            body.strip_prefix(crate::executor::markers::STORAGE_WORD_PREFIX)
                        {
                            // rubash#1965: the same storage arm as the mut
                            // ladder above — its decode-or-expand result must
                            // pass the value-boundary ANSI_C_IFS_GUARD strip
                            // the canonical funnel applies
                            // (expand_stored_here_string_word, &mut-only, so
                            // this &self ladder applies the identical strip).
                            let mut input = crate::executor::markers::strip_ansi_c_ifs_guard(
                                &decode_ansi_c_quoted_word(word)
                                    .unwrap_or_else(|| self.expand_word(word)),
                            );
                            input.push('\n');
                            return Some(input);
                        }
                        return Some(self.expand_heredoc_body_readback(body).text_lossy());
                    }
                }
                // Unnumbered `<<<` keeps its word in cmd.here_string; it is
                // handled at the bottom of this function.
                return cmd.here_string.as_ref().map(|word| {
                    if let Some(crate::parser::StdinBody::Preexpanded(text)) =
                        &cmd.here_string_carrier
                    {
                        let mut input = text.clone();
                        input.push('\n');
                        return input;
                    }
                    // rubash#4655: a here-string word undergoes quote removal
                    // (GNU redir.c:373 heredoc_expand), matching expand_here_string_mut.
                    let mut input = self.expand_here_string(word);
                    input.push('\n');
                    input
                });
            }
            // A later `< file` / `<&N` / `<>` outranks stdin bodies.
            Some(_) => {}
            // No ordered redirect info (synthesized commands): legacy
            // body-first behavior.
            None => {
                if let Some(redirect) = cmd.heredoc_redirects.iter().rev().find(|redirect| {
                    // rubash#3894: a `{var}<<` twin binds an allocated fd,
                    // never fd 0 — it is not an fd-0 stdin body.
                    !redirect.here_string
                        && redirect.fd_var.is_none()
                        && (redirect.fd.is_none() || redirect.fd == Some(0))
                }) {
                    if let Some(crate::parser::StdinBody::Preexpanded(text)) =
                        &redirect.body_carrier
                    {
                        let mut input = text.clone();
                        input.push('\n');
                        return Some(input);
                    }
                    if let Some(body) = redirect.body.as_deref() {
                        if let Some(word) =
                            body.strip_prefix(crate::executor::markers::STORAGE_WORD_PREFIX)
                        {
                            let mut input = decode_ansi_c_quoted_word(word)
                                .unwrap_or_else(|| self.expand_word(word));
                            input.push('\n');
                            return Some(input);
                        }
                        return Some(self.expand_heredoc_body_readback(body).text_lossy());
                    }
                }
                if let Some(crate::parser::StdinBody::Preexpanded(text)) = &cmd.heredoc_body {
                    let mut input = text.clone();
                    input.push('\n');
                    return Some(input);
                }
                if let Some(body) = &cmd.heredoc {
                    return Some(self.expand_heredoc_body_readback(body).text_lossy());
                }
            }
        }

        if let Some(redirect) = &cmd.redirect_in {
            if redirect.fd.unwrap_or(0) != 0 {
                return None;
            }
            let target = self.expand_redirect_target(redirect);
            if is_closed_redirect_target(&target) {
                return None;
            }
            // `<&N` / `< /dev/fd/N` / `< /dev/std{N}` are fd aliases: fd 0
            // reads from fd N's current target, i.e. the shell's virtual
            // stdin/pipe — never the host path `/dev/stdin` maps to
            // (niubash#118: `cat < /dev/stdin` must consume the pipe
            // input, not block opening CONIN$). The two spellings are
            // different instructions, though (rubash#2256): `<&N` is a
            // dup2 — the consumer shares fd N's stream below — while
            // the path spelling is an open, which for a regular-file
            // endpoint re-opens the target and serves the whole file
            // without moving fd N.
            if let Some(source_fd) = redirect_target_fd(&target) {
                // rubash#2329: the descriptor the spelling names is
                // the one bound AT THE WINNER'S LIST POSITION
                // (redir.c:237 do_redirections) — an in-list plain
                // file binding serves a fresh read of that file;
                // the ambient resolutions below serve only unbound
                // or ambient-chained aliases.
                use crate::executor::external_setup::InListBinding;
                let winner_position = cmd
                    .redirects
                    .iter()
                    .rposition(|entry| {
                        entry.fd.unwrap_or(0) == 0
                            && entry.kind == redirect.kind
                            && self.expand_redirect_target(entry) == target
                    })
                    .unwrap_or(cmd.redirects.len());
                let in_list_verdict = self.in_list_binding(cmd, winner_position, source_fd);
                let effective_fd = match &in_list_verdict {
                    InListBinding::AmbientOf(ambient_fd) => *ambient_fd,
                    _ => source_fd,
                };
                // rubash#2479: a `<&N` dup winner shares the description
                // N is bound to AT THIS POSITION — when that binding is
                // itself an alias-spelling open (`3< /dev/fd/6`), the
                // description is the open (fresh for a regular-file
                // target), not the ambient fd the spelling names. The
                // AmbientOf verdict alone cannot tell the two apart (a
                // dup-bound source, `3<&6`, chains to the same verdict
                // and DOES share the ambient stream), so the dup winner
                // takes the fresh serve below exactly when the winning
                // in-list entry for its source is an alias open.
                let dup_of_alias_open =
                    matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput)
                        && matches!(in_list_verdict, InListBinding::AmbientOf(_))
                        && self.in_list_entry_is_alias_open(cmd, winner_position, source_fd);
                if !matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput)
                    || dup_of_alias_open
                {
                    if let InListBinding::File(path) = &in_list_verdict {
                        if let Ok(bytes) = std::fs::read(path) {
                            return Some(
                                crate::executor::substitution_metadata::bytes_to_shell_text(&bytes),
                            );
                        }
                        return None;
                    }
                    // rubash#2276: a socket endpoint's spelling-open
                    // fails ENXIO (see fd_alias_spelling_open_error) —
                    // decline the text serve instead of falling
                    // through to the stream serve below, which is the
                    // `<&N` dup model. The reject gate reports the
                    // failure for gated commands; an ungated
                    // synthesized command must not stream the socket
                    // either.
                    if !matches!(
                        in_list_verdict,
                        InListBinding::Other | InListBinding::Closed
                    ) && self.fd_alias_spelling_open_error(effective_fd).is_some()
                    {
                        return None;
                    }
                    let reopen_path = match &in_list_verdict {
                        InListBinding::AmbientOf(ambient_fd) => {
                            self.fd_alias_reopen_path(*ambient_fd)
                        }
                        InListBinding::NotBound => self.fd_alias_reopen_path(source_fd),
                        _ => None,
                    };
                    if let Some(path) = reopen_path {
                        if let Ok(bytes) = std::fs::read(&path) {
                            return Some(
                                crate::executor::substitution_metadata::bytes_to_shell_text(&bytes),
                            );
                        }
                    }
                }
                if let Some(input) = self.virtual_fd_stdin_remaining(effective_fd) {
                    // GNU dup2 hands the consumer the live stream: bytes
                    // it took are gone for the next reader (procsub.tests
                    // count_lines `wc -l < $1` five times → 1,0,0,0,0).
                    self.fd_table.drain_input_to_eof(effective_fd);
                    return Some(input);
                }
                if source_fd == 0
                    && !self.fd_table.is_closed(0)
                    && !matches!(
                        self.fd_table.read_endpoint(0),
                        Some(FdReadEndpoint::File(_))
                    )
                {
                    // rubash#2249 (via #2256 wave 2): FUNCTION_STDIN is
                    // fd 0's mirror only while fd 0 itself is unbound —
                    // a function call's `<>` bind (or an exec rebind)
                    // installs a real File endpoint on fd 0, and a
                    // `<&0` dup must serve THAT endpoint (the fall-
                    // through below), not the caller's staged stage
                    // buffer. The guard mirrors
                    // function_stdin_is_command_source's predicate.
                    if let Some(input) = self.shell_state.env_vars.get(FUNCTION_STDIN) {
                        return Some(input.clone());
                    }
                }
                // No virtual input on the fd: duplicate its real endpoint.
                // fd 0 inherited from the process dups the real stdin
                // handle — a terminal blocks, matching GNU; a null/closed
                // stdin yields EOF.
                // rubash#2793: a socket endpoint drains through recv
                // (read_fd_read_endpoint_bytes) — the File form's
                // read_to_end reaches ReadFile, which rejects a socket.
                // Raw fd bytes are not necessarily UTF-8 (fd_redirects
                // c_external_cat_reads_raw_bytes: `exec 3<bin; cat <&3`
                // must stream 0xff through). Read bytes and re-encode to
                // shell text; callers decode on the way out.
                match self.read_fd_read_endpoint_bytes(effective_fd, &target) {
                    Ok(buf) => {
                        return Some(crate::executor::substitution_metadata::bytes_to_shell_text(
                            &buf,
                        ));
                    }
                    Err(_) => {
                        // rubash#2101: a hard read error is not an
                        // empty stream — a dup of a directory fd reads
                        // EISDIR (GNU's reader reports it and fails).
                        // Decline the text channel so the caller's
                        // descriptor path surfaces the failure.
                        return None;
                    }
                }
            }
            // The string channel never slurps a socket (vfs audit
            // §3.3, slice S2): a net target's bytes exist only as the
            // command reads them, and a connected UDP socket has no
            // EOF to slurp to. Decline by registry class — the bind
            // machinery performs the netopen itself and surfaces its
            // errors there. (Before the registry, this decline
            // happened only by accident, when the mapped pseudo-path
            // failed to open as a file.)
            if crate::special_paths::is_net_redirect_target(&target) {
                return None;
            }
            // rubash#2240: anchor at the session cwd with the same
            // ladder as open_input_redirect — the text channel's
            // create (for a `<>` word) and slurp open below are real
            // opens of the operand, and the bare mapped path resolved
            // them against the STARTUP directory after any cd (a
            // function call's `<>` staged the startup tree's file,
            // and the create planted a stray there). The empty word
            // stays un-joined (the #2211 empty-operand rule).
            let path = if target.is_empty() {
                shell_path_to_windows(&target, &self.shell_state.env_vars)
            } else {
                self.session_path(crate::executor::path::windows_operand_file_path(
                    shell_path_to_windows(&target, &self.shell_state.env_vars),
                    &self.shell_state.env_vars,
                ))
            };
            if redirect.append {
                // rubash#3875: this create performs the `<>` entry's
                // O_RDWR|O_CREAT open (the create side effect is the
                // redirection's, rubash#264) - when an earlier walk
                // already parked the entry's one open, skip it; when
                // this serve performs it, park the handle in the
                // pending channel instead of dropping it, so the
                // reject gate and the bind adopt the same description
                // rather than re-opening a file the umask may have
                // created without owner access (rubash#3828).
                let entry_position = cmd
                    .redirects
                    .iter()
                    .rposition(|entry| {
                        entry.fd.unwrap_or(0) == 0
                            && matches!(
                                entry.kind,
                                crate::parser::RedirectKind::Input
                                    | crate::parser::RedirectKind::ReadWrite
                            )
                            && self.expand_redirect_target(entry) == target
                    })
                    .unwrap_or(cmd.redirects.len());
                let already_parked = self
                    .pending_preopened_redirects
                    .borrow()
                    .get(&entry_position)
                    .is_some_and(|(recorded, _, _)| recorded == &target);
                if !already_parked {
                    if let Ok(file) = OpenOptions::new()
                        .create(true)
                        .truncate(false)
                        .read(true)
                        .write(true)
                        .open(&path)
                    {
                        self.store_pending_preopened(
                            entry_position,
                            &target,
                            FileFd::from_file(file, path.clone()),
                        );
                    }
                }
            }
            // Q11 /proc P1 (docs/proc-vfs-plan.md hook B): synthetic files
            // are served before the filesystem (read/cat/heredoc stdin path).
            if let Some(bytes) = crate::special_paths::synthetic_proc_content(&target) {
                return Some(crate::executor::substitution_metadata::bytes_to_shell_text(
                    &bytes,
                ));
            }
            // rubash#1103: the null device is an immediate EOF, not a live
            // character device — declining here made `cat </dev/null`
            // inside a pipeline-stage group fall through to the ambient
            // stage buffer and print the pipe bytes. GNU reads /dev/null
            // as empty, always.
            if is_null_device(&target) {
                return Some(String::new());
            }
            // GNU redir.c dup2's the descriptor — a character device has
            // no EOF, so slurping blocks forever on the console
            // (test.tests `t -t 0 < /dev/tty` hung via
            // function_call_stdin). Decline the text channel; the caller
            // binds the live fd for the command's duration instead.
            //
            // rubash#1820: the device check and the slurp below must use
            // ONE open. The check used to File::open the target and drop
            // it, and fs::read_to_string then opened it again; on a FIFO
            // the throwaway check open consumes the rendezvous pairing
            // and the slurp open waits for a second writer (or reads
            // EOF in the zero-writer gap), while GNU opens a redirect
            // target exactly once (redir.c do_redirection_internal).
            // A `<(cmd)` temp path is a pipe carrier, not a file: reopening
            // it must resume at the shared offset, not replay the contents
            // (subst.c:7143 command_substitute / redir.c dup semantics).
            // (Consulted before the open, as before: a carrier path need
            // not be openable as a plain path at all.)
            if let Some(bytes) = self.procsub_stream_take(&path) {
                return Some(crate::executor::substitution_metadata::bytes_to_shell_text(
                    &bytes,
                ));
            }
            // rubash#1903: on Windows a WinuxCmd fifo marker IS a regular
            // file on disk, so the plain File::open below succeeds
            // instantly and the slurp returns the 7 marker bytes — no
            // rendezvous server is ever created and the writer side
            // waits forever for a peer (the #2014 CI hang: `cat < f`
            // and `read x < g` shapes). The text channel's one open of
            // a marker is the read side of the named-pipe rendezvous,
            // resolved exactly like open_input_redirect's consume arm
            // (GNU's single open, redir.c do_redirection_internal).
            #[cfg(windows)]
            {
                let win_path = self.session_path(crate::executor::path::windows_operand_file_path(
                    shell_path_to_windows(&target, &self.shell_state.env_vars),
                    &self.shell_state.env_vars,
                ));
                if let Some(result) =
                    crate::winuxcmd_fifo::slurp_marker_bytes(&win_path, &self.shell_state.env_vars)
                {
                    let buf = result.ok()?;
                    return String::from_utf8(buf).ok();
                }
            }
            // rubash#3268: the slurp's one open is a shell-process
            // redirect open like the ladders above — from a deleted
            // cwd the joined spelling dies at its dead component, so
            // when the cwd anchor applies for the relative operand
            // the open spends it instead; the handle checks below run
            // on whichever handle answered (the rubash#1820 one-open
            // rule is preserved: classification and slurp still share
            // the single open).
            let mut file = {
                #[cfg(unix)]
                let anchored = {
                    let fs_operand = self.redirect_target_filesystem_path(&target);
                    if fs_operand.is_relative() {
                        self.open_via_cwd_anchor(&fs_operand, libc::O_RDONLY, 0)
                    } else {
                        None
                    }
                };
                #[cfg(not(unix))]
                let anchored: Option<io::Result<File>> = None;
                match anchored {
                    Some(result) => result.ok()?,
                    None => File::open(&path).ok()?,
                }
            };
            {
                #[cfg(unix)]
                use std::os::unix::io::AsRawFd;
                #[cfg(windows)]
                use std::os::windows::io::AsRawHandle;
                #[cfg(windows)]
                let raw = file.as_raw_handle() as crate::fd::HANDLE;
                #[cfg(unix)]
                let raw = file.as_raw_fd() as crate::fd::HANDLE;
                if crate::fd::is_char_device_handle(raw) {
                    return None;
                }
            }
            use std::io::Read as _;
            let mut buf = Vec::new();
            file.read_to_end(&mut buf).ok()?;
            // fs::read_to_string equivalence: invalid UTF-8 declines
            // the text channel exactly as the two-open version did.
            return String::from_utf8(buf).ok();
        }

        if let Some(input) = self.virtual_fd_stdin_remaining(0) {
            return Some(input);
        }

        // rubash#1102/#1103: an exec-installed fd 0 in the fd table shadows
        // the ambient FUNCTION_STDIN buffer. Inside a pipeline stage,
        // `exec <file` / `exec <&-` rebinds fd 0 for the rest of the stage
        // (GNU redir.c: the redirection is permanent in the forked stage
        // shell), so string-stdin consumers must read the rebound endpoint,
        // not the pipe bytes that were current before the exec. A closed
        // fd 0 is EOF; a file endpoint streams its remaining bytes
        // through the shared-offset dup in open_fd_read_endpoint_stream
        // (this face consumes fd 0's OWN stream — no alias open happens
        // here, so the fresh-open dispatch must not replay it).
        if self.fd_table.is_closed(0) {
            return Some(String::new());
        }
        if matches!(
            self.fd_table.read_endpoint(0),
            Some(FdReadEndpoint::File(_))
        ) {
            // rubash#2793: same socket-aware drain as the dup arm
            // above (read_fd_read_endpoint_bytes) — an exec-bound
            // fd 0 may be a netopen socket.
            match self.read_fd_read_endpoint_bytes(0, "fd 0") {
                Ok(buf) => {
                    return Some(crate::executor::substitution_metadata::bytes_to_shell_text(
                        &buf,
                    ));
                }
                Err(_) => {
                    // rubash#2101: same decline as the dup arm above —
                    // an exec-bound directory's EISDIR is not an empty
                    // stream. Returning None (not the ambient buffer
                    // below) keeps the endpoint's shadow over
                    // FUNCTION_STDIN; descriptor-path consumers then
                    // surface the read failure themselves.
                    return None;
                }
            }
        }

        // Check for FUNCTION_STDIN (set by pipeline execution for builtins)
        if let Some(input) = self.function_stdin_remaining() {
            return Some(input);
        }

        let word = cmd.here_string.as_ref()?;
        if let Some(crate::parser::StdinBody::Preexpanded(text)) = &cmd.here_string_carrier {
            let mut input = text.clone();
            input.push('\n');
            return Some(input);
        }
        // rubash#4655: a here-string word undergoes quote removal
        // (GNU redir.c:373 heredoc_expand), matching expand_here_string_mut.
        let mut input = self.expand_here_string(word);
        input.push('\n');
        Some(input)
    }

    /// rubash#1642: the stdin text `source /dev/stdin` must read for a
    /// command — GNU source.def opens /dev/stdin, a dup of fd 0, so the
    /// bytes are whatever fd 0 is bound to for this command (its own
    /// `< file` / `<<<` / `<<EOF` redirections, an enclosing scope's fd-0
    /// binding, or the pipeline stage buffer), resolved by the same
    /// ladder every other stdin consumer uses. None when no channel
    /// binds stdin (plain inherited process stdin).
    pub(crate) fn command_stdin_text(&self, cmd: &CommandNode) -> Option<String> {
        self.stdin_string_for_command(cmd)
    }

    /// rubash#1642: whether the command carries its own fd-0 input
    /// redirection. When it does but resolves to no text (missing file,
    /// closed fd), `source /dev/stdin` must source nothing rather than
    /// fall through to a process stdin GNU never consults for it.
    pub(crate) fn command_has_fd0_input_redirect(&self, cmd: &CommandNode) -> bool {
        fd0_stdin_redirect_winner(cmd).is_some()
    }
}

#[cfg(test)]
thread_local! {
    /// Test-only count of `/dev/null` redirect opens (rubash#3232).
    pub(crate) static NULL_DEVICE_OPENS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
