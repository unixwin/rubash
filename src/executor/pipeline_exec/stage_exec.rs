use super::super::*;
use super::{Stage0StdinBase, Stage0StdinCarrier};

use super::super::command_registry::{pipeline_precheck_claims, pipeline_stage_slot, PipelineSlot};
use super::inline_filters::*;
use crate::executor::command_prepare::mixed_assignment_statement_admission;
use crate::executor::markers::STORAGE_WORD_PREFIX;

impl Executor {
    pub(in crate::executor) fn pipeline_exit_status(&self, statuses: &[i32]) -> i32 {
        if self.shell_state.env_vars.shell_option_enabled("pipefail") {
            return statuses
                .iter()
                .rev()
                .copied()
                .find(|status| *status != 0)
                .unwrap_or(0);
        }

        statuses.last().copied().unwrap_or(0)
    }

    /// GNU execute_simple_command: an unquoted expansion in the command word
    /// undergoes field splitting; the first resulting field is the command
    /// name and the remaining fields become arguments (`v="echo hi there";
    /// $v | cat` must run `echo hi there`, not look up a command named
    /// "echo hi there"; issue #68). The stage fast paths below dispatch on
    /// the raw first word, so materialize the split before dispatching.
    fn split_pipeline_stage_command_word(&mut self, command: &CommandNode) -> CommandNode {
        if command.words.is_empty() {
            return command.clone();
        }
        let mut lead_idx = None;
        let mut fields = Vec::new();
        for (idx, word) in command.words.iter().enumerate() {
            if self.shell_state.parameter_bad_substitution.get()
                || self.parameter_assignment_failure.get()
                || self.shell_state.arithmetic_fatal_error.get()
                || self.shell_state.arithmetic_nonfatal_error.get()
                || self.shell_state.arithmetic_nounset_error.get()
                || self.no_closing_brace_failure.get()
            {
                return command.clone();
            }
            let raw = command
                .word_metadata
                .get(idx)
                .map(|metadata| metadata.raw.as_str());
            let expanded = self.expand_command_word(command, idx, word, raw);
            if !expanded.is_empty() {
                lead_idx = Some(idx);
                fields = expanded;
                break;
            }
        }
        let Some(lead_idx) = lead_idx else {
            return command.clone();
        };
        if lead_idx == 0 && fields.len() <= 1 {
            return command.clone();
        }
        let mut rebuilt = command.clone();
        let mut words = fields.clone();
        words.extend(command.words[lead_idx + 1..].iter().cloned());
        rebuilt.words = words;
        let mut metadata = Vec::with_capacity(rebuilt.words.len());
        for (index, field) in fields.iter().enumerate() {
            // The fields are already fully expanded; literal metadata with
            // the field text as its raw keeps downstream per-word expansion
            // idempotent for plain results, and seeding the stage word memo
            // prevents re-expanding any `$` or backtick inside the field.
            metadata.push(crate::parser::WordMetadata::literal(
                index,
                field.clone(),
                field.clone(),
            ));
            if let Some(map) = self.pipeline_stage_word_memo.borrow_mut().as_mut() {
                map.insert(
                    (index, field.clone(), Some(field.clone())),
                    vec![field.clone()],
                );
            }
        }
        for (tail_offset, metadata_entry) in
            command.word_metadata.iter().skip(lead_idx + 1).enumerate()
        {
            let mut entry = metadata_entry.clone();
            entry.word_index = fields.len() + tail_offset;
            metadata.push(entry);
        }
        rebuilt.word_metadata = metadata;
        rebuilt.word_kinds = std::iter::repeat_n(crate::lexer::TokenKind::Word, fields.len())
            .chain(command.word_kinds.iter().skip(lead_idx + 1).cloned())
            .collect();
        if command.word_start_lines.len() == command.words.len() {
            let head_line = command.word_start_lines[lead_idx];
            rebuilt.word_start_lines = std::iter::repeat_n(head_line, fields.len())
                .chain(command.word_start_lines[lead_idx + 1..].iter().copied())
                .collect();
        }
        rebuilt
    }

    fn expand_stage_inline_word(
        &mut self,
        command: &CommandNode,
        index: usize,
        word: &str,
    ) -> String {
        if !word.contains('$') && !word.contains('`') {
            return self.expand_word(word);
        }
        let raw = command
            .word_metadata
            .get(index)
            .map(|metadata| metadata.raw.as_str());
        let memo_key = (
            index,
            word.to_string(),
            raw.map(std::string::ToString::to_string),
        );
        if let Some(cached) = self
            .pipeline_stage_word_memo
            .borrow()
            .as_ref()
            .and_then(|map| map.get(&memo_key).cloned())
        {
            return cached
                .iter()
                .map(|field| crate::executor::markers::decode_word_position_carriers(field))
                .collect::<Vec<_>>()
                .join(" ");
        }
        self.expand_word(word)
    }

    /// Expand a pipeline stage's argument words and apply pathname
    /// expansion.
    ///
    /// GNU execute_simple_command (execute_cmd.c) runs the full word
    /// expansion sequence on every pipeline element: parameter expansion,
    /// word splitting, then pathname expansion. This stage fast path
    /// expanded the words but never reached the pathname-expansion step,
    /// so `echo * | cat` handed echo the literal pattern `*` instead of
    /// the directory listing (probe 2026-09-09: top-level `echo *` is
    /// correct, every pipeline element is not).
    fn expand_pipeline_stage_arg_words(
        &mut self,
        command: &CommandNode,
        first_index: usize,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for (offset, word) in command.words[first_index..].iter().enumerate() {
            // rubash#3499: GNU abandons the word list at the first
            // expansion failure (subst.c:4288-4296) — later words are
            // never expanded, so their command substitutions never run
            // and their diagnostics never print (same guard as #3019
            // in expand_command_words).
            if self.shell_state.parameter_bad_substitution.get() {
                break;
            }
            let index = offset + first_index;
            let raw = command
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str());
            for expanded in self.expand_command_word(command, index, word, raw) {
                // Argv materialization for a pipeline stage: GNU runs
                // dequote_word on every word leaving
                // expand_word_list_internal (subst.c:13219 -> 4865), so the
                // quote-data carriers (\x17 et al., the CTLESC port of
                // parse.y:5694-5706) become literal characters before the
                // word reaches argv or the glob expander. Without this a
                // pipeline word mixing an escaped quote with a live
                // backtick leaked \x17 (rubash#153 n26/n27).
                let expanded = crate::executor::markers::decode_word_position_carriers(&expanded);
                //  marks a fully quoted word and  a quoted tilde;
                // both stay literal, exactly as command_prepare does.
                if expanded.starts_with(STORAGE_WORD_PREFIX)
                    || expanded.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
                {
                    out.push(unguard_pipeline_operand(&expanded));
                    continue;
                }
                // Quoted words (e.g. "*.txt") must not be glob-expanded.
                let metadata = command.word_metadata.get(index);
                if crate::executor::command_prepare::raw_word_suppresses_pathname_expansion(
                    raw, metadata,
                ) {
                    out.push(unguard_pipeline_operand(&expanded));
                    continue;
                }
                let glob_pattern = raw
                    .and_then(glob::source_literal_glob_pattern)
                    .unwrap_or_else(|| expanded.clone());
                match glob::pathname_expand_word(
                    &glob_pattern,
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                    &self.open_fds(),
                ) {
                    glob::PathnameExpansion::Matches(matches) => out.extend(matches),
                    glob::PathnameExpansion::NoMatch => {
                        out.push(unguard_pipeline_operand(&expanded))
                    }
                    // rubash#1540: failglob in a pipeline element was
                    // silently degraded to the literal word (no
                    // diagnostic, element ran, status 0). GNU's
                    // failglob_error (subst.c -> expand_word_error)
                    // reports and DISCARDs the element. Report through
                    // the same funnel the simple-command path uses and
                    // latch the pending; the stage wrapper converts it
                    // to the element's (empty, 1) result. The replace
                    // guard keeps a second failing word in the same
                    // stage from printing again — GNU abandons the
                    // word list at the first failure.
                    glob::PathnameExpansion::Fail(pattern) => {
                        if !self.evalerror_failglob_pending.replace(true) {
                            self.report_failglob(&pattern);
                        }
                        out.push(unguard_pipeline_operand(&expanded))
                    }
                }
            }
            // rubash#3499: this word's expansion raised the
            // bad-substitution verdict — the element is discarded, so
            // drop every argument gathered so far: a pre-failure
            // `file` in `rm file ${-x}` must not reach the command
            // (its side effect survives no harvest). The loop-top
            // guard above guarantees the verdict was clear when this
            // word started, so a set value here is this word's own.
            if self.shell_state.parameter_bad_substitution.get() {
                return Vec::new();
            }
        }
        out
    }

    pub(in crate::executor) fn execute_pipeline_stage(
        &mut self,
        command: &CommandNode,
        input: &str,
        stdin_inherit: bool,
        live_stdin: bool,
        stdin_is_pipe: bool,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        // rubash#3387: a pipeline element is a forked child (GNU
        // execute_cmd.c:2620 execute_pipeline), so its `times` reads
        // from this stage's entry baseline, not the host's
        // accumulated rusage. The guard pops on every exit path. The
        // lastpipe last element never comes through here
        // (execute_lastpipe_stage), so its `times` keeps the
        // accumulated reading (execute_cmd.c:2758).
        let _times_baseline = crate::executor::read_helpers::TimesBaselineGuard::enter(
            crate::executor::read_helpers::TimesBaselineKind::PipelineStage,
            self.shell_state.subshell_depth.get(),
        );
        // rubash#1333/niubash#345: SIGPIPE is SIG_DFL for the shell
        // process (GNU parity), but a pipeline member executed in
        // process shares that disposition — GNU forks members, so a
        // member's write to a closed pipe may only kill the MEMBER.
        // Block SIGPIPE for the stage's duration: member writes fail
        // with EPIPE and the stage machinery reports 141 for the member
        // while the shell survives.
        #[cfg(unix)]
        let _sigpipe_block = crate::signals::sigpipe_block_guard();
        // rubash#1551: a pipeline element is a forked child (see the
        // RANDOM bracket below) — its hash-table writes stay inside it.
        let _hashed_fork =
            crate::executor::path::hashed_cache_fork_guard(&self.shell_state.env_vars);
        // rubash#2126: same fork argument for the evalstring tracker
        // bit — a stage's dispatches happen in the forked element, so
        // the parent's this_shell_builtin (builtins/common.c:70) is
        // untouched by them; restored with the other stage state below.
        // (execute_lastpipe_stage deliberately does NOT come through
        // here: the lastpipe element runs in the current shell.)
        let saved_dispatch_tracker = self.shell_state.last_dispatch_was_eval_or_source;
        // rubash#2397: same isolation for the this/last builtin pair —
        // a stage's rolls stay inside the element (builtins/common.c:70).
        let saved_builtin_classes = (
            self.shell_state.this_builtin_class,
            self.shell_state.last_builtin_class,
        );
        // `|&` → trailing `2>&1` (parse.y:1470-1487; normalize_pipeerr_stage).
        // execute_simple_pipeline already normalized every gathered stage;
        // this idempotent pass covers the recursion entry points that bypass
        // the gather (the `time` prefix arm and the timed-read followup).
        let command = &normalize_pipeerr_stage(command);
        // rubash#1843: GNU stamps every simple element's own line
        // before it runs (execute_cmd.c:936 SET_LINE_NUMBER in
        // execute_simple_command) — execute_pipeline forks each
        // element into that same funnel. This stage funnel never
        // re-entered the command_execute stamping seam, so an element
        // inside a function body reported the body's ambient
        // (definition) line for its diagnostics instead of its own.
        // set_current_line's fallback keeps wrapper/compound elements
        // on the ambient line per the command_sets_own_line table.
        self.set_current_line(command);
        // rubash#1115: GNU forks every pipeline element
        // (execute_cmd.c:2620 execute_pipeline -> execute_simple_command
        // in the child), so the element's word expansion and body draw
        // from a RESEEDED generator (variables.c:1418-1423
        // get_random_number) and never advance the parent's sequence.
        // The stage runs in place on the shared executor here, so
        // bracket it: snapshot the parent's generator, reseed for the
        // stage's duration, restore on exit. (lastpipe's last element
        // runs through execute_lastpipe_stage instead — it IS the
        // current shell and keeps the parent sequence.)
        let saved_random = self.shell_state.random_state.clone_state();
        self.shell_state.random_state.reseed_fresh();
        // rubash#2438: the forked element also loses login_shell —
        // a builtin/function element runs through
        // execute_subshell_builtin_or_function (execute_cmd.c:5474-5475)
        // and a compound element through execute_in_subshell
        // (execute_cmd.c:1636-1637); both reset it. The stage runs in
        // place here, so bracket the reset like the generator above:
        // `logout | cat` in a login shell reports not-login with stage
        // status 1 instead of silently exiting the element as a login
        // shell. (lastpipe's last element runs through
        // execute_lastpipe_stage instead — it IS the current shell and
        // keeps login_shell.)
        let saved_login_cleared = self.shell_state.subshell_login_cleared.replace(true);
        // rubash#2487: the same fork erases the job_control variable
        // (jobs.c:5356-5366 without_job_control, the call the
        // job-table swap below already cites via rubash#1349): the
        // element's `suspend` must refuse even when the enclosing
        // shell ran `set -m`, while the monitor flag letter stays in
        // the element's `$-`. Bracket the variable like the login
        // reset; a `set -m` inside the element re-arms it through
        // flags.c:257. (lastpipe's last element keeps the variable —
        // it IS the current shell.)
        let saved_job_control = self.shell_state.job_control.replace(false);
        // rubash#2694: the same fork argument for the PROCESS umask.
        // The element runs in place on this process, so a `umask`
        // executed inside the element re-masks the parent shell
        // itself; GNU's element child (execute_cmd.c:2620
        // execute_pipeline -> execute_simple_command in the fork)
        // takes its mask changes to its grave. Bracket the process
        // mask like the generator above — the command-substitution
        // boundary (InteriorSnapshot::process_umask) and the `( )`
        // boundary (fork_saved_process_umask) already carry this
        // half; the pipeline-stage path was the one boundary missing
        // it, so `umask 077 | cat` leaked 0077 into the parent.
        let saved_process_umask = crate::builtins::umask::snapshot_process_umask();
        // rubash#2636: the same fork argument for the PROCESS rlimit
        // set — a `ulimit` executed inside the element re-limits the
        // parent shell itself (builtins/ulimit.rs drives the real
        // setrlimit on unix); GNU's element child takes its limit
        // changes to its grave. Bracket the set like the mask above.
        let saved_process_rlimits = crate::builtins::ulimit::snapshot_process_rlimits();
        // rubash#3605: the element is one more in-process GNU fork
        // child — its `ulimit` sets must virtualize (env cells) instead
        // of setrlimit, where a hard drop could never be restored. The
        // env cells die with the element; an enclosing virtualized
        // region's own cells are preserved.
        let saved_ulimit_cells =
            crate::builtins::ulimit::emulated_cells_snapshot(&self.shell_state.env_vars);
        self.emulated_child_depth
            .set(self.emulated_child_depth.get() + 1);
        // rubash#4445: the same fork argument for the trap table.
        // GNU's element child starts from reset signal handlers
        // (execute_cmd.c:1670 -> trap.c:1480 reset_signal_handlers);
        // a stage clone derives that state through
        // reset_for_subshell_child, but an in-place stage shares the
        // parent's live table, so an inherited caught trap is
        // indistinguishable from one the element installs itself.
        // Snapshot the trap family and mark the inherited caught
        // signal traps reset for the stage's duration (restored
        // with the other brackets below): get_trap_action then
        // reads an inherited disposition as unset — the element's
        // SIGPIPE death — while a trap the element installs itself
        // un-resets and is unambiguously local.
        let saved_trap_family: Vec<(String, Option<String>)> = self
            .shell_state
            .env_vars
            .keys()
            .filter(|key| {
                key.starts_with(crate::builtins::trap::TRAP_PREFIX)
                    || key.as_str() == crate::builtins::trap::TRAP_LIST
            })
            .map(|key| (key.clone(), self.shell_state.env_vars.get(key).cloned()))
            .collect();
        crate::builtins::trap::mark_inherited_signal_traps_reset(&mut self.shell_state.env_vars);
        // rubash#1349: GNU forks every pipeline element, and
        // execute_cmd.c's execute_subshell_builtin_or_function calls
        // without_job_control() (jobs.c: delete_all_jobs) in the child —
        // a pipeline element starts from an EMPTY job table, so
        // `compgen -A job | cat` lists nothing even when the parent shell
        // has live jobs. The one exception is the jobs builtin itself
        // (execute_cmd.c's jobs_hack keeps the table for it). Stages run
        // in place on the shared executor here, so swap the table out
        // for the stage's duration and restore it below. (The lastpipe
        // last element runs through execute_lastpipe_stage instead — it
        // IS the current shell and keeps its jobs.)
        let stage_is_jobs = command.words.first().map(String::as_str) == Some("jobs");
        let saved_job_table = if stage_is_jobs {
            None
        } else {
            Some(std::mem::take(&mut self.shell_state.job_table))
        };
        // A pipeline element runs in its own subshell: an expansion error
        // raised while expanding the element's words on the shared executor
        // (notably `set -u` unbound in `$(( ))`) terminates only that
        // element with status 127, not the enclosing script (GNU 5.2:
        // `set -u; echo $((b)) | cat; echo after` prints the diagnostic and
        // "after", rc=0; issue #67). Snapshot and restore the arithmetic
        // error flags around the stage so the outer word-expansion check in
        // command_execute never observes them.
        let saved = self.snapshot_arithmetic_error_flags();
        // rubash#1540: the same fork containment for the rest of the
        // DISCARD latch family. The stage runs in place on this
        // executor (its inline arms expand the element's words here;
        // the helper stages run on clones), so snapshot the latches,
        // clear the adjudication inputs, and at exit convert whatever
        // the stage raised into the element's own (output, status) —
        // GNU's element child dies on its expansion error
        // (execute_cmd.c:2620 execute_pipeline -> execute_simple_command
        // -> subst.c:11229 expand_word_internal -> expand_word_error ->
        // jump_to_top_level(DISCARD)) with the class's pre-set status
        // and no output, and the parent never learns it happened.
        // command_expansion_failed is snapshot/restore only: it gates
        // the PARENT's ERR-trap adjudication, which an element's
        // failure must not suppress.
        let saved_discard = self.snapshot_discard_latches();
        self.parameter_assignment_failure.set(false);
        self.parameter_assignment_failure_prev_status.set(None);
        self.evalerror_failglob_pending.set(false);
        self.evalerror_pending.set(false);
        self.evalerror_exit_toomany_pending.set(false);
        // rubash#3499: the bad-substitution verdict is cleared with the
        // rest of the family (the element starts clean, like GNU's
        // forked child). The print budget is NOT cleared: a speculative
        // attempt may already have printed this element's diagnostic,
        // and the re-expansion below must not print it again.
        let stage_bad_sub_reported_before = self.shell_state.bad_substitution_reported.get();
        self.shell_state.parameter_bad_substitution.set(false);
        self.shell_state.bad_substitution_discard_only.set(false);
        self.pipeline_stage_bad_substitution_discarded.set(false);
        let saved_stage_word_memo = self.pipeline_stage_word_memo.replace(Some(HashMap::new()));
        // rubash#3605: GNU's element child ORs the async-stdin flag
        // with its own pipe-fed fd 0 (execute_cmd.c:4570,
        // `stdin_redir |= (pipe_in != NO_PIPE)`, in the forked element
        // before its inner dispatch) — a pipe-fed element's `cmd &`
        // then inherits the pipe instead of taking the /dev/null arm
        // at execute_cmd.c:2837. The stage runs in place on this
        // executor, so bracket the same verdict and restore below.
        // Stage 0 reads the shell's fd 0 (pipe_in == NO_PIPE ->
        // stdin_is_pipe false); the lastpipe element never reaches
        // here — GNU dispatches it with prev == NO_PIPE
        // (execute_cmd.c:2725-2741), so it keeps the shell's flag.
        let saved_stdin_redir = self.shell_state.stdin_redir.get();
        if stdin_is_pipe {
            self.shell_state.stdin_redir.set(true);
        }
        // rubash#1564: the same fork containment for the VARIABLE
        // state — the one piece of child state the brackets above do
        // not cover. The stage's word expansions, classification
        // probes and inline arms run on this shared executor, so a
        // successful side-effecting expansion (`${var:=word}`,
        // `$((var=expr))`, an array-element bind) would otherwise
        // stay bound in the parent after the pipeline. Snapshot both
        // stores before the stage (gated on expansion-bearing text so
        // literal stages pay nothing) and restore them in the funnel
        // below; the stage's own execution — including the child
        // environment an external element spawns with — still sees
        // the binds, exactly like GNU's forked element.
        let saved_stage_variables = self.snapshot_spec_env(command);
        // GNU forks a <( ) / >( ) child while expanding the pipeline
        // element's words inside that element's subshell (subst.c
        // process_substitute, execute_cmd.c). The builtin/function/external
        // stage helpers each run their own materialization, but the inline
        // arms below consume command.words directly, so a procsub argument
        // there survived as a literal path (issue #113:
        // `cat <(echo ps) | grep -q ps`). Run the shared materialization
        // here so every stage form sees real paths; the helpers' own
        // materialization calls are no-ops on the rewritten node.
        // GNU gives every pipeline stage the pipe as its fd 0. Stage helpers
        // and external stages already receive it through FUNCTION_STDIN;
        // expose it the same way while the inline arms run so fd-alias
        // redirections like `cat < /dev/stdin` (niubash#118) resolve to the
        // stage input instead of the process's own stdin handle.
        // rubash#1902: the fd-0 stage-pipe fact rides the same
        // save/restore bracket (see the mirror installation below).
        let old_stage_pipe_fact = self.shell_state.env_vars.get(FD0_STAGE_PIPE).cloned();
        let old_stdin = self.shell_state.env_vars.get(FUNCTION_STDIN).cloned();
        let old_stdin_offset = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .cloned();
        // rubash#761: a streaming tail reads fd 0 directly (a real OS pipe
        // bound by `execute_external_prefix_streaming_tail`), so the
        // FUNCTION_STDIN mirror must stay ABSENT — a present mirror (even an
        // empty one) short-circuits `read` back to the buffered channel and
        // it would see EOF instead of the producer's stream
        // (read_io.rs:361-363).
        // rubash#1873: the same absence for a stage-0 element whose fd 0
        // is the shell's live fd 0 (live_stdin, classified by the
        // drivers): its readers must reach the fd-table transports, not
        // an empty payload mirror.
        let streaming_stdin = self.pipeline_stdin_stream.is_some();
        // The staged mirror IS the stage's fd 0. GNU execute_cmd.c
        // execute_pipeline forks every element and do_piping
        // (execute_cmd.c:6373, `if (pipe_in) dup2 (pipe_in, 0)`) replaces
        // the forked element's fd 0 with the inter-stage pipe; an element
        // whose fd 0 is a staged payload (heredoc, here-string, its own
        // `< file`) gets the same replacement from its own
        // do_redirections. A PERSISTENT shell binding must not leak into
        // the stage: after `exec 0</dev/null` (trap_exec.rs
        // execute_stdio_only_exec_redirect binds fd-table slot 0
        // persistently) or an enclosing `while read; done < file` stream
        // bind (command_input_scope.rs bind_command_fd0_input), every
        // stage consumer that judges fd 0 from the fd table (read_io.rs's
        // fd-0 File arm, external_setup.rs apply_external_stdin_redirect's
        // inherit arm) read the binding instead of the pipe payload staged
        // in FUNCTION_STDIN. Clear the slot for the stage's duration so
        // the staged mirror governs — the same shape the streaming tail
        // uses when it binds the tail pipe onto fd 0
        // (execute_external_prefix_streaming_tail) — and restore the
        // snapshot in the unwind below: the dup2 happens in GNU's forked
        // child, so the parent's descriptor survives the pipeline.
        let saved_stage_fd0 = if streaming_stdin || live_stdin {
            self.shell_state.env_vars.remove(FUNCTION_STDIN);
            self.shell_state.env_vars.remove(FUNCTION_STDIN_OFFSET);
            None
        } else {
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN.to_string(), input.to_string());
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
            // rubash#1902: the staged mirror IS the stage's fd 0 and the
            // fd-table slot is cleared below, so the fd-fact sync has no
            // entry to classify — record what the mirror stands for.
            // When the mirror carries an upstream stage's payload (or a
            // text-production payload: heredoc / here-string / procsub,
            // all pipes in GNU) fd 0 is the pipe; the inherit arm instead
            // hands the element the ambient fd 0 itself, whose fact an
            // outer stage's installation (or no installation) already
            // states, so it is left untouched.
            if !stdin_inherit {
                self.shell_state
                    .env_vars
                    .insert(FD0_STAGE_PIPE.to_string(), "1".to_string());
            }
            Some(self.fd_table.entries.remove(&0))
        };
        self.pipeline_stdin_consumed.set(None);
        let result = if command_has_pipeline_process_substitution(command) {
            // The substitution child inherits the stage's stdin — the
            // upstream pipe — so expose the captured input while the
            // substitution sources run.
            let old_stdin = self.shell_state.env_vars.get(FUNCTION_STDIN).cloned();
            let old_stdin_offset = self
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN_OFFSET)
                .cloned();
            if !streaming_stdin && !live_stdin {
                self.shell_state
                    .env_vars
                    .insert(FUNCTION_STDIN.to_string(), input.to_string());
                self.shell_state
                    .env_vars
                    .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
            }
            let materialized = self.command_with_process_substitution_files(command);
            restore_optional_env_var(&mut self.shell_state.env_vars, FUNCTION_STDIN, old_stdin);
            restore_optional_env_var(
                &mut self.shell_state.env_vars,
                FUNCTION_STDIN_OFFSET,
                old_stdin_offset,
            );
            match materialized {
                Ok((materialized, process_substitutions)) => {
                    // rubash#2184: materialization rewrites a redirect-
                    // position `>(...)` target into an empty carrier
                    // path, but the stage runners capture the stage's
                    // streams as strings and leave placement to the
                    // driver loop's routing walk — which re-resolves
                    // the ORIGINAL node's redirects, so the payload
                    // lands in a literal file named after the raw
                    // `>(...)` text while the consumer (spawned by
                    // finish below) reads the still-empty carrier.
                    // GNU connects the element's redirected fd straight
                    // to the substitution pipe (subst.c process_
                    // substitute; execute_cmd.c execute_pipeline runs
                    // each element with its own redirects applied), so
                    // when a redirect target was rewritten into a
                    // carrier, route the captured streams here, through
                    // the MATERIALIZED node's redirect state, before
                    // finish spawns the consumer, and mark the stage
                    // pre-wired so the driver skips its own walk.
                    let redirect_carrier =
                        stage_redirect_rewritten_to_carrier(command, &materialized);
                    let mut inner = self.execute_pipeline_stage_inner(
                        &materialized,
                        input,
                        stdin_inherit,
                        streaming_stdin,
                        live_stdin,
                        stdin_is_pipe,
                    );
                    // A stage whose runner already placed its streams
                    // itself — a function stage applying redirects to
                    // its fd table, an external stage on the shared-
                    // file arm — claims so via pipeline_stage_fds_pre_
                    // wired; its carrier already holds the payload and
                    // the captured strings are empty, so routing them
                    // would only truncate the carrier back to empty.
                    // Compound stages place their streams inside their
                    // stage subshell the same way and are likewise out
                    // of the routing population — the driver loop's
                    // routing walk skips exactly this same set.
                    if redirect_carrier
                        && !self.pipeline_stage_fds_pre_wired.get()
                        && !self.pipeline_stage_bad_substitution_discarded.get()
                        && !command_is_compound_pipeline_stage(command)
                    {
                        inner = match inner {
                            Ok(Some((mut output, mut stderr, mut status))) => {
                                match self.route_pipeline_stage_streams(
                                    &materialized,
                                    &mut output,
                                    &mut stderr,
                                    &mut status,
                                ) {
                                    Ok(true) => {
                                        self.pipeline_stage_fds_pre_wired.set(true);
                                        Ok(Some((output, stderr, status)))
                                    }
                                    Ok(false) => Ok(Some((output, stderr, status))),
                                    Err(error) => Err(error),
                                }
                            }
                            other => other,
                        };
                    }
                    match self.finish_process_substitutions(process_substitutions) {
                        Err(error) => Err(error),
                        Ok(()) => inner,
                    }
                }
                Err(error) => Err(error),
            }
        } else {
            self.execute_pipeline_stage_inner(
                command,
                input,
                stdin_inherit,
                streaming_stdin,
                live_stdin,
                stdin_is_pipe,
            )
        };
        self.pipeline_stage_word_memo.replace(saved_stage_word_memo);
        // Restore the parent's job table (rubash#1349 swap above).
        if let Some(saved) = saved_job_table {
            self.shell_state.job_table = saved;
        }
        // Restore the ambient fd-0 binding the stage replaced: GNU's
        // do_piping dup2 ran in the forked element, so the parent shell
        // keeps its own descriptor after the pipeline (redir.c RX_ACTIVE
        // persistence for `exec 0<target`).
        if let Some(saved) = saved_stage_fd0 {
            match saved {
                Some(entry) => {
                    self.fd_table.entries.insert(0, entry);
                }
                None => {
                    self.fd_table.entries.remove(&0);
                }
            }
        }
        // Inline stage arms that ran on `self` consumed FUNCTION_STDIN
        // directly; subshell/child stages report through the cell. Whichever
        // is missing falls back to the cursor visible here.
        if self.pipeline_stdin_consumed.get().is_none() {
            let measured = self
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN_OFFSET)
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            self.pipeline_stdin_consumed.set(Some(measured));
        }
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            FD0_STAGE_PIPE,
            old_stage_pipe_fact,
        );
        restore_optional_env_var(&mut self.shell_state.env_vars, FUNCTION_STDIN, old_stdin);
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            FUNCTION_STDIN_OFFSET,
            old_stdin_offset,
        );
        // rubash#1564: roll the stage's variable side effects back
        // (after the FUNCTION_STDIN bookkeeping above has read and
        // restored its own mirror entries in the stage's table).
        self.restore_spec_variables(saved_stage_variables);
        // rubash#3605: the element's stdin_redir verdict dies with it.
        self.shell_state.stdin_redir.set(saved_stdin_redir);
        self.shell_state.random_state.restore_state(&saved_random);
        // rubash#2438: the element's login reset dies with the element.
        self.shell_state
            .subshell_login_cleared
            .set(saved_login_cleared);
        // rubash#2487: the element's job-control erasure dies with it.
        self.shell_state.job_control.set(saved_job_control);
        // rubash#2694: the element's process-umask changes die with it.
        if let Some(mask) = saved_process_umask {
            crate::builtins::umask::apply_process_umask(mask);
        }
        // rubash#2636: the element's process-rlimit changes die with
        // it too.
        if let Some(rlimits) = &saved_process_rlimits {
            crate::builtins::ulimit::apply_process_rlimits(rlimits);
        }
        self.emulated_child_depth
            .set(self.emulated_child_depth.get() - 1);
        crate::builtins::ulimit::emulated_cells_restore(
            &mut self.shell_state.env_vars,
            &saved_ulimit_cells,
        );
        // rubash#4445: the stage's trap bookkeeping dies with it —
        // drop any trap-family keys the element created (including
        // the reset markers added at entry) and put the entry state
        // back, so neither a locally installed trap nor the reset
        // marking leaks into the parent.
        let element_trap_keys: Vec<String> = self
            .shell_state
            .env_vars
            .keys()
            .filter(|key| {
                key.starts_with(crate::builtins::trap::TRAP_PREFIX)
                    || key.as_str() == crate::builtins::trap::TRAP_LIST
            })
            .cloned()
            .collect();
        for key in element_trap_keys {
            if !saved_trap_family.iter().any(|(saved, _)| saved == &key) {
                self.shell_state.env_vars.remove(&key);
            }
        }
        for (key, value) in saved_trap_family {
            match value {
                Some(value) => {
                    self.shell_state.env_vars.insert(key, value);
                }
                None => {
                    self.shell_state.env_vars.remove(&key);
                }
            }
        }
        // rubash#2126: the stage's dispatches stay inside the element.
        self.shell_state.last_dispatch_was_eval_or_source = saved_dispatch_tracker;
        self.shell_state.this_builtin_class = saved_builtin_classes.0;
        self.shell_state.last_builtin_class = saved_builtin_classes.1;
        // rubash#1540: harvest the DISCARD latches this stage raised
        // (they were cleared at entry), then restore the entry state so
        // nothing leaks to the parent. The arithmetic verdict delta is
        // read before restore_arithmetic_error_flags puts the entry
        // values back.
        let stage_param_assign_failed = self.parameter_assignment_failure.get();
        let stage_param_assign_prev = self.parameter_assignment_failure_prev_status.get();
        let stage_failglob_failed = self.evalerror_failglob_pending.get();
        let stage_toomany_raised = self.evalerror_exit_toomany_pending.get();
        let stage_arith_failed = (self.shell_state.arithmetic_fatal_error.get() && !saved.2)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !saved.1);
        // rubash#3499: a bad substitution raised while expanding this
        // element's words (GNU subst.c:10277-10288 expand_word_error ->
        // DISCARD, pre-set status 1, no output). Read before the
        // restore below: the verdict was cleared at entry, so a set
        // value here is this element's own failure — including one a
        // speculative attempt raised and the sequential re-expansion
        // re-raised silently under the held print budget. Unlike the
        // arithmetic delta above this is set-at-exit, not a delta:
        // the re-raised verdict is indistinguishable from the held
        // one, and a held verdict always belongs to this element's
        // own words (the driver restores the family before the loop,
        // so no earlier element's verdict can be standing here).
        let stage_bad_sub = self.shell_state.parameter_bad_substitution.get();
        self.restore_discard_latches(&saved_discard);
        if stage_bad_sub {
            // The harvest below consumes the verdict, so the print
            // budget for this diagnostic is spent with it (the
            // restore above put the entry verdict back; a raised
            // verdict must not leak to the parent).
            self.shell_state.parameter_bad_substitution.set(false);
            self.shell_state.bad_substitution_reported.set(false);
            self.shell_state.bad_substitution_discard_only.set(false);
        } else if saved_discard.7 {
            // The inner consumed a verdict it inherited: the
            // diagnostic that verdict carried is spent, so the print
            // budget dies with it instead of being restored.
            self.shell_state.bad_substitution_reported.set(false);
        } else {
            self.shell_state
                .bad_substitution_reported
                .set(stage_bad_sub_reported_before);
        }
        let nounset_hit = self.restore_arithmetic_error_flags(&saved);
        match result {
            Ok(Some((output, stderr, _status))) if nounset_hit => {
                // The stage re-raised (or consumed) the unbound-variable
                // error; clear the expansion-error latch so it does not
                // leak into the enclosing command's exit-status handling.
                self.shell_state.arithmetic_expansion_error.set(false);
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((output, stderr, 127)))
            }
            // rubash#1540/#1542: a failed `${var:=word}` bind raised
            // while expanding this element's words on the shared
            // executor. GNU's element child prints the diagnostic from
            // inside bind_variable (variables.c err_readonly ->
            // error.c report_error): under a live errexit flag
            // report_error exit_shells the child with the pre-bind
            // status (EXECUTION_FAILURE for 0); otherwise the DISCARD
            // keeps the pre-set EX_BADUSAGE 2 — folded to 1 when this
            // pipeline itself runs inside a command-substitution body
            // (the parse_and_execute catch, builtins/evalstring.c:
            // 423-426). The element produces no output.
            Ok(Some((_, stderr, _))) if stage_param_assign_failed => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                let code =
                    self.param_assign_discard_status(2, stage_param_assign_prev.unwrap_or(0));
                Ok(Some((String::new(), stderr, code)))
            }
            // rubash#1540: an arithmetic expansion error in the
            // element's words — the pre-set status is EXECUTION_FAILURE
            // (subst.c:4295-4296 set_exit_status before the DISCARD),
            // and the failed expansion's empty product must not run.
            Ok(Some((_, stderr, _))) if stage_arith_failed => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((String::new(), stderr, 1)))
            }
            // rubash#1540: a failglob failure in the element's words —
            // subst.c failglob_error -> expand_word_error (DISCARD)
            // with the pre-set status 1, no output.
            Ok(Some((_, stderr, _))) if stage_failglob_failed => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((String::new(), stderr, 1)))
            }
            // rubash#3499: a bad substitution in the element's words —
            // subst.c:10277-10288 expand_word_error (DISCARD) with the
            // pre-set status 1, no output. The diagnostic already
            // printed once during the element's expansion (through the
            // ambient fd 2, never the stage's captured stderr), so the
            // captured stderr here holds only the doomed run's own
            // noise — a `""` argv's filename error, a usage error on
            // the dropped argv — and is discarded with the output. A
            // pipeline element is a forked child, so even POSIX mode
            // contains the jump at execute_cmd.c:1811 and exits 1 —
            // the plain 1 here, not the top-level fatal mapping.
            // GNU runs expand_words before do_redirections, so the
            // element's redirects never apply: flag the discard so
            // the driver's routing walk does not materialize them
            // (a `>file` would otherwise be created).
            Ok(Some((_, _, _))) if stage_bad_sub => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((String::new(), String::new(), 1)))
            }
            // rubash#1540: a no_args DISCARD (break/continue/exit/
            // return with too many arguments) raised by an inline stage
            // arm on this executor — inside the forked element the
            // execute_subshell_builtin_or_function trampoline
            // (execute_cmd.c) converts it to subshell_exit(1). Helper
            // stages running on clones fold at their own harvest.
            Ok(Some((output, stderr, _))) if stage_toomany_raised => Ok(Some((output, stderr, 1))),
            other => other,
        }
    }

    /// rubash#3456: fold a fatal arithmetic error raised while composing
    /// a pipeline element's prefix assignments into the element's
    /// status. `before` is the arithmetic-flag snapshot taken before the
    /// composing region (see `snapshot_arithmetic_error_flags`); returns
    /// `Some(1)` when the region newly raised a fatal arithmetic error —
    /// including a `set -u` unbound variable inside `$(( ))`, whose GNU
    /// element status is 1, not 127 — and `None` otherwise. On `Some`,
    /// the flags are restored to `before`: the diagnostic was already
    /// printed exactly once by the expansion itself, and the status
    /// carries the verdict, so no latch may leak into the next command
    /// (the concurrent spawners have no stage wrapper to restore them).
    /// The expansion-failed latch is set so no ERR trap fires for a
    /// stage that never ran.
    pub(in crate::executor) fn take_prefix_arith_failure(
        &mut self,
        before: &(
            bool,
            bool,
            bool,
            bool,
            Option<crate::executor::arithmetic::ArithmeticErrorCategory>,
        ),
    ) -> Option<i32> {
        let nounset_hit = self.shell_state.arithmetic_nounset_error.get() && !before.3;
        let fatal_hit = (self.shell_state.arithmetic_expansion_error.get() && !before.0)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !before.1)
            || (self.shell_state.arithmetic_fatal_error.get() && !before.2);
        if !nounset_hit && !fatal_hit {
            return None;
        }
        self.restore_arithmetic_error_flags(before);
        self.command_expansion_failed.set(true);
        Some(1)
    }

    /// rubash#3456: the sequential-external-stage variant of
    /// `take_prefix_arith_failure`. The host channel
    /// (`invoke_host_external_command`) already expanded this prefix
    /// once with the non-consuming `expand_assignment_value_with_raw`
    /// before the sequential stage's own composition loop, so a
    /// snapshot-delta taken here would miss the failure — the flags
    /// were already set on entry. The three arithmetic flags are
    /// therefore read absolutely: between the stage's post-scan
    /// adjudication (which returns early on a fatal word error) and
    /// this loop, only the prefix expansion can set them, and a set
    /// flag means GNU discards the element whether the failure came
    /// from the prefix or (hypothetically) a re-expanded word. The
    /// nounset flag still uses the delta: a word-scan nounset is the
    /// words' own failure, adjudicated by the wrapper, not the prefix's.
    pub(in crate::executor) fn take_prefix_arith_failure_absolute(
        &mut self,
        before: &(
            bool,
            bool,
            bool,
            bool,
            Option<crate::executor::arithmetic::ArithmeticErrorCategory>,
        ),
    ) -> Option<i32> {
        let nounset_hit = self.shell_state.arithmetic_nounset_error.get() && !before.3;
        let fatal_hit = self.shell_state.arithmetic_expansion_error.get()
            || self.shell_state.arithmetic_nonfatal_error.get()
            || self.shell_state.arithmetic_fatal_error.get();
        if !nounset_hit && !fatal_hit {
            return None;
        }
        self.restore_arithmetic_error_flags(before);
        self.command_expansion_failed.set(true);
        Some(1)
    }

    /// rubash#3456: probe a pipeline element's prefix assignments for a
    /// fatal arithmetic expansion error, without binding anything. GNU
    /// expands the assignments during expand_words, before dispatch
    /// (subst.c expand_word_list_internal -> assign_in_env): a fatal
    /// `$(( ))` error prints once and discards the whole element with
    /// status 1. The inline slot arms below never expand the assignments
    /// at all, so `x=$((1/0)) echo hi | cat` ran echo with status 0 and
    /// no diagnostic. Expand each RHS once here — the diagnostic prints
    /// once through the expansion itself — and return the discard status
    /// (`Some(1)`); `None` when the prefix expands clean. Expansion
    /// stops at the first failure, matching GNU's DISCARD mid-expansion.
    /// The probe runs on the shared executor, so every variable write it
    /// performs is rolled back afterwards: GNU ran the expansion in the
    /// forked child and the parent never sees it. The expanded VALUES
    /// are discarded — the inline arms expand their arguments against
    /// the outer environment, exactly as GNU expands the command's words
    /// before the prefix binds. Only call where the stage has committed
    /// to an inline arm: the builtin/function/external routes expand the
    /// prefix themselves, and a probe there would print the diagnostic a
    /// second time.
    pub(in crate::executor) fn pipeline_prefix_arith_status(
        &mut self,
        command: &CommandNode,
    ) -> Option<i32> {
        if command.assignments.is_empty() {
            return None;
        }
        let saved_env_vars = self.shell_state.env_vars.clone();
        let saved_variables = self.shell_state.variables.clone();
        let saved_exit_code = self.exit_code;
        let arith_before = self.snapshot_arithmetic_error_flags();
        let raws_aligned = command.assignment_raws.len() == command.assignments.len();
        let mut status = None;
        for (index, (name, value)) in command.assignments.iter().enumerate() {
            let raw = raws_aligned
                .then(|| command.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            let result = self.expand_assignment_value_result_with_raw(name, value, raw);
            // A `set -u` unbound variable inside `$(( ))` is reported
            // through arithmetic_nounset_error, which the _result_
            // variant does not consume — and it also sets
            // arithmetic_error, so test it first. Only a flag newly set
            // by THIS rhs counts: a stale flag from the word scan is the
            // words' own failure, adjudicated by the wrapper.
            if self.shell_state.arithmetic_nounset_error.get() && !arith_before.3 {
                self.shell_state.arithmetic_nounset_error.set(false);
                status = Some(1);
                break;
            }
            if result.arithmetic_error || result.arithmetic_nonfatal_error {
                status = Some(1);
                break;
            }
        }
        // Roll back the probe's writes (GNU ran this expansion in the
        // forked child) and restore the arithmetic flags to the
        // pre-probe snapshot — the verdict is carried by `status`, and
        // no probe latch may leak into the stage or the next command.
        self.shell_state.env_vars = saved_env_vars;
        self.shell_state.variables = saved_variables;
        self.exit_code = saved_exit_code;
        self.restore_arithmetic_error_flags(&arith_before);
        if status.is_some() {
            self.command_expansion_failed.set(true);
        }
        status
    }

    fn execute_pipeline_stage_inner(
        &mut self,
        command: &CommandNode,
        input: &str,
        stdin_inherit: bool,
        streaming_stdin: bool,
        live_stdin: bool,
        stdin_is_pipe: bool,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        // rubash#3324: an inline arm records its ordered output
        // chunks here for the driver's merge (see the field doc); a
        // stage that records none must not inherit the previous
        // stage's log, so clear it up front. This is the single
        // dispatch point for the slot arms (the outer wrapper and
        // the redirect-carrier path both come through here).
        self.pipeline_stage_ordered_chunks.borrow_mut().take();
        // rubash#1540: entry snapshot for the post-scan adjudication
        // below — the no-fields scan expands every word with the full
        // walker, and the arithmetic verdict flags / brace latch it
        // may raise are delta-checked there (the wrapper owns the
        // restore side).
        let inner_saved_arith = self.snapshot_arithmetic_error_flags();
        let inner_saved_no_closing_brace = self.no_closing_brace_failure.get();
        // rubash#3499: entry value for the delta adjudication below
        // (same shape as the no-closing-brace latch).
        let inner_saved_bad_substitution = self.shell_state.parameter_bad_substitution.get();
        if let Some(time_command) = &command.time_command {
            let started = time_command_started();
            let Some((output, stderr, status)) = self.execute_pipeline_stage(
                &time_command.command,
                input,
                false,
                live_stdin,
                stdin_is_pipe,
            )?
            else {
                return Ok(None);
            };
            if self.defer_stage_time_report {
                // Element 0 of a pipeline: GNU's `time`/`!` bind to the
                // whole pipeline, so neither print nor invert here — the
                // pipeline executor owns both (rubash#1263).
                self.pending_stage_time_report = Some((started, time_command.posix_format));
                return Ok(Some((output, stderr, status)));
            }
            self.print_time_shell(time_command.posix_format, started);
            let status = if time_command.inverted {
                invert_exit_status(status)
            } else {
                status
            };
            return Ok(Some((output, stderr, status)));
        }

        if command_is_compound_pipeline_stage(command) {
            return self
                .execute_compound_pipeline_stage(
                    command,
                    input,
                    streaming_stdin,
                    live_stdin,
                    stdin_is_pipe,
                )
                .map(Some);
        }

        // rubash#1568: an element that is entirely assignment words
        // is an assignment STATEMENT in the element's subshell (GNU
        // execute_simple_command's WORDS==0 arm in the forked child):
        // every word binds there permanently and nothing leaks to
        // the parent. The compound route supplies the subshell
        // isolation and capture plumbing; the clone's own funnel
        // runs the mixed-statement arm.
        if mixed_assignment_statement_admission(command) {
            return self
                .execute_compound_pipeline_stage(
                    command,
                    input,
                    streaming_stdin,
                    live_stdin,
                    stdin_is_pipe,
                )
                .map(Some);
        }

        // rubash#1568: the pipeline-level strip covers the common
        // routes; a `time`-wrapped element reaches this point with
        // its prefix intact (the time arm above re-dispatches the
        // inner command), so apply the same strip here. Diagnostics
        // route to the ambient fd 2, matching the expansion-error
        // checks below (GNU reports them during the element's word
        // expansion, before its own redirections apply).
        let stage_stripped;
        let command =
            if !command.words.is_empty() && command_word_is_array_element_assignment(command, 0) {
                let (stripped, diagnostics) =
                    self.strip_invalid_env_assignment_prefixes_collecting(command);
                for line in &diagnostics {
                    self.write_default_stderr(line.as_bytes())?;
                }
                stage_stripped = stripped;
                &stage_stripped
            } else {
                command
            };

        // GNU execute_cmd.c:4617 expand_words runs BEFORE the element's own
        // do_redirections (execute_builtin_or_function execute_cmd.c:5606),
        // so a word-expansion diagnostic (`${x?word}`, bad substitution)
        // writes to the element's ambient fd 2 — the real stderr for a
        // top-level pipeline — never through the command's own `2>&1`.
        // Stage helpers expand words via expand_command_word which would
        // silently substitute the `${x?word}` error word, so run the same
        // expansion-error check the top-level command path runs first.
        if let Some((name, message, status)) = self.parameter_expansion_error(command) {
            let line = format!("{}{}: {}\n", self.diagnostic_prefix(), name, message);
            self.write_default_stderr(line.as_bytes())?;
            let code = if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                // subst.c:10416-10418/11032-11034: interactive_shell takes
                // the error branch (DISCARD) — the pipeline is abandoned
                // with status 1 and the session keeps reading.
                if self.expansion_error_is_interactive_discard() {
                    self.note_unit_expansion_error_discard();
                    1
                } else {
                    self.expansion_fatal_status()
                }
            } else if status == 2 {
                // rubash#2556: status 2 here is the EX_BADUSAGE DISCARD
                // class (subst.c:8164 pre-set + bash_variable_assignment_
                // error) — the one gate status a parse_and_execute catch
                // folds (builtins/evalstring.c:423-450: `-c`, eval, and
                // comsub-body catches fold to EXECUTION_FAILURE, while
                // the script reader_loop, eval.c:111-118, preserves 2).
                // The gate returns before the stage runs, so the stage
                // wrapper's latch tail never sees this bind; fold here
                // with the same function and prev-status semantics it
                // uses, or an inline/builtin/external element keeps 2
                // under `-c`/eval where GNU gives 1 (oracle-verified
                // across all three routes). Other gate statuses are
                // frame-independent (1 stays 1) and untouched.
                self.param_assign_discard_status(2, self.exit_code)
            } else {
                status
            };
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), code)));
        }

        // Same gate for the element's heredoc bodies and here-string word:
        // GNU applies do_redirections inside the element's forked child
        // (execute_cmd.c:5606/5884), so a nounset unbound variable in a
        // `<<<` word or heredoc body reports and kills only the element —
        // the top-level command path runs this check
        // (parameter_heredoc_expansion_error, command_execute.rs), but the
        // stage path skipped it, so `cat <<< prefix$p | wc -w` silently
        // expanded `$p` to empty (rubash#1130).
        if let Some((name, message, status)) = self.parameter_heredoc_expansion_error(command) {
            let line = format!("{}{}: {}\n", self.diagnostic_prefix(), name, message);
            self.write_default_stderr(line.as_bytes())?;
            let code = if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                if self.expansion_error_is_interactive_discard() {
                    self.note_unit_expansion_error_discard();
                    1
                } else {
                    self.expansion_fatal_status()
                }
            } else if status == 2 {
                // rubash#2556: same EX_BADUSAGE DISCARD fold as the word
                // gate above — a `:=` bad-subscript bind in a here-string
                // or heredoc body is the same bind class, and its element
                // status folds at a parse_and_execute catch identically.
                self.param_assign_discard_status(2, self.exit_code)
            } else {
                status
            };
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), code)));
        }

        // GNU runs brace expansion exactly ONCE per word, inside
        // expand_word_internal (subst.c:11229 -> braces.c brace_expand),
        // reached from this stage through the per-word machinery below
        // (split_pipeline_stage_command_word's expand_command_word for the
        // head, expand_pipeline_stage_arg_words for the arguments). The
        // text-level pre-pass this port used to pay here rewrote `words`
        // while leaving `word_metadata` on the pre-expansion word, so the
        // per-word expansion re-ran braces from the stale raw and
        // duplicated the tail fields (`printf 'x\n' | printf '%s\n' {a,b}`
        // printed a, b, b), and for a quoted-brace word (`'{a,b}'{c,d}`)
        // the rewritten field lost the quote state only the raw carries.
        let command = self.split_pipeline_stage_command_word(command);
        let command = &command;
        let Some(name) = command.words.first().map(String::as_str) else {
            return self
                .execute_compound_pipeline_stage(
                    command,
                    input,
                    streaming_stdin,
                    live_stdin,
                    stdin_is_pipe,
                )
                .map(Some);
        };

        // GNU execute_simple_command (execute_cmd.c:4617): expand_words
        // runs BEFORE do_redirections (execute_cmd.c:5518/5606). Every
        // word of the pipeline element is expanded once into the
        // stage-scoped memo (`pipeline_stage_word_memo`) here:
        // - word-expansion side effects (`$((x=5))`, `${x:=5}`, comsubs)
        //   take effect before redirect targets (`2>$x`) are expanded
        //   (rubash#4313);
        // - word-expansion failures (`$((8#8))`, `set -u` nounset,
        //   bad substitution, readonly/bad-subscript assignment,
        //   failglob) discard the element BEFORE the redirect preflight
        //   opens or creates any target file (rubash#4305, rubash#4312);
        // - downstream stage routes consume the memoized expansion so
        //   command substitutions never run twice (rubash#4311).
        let mut stage_expands_to_no_fields = !command.words.is_empty();
        for (index, word) in command.words.iter().enumerate() {
            if self.shell_state.parameter_bad_substitution.get()
                || self.parameter_assignment_failure.get()
                || (self.shell_state.arithmetic_fatal_error.get() && !inner_saved_arith.2)
                || (self.shell_state.arithmetic_nonfatal_error.get() && !inner_saved_arith.1)
                || (self.shell_state.arithmetic_nounset_error.get() && !inner_saved_arith.3)
                || (self.no_closing_brace_failure.get() && !inner_saved_no_closing_brace)
            {
                stage_expands_to_no_fields = false;
                break;
            }
            let raw = command
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str());
            if !self
                .expand_command_word(command, index, word, raw)
                .is_empty()
            {
                stage_expands_to_no_fields = false;
            }
        }

        if self.parameter_assignment_failure.get() {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            let prev = self.parameter_assignment_failure_prev_status.get();
            return Ok(Some((
                String::new(),
                String::new(),
                self.param_assign_discard_status(2, prev.unwrap_or(self.exit_code)),
            )));
        }
        if let Some((name, message)) = self.parameter_assignment_error(command) {
            let class = if matches!(message, "readonly variable" | "bad array subscript" | "") {
                2
            } else {
                1
            };
            if !message.is_empty() {
                let line = format!("{}{}: {}\n", self.error_prefix(), name, message);
                self.write_diagnostic_fd2(line.as_bytes());
            }
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((
                String::new(),
                String::new(),
                self.param_assign_discard_status(class, self.exit_code),
            )));
        }
        if self.shell_state.arithmetic_nounset_error.get() && !inner_saved_arith.3 {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 127)));
        }
        if (self.shell_state.arithmetic_fatal_error.get() && !inner_saved_arith.2)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !inner_saved_arith.1)
            || (self.no_closing_brace_failure.get() && !inner_saved_no_closing_brace)
        {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 1)));
        }
        if self.shell_state.parameter_bad_substitution.get() && !inner_saved_bad_substitution {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 1)));
        }
        if self.evalerror_failglob_pending.get() {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 1)));
        }
        for word in &command.words {
            if !crate::executor::parameter_errors::word_has_unquoted_glob_meta(word)
                || word.contains('$')
                || word.contains('`')
            {
                continue;
            }
            if let glob::PathnameExpansion::Fail(pattern) = glob::pathname_expand_word(
                word,
                &self.shell_state.env_vars,
                &self.shell_state.cwd,
                &self.open_fds(),
            ) {
                if !self.evalerror_failglob_pending.replace(true) {
                    self.report_failglob(&pattern);
                }
                self.pipeline_stage_bad_substitution_discarded.set(true);
                return Ok(Some((String::new(), String::new(), 1)));
            }
        }

        // Bash applies a pipeline element's redirections before running the
        // command (redir.c do_redirection_internal runs for every command, and
        // the dup arms report failures through the already-redirected fd2).
        let saved_capture = crate::executor::shell_options::begin_stdout_capture();
        let settle_superseded_net_outputs =
            self.superseded_net_output_settlement_applies(command, true);
        let stage_has_varfd = super::redirection::command_has_dynamic_fd_var_redirects(command);
        let writes_mark = Self::scan_pending_writes_mark();
        if stage_has_varfd {
            let fd_var_walk_undoable = self.fd_var_walk_undoable(command);
            match self.apply_dynamic_fd_var_redirects(command, true, fd_var_walk_undoable) {
                Ok(false) => {}
                Ok(true) => {
                    self.undo_child_fd_var_redirects();
                    Self::scan_pending_writes_rollback(writes_mark);
                    self.pipeline_stage_fds_pre_wired.set(true);
                    let captured = crate::executor::shell_options::take_stdout_capture();
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Ok(Some((
                        crate::executor::substitution_metadata::bytes_to_shell_text(&captured),
                        String::new(),
                        1,
                    )));
                }
                Err(error) => {
                    Self::scan_pending_writes_rollback(writes_mark);
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Err(error);
                }
            }
        }
        let stage_redirect_rejected =
            match self.reject_invalid_redirects(command, settle_superseded_net_outputs, false) {
                Ok(rejected) => rejected,
                Err(error) => {
                    if stage_has_varfd {
                        self.undo_child_fd_var_redirects();
                    }
                    Self::scan_pending_writes_rollback(writes_mark);
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Err(error);
                }
            };
        if stage_has_varfd {
            self.undo_child_fd_var_redirects();
        }
        Self::scan_pending_writes_rollback(writes_mark);
        if stage_redirect_rejected.is_some() {
            self.pipeline_stage_fds_pre_wired.set(true);
            let captured = crate::executor::shell_options::take_stdout_capture();
            crate::executor::shell_options::restore_stdout_capture(saved_capture);
            return Ok(Some((
                crate::executor::substitution_metadata::bytes_to_shell_text(&captured),
                String::new(),
                1,
            )));
        }
        let (stage_output_redirect_failed, mut stage_preopened) =
            match self.pipeline_stage_output_redirect_fails_with_preopened(command) {
                Ok(pair) => pair,
                Err(error) => {
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Err(error);
                }
            };
        self.park_preopened_redirects(command, &stage_preopened);
        if stage_output_redirect_failed {
            self.pipeline_stage_fds_pre_wired.set(true);
            let captured = crate::executor::shell_options::take_stdout_capture();
            crate::executor::shell_options::restore_stdout_capture(saved_capture);
            return Ok(Some((
                crate::executor::substitution_metadata::bytes_to_shell_text(&captured),
                String::new(),
                1,
            )));
        }
        crate::executor::shell_options::restore_stdout_capture(saved_capture);

        if let Some(restricted) = self.restricted_command_error(command, name) {
            self.pipeline_stage_restricted_refused.set(true);
            return Ok(Some((String::new(), restricted, 1)));
        }

        if stage_expands_to_no_fields {
            return Ok(Some((String::new(), String::new(), 0)));
        }

        // GNU execute_cmd.c:4649 (execute_simple_command): every pipeline
        // element is a simple command in its own forked subshell, and its
        // xtrace line (indirection_level_string + expanded words) prints
        // right before dispatch — `false | false | false` under `set -x`
        // traces each `false` at its own line (trap3.sub). The in-process
        // stage fast path below bypasses the full command path, so trace
        // here once for every simple stage.
        if self.xtrace_enabled() {
            let prefix = self.xtrace_prefix();
            let mut trace = Vec::new();
            for line in self.xtrace_command_lines(command) {
                writeln!(trace, "{prefix}{line}").ok();
            }
            self.xtrace_write(&trace);
        }

        // GNU execute_simple_command classifies a pipeline element exactly
        // like a top-level command: special builtins first
        // (execute_cmd.c:4657-4663), then func = find_function
        // (execute_cmd.c:4674-4677) — a user-defined function shadows every
        // ordinary builtin — and only when BOTH lookups miss does
        // execute_from_filesystem (execute_cmd.c:4919-4925
        // execute_disk_command) search $PATH. execute_pipeline
        // (execute_cmd.c:2620) routes every element through that same
        // execute_command, so `date(){ echo FAKE; }; date | cat` runs the
        // function (WSL GNU 5.3.0: FAKE). The hardcoded ordinary-builtin
        // arms below and execute_builtin_pipeline_stage classify by name
        // alone and never consult the function table, and the concurrent
        // native pipelines fall back to the sequential loop for them, so
        // function-named members previously fell through to the disk
        // command (issue #587: the real date(1) ran; `t(){ ...; }; t git
        // log | wc -l` silently executed a PATH stub). Route function-named
        // elements to the function stage first, keeping
        // execute_function_command_invocation's posix special-builtin
        // exception (command_prepare.rs; GNU: in posix mode a special
        // builtin precludes find_function, execute_cmd.c:4657-4663).
        // Classification precedes the fd-0 redirect routing below:
        // GNU's find_function runs in the element's forked child
        // regardless of the element's own redirections, which the
        // chosen execution path then applies internally
        // (execute_function's do_redirections, execute_cmd.c:5606).
        // Routing a function-named element with `< file` straight to
        // the external spawner skipped the function table entirely
        // and reported the function as `command not found`
        // (rubash#1823).
        if let Some(word) = command.words.first() {
            let function_shadows = !(self.posix_mode_enabled() && is_posix_special_builtin(word))
                && self.function_name_for_command_word(word).is_some();
            if function_shadows {
                return self.execute_function_pipeline_stage(command, input, live_stdin);
            }
        }

        // GNU forks every pipeline element and applies the ELEMENT'S OWN
        // redirections in the forked child (execute_cmd.c:4617
        // execute_simple_command -> redir.c do_redirection_internal), so a
        // stage carrying an fd-0 FILE redirect (`< /dev/null`, `<> f`, `<&N`)
        // runs with its fd 0 ON THE REDIRECT TARGET — the inline builtin
        // arms below read the upstream payload instead and would drop the
        // redirect (`echo hi | cat < /dev/null` prints nothing under GNU).
        // Only a file/ReadWrite winner routes: a heredoc/here-string winner
        // IS the payload the inline arms read (initial_pipeline_input), and
        // the external spawner resolves the same winner through
        // apply_external_stdin_redirect (rubash#429 class).
        let stage_fd0_file_redirect =
            match crate::executor::shell_options::fd0_stdin_redirect_winner(command) {
                Some(crate::parser::RedirectKind::Input)
                | Some(crate::parser::RedirectKind::ReadWrite) => true,
                Some(_) => false,
                None => command.redirect_in.is_some(),
            };
        if stage_fd0_file_redirect {
            // GNU runs every element in a forked subshell and applies the
            // element's redirections there before dispatch — a BUILTIN
            // element with an fd-0 file redirect runs as the builtin with
            // its stdin on the file, not as an external child (a pipeline
            // `read x < f` is still the read builtin; routing it to the
            // external spawner reported `read: command not found` with
            // status 127 where GNU runs the builtin, rubash#525). External
            // programs keep the spawner route below.
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if !builtin_stage {
                return self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                );
            }
        }

        // rubash#3792: a NON-builtin stage whose fd-0 winner is a
        // `<&N` dup of a WRITE-only fd (`printf x | cat <&3` after
        // `exec 3>f`) cannot be served by the inline slot arms either:
        // GNU applies the element's do_redirections after do_piping
        // (execute_cmd.c:2620 execute_pipeline), so the dup replaces
        // the pipe on the element's fd 0 and the element's own reads
        // fail EBADF — the ELEMENT reports it (redir.c:1193 dup2 takes
        // no access-mode argument). The text serve declines that dup
        // by design (#2101) and the arms would fall back to the
        // upstream payload the dup already superseded. Route to the
        // external stage spawner like the file winners above: its
        // fd-0 adjudication (#2255) replays
        // apply_external_stdin_redirect, which dups the write
        // endpoint's handle into the child. Builtin stages keep the
        // stage-subshell route (their funnel binds fd 0 itself).
        if self.fd0_write_only_dup_source(command).is_some() {
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if !builtin_stage {
                return self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                );
            }
        }

        // rubash#2255: a NON-builtin stage whose own redirect list
        // binds a numbered input fd (`3<seed`, `3< <(...)`, `4<&0`)
        // cannot be served by the inline slot arms below: they run on
        // this executor against the stage's text payload and hold no
        // per-element fd table, so the binding — and every `<&N` dup
        // or /dev/fd/N operand that reads it — is silently dropped
        // (`cat 3<seed <&3 | wc -c` printed 0). GNU forks the element
        // and applies its whole ordered list in the child
        // (redir.c:237 do_redirections), so decline to the external
        // stage spawner, which applies the list through the shared
        // path (apply_external_stdin_redirect for fd 0,
        // apply_external_fd_delivery for the numbered bindings) —
        // the same decline the fd-0 file gate above makes. Builtin
        // stages keep the stage-subshell route, whose funnel binds
        // numbered fds into the clone's table; {var} entries belong
        // to the dynamic-fd applier, not this gate.
        {
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if !builtin_stage
                && command.redirects.iter().any(|redirect| {
                    redirect.fd_var.is_none()
                        && redirect.fd.is_some_and(|fd| fd >= 3)
                        && matches!(
                            redirect.kind,
                            crate::parser::RedirectKind::Input
                                | crate::parser::RedirectKind::ReadWrite
                                | crate::parser::RedirectKind::DuplicateInput
                                | crate::parser::RedirectKind::CloseInput
                        )
                })
            {
                return self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                );
            }
        }

        // rubash#2124: a builtin element carrying a /dev/tcp|udp input
        // redirect (fd-0 winner or a numbered fd) must run in the
        // stage subshell, where the simple-command funnel's bind
        // performs the open — for a net target the open IS the
        // connect (redir.c do_redirections in the element's fork,
        // execute_cmd.c:2620). The inline slot arms below apply no
        // redirections at all, so the connect silently never happened
        // (`echo hi < /dev/tcp/... | cat` connected zero times). The
        // external route above already owns non-builtin stages.
        {
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if builtin_stage {
                let has_net_input = command.redirects.iter().any(|redirect| {
                    redirect.kind == crate::parser::RedirectKind::Input
                        && !redirect.append
                        && crate::special_paths::is_net_redirect_target(
                            &self.expand_redirect_target(redirect),
                        )
                }) || command.redirect_in.as_deref().is_some_and(|redirect| {
                    redirect.kind == crate::parser::RedirectKind::Input
                        && !redirect.append
                        && crate::special_paths::is_net_redirect_target(
                            &self.expand_redirect_target(redirect),
                        )
                });
                if has_net_input {
                    return self.execute_builtin_pipeline_stage(
                        command,
                        input,
                        streaming_stdin,
                        live_stdin,
                    );
                }
            }
        }

        // rubash#815 profiler: the pipeline-stage dispatch point (GNU runs
        // every element through execute_simple_command in its forked child,
        // execute_cmd.c:2620 execute_pipeline -> 4617). Armed TENTATIVE like
        // the top-level dispatch frame: the arms that re-route through the
        // classified helpers cancel it (external stage guard, function
        // entry, the builtin stage's re-dispatch through execute_command),
        // and a pure inline fast-path arm (`echo`/`printf`/`tr`/...) is
        // confirmed as a builtin when the stage returns.
        let _profiler_stage = super::profiler::enter_prepared_command(name);
        // GNU findcmd.c search_for_command: a slash-free external name
        // runs only when it resolves — with PATH unset nothing resolves
        // (rubash#1126), and a set PATH holding no such command fails
        // identically (rubash#1545). The inline arms below that emulate
        // external programs (head, cat, sed, grep, wc, tr) must stand
        // down in both cases and let the external stage report the
        // failure. Builtin arms are unaffected.
        // The pre-check set is the registry's PIPELINE_PRECHECK
        // projection (rubash#2036 S4): the non-builtin stage claims.
        if pipeline_precheck_claims(name) && self.emulated_external_stands_down(name) {
            return self.execute_external_pipeline_stage(
                command,
                input,
                stdin_inherit,
                Some(&mut stage_preopened),
            );
        }
        // The stage arms are the registry's PIPELINE_STAGE projection
        // (rubash#2036 S4); the restricted-guard claims (`.`, cd,
        // command, exec, source) never reach this match — they were
        // judged by restricted_command_error above.
        // rubash#3456: the never-declining inline arms (echo/printf/:/false)
        // never expand the element's prefix assignments, so a fatal
        // arithmetic error there was swallowed whole. Probe the prefix
        // now — the arms below that decline to the builtin/external
        // routes probe at their own commit points instead, so a declined
        // stage is never expanded twice.
        if matches!(
            pipeline_stage_slot(name),
            Some(
                PipelineSlot::TrueColon
                    | PipelineSlot::False
                    | PipelineSlot::Echo
                    | PipelineSlot::Printf
            )
        ) {
            if let Some(status) = self.pipeline_prefix_arith_status(command) {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                return Ok(Some((String::new(), String::new(), status)));
            }
        }
        match pipeline_stage_slot(name) {
            Some(PipelineSlot::TrueColon) => Ok(Some((String::new(), String::new(), 0))),
            Some(PipelineSlot::False) => Ok(Some((String::new(), String::new(), 1))),
            Some(PipelineSlot::Echo) => {
                // rubash#1488: same variable-table locale guard as the
                // plain execute_echo path — a pipeline stage's \u/\U
                // gate must see the shell's LC_ALL, not the process env.
                let _locale_guard =
                    crate::locale::ShellLocaleGuard::new(&self.shell_state.env_vars);
                let args = self.expand_pipeline_stage_arg_words(command, 1);
                let mut output = Vec::new();
                crate::builtins::echo::write_echo_decoded(
                    args.iter().map(String::as_str),
                    &mut output,
                )?;
                // rubash#4445: the reader-less-pipe verdict for a payload
                // past the pipe capacity (see inline_slot_dead_pipe_verdict).
                if let Some((kept, stderr_line, status)) =
                    self.inline_slot_dead_pipe_verdict("echo", output.len())
                {
                    output.truncate(kept);
                    return Ok(Some((
                        crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                        stderr_line,
                        status,
                    )));
                }
                Ok(Some((
                    crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                    String::new(),
                    0,
                )))
            }
            Some(PipelineSlot::Printf) => {
                let args: Vec<String> = self.expand_pipeline_stage_arg_words(command, 1);
                let mut env_vars = self.shell_state.env_vars.clone();
                // rubash#3324: same ordered-log treatment as the Trap
                // arm below — printf interleaves its values with its
                // diagnostics (e.g. `printf '%d\n' 5 bad 7` prints 5,
                // the `bad: invalid number` diagnostic, then 0, 7), and
                // the two-Vec split loses that order.
                let mut log = super::trap_stack_builtins::OrderedOutputLog::new();
                // rubash#3453: tag printf's rendering pass boundaries
                // into the log — the driver's stream routing drops the
                // passes GNU's printf.def:819 ferror abort never
                // renders once an fd-1 write fails.
                let mut pass_boundary = log.pass_boundary_writer();
                let status = crate::builtins::printf::execute_with_io_and_store(
                    args.iter().map(String::as_str),
                    &mut env_vars,
                    None,
                    &mut log.stdout_writer(),
                    &mut log.stderr_writer(),
                    Some(&mut pass_boundary),
                )?;
                // rubash#4445: the reader-less-pipe verdict for a payload
                // past the pipe capacity (see inline_slot_dead_pipe_verdict).
                // The fold runs on the ordered log so the stream routing
                // sees the truncated fd-1 channel plus the trailing
                // diagnostic chunk, keeping every transport consistent.
                let mut status = status;
                {
                    let written: usize = log
                        .chunks()
                        .iter()
                        .filter(|(fd, _)| *fd == 1)
                        .map(|(_, bytes)| bytes.len())
                        .sum();
                    if let Some((kept, stderr_line, verdict)) =
                        self.inline_slot_dead_pipe_verdict("printf", written)
                    {
                        log.truncate_stdout_channel(kept, stderr_line.as_bytes());
                        status = verdict;
                    }
                }
                let mut output = Vec::new();
                let mut stderr = Vec::new();
                let mut chunks = Vec::new();
                let mut pass = 0u32;
                for (fd, bytes) in log.chunks().iter() {
                    if *fd == u8::MAX {
                        pass += 1;
                        continue;
                    }
                    match fd {
                        1 => output.extend_from_slice(bytes),
                        _ => stderr.extend_from_slice(bytes),
                    }
                    chunks.push((
                        *fd,
                        crate::executor::substitution_metadata::bytes_to_shell_text(bytes),
                        pass,
                    ));
                }
                *self.pipeline_stage_ordered_chunks.borrow_mut() = Some(chunks);
                Ok(Some((
                    crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                    crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
                    status,
                )))
            }
            Some(PipelineSlot::Trap) => {
                // A `trap ACTION EXIT` install as a pipeline element runs in
                // the forked subshell in GNU and fires at the element's exit
                // (execute_cmd.c:1761-1763; rubash#1104: `trap 'echo X' EXIT
                // | cat` carries X down the pipe). The inline path below runs
                // the builtin against a throwaway env clone, so an install
                // would be silently discarded. Decline EXIT installs to the
                // subshell stage (which resets and runs the EXIT trap);
                // queries (`trap -p`), resets (`trap - EXIT`), and non-EXIT
                // installs keep the inline path — a stage is a single
                // command, so DEBUG/RETURN/ERR installs have nothing left to
                // fire at, and resets are no-ops on the reset table.
                if trap_stage_installs_exit(command) {
                    return self.execute_builtin_pipeline_stage(
                        command,
                        input,
                        streaming_stdin,
                        live_stdin,
                    );
                }
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect::<Vec<_>>();
                // rubash#2753: CASE_HELPOPT (builtins/common.h:38-41)
                // for the inline stage — this arm calls the trap
                // handler directly, so the shared gate decision is
                // applied here: `trap --help | cat` prints the long
                // help down the pipe with status 2, exactly as the
                // funnel gate's plain dispatch does.
                if let Some(row) = super::builtin_table::builtin_table_row("trap") {
                    if super::builtin_opt::help_opt_requested(row, &args) {
                        let mut out = Vec::new();
                        crate::builtins::help::print_builtin_help("trap", &mut out)?;
                        return Ok(Some((
                            crate::executor::substitution_metadata::bytes_to_shell_text(&out),
                            String::new(),
                            2,
                        )));
                    }
                }
                let mut env_vars = self.shell_state.env_vars.clone();
                // rubash#3324: run the handler against the ordered log
                // (#2699) instead of two separate Vecs — the log keeps
                // the listing/diagnostic production order (GNU's
                // display_traps writes both to the element's own
                // descriptors, builtins/trap.def:333) so the driver's
                // merge can interleave the streams when the stage
                // merges them (`2>&1`). The split pair below stays the
                // stage's result for the unmerged legs.
                let log = super::trap_stack_builtins::OrderedOutputLog::new();
                let status = crate::builtins::trap::execute_with_io_for_platform(
                    &args,
                    &mut env_vars,
                    &mut log.stdout_writer(),
                    &mut log.stderr_writer(),
                    self.shell_state.platform,
                )?;
                // The POSIX reset-by-name usage failure returns GNU's raw
                // internal EX_USAGE (258) for the execute_trap wrapper's
                // special_builtin_failed gate; a pipeline stage surfaces the
                // user-visible conversion instead (execute_cmd.c:4886-4888).
                let status = if status > 256 { 2 } else { status };
                let mut output = Vec::new();
                let mut stderr = Vec::new();
                let mut chunks = Vec::new();
                for (fd, bytes) in log.chunks().iter() {
                    match fd {
                        1 => output.extend_from_slice(bytes),
                        _ => stderr.extend_from_slice(bytes),
                    }
                    chunks.push((
                        *fd,
                        crate::executor::substitution_metadata::bytes_to_shell_text(bytes),
                        0,
                    ));
                }
                *self.pipeline_stage_ordered_chunks.borrow_mut() = Some(chunks);
                Ok(Some((
                    crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                    crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
                    status,
                )))
            }
            Some(PipelineSlot::Head) => {
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect::<Vec<_>>();
                // GNU head with file operands ignores stdin and reads the
                // files (`printf x | head -1 f*` prints the file header, not
                // the pipe input), and byte mode has no line representation.
                // Only the plain line-count shapes parse_head_line_count
                // accepts may stay inline; every malformed/missing/negative
                // count (niubash#708) declines so the real head reports it.
                let Some(spec) = parse_head_line_count(&args) else {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                };
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                let output = spec.apply(input);
                // rubash#2029: the arm consumed exactly the prefix it printed,
                // through the stage's payload COPY. Report the amount so the
                // driver folds it into the shared cursor — the FUNCTION_STDIN
                // base for an ambient-buffer source, or the materialized
                // stage-0 fd-alias endpoint (#2003) for a `<&N` source. GNU
                // forks the element with the shell's own descriptors and the
                // element's `<&N` is a dup2 sharing the open-file offset
                // (execute_cmd.c:2620 execute_pipeline; redir.c:1138
                // do_redirection_internal case r_duplicating_input -> dup2 at
                // :1193), so head's reads advance the position a later
                // `cat <&3` continues from — this report is the missing
                // consumption-amount channel for the inline arm.
                self.pipeline_stdin_consumed.set(Some(spec.consumed(input)));
                Ok(Some(self.fold_inline_external_dead_pipe(
                    "head",
                    output,
                    String::new(),
                    0,
                )))
            }
            Some(PipelineSlot::Cat) => {
                // rubash#2066: this arm IS the in-process layer, so the
                // host flag gates it exactly like the simple-command face
                // (handle_external_file_builtins returns not-handled when
                // the flag is off): with the layer off, the stage runs
                // the real PATH program. Spotted downstream by
                // SpookyWaste/dsh-bash-native patch 0003 — the pipeline
                // faces never read the flag.
                if !self.emulated_external_backend_active() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                use crate::executor::external_file_builtins::{
                    cat_format, parse_cat_argv, CatParsed,
                };
                // niubash#165: GNU cat (coreutils 9.4 src/cat.c) parses its
                // whole option surface once in main() (getopt_long) and
                // passes the SAME option block to cat() for every input fd
                // — file operands, `-', and the no-operand stdin fallback
                // all run the identical filter loop, so options apply
                // identically on pipe input. This inline stage arm used to
                // carry its own `-v'-only mini-cat, silently dropping
                // -n/-b/-s/-E/-T/-e/-t/-A, long options, cross-operand
                // filter state, and usage-error validation whenever cat
                // read a pipe (`printf 'z\n' | cat -n' printed `z').
                // Route the stage through the same parse_cat_argv +
                // cat_format pair the simple-command path (external_cat,
                // rubash#415) uses: one parser, one formatter.
                let (options, operands) = match parse_cat_argv(command) {
                    CatParsed::HelpOrVersion => {
                        // The real binary prints its own --help/--version.
                        return self.execute_external_pipeline_stage(
                            command,
                            input,
                            stdin_inherit,
                            Some(&mut stage_preopened),
                        );
                    }
                    CatParsed::Usage(message) => {
                        return Ok(Some((String::new(), message, 1)));
                    }
                    CatParsed::Options { options, operands } => (options, operands),
                };
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                // Pathname-expand the operands the way
                // execute_simple_command does, or `cat f*` opens the
                // literal name "f*" and reports it as missing (probe
                // 2026-09-09: `printf x | cat f*` printed nothing).
                // parse_cat_argv lends references straight out of
                // command.words, so pointer identity recovers each
                // operand's word index for its quoting metadata.
                let mut file_operands: Vec<String> = Vec::new();
                for word in operands {
                    // GNU cat: a bare `-` operand is stdin at that
                    // position, never a flag.
                    if word.as_str() == "-" {
                        file_operands.push(word.clone());
                        continue;
                    }
                    let word_index = command
                        .words
                        .iter()
                        .position(|candidate| std::ptr::eq(candidate, word))
                        .unwrap_or(0);
                    let value = self.expand_stage_inline_word(command, word_index, word);
                    // \x1d marks a fully quoted word and \x1b a quoted
                    // tilde; both stay literal.
                    if value.starts_with(STORAGE_WORD_PREFIX)
                        || value.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
                    {
                        file_operands.push(unguard_pipeline_operand(&value));
                        continue;
                    }
                    // Quoted words (e.g. "*.txt") must not be glob-expanded.
                    let metadata = command.word_metadata.get(word_index);
                    let raw = metadata.map(|metadata| metadata.raw.as_str());
                    if crate::executor::command_prepare::raw_word_suppresses_pathname_expansion(
                        raw, metadata,
                    ) {
                        file_operands.push(unguard_pipeline_operand(&value));
                        continue;
                    }
                    let glob_pattern = raw
                        .and_then(glob::source_literal_glob_pattern)
                        .unwrap_or_else(|| value.clone());
                    match glob::pathname_expand_word(
                        &glob_pattern,
                        &self.shell_state.env_vars,
                        &self.shell_state.cwd,
                        &self.open_fds(),
                    ) {
                        glob::PathnameExpansion::Matches(matches) => file_operands.extend(matches),
                        glob::PathnameExpansion::NoMatch | glob::PathnameExpansion::Fail(_) => {
                            file_operands.push(unguard_pipeline_operand(&value))
                        }
                    }
                }
                if !file_operands.is_empty() {
                    // GNU cat.c: one filter pass over the concatenation —
                    // the numbering counter and squeeze state carry across
                    // operand boundaries, so `cat -n - f' numbers f's
                    // first line after stdin's (WSL 9.4 probes, rubash#415).
                    let mut stream: Vec<u8> = Vec::new();
                    let mut stderr = String::new();
                    let mut status = 0;
                    // `cat -` consumes the stage's stdin once; later `-`
                    // operands see EOF. Resolved lazily so commands without
                    // a `-` operand never touch the stdin machinery.
                    let mut stdin_remaining: Option<String> = None;
                    for path in file_operands {
                        if path == "-" {
                            if stdin_remaining.is_none() {
                                stdin_remaining = Some(
                                    self.stdin_string_for_command_mut(command)
                                        .unwrap_or_else(|| input.to_string()),
                                );
                            }
                            let text = stdin_remaining.take().unwrap_or_default();
                            stream.extend(
                                crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                    &text,
                                ),
                            );
                            continue;
                        }
                        // `/dev/stdin`/`/dev/fd/N`/`/proc/self/fd/N`
                        // operands resolve against this stage's fd
                        // endpoints, not the filesystem: fd 0 is the
                        // stage input (same lazy cursor as `-`), higher
                        // fds come from the executor's fd table.
                        if let Some(fd) = crate::executor::dev_fd_operands::dev_operand_fd(&path) {
                            let bytes_opt = if fd == 0 {
                                if stdin_remaining.is_none() {
                                    stdin_remaining = Some(
                                        self.stdin_string_for_command_mut(command)
                                            .unwrap_or_else(|| input.to_string()),
                                    );
                                }
                                Some(
                                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                        &stdin_remaining.take().unwrap_or_default(),
                                    ),
                                )
                            } else {
                                match self.dev_fd_operand_bytes_for_command(command, fd) {
                                    // GNU cat.c: the operand resolves to the
                                    // file fd 1 writes to — report, skip,
                                    // exit 1.
                                    Some(read) if read.stdout_file && !read.bytes.is_empty() => {
                                        stderr.push_str(&format!(
                                            "{}cat: {path}: input file is output file\n",
                                            self.diagnostic_prefix()
                                        ));
                                        status = 1;
                                        None
                                    }
                                    other => other.map(|read| read.bytes),
                                }
                            };
                            match bytes_opt {
                                Some(bytes) => stream.extend(bytes),
                                None => {
                                    stderr.push_str(&format!(
                                        "{}cat: {path}: No such file or directory\n",
                                        self.diagnostic_prefix()
                                    ));
                                    status = 1;
                                }
                            }
                            continue;
                        }
                        // niubash#177: resolve through the operand form so a
                        // virtual-root file operand that exists only under
                        // its `.exe` spelling (`/usr/bin/seq`) opens like the
                        // spawned cat.exe sees it (same exists-first rule as
                        // the argv funnel).
                        let operand_path =
                            self.session_path(crate::executor::path::windows_operand_file_path(
                                shell_path_to_windows(&path, &self.shell_state.env_vars),
                                &self.shell_state.env_vars,
                            ));
                        // rubash#4175: GNU cat.c — the same refusal as
                        // the simple-command serve: a last stage under
                        // an exec-persisted stdout writes to that file,
                        // so an operand naming it is reported and
                        // skipped instead of being read and written
                        // back. A middle stage's fd 1 binds the pipe,
                        // so command_stdout_file_target finds no file
                        // target and nothing fires there.
                        if self.cat_operand_is_output_file(command, &operand_path) {
                            stderr.push_str(&format!(
                                "{}cat: {path}: input file is output file\n",
                                self.diagnostic_prefix()
                            ));
                            status = 1;
                            continue;
                        }
                        match fs::read(operand_path) {
                            Ok(bytes) => stream.extend(bytes),
                            Err(_) => {
                                stderr.push_str(&format!(
                                    "{}cat: {path}: No such file or directory\n",
                                    self.diagnostic_prefix()
                                ));
                                status = 1;
                            }
                        }
                    }
                    let output = crate::executor::substitution_metadata::bytes_to_shell_text(
                        &cat_format(&stream, &options),
                    );
                    return Ok(Some(
                        self.fold_inline_external_dead_pipe("cat", output, stderr, status),
                    ));
                }
                let output = if options.identity() {
                    // Byte-identical passthrough keeps the transport text
                    // as-is (no decode round trip).
                    self.stdin_string_for_command_mut(command)
                        .unwrap_or_else(|| input.to_string())
                } else {
                    // The line filters (numbering, squeeze, $-ends) carry
                    // state across the whole stream, so a formatting
                    // invocation formats the complete stdin (GNU streams;
                    // the in-process emulation buffers — bounded by the
                    // stage input, like every other emulated reader).
                    let text = self
                        .stdin_string_for_command_mut(command)
                        .unwrap_or_else(|| input.to_string());
                    crate::executor::substitution_metadata::bytes_to_shell_text(&cat_format(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&text),
                        &options,
                    ))
                };
                Ok(Some(self.fold_inline_external_dead_pipe(
                    "cat",
                    output,
                    String::new(),
                    0,
                )))
            }
            Some(PipelineSlot::Sed) => {
                // rubash#2066: same host-flag gate as the cat arm above —
                // with the in-process layer off, the stage runs the real
                // PATH program (and reports 127 when there is none),
                // never the bridge. Without the gate, the inverted
                // recheck below only half-masked the blind spot: a host
                // that turned the layer off still got the bridge on
                // the one shape the recheck cannot see (hash-resolved
                // but missed by the PATH walk).
                if !self.emulated_external_backend_active() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect::<Vec<_>>();
                // GNU has no sed builtin: a bare `sed` resolves through
                // PATH (findcmd.c), so when a sed IS resolvable the
                // internal bridge must not shadow it — a user or test
                // harness sed earlier in PATH is the program GNU would
                // run (rubash#1462). The bridge only serves the
                // no-sed-on-PATH case it was built for.
                if find_user_command("sed", &self.shell_state.env_vars).is_some() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                if let Some(output) = apply_simple_sed_args(input, &args) {
                    // rubash#2029: the arm transformed the whole payload
                    // copy — report the full consumption so the driver
                    // folds the shared cursor (a stream reader's sed
                    // consumes its whole input).
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    Ok(Some(self.fold_inline_external_dead_pipe(
                        "sed",
                        output,
                        String::new(),
                        0,
                    )))
                } else {
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                }
            }
            Some(PipelineSlot::Grep) => {
                // The inline fast path handles the flag forms GNU pipelines use
                // most (grep [-cinvq] [--] PATTERN with stdin input only).
                // Anything else -- regex engine flags, file operands, unknown
                // options -- must run the real grep; historically words[1] was
                // treated as the pattern even when it was a flag, so
                // "set | grep -c VTILDE" grepped for the literal "-c" (it
                // matched SHELLOPTS' "interactive-comments") and printed the
                // matching lines instead of a count.
                let args: Vec<String> = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect();
                let Some(spec) = inline_grep_args(&args) else {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                };
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                let mut selected = 0usize;
                let mut line_number = 0usize;
                let mut output = String::new();
                for line in input.split_inclusive('\n') {
                    line_number += 1;
                    let comparable = line.strip_suffix('\n').unwrap_or(line);
                    let haystack = if spec.ignore_case {
                        comparable.to_lowercase()
                    } else {
                        comparable.to_string()
                    };
                    let needle = if spec.ignore_case {
                        spec.pattern.to_lowercase()
                    } else {
                        spec.pattern.to_string()
                    };
                    let hit = simple_grep_pattern_matches(&haystack, &needle) != spec.invert;
                    if !hit {
                        continue;
                    }
                    selected += 1;
                    if spec.quiet || spec.count_mode {
                        continue;
                    }
                    if spec.line_numbers {
                        output.push_str(&line_number.to_string());
                        output.push(':');
                    }
                    output.push_str(line);
                    if !line.ends_with('\n') {
                        output.push('\n');
                    }
                }
                if spec.count_mode {
                    output = format!("{selected}\n");
                }
                // rubash#2029: the arm scanned the whole payload copy —
                // report the full consumption so the driver folds the
                // shared cursor (a stream reader's grep reads to EOF).
                self.pipeline_stdin_consumed.set(Some(input.len()));
                Ok(Some(self.fold_inline_external_dead_pipe(
                    "grep",
                    output,
                    String::new(),
                    i32::from(selected == 0),
                )))
            }
            Some(PipelineSlot::Wc) => {
                let args: Vec<String> = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect();
                // niubash#383: the stage input is transport text, so carrier
                // bytes such as 0x1B/0x0C travel as U+E000+U+E0xx marker
                // pairs (locale.rs:352). A bare `input.as_bytes().len()` or
                // `input.bytes()` therefore measures the CARRIER encoding,
                // not the payload: `printf '\033' | wc -c` reported 6. Byte
                // and word counts must therefore run over exactly the payload
                // bytes the external wc would receive
                // (`shell_text_to_raw_bytes`, the same boundary its
                // child-stdin write uses). The carrier encoding hides a
                // whitespace byte (0x0C) inside U+E000+U+E0xx, so splitting on
                // transport text counts `printf 'a\014b' | wc -w` as 1 where
                // GNU reports 2, and payload must never be fed to
                // `decode_to_visible_text` (internal-text decoder: a payload
                // control byte such as 0x11 is taken as the CTLESC carrier
                // and consumes the following character, corrupting the byte
                // stream — the output-side asserts that used to catch this
                // were removed by #838, so the corruption is silent). The
                // line-count arm needs no decode:
                // 0x0A is not a carrier byte, so every `\n` is already real.
                // Only the single-flag fast paths are emulated inline; every
                // other invocation (-L, -m, --words, combined flags, file
                // operands) must run the real external `wc`. Returning None
                // here would abort the whole pipeline with the misleading
                // "pipeline command could not execute" diagnostic.
                if args.len() == 1 {
                    // rubash#3456: committed to the inline arm — probe the prefix.
                    if let Some(status) = self.pipeline_prefix_arith_status(command) {
                        return Ok(Some((String::new(), String::new(), status)));
                    }
                    let value = match args[0].as_str() {
                        "-c" => {
                            crate::executor::substitution_metadata::shell_text_to_raw_bytes(input)
                                .len()
                        }
                        "-l" => input.bytes().filter(|byte| *byte == b'\n').count(),
                        "-w" => inline_wc_word_count(input),
                        _ => {
                            return self.execute_external_pipeline_stage(
                                command,
                                input,
                                stdin_inherit,
                                Some(&mut stage_preopened),
                            );
                        }
                    };
                    // rubash#2029: full consumer — report the consumption so
                    // the driver folds the shared cursor to EOF.
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    return Ok(Some((format!("{value}\n"), String::new(), 0)));
                }
                // Default (no operands) matches GNU wc: lines, words, bytes.
                if args.is_empty() {
                    // rubash#3456: committed to the inline arm — probe the prefix.
                    if let Some(status) = self.pipeline_prefix_arith_status(command) {
                        return Ok(Some((String::new(), String::new(), status)));
                    }
                    let lines = input.bytes().filter(|byte| *byte == b'\n').count();
                    let words = inline_wc_word_count(input);
                    let bytes =
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(input)
                            .len();
                    // rubash#2029: full consumer — same fold report.
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    return Ok(Some((
                        format!("{lines:>7} {words:>7} {bytes:>7}\n"),
                        String::new(),
                        0,
                    )));
                }
                self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                )
            }
            Some(PipelineSlot::Tr) => {
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| {
                        unguard_pipeline_operand(&self.expand_stage_inline_word(
                            command,
                            offset + 1,
                            word,
                        ))
                    })
                    .collect::<Vec<_>>();
                // Options (-d/-s/-c/-t/--) are NOT sets: `tr -d b` would be read as
                // SET1="-d" by the translate fast path — input without '-'
                // or 'd' then passes through unchanged, rc=0, silent
                // (niubash#166). GNU coreutils tr owns option parsing; only
                // plain two-set operands may take the fast path. A bare `-`
                // of length 1 is a literal 1-char set (`tr " " "-"`), not an
                // option cluster.
                if args.iter().any(|arg| arg.starts_with('-') && arg.len() > 1) {
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                } else if args.len() == 2 && matches!(args[0].as_str(), "\\n" | "\n") {
                    if let Some(target_set) =
                        inline_expand_tr_set(&args[1]).filter(|set| set.len() == 1)
                    {
                        // rubash#3456: committed to the inline arm — probe the prefix.
                        if let Some(status) = self.pipeline_prefix_arith_status(command) {
                            return Ok(Some((String::new(), String::new(), status)));
                        }
                        // rubash#2029: full consumer — fold report (see wc).
                        self.pipeline_stdin_consumed.set(Some(input.len()));
                        let mut buf = [0u8; 4];
                        let replacement = target_set[0].encode_utf8(&mut buf);
                        Ok(Some(self.fold_inline_external_dead_pipe(
                            "tr",
                            input.replace('\n', replacement),
                            String::new(),
                            0,
                        )))
                    } else {
                        // rubash#4524: SET2 has escapes, multiple chars, classes, or is
                        // empty — defer to the real external `tr`.
                        self.execute_external_pipeline_stage(
                            command,
                            input,
                            stdin_inherit,
                            Some(&mut stage_preopened),
                        )
                    }
                } else if args.len() == 2
                    && inline_expand_tr_set(&args[0]).is_some()
                    && inline_expand_tr_set(&args[1]).is_some()
                {
                    // rubash#3456: committed to the inline arm — probe the prefix.
                    if let Some(status) = self.pipeline_prefix_arith_status(command) {
                        return Ok(Some((String::new(), String::new(), status)));
                    }
                    // rubash#2029: full consumer — fold report (see wc).
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    Ok(Some(self.fold_inline_external_dead_pipe(
                        "tr",
                        translate_tr(input, &args[0], &args[1]),
                        String::new(),
                        0,
                    )))
                } else {
                    // Specs the inline fast path cannot represent (POSIX
                    // classes it does not know, `[x*n]` repeats, escapes)
                    // must run the real external `tr`; silently returning the
                    // input unchanged is never acceptable.
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                }
            }
            // #800A: the same inline stand-in the simple-command path uses
            // (external_file_builtins::external_tput). The harvest assets'
            // `$(tput …)` bodies are single-command pipelines, so without
            // this arm the stage spawner paid the full child spawn per call
            // (~17ms host, ~300ms on the harvest runner). Admission stays
            // the byte-exact whitelist; anything else falls through to the
            // real binary exactly as before.
            #[cfg(windows)]
            Some(PipelineSlot::Tput) => {
                // rubash#2066: same host-flag gate as the cat/sed arms —
                // the simple-command tput face sits behind the flag in
                // handle_external_file_builtins, so the stage arm must
                // not answer when the host turned the layer off.
                if !self.emulated_external_backend_active() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                // Stage argv is pre-expansion here (the arms expand their
                // own arguments), so resolve against the expanded operands
                // — a non-admitted expansion falls through below.
                let args = self.expand_pipeline_stage_arg_words(command, 1);
                let mut probe = command.clone();
                probe.words = vec![command.words[0].clone()];
                probe.words.extend(args);
                if let Some(outcome) = self.admitted_tput_outcome(&probe) {
                    self.record_tput_resolution(&probe);
                    let (output, status) = match outcome {
                        crate::executor::tput_emulation::TputOutcome::Bytes(bytes) => {
                            (bytes.into_owned(), 0)
                        }
                        // ncurses: an absent capability prints nothing,
                        // exits 1 (verified `TERM=vt100 tput setaf 1`).
                        crate::executor::tput_emulation::TputOutcome::Absent => (String::new(), 1),
                    };
                    Ok(Some((output, String::new(), status)))
                } else {
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                }
            }
            // Unclaimed names — and, off Windows, the Tput slot (its
            // arm is cfg(windows): the whitelist exists to dodge the
            // Windows spawn floor) — take the historical fallback:
            // function stage, builtin stage, external stage.
            _ => {
                if let Some(output) =
                    self.execute_function_pipeline_stage(command, input, live_stdin)?
                {
                    Ok(Some(output))
                } else {
                    if let Some(output) = self.execute_builtin_pipeline_stage(
                        command,
                        input,
                        streaming_stdin,
                        live_stdin,
                    )? {
                        Ok(Some(output))
                    } else {
                        self.execute_external_pipeline_stage(
                            command,
                            input,
                            stdin_inherit,
                            Some(&mut stage_preopened),
                        )
                    }
                }
            }
        }
    }

    pub(in crate::executor) fn restricted_command_error(
        &self,
        command: &CommandNode,
        name: &str,
    ) -> Option<String> {
        if !self.shell_state.env_vars.shell_option_enabled("restricted") {
            return None;
        }
        let slash = |value: &str| value.contains('/') || value.contains('\\');
        if slash(name) {
            return Some(format!(
                "{}{}: restricted: cannot specify `/' in command names\n",
                self.diagnostic_prefix(),
                name
            ));
        }
        if name == "cd" {
            // GNU builtins/cd.def:267-274 refuses any cd in a restricted
            // shell: sh_restricted(NULL) -> "cd: restricted".
            return Some(format!(
                "{}{}: restricted\n",
                self.diagnostic_prefix(),
                name
            ));
        }
        if name == "exec" {
            // GNU builtins/exec.def:118-145: bare `exec` (redirects only)
            // still succeeds in a restricted shell; an operand triggers
            // sh_restricted(NULL) -> "exec: restricted".
            if command.words.len() > 1 {
                return Some(format!(
                    "{}{}: restricted\n",
                    self.diagnostic_prefix(),
                    name
                ));
            }
        }
        if matches!(name, "." | "source") {
            // GNU builtins/source.def:148-155 refuses when the filename
            // operand contains a slash: sh_restricted(filename) ->
            // ".: <filename>: restricted".
            if let Some(operand) = command.words.get(1) {
                let filename = self.expand_word(operand);
                if slash(&filename) {
                    return Some(format!(
                        "{}{}: {}: restricted\n",
                        self.diagnostic_prefix(),
                        name,
                        filename
                    ));
                }
            }
        }
        if name == "command" {
            // #804 gap 13: GNU strips the `command` prefix at
            // execute_simple_command (CMD_COMMAND_BUILTIN pseudo-reserved
            // prefix, execute_cmd.c) and dispatches the operand as the
            // command, so the RESTRICTED_SHELL '/' scan at
            // execute_disk_command (execute_cmd.c:5789) fires on the FIRST
            // operand word — `command /bin/echo` reports
            // "/bin/echo: restricted: cannot specify `/' in command names".
            // Option forms mirror command_builtin's own option loop
            // (command.def:68-103 + internal_getopt): `-p` in OPTION
            // position is refused before anything else (sh_restricted("-p")
            // — `command echo -p` treats the `-p` as echo's argument and
            // runs it), `-v`/`-V` take the describe path that returns
            // before any execution (command.def:104-118) so their operands
            // are not checked, `--` ends the option list, and any other
            // option is a usage error at the builtin that never reaches
            // execution either.
            let mut option_scan = true;
            let mut verbose = false;
            let mut operand: Option<String> = None;
            for word in command.words.iter().skip(1) {
                let value = self.expand_word(word);
                if option_scan {
                    match value.as_str() {
                        "--" => {
                            option_scan = false;
                            continue;
                        }
                        "-p" => {
                            return Some(format!(
                                "{}command: -p: restricted\n",
                                self.diagnostic_prefix()
                            ));
                        }
                        "-v" | "-V" => {
                            verbose = true;
                            continue;
                        }
                        other if other.starts_with('-') && other.len() > 1 => continue,
                        _ => {}
                    }
                }
                operand = Some(value);
                break;
            }
            if !verbose {
                if let Some(operand) = operand {
                    if slash(&operand) {
                        return Some(format!(
                            "{}{}: restricted: cannot specify `/' in command names\n",
                            self.diagnostic_prefix(),
                            operand
                        ));
                    }
                }
            }
        }
        for redirect in &command.redirects {
            // #804 gaps 11/12: GNU refuses the redirection DIRECTION, not a
            // slash in the target (command.h:57 WRITE_REDIRECT over
            // redir.c:919). The exact post-expansion resolution lives in the
            // apply-time gate (reject_invalid_redirects, this file's stage
            // sites run it right after this scan); the scan here decides the
            // plain file directions and the dup words that are ALREADY
            // decidable on the raw text (`>& out.txt`), so a refused member
            // still diverts the concurrent fast paths to the sequential
            // executor instead of spawning with the write wired natively.
            // Read-only input stays allowed.
            if !is_restricted_write_redirect(&redirect.kind)
                && !is_raw_err_and_out_redirect(redirect)
            {
                continue;
            }
            let target = self.expand_redirect_target(redirect);
            let filename = target.strip_prefix('&').unwrap_or(&target);
            return Some(format!(
                "{}{}: restricted: cannot redirect output\n",
                self.error_prefix(),
                filename
            ));
        }
        None
    }

    pub(super) fn lastpipe_enabled(&self) -> bool {
        // GNU: lastpipe takes effect only when job control is not active
        // (execute_cmd.c execute_pipeline / shopt.def lastpipe: the last
        // element runs in the current shell "if job control is not active";
        // under `set -m` every element forks, so a variable set by the last
        // element never reaches the parent). Gate on the monitor option so
        // `set -m; shopt -s lastpipe` stays inert (rubash#1476).
        crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "lastpipe")
            && !self.shell_state.env_vars.shell_option_enabled("monitor")
    }

    /// rubash#1873: whether pipeline element 0's stdin is the shell's
    /// CURRENT fd 0 rather than a payload the stage machinery computes.
    /// GNU execute_pipeline (execute_cmd.c:2620) starts prev at pipe_in
    /// — NO_PIPE unless the enclosing context itself piped into this
    /// pipeline — and do_piping (execute_cmd.c:6375) replaces fd 0 only
    /// when pipe_in != NO_PIPE, so the first element is forked with the
    /// shell's own fd 0, whatever it designates. The element qualifies
    /// when it carries no fd-0 binding of its own (no `<`/`<<`/`<<<`/
    /// `<&` winner and no legacy redirect/heredoc fields) and fd 0 is a
    /// live descriptor: the inherited process stdin, or a file
    /// description an `exec < file` / compound bind installed. For such
    /// an element there is NO payload: the string channel declines the
    /// inherited handle by design (stdin_string_for_command serves
    /// redirects, virtual endpoints, file endpoints and the
    /// FUNCTION_STDIN mirror — never the process stdin), and slurping a
    /// file endpoint through open_fd_read_endpoint_stream's shared-offset
    /// dup would drain the very descriptor the element must read. The stage
    /// machinery therefore keeps the FUNCTION_STDIN mirror ABSENT (the
    /// #761 streaming treatment) and the element's readers use the
    /// fd-table transports, whose offsets are the descriptor's own — a
    /// stage that reads one line leaves the next for the shell, exactly
    /// GNU's shared open file description. An ambient FUNCTION_STDIN
    /// mirror still wins over the inherited endpoint (in that state the
    /// mirror IS fd 0 and initial_pipeline_input serves its remainder);
    /// a file endpoint wins over the mirror (an `exec` rebind shadows
    /// the ambient buffer, #1102/#1103).
    pub(super) fn pipeline_stage0_stdin_live(&self, command: &CommandNode) -> bool {
        if self.function_stdin_is_command_source(command) {
            return false;
        }
        if crate::executor::shell_options::fd0_stdin_redirect_winner(command).is_some()
            || command.redirect_in.is_some()
            || command.heredoc.is_some()
            || command.heredoc_body.is_some()
            || command.here_string.is_some()
            || command.here_string_carrier.is_some()
            || command
                .heredoc_redirects
                .iter()
                // rubash#3894: a `{var}<<` twin binds an allocated fd,
                // never fd 0 — it is not an fd-0 stdin body.
                .any(|redirect| {
                    redirect.fd_var.is_none() && (redirect.fd.is_none() || redirect.fd == Some(0))
                })
        {
            return false;
        }
        match self.fd_table.entries.get(&0) {
            None => !self.shell_state.env_vars.contains_key(FUNCTION_STDIN),
            Some(entry) => {
                !entry.closed
                    && match entry.read {
                        Some(FdReadEndpoint::InheritedProcessStdin) => {
                            !self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
                        }
                        Some(FdReadEndpoint::File(_)) => true,
                        _ => false,
                    }
            }
        }
    }

    /// Computes the first pipeline element's fd-0 payload. GNU gives every
    /// element the same open file description (execute_cmd.c execute_pipeline):
    /// the shared FUNCTION_STDIN cursor may move only when the element
    /// actually reads. stdin_string_for_command_mut's drain-to-EOF models a
    /// consumer, so the cursor is snapshot/restored here and the real
    /// consumption is folded back by execute_simple_pipeline after the stage
    /// runs (pipeline_stdin_consumed reports subshell/child reads). Returns
    /// the input plus the FUNCTION_STDIN base offset when the buffer was the
    /// source (None for heredoc/redirect/virtual-fd/process-stdin sources,
    /// whose cursors live elsewhere). rubash#2029: when the source was a
    /// stage-0 fd alias (#2003's materialization), it also returns
    /// `(fd, fold_base, pipe_like)` — the materialized endpoint and the RAW
    /// byte offset the stage's measured consumption adds onto (0 for a
    /// replaced handle-backed endpoint, the restored cursor for a buffered
    /// one), plus whether the pre-materialization source was pipe-like: a
    /// regular-file (coproc pipe read end aside) dup keeps GNU head's
    /// seek-back-to-printed-boundary consumption, a Text/ProcessSubstitution
    /// source models an unseekable stream whose first block read drains it.
    /// `stage0_heredoc_death` receives `Some(N)` when the stage's stdin
    /// bodies latched a funsub `exit` inside the fork emulation — the
    /// element died during do_redirections (execute_cmd.c:5522) before
    /// it ran, so the stage contributes status N and no stream (the
    /// sequential stage loop owns the verdict; the concurrent drivers
    /// decline on it).
    pub(in crate::executor) fn open_stage0_stdin_carrier(
        &self,
        raw: &[u8],
    ) -> Option<(Stage0StdinCarrier, std::fs::File)> {
        let path = self.process_substitution_temp_path().ok()?;
        std::fs::write(&path, raw).ok()?;
        let file = std::fs::File::open(&path).ok()?;
        let dup = file.try_clone().ok()?;
        Some((Stage0StdinCarrier { file, path }, dup))
    }

    pub(super) fn apply_stage0_stdin_raw_consumed(
        &mut self,
        base: Stage0StdinBase,
        stage0_input: &str,
        raw_consumed: usize,
    ) {
        match base {
            Stage0StdinBase::FunctionMirror(base_offset) => {
                let delta = crate::executor::substitution_metadata::shell_text_prefix_for_raw_len(
                    stage0_input,
                    raw_consumed,
                );
                self.shell_state.env_vars.insert(
                    FUNCTION_STDIN_OFFSET.to_string(),
                    (base_offset + delta).to_string(),
                );
            }
            Stage0StdinBase::FdText(base_offset) => {
                let offset = base_offset + raw_consumed;
                self.fd_table.set_input_offset(0, offset);
                self.shell_state
                    .env_vars
                    .insert(crate::executor::fd_stdin_offset_key(0), offset.to_string());
            }
        }
    }

    pub(super) fn apply_stage0_stdin_transport_consumed(
        &mut self,
        base: Stage0StdinBase,
        stage0_input: &str,
        transport_consumed: usize,
    ) {
        match base {
            Stage0StdinBase::FunctionMirror(base_offset) => {
                self.shell_state.env_vars.insert(
                    FUNCTION_STDIN_OFFSET.to_string(),
                    (base_offset + transport_consumed).to_string(),
                );
            }
            Stage0StdinBase::FdText(base_offset) => {
                let prefix = stage0_input
                    .get(..transport_consumed.min(stage0_input.len()))
                    .unwrap_or(stage0_input);
                let raw_consumed =
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(prefix).len();
                let offset = base_offset + raw_consumed;
                self.fd_table.set_input_offset(0, offset);
                self.shell_state
                    .env_vars
                    .insert(crate::executor::fd_stdin_offset_key(0), offset.to_string());
            }
        }
    }

    pub(super) fn initial_pipeline_input(
        &mut self,
        command: &CommandNode,
        stage0_heredoc_death: &mut Option<i32>,
    ) -> (String, Option<Stage0StdinBase>, Option<(u32, usize, bool)>) {
        self.apply_comsub_stdin_writeback();
        let base = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let from_function_stdin = self.function_stdin_is_command_source(command);
        // GNU execute_cmd.c execute_pipeline forks every element with the
        // shell's own descriptors: the first element's fd 0 IS the shell's
        // fd 0 (the inherited process stdin when nothing rebound it), and
        // the parent NEVER reads a child's stdin — there is no eager
        // materialization anywhere in GNU. An earlier version slurped the
        // whole inherited stdin here for a name list of utilities
        // (cat/grep/sed/...), which blocked forever on an open pipe
        // (`cat list.txt | while read ...` in a script whose parent stdin
        // stayed piped-open never even reached stage 0) and consumed
        // stdin GNU would leave for later readers. The stage gets the real
        // handle instead: execute_pipeline_stage's stdin_inherit arm for
        // external children, and the builtin readers' own inherited-handle
        // paths (e.g. stream_inherited_cat) — both keyed on fd 0 actually
        // designating the process stdin, not on the command's name.
        // rubash#1564: the heredoc body is expanded HERE, in the parent,
        // to materialize the element's stdin — but in GNU that
        // expansion happens inside the forked element, so its variable
        // side effects (`${var:=word}` in the body) die with the
        // element. Bracket the expansion with the spec snapshot; the
        // produced text keeps the expanded values, the binds do not
        // survive. (The FUNCTION_STDIN_OFFSET bookkeeping below runs
        // after the restore, on the restored table.)
        let saved_input_env = self.snapshot_spec_env(command);
        // rubash#2003: snapshot an fd-alias source before the resolution
        // below drains it (see stage_fd_alias_source). rubash#2502: the
        // snapshot/materialize/fold target is the plan's DELIVERY fd —
        // for a true-dup winner that is the chain's terminal descriptor
        // (the one the resolution actually drains), not the spelling's
        // fd, and for a fresh-open spelling winner there is no delivery
        // at all (see stage0_alias_plan).
        let alias_source = match self.stage0_alias_plan(command) {
            Some(Stage0AliasPlan::Deliver(fd)) => Some(fd),
            _ => None,
        };
        let alias_buffered_offset = alias_source
            .and_then(|fd| self.fd_table.input_snapshot_bytes(fd))
            .map(|(_, offset)| offset);
        // rubash#2763: a pipeline element's stdin bodies expand inside
        // the forked element — do_redirections runs after do_piping in
        // the element's child (execute_cmd.c:2620, execute_cmd.c:5522;
        // the builtin/function asymmetry of a bare command does not
        // exist here because execute_pipeline forks EVERY element). Run
        // the body expansion inside the fork emulation so its
        // side-effect die with the element and, crucially, a funsub
        // `exit` latch surfaces as the ELEMENT's death status rather
        // than lingering on the main shell as a shell abort (the
        // command_execute.rs consumer never sees a pipeline stage).
        let fd0_winner = crate::executor::shell_options::fd0_stdin_redirect_winner(command);
        let bodies_expand_in_element = match fd0_winner {
            Some(crate::parser::RedirectKind::HereDoc)
            | Some(crate::parser::RedirectKind::HereString) => true,
            Some(_) => false,
            None => {
                command.heredoc.is_some()
                    || command.heredoc_body.is_some()
                    || command.here_string.is_some()
                    || command
                        .heredoc_redirects
                        .iter()
                        .any(|redirect| redirect.fd.unwrap_or(0) == 0)
            }
        };
        let fd0_text_base = if !from_function_stdin
            && alias_source.is_none()
            && !bodies_expand_in_element
            && fd0_winner.is_none()
        {
            self.fd_table.input_offset(0)
        } else {
            None
        };
        let resolved = if bodies_expand_in_element {
            let saved_latch = self.current_shell_substitution_exit.take();
            let resolved = self.with_forked_heredoc_expansion(|executor| {
                executor.stdin_string_for_command_mut(command)
            });
            *stage0_heredoc_death = self.current_shell_substitution_exit.take();
            self.current_shell_substitution_exit.set(saved_latch);
            resolved
        } else {
            self.stdin_string_for_command_mut(command)
        };
        self.restore_spec_variables(saved_input_env);
        let mut alias_fold = None;
        if let (Some(fd), Some(payload)) = (alias_source, &resolved) {
            // The pre-materialization kind decides the fold semantics: a
            // seekable regular-file source keeps head's lseek-back
            // consumption (coreutils head.c seeks a regular input back to
            // the last printed byte); every other source — a buffered Text
            // carrier, a procsub stream (both the Text carrier and the
            // `<(...)`-path pipe-reader FileFd that `exec 3< <(...)` binds,
            // spawn_input_process_substitution_child), a coproc read end —
            // models an unseekable pipe whose first block read drains it.
            let pipe_like = match self.fd_table.read_endpoint(fd) {
                Some(FdReadEndpoint::File(file)) => {
                    // Pipe-like only when this FileFd is an input-procsub
                    // pipe reader (spawn_input_process_substitution_child
                    // stamps the `<(…)` carrier as its path). String-prefix
                    // check, NOT Path::starts_with — that one compares
                    // whole components and never matches the carrier
                    // spelling. A plain file stays seekable (prefix fold).
                    file.path.to_string_lossy().starts_with("<(")
                }
                Some(_) => true,
                None => false,
            };
            self.materialize_stage0_alias_source(fd, payload, alias_buffered_offset);
            // rubash#2029: the fold base is the endpoint cursor AFTER the
            // materialization — 0 for a handle-backed source replaced by an
            // in-memory endpoint, the restored pre-resolution offset for a
            // buffered source (whose payload is data[base..]). Raw bytes:
            // the fd-table TextInput cursor indexes the raw data.
            alias_fold = self
                .fd_table
                .input_snapshot_bytes(fd)
                .map(|(_, offset)| (fd, offset, pipe_like));
        }
        let input = resolved.unwrap_or_default();
        if from_function_stdin {
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), base.to_string());
            (
                input,
                Some(Stage0StdinBase::FunctionMirror(base)),
                alias_fold,
            )
        } else if let Some(fd0_base) = fd0_text_base {
            // rubash#4924: restore the buffered fd-0 cursor drained by
            // stdin_string_for_command_mut; stage 0's measured consumption
            // will advance it after the stage exits.
            self.fd_table.set_input_offset(0, fd0_base);
            self.shell_state.env_vars.insert(
                crate::executor::fd_stdin_offset_key(0),
                fd0_base.to_string(),
            );
            (input, Some(Stage0StdinBase::FdText(fd0_base)), alias_fold)
        } else {
            (input, None, alias_fold)
        }
    }

    /// rubash#2502: the element's fd-0 winner redirect, in the two
    /// presentations stage_fd_alias_source searches: an entry of the
    /// command's own redirect list (with its list index), or the
    /// synthesized `redirect_in`. Mirrors stage_fd_alias_source's
    /// search exactly — a heredoc/here-string/close winner, or a
    /// {var} winner, is NOT an alias winner and yields None, as does
    /// the absence of any fd-0 entry.
    fn stage0_fd0_winner<'a>(
        &self,
        command: &'a CommandNode,
    ) -> Option<(usize, &'a crate::parser::Redirect)> {
        let winner = command
            .redirects
            .iter()
            .enumerate()
            .rev()
            .find(|(_, redirect)| {
                redirect.fd.unwrap_or(0) == 0
                    && matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::Input
                            | crate::parser::RedirectKind::DuplicateInput
                            | crate::parser::RedirectKind::ReadWrite
                            | crate::parser::RedirectKind::CloseInput
                            | crate::parser::RedirectKind::HereDoc
                            | crate::parser::RedirectKind::HereString
                    )
            });
        match winner {
            Some((position, redirect))
                if matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                ) && redirect.fd_var.is_none() =>
            {
                Some((position, redirect))
            }
            Some(_) => None,
            None => {
                let redirect = command.redirect_in.as_ref().filter(|redirect| {
                    redirect.fd.unwrap_or(0) == 0 && redirect.fd_var.is_none()
                })?;
                // The position the payload resolution adjudicates the
                // synthesized redirect at: the matching list entry when
                // redirect_in is also listed, else past the list end
                // (mirrors stdin_string_for_command's winner_position).
                let target = self.expand_redirect_target(redirect);
                let position = command
                    .redirects
                    .iter()
                    .rposition(|entry| {
                        entry.fd.unwrap_or(0) == 0
                            && entry.kind == redirect.kind
                            && self.expand_redirect_target(entry) == target
                    })
                    .unwrap_or(command.redirects.len());
                Some((position, redirect))
            }
        }
    }

    /// rubash#2502: where stage 0's resolved payload must be DELIVERED
    /// so the stage's descriptor-channel consumers read it exactly
    /// once — GNU's model has no delivery at all: the forked element
    /// applies its own redirections against the shell's descriptors
    /// (execute_cmd.c:2620, :4617), a dup shares the description it
    /// names (redir.c:1193 dup2), and an alias-spelling open opens the
    /// descriptor's target fresh (redir.c:725). Rubash's resolution
    /// drains a descriptor to build the payload, so the materialized
    /// copy must land on the descriptor the stage's re-resolution
    /// actually reads through:
    ///
    /// - A true-dup winner (`<&N` whose in-list chain ends at an
    ///   ambient fd) drains the chain's TERMINAL descriptor — the
    ///   resolution's own effective fd — so the copy and the fold
    ///   belong on the terminal, not on the spelling's fd
    ///   (`cat 3<&6 <&3 | wc -c` drained fd 6 but materialized onto
    ///   fd 3, which no consumer reads: the stage read EOF).
    /// - A dup OF an alias open (rubash#2479) shares the open, not
    ///   the ambient stream: the copy stays on the spelling's fd.
    /// - An alias-spelling winner (`< /dev/fd/N`) whose target
    ///   re-opens fresh never drains the descriptor at all — the
    ///   resolution served a fresh open and the stage re-resolves
    ///   the same way — so there is nothing to deliver and nothing
    ///   to fold (FreshOpen). Materializing anyway replaced the
    ///   descriptor's file endpoint with the payload copy, and the
    ///   next identical command in the same process fell to the
    ///   copy's EOF remainder (`cat < /dev/fd/6 | wc -c` twice
    ///   printed 12, then 0).
    fn stage0_alias_plan(&self, command: &CommandNode) -> Option<Stage0AliasPlan> {
        use crate::executor::external_setup::InListBinding;
        let source = self.stage_fd_alias_source(command)?;
        let (position, winner) = self.stage0_fd0_winner(command)?;
        match winner.kind {
            crate::parser::RedirectKind::DuplicateInput => {
                // The resolution's own adjudication of the dup winner
                // (stdin_string_for_command): the in-list verdict for
                // the winner's target, with the alias-open carve-out.
                let verdict = self.in_list_binding(command, position, source);
                if matches!(verdict, InListBinding::AmbientOf(_))
                    && self.in_list_entry_is_alias_open(command, position, source)
                {
                    return Some(Stage0AliasPlan::Deliver(source));
                }
                match verdict {
                    InListBinding::AmbientOf(terminal) if terminal != source => {
                        Some(Stage0AliasPlan::Deliver(terminal))
                    }
                    _ => Some(Stage0AliasPlan::Deliver(source)),
                }
            }
            crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite => {
                if self.fd_alias_reopen_path(source).is_some() {
                    Some(Stage0AliasPlan::FreshOpen)
                } else {
                    Some(Stage0AliasPlan::Deliver(source))
                }
            }
            _ => Some(Stage0AliasPlan::Deliver(source)),
        }
    }

    /// rubash#2003: the fd that a pipeline element's own fd-0 redirect
    /// aliases (`<&N`, `0<&N`, `< /dev/fd/N` and the other dev-stdio
    /// spellings), when that redirect is the element's fd-0 winner and
    /// its target is decidable without command substitution. Used by
    /// initial_pipeline_input (stage 0's payload materialization) and
    /// by the compound/function stage funnels (binding the stage
    /// clone's fd 0 to the aliased descriptor). GNU
    /// execute_pipeline (execute_cmd.c:2620) forks every element with
    /// the shell's own descriptors and the element applies its own
    /// redirections inside the fork (execute_cmd.c:4617
    /// execute_simple_command -> redir.c do_redirection_internal), so
    /// the element's reads ARE the aliased descriptor's reads, exactly
    /// once. Rubash's stage-0 payload resolution
    /// (stdin_string_for_command_mut) instead serves the alias by
    /// draining the shared descriptor to EOF, while several stage
    /// funnels consume the element's stdin through the descriptor
    /// channel itself — the inline cat arm re-resolving the redirect,
    /// a compound stage binding fd 0 to the endpoint, function and
    /// builtin stages running on clones whose fd tables share the
    /// endpoint, the external spawner materializing it by handle — so
    /// every one of them read EOF from the descriptor the resolution
    /// had just drained and the payload vanished (`exec 3<f; cat <&3 |
    /// wc -l` printed 0; `x=$(cat < <(seq 5) | wc -l)` captured 0).
    /// initial_pipeline_input therefore materializes the aliased fd's
    /// endpoint after resolving the payload (see
    /// materialize_stage0_alias_source), restoring the
    /// single-consumption contract. fd 0 itself is excluded: it is the
    /// element's own slot, owned by the stage machinery.
    pub(in crate::executor) fn stage_fd_alias_source(&self, command: &CommandNode) -> Option<u32> {
        let winner = command.redirects.iter().rev().find(|redirect| {
            redirect.fd.unwrap_or(0) == 0
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                        | crate::parser::RedirectKind::CloseInput
                        | crate::parser::RedirectKind::HereDoc
                        | crate::parser::RedirectKind::HereString
                )
        });
        let redirect = match winner {
            Some(redirect)
                if matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                ) && redirect.fd_var.is_none() =>
            {
                redirect
            }
            // A heredoc/here-string/close winner IS the fd-0 source;
            // the payload never came from an aliased descriptor.
            Some(_) => return None,
            None => command
                .redirect_in
                .as_ref()
                .filter(|redirect| redirect.fd.unwrap_or(0) == 0 && redirect.fd_var.is_none())?,
        };
        if redirect.target.contains("$(") || redirect.target.contains('`') {
            return None;
        }
        let target = self.expand_redirect_target(redirect);
        redirect_target_fd(&target).filter(|fd| *fd != 0)
    }

    /// rubash#2591: whether the fd-0 alias winner
    /// `stage_fd_alias_source` reports is a SPELLED open
    /// (`< /dev/fd/N`, Input/ReadWrite kind) rather than a `<&N` dup
    /// (DuplicateInput). GNU binds the two differently inside the
    /// element's fork: the dup shares the source's open file
    /// description (redir.c:1193 dup2), while the spelling is a
    /// plain open of the magic link (redir.c:725) — a fresh
    /// description at offset 0 for a regular-file target, the
    /// donor's offset unmoved. Mirrors stage_fd_alias_source's
    /// winner search (the redirects list first, then the
    /// synthesized `redirect_in`); only consulted when that search
    ///
    /// rubash#2003: leave the fd that element 0's payload was resolved
    /// from holding that payload as a buffered endpoint, so the stage's
    /// descriptor-channel consumers read the same bytes through the
    /// shared cursor — one consumption, like GNU's dup — instead of
    /// EOF from a drained descriptor. A buffered source only had its
    /// cursor advanced by the resolution's drain, so restoring the
    /// pre-resolution offset undoes it; a handle-backed source (a
    /// regular file, a streamed procsub pipe, a coproc read end) was
    /// read to EOF through the shared handle and cannot be un-read, so
    /// its endpoint is replaced by a buffered one carrying the payload
    /// bytes (the transport encoding round-trips raw bytes by design).
    fn materialize_stage0_alias_source(
        &mut self,
        fd: u32,
        payload: &str,
        buffered_offset: Option<usize>,
    ) {
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::Text(_)) | Some(FdReadEndpoint::ProcessSubstitution(_)) => {
                if let Some(offset) = buffered_offset {
                    self.fd_table.set_input_offset(fd, offset);
                }
            }
            Some(FdReadEndpoint::File(file)) => {
                let dynamic = self
                    .fd_table
                    .entries
                    .get(&fd)
                    .map(|entry| entry.dynamic)
                    .unwrap_or(false);
                let bytes =
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(payload);
                // rubash#2502: the copy remembers the file it was
                // drained from when that file re-opens fresh, so a
                // later alias-spelling open of this slot still opens
                // the file instead of serving the copy's remainder
                // (see FdReadEndpoint::bytes_with_origin).
                let origin = if file.reopens_fresh() {
                    Some(file.path.clone())
                } else {
                    None
                };
                let copy = FdReadEndpoint::bytes_with_origin(bytes, origin);
                // rubash#2502: every other slot holding the SAME open
                // file description (an earlier dup — `exec 7<&6` —
                // shares the Rc) must see the same copy: GNU's dup
                // shares one description (redir.c:1193), so the
                // stage's consumption is the siblings' consumption
                // too. Slots are only replaced, never created — an
                // fd with no ambient entry is an in-list-only binding
                // and dies with its element.
                let siblings: Vec<u32> = self
                    .fd_table
                    .entries
                    .keys()
                    .copied()
                    .filter(|other| *other != fd)
                    .filter(|other| {
                        matches!(self.fd_table.read_endpoint(*other),
                            Some(FdReadEndpoint::File(other_file))
                            if std::rc::Rc::ptr_eq(&other_file, &file))
                    })
                    .collect();
                self.fd_table.open_input(fd, copy.clone(), dynamic);
                for sibling in siblings {
                    let sibling_dynamic = self
                        .fd_table
                        .entries
                        .get(&sibling)
                        .map(|entry| entry.dynamic)
                        .unwrap_or(false);
                    self.fd_table
                        .open_input(sibling, copy.clone(), sibling_dynamic);
                }
            }
            Some(FdReadEndpoint::CoprocStdout { .. }) => {
                let dynamic = self
                    .fd_table
                    .entries
                    .get(&fd)
                    .map(|entry| entry.dynamic)
                    .unwrap_or(false);
                let bytes =
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(payload);
                self.fd_table
                    .open_input(fd, FdReadEndpoint::bytes(bytes), dynamic);
            }
            _ => {}
        }
    }

    /// rubash#2029: fold a stage's measured payload consumption back into
    /// the materialized stage-0 fd-alias endpoint. GNU execute_pipeline
    /// (execute_cmd.c:2620) forks every element with the shell's own
    /// descriptors and the element applies `<&N` inside the fork as a dup2
    /// (redir.c:1138 do_redirection_internal case r_duplicating_input ->
    /// dup2 at :1193), so the element's reads advance the SHARED
    /// open-file offset a later `cat <&3` continues from. Rubash
    /// materialized the alias as a buffered endpoint (#2003) and the stage
    /// consumed the payload COPY, so the measured amount must be folded
    /// back here. `base` is the raw endpoint cursor measured when the
    /// payload was snapshotted; `consumed` is the stage report in
    /// transport units (pipeline_stdin_consumed's convention) and is
    /// converted through the payload prefix it names. For a pipe-like
    /// source (`pipe_like`, an unseekable stream behind the alias), the
    /// report models the consumer's block read instead: a reading stage
    /// drained the materialized stream (GNU head's first read(2) takes
    /// everything a procsub-sized pipe holds; coreutils head.c copy_fd),
    /// a non-reading one (`head -n 0`) left it untouched. The fold never
    /// rewinds: a descriptor-channel consumer in the same stage (the
    /// inline cat arm's endpoint drain) already advanced the shared
    /// cursor, and the position after the stage is the FURTHEST any
    /// consumer reached — the same open-file-description semantics the
    /// GNU dup models.
    pub(super) fn fold_stage0_alias_consumption(
        &mut self,
        fd: u32,
        base: usize,
        consumed: usize,
        pipe_like: bool,
        payload: &str,
    ) {
        let Some((data, current)) = self.fd_table.input_snapshot_bytes(fd) else {
            return;
        };
        let consumed = if pipe_like && consumed > 0 {
            payload.len()
        } else {
            consumed
        };
        // Slice the payload at the consumed transport boundary (char
        // boundary) and convert to raw bytes: the endpoint cursor indexes
        // the raw data, the report counts transport chars.
        let boundary = payload
            .char_indices()
            .nth(consumed)
            .map(|(index, _)| index)
            .unwrap_or(payload.len());
        let consumed_raw =
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&payload[..boundary])
                .len();
        let target = base.saturating_add(consumed_raw).min(data.len());
        if target > current {
            self.fd_table.set_input_offset(fd, target);
        }
    }
}
