use super::*;

impl Executor {
    /// Single writer for `__RUBASH_CURRENT_LINE` (wt34/perf2). GNU's
    /// line_number is one process-local C int (execute_cmd.c SET_LINE_NUMBER
    /// sites) written by plain assignment; the env-map encoding paid an
    /// unconditional key+value String allocation at every loop-restore site
    /// (for-arith test/update restore twice per iteration where GNU's
    /// execute_cmd.c:3236 restore is an int store; word-list for restores
    /// once per value). Every writer now funnels through this ONE
    /// equality-gated entry point — the env entry (what builtin
    /// diagnostics and child environments consume) keeps exactly one
    /// author, and a byte-identical re-stamp skips the insert
    /// (idempotence-preserving; the perf11 stamp gate extended to the
    /// restore brackets).
    pub(crate) fn set_current_line_value(&mut self, line: usize) {
        self.shell_state
            .env_vars
            .stamp_line(LineStamp::Current, line);
    }

    /// rubash#817: push a fresh read-unit generation for a nested read —
    /// a `source`d file (builtins/source/execution.rs) or an `eval` string
    /// (trap_exec.rs execute_eval_source). GNU gives each such unit its own
    /// input stream (evalfile.c:253-257 push_stream; evalstring.c
    /// parse_and_execute's pushed string), and the executor-level alias
    /// same-read guard (arithmetic_aliases.rs alias_defined_on_current_line)
    /// compares (generation, line) so a definition recorded inside the unit
    /// can never collide with the sourcer's own later physical lines.
    /// Returns the caller's generation for exit_read_unit; the ceiling never
    /// decreases, so sibling units never share a value.
    pub(crate) fn enter_read_unit(&mut self) -> usize {
        let saved = self.shell_state.read_generation;
        self.shell_state.read_generation_ceiling =
            self.shell_state.read_generation_ceiling.wrapping_add(1);
        self.shell_state.read_generation = self.shell_state.read_generation_ceiling;
        saved
    }

    /// Restore the caller's read-unit generation saved by enter_read_unit.
    /// GNU's run_unwind_frame pops the pushed stream — restoring
    /// line_number — before source_file runs the RETURN trap
    /// (evalfile.c:395), so the trap action and every later sourcer command
    /// are read by the sourcer's own unit again.
    pub(crate) fn exit_read_unit(&mut self, saved: usize) {
        self.shell_state.read_generation = saved;
    }

    pub(in crate::executor) fn set_current_line(&mut self, cmd: &CommandNode) {
        // GNU execute_cmd.c: only some command kinds stamp `line_number`
        // from their own `->line` (cm_simple :936, cm_subshell :696,
        // cm_for :3001, cm_select :3513, cm_case :3653, cm_arith :3904,
        // cm_cond :4138, cm_arith_for :3236). while/until/if/group and the
        // connection/pipeline/&/! wrappers run under the ambient line —
        // the enclosing body's frozen line or, at top level, this
        // command's own parse-end line (see CommandNode::end_line).
        let own_line = command_sets_own_line(cmd);
        let line = if own_line {
            // cm_simple stamps Simple->line, which parse.y:5851 captured at
            // the END of the command's first word — a multi-line first word
            // (assignment RHS, quoted word) stamps its last line, and that
            // is the base every command substitution inside it is numbered
            // from (rubash#201: evalstring.c:345-346 keeps the enclosing
            // command's line for the string's first canonical line).
            simple_command_first_word_end_line(cmd).or(cmd.line)
        } else {
            self.ambient_line.get().or(cmd.end_line).or(cmd.line)
        };
        // The command's START line (first token) for the comsub here-document
        // paths: GNU gathers a comsub's here-document during the outer
        // script parse (parse.y parse_comsub yyparse ->
        // gather_here_documents), so those warnings carry the physical
        // `cat <<EOF` line, not the execution-time `line_number`
        // (comsub-eof0.sub: `foo=$(cat <<EOF ... EOF)` spanning lines 2-4
        // warns "line 4: ... at line 2" — physical, unaffected by
        // Simple->line).
        let start_line = if own_line {
            cmd.line
        } else {
            self.ambient_line.get().or(cmd.end_line).or(cmd.line)
        };
        if let Some(start_line) = start_line {
            self.shell_state
                .env_vars
                .stamp_line(LineStamp::Start, start_line);
        }
        if let Some(line) = line {
            // GNU's line_number is a C int (execute_cmd.c SET_LINE_NUMBER
            // sites) — restamping it per command costs nothing. The env
            // encoding pays a HashMap insert per stamp, and every command
            // is stamped twice (the reader loop stamps, then
            // execute_command stamps again); a body command inside a loop
            // re-stamps the SAME line thousands of times. Insert only when
            // the rendered value differs from what is already stored —
            // byte-identical inserts are idempotent, so skipping them
            // changes nothing observable.
            // GNU line_number_for_err_trap (execute_cmd.c:291): a second
            // tracker fed ONLY by the leaf kinds — simple :936, subshell
            // :696, arith :3904, cond :4138 — and by the ambient pins at
            // pipeline :2895 and the misc-compound frame :1141. The ERR
            // trap action for a compound's OWN redirect failure reports
            // this stale line rather than the compound's (execute_cmd.c:
            // 854-883), so `{ :; } </bad` names the previous leaf and a
            // failing compound inside a function names the call line
            // (rubash#3553). SET_LINE_NUMBER skips the write while the
            // ERR trap itself runs (the signal_in_progress guard).
            if !self.error_trap_running {
                if crate::executor::command_text::command_stamps_err_trap_line(cmd) {
                    self.err_trap_line.set(Some(line));
                } else if crate::executor::command_text::command_stamps_err_trap_line_ambient(cmd) {
                    // The ambient pin reads `line_number` — the LAST
                    // stamped line, which for/select/case advance by raw
                    // assignment too (execute_cmd.c:3000/3513/3653).
                    // `__RUBASH_CURRENT_LINE` still holds that stamp here;
                    // this command's own lands just below.
                    let last_stamped = self
                        .shell_state
                        .env_vars
                        .get("__RUBASH_CURRENT_LINE")
                        .and_then(|value| value.parse::<usize>().ok())
                        .or(self.ambient_line.get());
                    self.err_trap_line
                        .set(last_stamped.or(cmd.line).or(Some(line)));
                }
            }
            self.set_current_line_value(line);
            // GNU's line_number is a single process-global C int
            // (execute_cmd.c:295 SET_LINE_NUMBER writes the one global;
            // there is no per-builtin copy), so EVERY reader must see the
            // same value. The env_vars map is the canonical store, and the
            // session environment view is its second storage for the
            // builtins whose execute signatures carry no env map (alias,
            // help, kill, shift, shopt, setattr read it through
            // builtins::prefix::session_carrier). rubash#4205: that second
            // storage used to be the real process environment, where a
            // sibling session on another thread stamped its own lines
            // over ours; it is now this executor's own view, written
            // directly (never via the thread's stack, which may name
            // another lineage between runs).
            // rubash#2580: the mirror write used to be gated by a
            // 15-word whitelist matched on the RAW command words, so an
            // indirectly invoked builtin (`x=shift; $x 5`, host
            // call_function dispatch) read a stale or missing mirror and
            // printed diagnostics with the wrong/absent line, while
            // `echo kill` stamped the mirror for no reason. Write BOTH
            // storages on every stamp instead (the #2564 COLUMNS
            // both-storages shape): the view write still only happens
            // when the stamped value differs from the last one WE wrote —
            // a loop body re-stamps the same line thousands of times. The
            // gate compares against the last view write, not the map
            // value: ambient-line restores write the map directly, so a
            // map-equality gate left the view stale (alias/declare
            // diagnostics reported an earlier line).
            if self.line_session_env_value.get() != Some(line) {
                // set_current_line_value has already rendered this exact stamp.
                let rendered = &self.shell_state.env_vars["__RUBASH_CURRENT_LINE"];
                self.record_session_env("__RUBASH_CURRENT_LINE", Some(rendered));
                self.line_session_env_value.set(Some(line));
            }
            // The FILE half of the same frame stamp (rubash#3035):
            // wherever the line is current, the frame's file must be
            // current too — see stamp_current_file.
            self.stamp_current_file();
        }
    }

    /// rubash#3035: stamp the diagnostic frame's FILE into the
    /// `__RUBASH_CURRENT_FILE` carrier, in the same two storages and
    /// under the same equality gates as `__RUBASH_CURRENT_LINE`.
    ///
    /// GNU's diagnostic prolog name is `get_name_for_error`
    /// (error.c:90-120) = BASH_SOURCE[0]; at a function call the
    /// innermost frame's source is the function's DEFINITION file
    /// (execute_cmd.c:5310-5313 execute_function pushes the recorded
    /// `source_file`). `current_error_file_name` is that composed
    /// view — the same source `diagnostic_prolog` reads — but the
    /// builtins-layer diagnostics (the private `diagnostic_prefix`
    /// copies in test/ulimit/trap/cd/exec/...) only receive an env
    /// map or the session view, and the stored BASH_SOURCE mirror
    /// refreshes only at source-frame push/pop, never at function
    /// entry, so they cannot derive the frame file themselves. They
    /// used to pair the per-frame line with the top-level-only
    /// `__RUBASH_SCRIPT_NAME`, reporting the right line under the
    /// wrong file inside any sourced-file function.
    ///
    /// Stamping here — the per-command stamp every dispatch path
    /// already crosses — keeps the carrier equal to the composed
    /// view across function entry/exit, source, eval and trap frames
    /// with no paired push/pop bookkeeping. When the composed view
    /// names nothing, the carrier is removed and readers fall back
    /// to `__RUBASH_SCRIPT_NAME`, the pre-carrier behavior.
    fn stamp_current_file(&mut self) {
        // Both stores are already current for almost every command.
        if let Some(name) = self.current_error_file().filter(|name| !name.is_empty()) {
            let stored = self.shell_state.env_vars.get("__RUBASH_CURRENT_FILE");
            if stored.is_some_and(|stored| *stored == *name)
                && self.file_session_env_value.borrow().as_deref() == Some(&*name)
            {
                return;
            }
        }
        match self
            .current_error_file_name()
            .filter(|name| !name.is_empty())
        {
            Some(name) => {
                if self
                    .shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_FILE")
                    .map(String::as_str)
                    != Some(name.as_str())
                {
                    self.shell_state
                        .env_vars
                        .insert("__RUBASH_CURRENT_FILE".to_string(), name.clone());
                }
                if self.file_session_env_value.borrow().as_deref() != Some(name.as_str()) {
                    self.record_session_env("__RUBASH_CURRENT_FILE", Some(&name));
                    *self.file_session_env_value.borrow_mut() = Some(name);
                }
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_CURRENT_FILE");
                if self.file_session_env_value.borrow().is_some() {
                    self.record_session_env("__RUBASH_CURRENT_FILE", None);
                    *self.file_session_env_value.borrow_mut() = None;
                }
            }
        }
    }

    /// Runs `f` with GNU's ambient `line_number` pinned to `line` for its
    /// duration — the enclosing line-setting command's `->line` in force
    /// while its body executes (execute_cmd.c SET_LINE_NUMBER sites).
    /// Non-line-setting commands inside the body report diagnostics
    /// against this line rather than their own keyword line.
    pub(in crate::executor) fn with_ambient_line<T>(
        &mut self,
        line: Option<usize>,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let saved = self.ambient_line.replace(line);
        let result = f(self);
        self.ambient_line.set(saved);
        result
    }

    pub(in crate::executor) fn set_current_command(&mut self, cmd: &CommandNode) {
        // GNU the_printed_command_except_trap is only refreshed when no trap
        // action is running — every print site guards with
        // `signal_in_progress (DEBUG_TRAP) == 0 && running_trap == 0`
        // (execute_cmd.c:4499-4501 and the compound heads), so commands
        // executed inside a DEBUG/ERR/RETURN/signal trap action never replace
        // the trapped command's text that BASH_COMMAND exposes
        // (variables.c:1558 get_bash_command).
        if self.debug_trap_running
            || self.error_trap_running
            || self.return_trap_running
            || self.signal_trap_running
        {
            return;
        }
        // GNU set -v (verbose) echoes input lines as they are READ,
        // never at execution time (flags.c:284 echo_input_at_read =
        // verbose_flag; parse.y:2712 prints shell_input_line as the
        // reader consumes it). That echo lives at the read points —
        // script_driver::echo_verbose_input_lines, called from the
        // grouped reader's per-line consumption and from the
        // whole-string read units (rubash#2773). This preamble keeps
        // only the $BASH_COMMAND bookkeeping below; an execution-time
        // echo here rendered each command a second time (split at `;`,
        // comments dropped, compound bodies re-rendered per stage).
        // GNU the_printed_command is produced by print_command
        // (print_cmd.c), which covers every command form — a `[[ ]]`
        // node must record `[[ -n $unset ]]`, not a word-list dump
        // (`'[[' '-n' '$unset' ']]'`); pipelines record the full
        // `a | b` text. bash_command_source_text is that renderer;
        // bash_command_text only knows simple commands.
        // GNU `case` is the exception: execute_cmd.c:3655 prints only the
        // HEAD (`print_case_command_head` -> `case WORD in `), never the
        // clause list, so `$BASH_COMMAND` during the case word expansion is
        // the head. Rendering all N arms per execution here was also the
        // dominant per-arm cost of a literal-arm `case` loop.
        //
        // Literal fast render (same whitelist as the expansion fast
        // paths): an all-literal command's text is just its words joined
        // with single spaces — no renderer walk, no per-word String allocs.
        // Anything else falls through to the full renderer below, so the
        // stored text is byte-identical either way (the contract test pins
        // fast == slow on dispatch-verb and quoting shapes).
        let command = cmd
            .cached_command_text
            .get_or_init(|| render_current_command_uncached(cmd));
        // Same equality gate as the line stamps: GNU keeps
        // the_printed_command in a C global, so recording it is a pointer
        // store; inserting a byte-identical value into both env keys for
        // every repeated command in a loop is pure churn. Update in place
        // when the key already exists to reuse the String buffer.
        let needs_update = self
            .shell_state
            .env_vars
            .get("__RUBASH_LAST_COMMAND")
            .map(String::as_str)
            != Some(command);
        if needs_update {
            if let Some(slot) = self.shell_state.env_vars.get_mut("__RUBASH_LAST_COMMAND") {
                slot.clear();
                slot.push_str(command);
            } else {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_LAST_COMMAND".to_string(), command.to_string());
            }
            if let Some(slot) = self
                .shell_state
                .env_vars
                .get_mut("__RUBASH_CURRENT_COMMAND")
            {
                slot.clear();
                slot.push_str(command);
            } else {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_CURRENT_COMMAND".to_string(), command.to_string());
            }
        }
    }
}
