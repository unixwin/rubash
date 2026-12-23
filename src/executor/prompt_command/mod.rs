//! PROMPT_COMMAND execution, ported from GNU eval.c:305
//! `execute_prompt_command()`:
//!
//! - a set indexed array runs each non-empty element in order
//!   (eval.c:286 `execute_array_command` skips empty elements);
//! - an associative array is a no-op ("currently don't allow associative
//!   arrays here", eval.c:324-325);
//! - a plain string runs once via the evalstring equivalent;
//! - unset/invisible/empty returns before any work (eval.c:314-316).
//!
//! GNU calls this from `parse_command` (eval.c:336 "This is where
//! PROMPT_COMMAND is executed") under `interactive && bash_input.type !=
//! st_string && parser_expanding_alias() == 0` — i.e. before each primary
//! prompt read. Interactive hosts (rubash's own REPL loops, embedding
//! shells) drive it from their pre-prompt hook.
//!
//! Shape dispatch uses `${var@a}` attribute expansion, the shell-space
//! equivalent of GNU's `array_p`/`assoc_p` cell-type checks, so the
//! engine's own array semantics decide the branch.

impl crate::executor::Executor {
    /// evalstring.c parse_and_execute flag for PROMPT_COMMAND: the runner
    /// text is not a readline line and never enters the history list
    /// (eval.c:318-330 execute_variable_command passes the string straight
    /// to parse_and_execute; nothing in that path calls bash_add_history).
    /// The grouped driver consults this marker to skip both the history
    /// EXPANSION and the RECORD of the runner lines.
    pub(crate) const PROMPT_COMMAND_NOHIST: &str = "__RUBASH_PC_NOHIST";

    /// Run PROMPT_COMMAND per GNU eval.c:305. Returns the last executed
    /// element's exit status, or None when nothing ran (unset, empty,
    /// associative array).
    pub fn execute_prompt_command(&mut self) -> Option<i32> {
        // eval.c:314-316: absent/unset/invisible -> no work. An unset-but-
        // declared variable still occupies env storage with an empty value,
        // and the empty-string check below covers eval.c:329-330's
        // `command_to_execute && *command_to_execute`.
        let value = self.get_env("PROMPT_COMMAND").map(str::to_owned)?;
        if value.trim().is_empty() {
            return None;
        }

        // eval.c:322-327: the array_p/assoc_p dispatch on the variable's
        // cell type. eval.c:324-325 refuses associative arrays outright.
        if self.is_assoc_parameter_array("PROMPT_COMMAND") {
            return None;
        }

        let session = self.get_session_history();
        self.set_env(Self::PROMPT_COMMAND_NOHIST, "1");
        let array_storage = self.parameter_array_storage("PROMPT_COMMAND");
        let code = if array_storage
            .as_deref()
            .is_some_and(crate::executor::arrays::is_array_storage)
        {
            // eval.c:286-307 execute_array_command: a plain C loop over
            // array_to_argv; each non-empty element goes through its OWN
            // execute_variable_command (eval.c:318-330 ->
            // parse_and_execute), so nothing an ELEMENT evaluates can
            // unwind the loop — a failing status is discarded and a
            // `break` inside an element is a top-level "only meaningful in
            // a `for', `while', or `until' loop" error while the remaining
            // elements still run (verified GNU bash 5.3.0). The old
            // shell-level `for ... eval` runner shared ITS loop with the
            // evaluated text, so an element's `break` broke the runner
            // itself and silently dropped every later element
            // (rubash#430). Existing elements in index order (GNU
            // array_to_argv walks the element list — sparse holes never
            // stop the walk), empties skipped (eval.c:296-298).
            let storage = array_storage?;
            let mut last = 0;
            for (_, element) in crate::executor::arrays::indexed_array_entries(&storage) {
                let element = crate::executor::arrays::normalize_array_expanded_value(element);
                if !element.is_empty() {
                    last = self.run_prompt_command_text(&element, session.clone());
                    // eval.c:291-301 execute_array_command: the element's
                    // parse_and_execute re-raises an EXITPROG/ERREXIT jump
                    // (evalstring.c:618-619), and the longjmp UNWINDS this
                    // loop — elements after an `exit` element never run
                    // (verified WSL GNU 5.3.0: PC=([0]='echo A' [1]='exit'
                    // [2]='echo C') prints only A, rc 0). run_prompt_command_text
                    // re-arms the jump below; stop the walk to match.
                    if self.exit_jump_pending.get() {
                        break;
                    }
                }
            }
            last
        } else {
            // eval.c:327-330: a plain string runs once — the text itself is
            // the parse_and_execute payload (execute_variable_command),
            // with no extra eval layer.
            self.run_prompt_command_text(&value, session)
        };
        self.remove_env(Self::PROMPT_COMMAND_NOHIST);
        Some(code)
    }

    /// eval.c:318-330 execute_variable_command: parse_and_execute the text
    /// in the CURRENT shell environment, never recording it as a readline
    /// line (eval.c:305 execute_prompt_command -> execute_variable_command
    /// -> parse_and_execute(..., SEVAL_NONINT|SEVAL_NOHIST); nothing in
    /// that path calls bash_add_history). SEVAL_NONINT zeroes the
    /// `interactive` global for the duration (evalstring.c:284-285, restored
    /// at :612 from interactive_shell): the exit.def:59-62 interactive
    /// "exit" echo is suppressed while the text runs (verified WSL GNU 5.3.0
    /// piped-`-i`: PROMPT_COMMAND='exit' dies rc=0 with NO "exit" echo), and
    /// the `__RUBASH_INTERACTIVE_FLAG_OFF` env is this engine's stand-in for
    /// that zeroed global. A top-level unwind inside the text — a real
    /// `exit`, or the errexit break — is RE-ARMED as the exit jump the
    /// caller must honor: evalstring.c:396-403 catches EXITPROG/ERREXIT at
    /// parse_and_execute's own setjmp and :618-619 re-raises
    /// jump_to_top_level, so the jump continues through
    /// execute_variable_command into the reader's top level and ends the
    /// shell (rubash#433; verified: PC='exit' dies rc=0, PC='exit 5' dies
    /// rc=5, PC='set -e; false' dies rc=1 — while a parse error
    /// (PC='echo )') and a plain failing status (PC='false') leave the shell
    /// alive). The session history list stays live across the prompt —
    /// bash-it themes drive `history -a/-c/-r` from PROMPT_COMMAND against
    /// the user's own list, and the grouped driver's fresh-SessionHistory
    /// swap + self-record used to append the whole runner into $HISTFILE at
    /// every prompt and drop the commands typed since the last prompt
    /// (wt90/themehang). PROMPT_COMMAND_NOHIST gates both the history
    /// EXPANSION and the RECORD inside that driver.
    fn run_prompt_command_text(
        &mut self,
        text: &str,
        session: Option<std::rc::Rc<std::cell::RefCell<crate::history::SessionHistory>>>,
    ) -> i32 {
        // evalstring.c:284-285 / :612 — SEVAL_NONINT's zeroed `interactive`
        // global, keyed the way main.rs's `bash -i script` path keys it.
        self.set_env("__RUBASH_INTERACTIVE_FLAG_OFF", "1");
        // parse.y:3013/3021 execute_variable_command brackets the PC's
        // parse_and_execute with save_parser_state/restore_parser_state;
        // the snapshot carries last_command_exit_value (parse.y:7248) and
        // PIPESTATUS (:7250) and is written back at :7313/:7315 — a PC that
        // returns normally leaves $? and PIPESTATUS untouched (verified WSL
        // GNU 5.3.0 piped-`-i`: after PROMPT_COMMAND=false the next typed
        // command sees $? = the pre-PC value, 0). The restore line sits
        // AFTER parse_and_execute, so the re-raised exit jump longjmps past
        // it — an `exit'/errexit unwind keeps the jump's status (verified:
        // PC='exit 5' -> rc 5, PC='set -e; false' -> rc 1).
        let saved_exit_code = self.exit_code;
        let saved_pipestatus = self.shell_state.pipestatus.clone();
        // parse.y:3017 execute_variable_command also snapshots `$_` around
        // the PC's parse_and_execute (last_lastarg = save_lastarg();
        // save_parser_state itself carries no lastarg — parse.y:7248/:7250
        // cover only the exit value and PIPESTATUS) and :3022-3023 rebinds
        // it on every normal return (bind_lastarg). Without the bracket, a
        // PC whose text runs commands (bash-preexec's install string, wezterm
        // user-var hooks — rubash#797's asset) leaves `$_` on the PC's OWN
        // last command word, and the DEBUG trap installed by that PC then
        // hands that leaked word to `preexec "$_"` instead of the last
        // user-command word (verified WSL GNU 5.3.0 piped-`-i`: after
        // PROMPT_COMMAND='bp_install' renders, the DEBUG trap's "$_" is
        // still the last typed word — `trap -p DEBUG`'s DEBUG — while the
        // unbracketed engine reported `bp_install`). bind_lastarg(NULL)
        // binds the null string (execute_cmd.c:4192-4193), so an unset
        // pre-PC `$_` comes back as "".
        let saved_underscore = self.shell_variable_value("_");
        let (status, exit_shell) = match session {
            Some(session) => {
                crate::script_driver::run_script_with_history_in_tracked(self, text, session, None)
            }
            // No live session: the scratch must install only when no host
            // provider owns the interactive list — a provider IS
            // the_history_list, and a per-prompt scratch installing over it
            // emptied `history`/`fc` for the rest of the session
            // (unixwin/niubash#508).
            None => {
                crate::script_driver::run_script_with_fresh_history_in_tracked(self, text, None)
            }
        };
        self.remove_env("__RUBASH_INTERACTIVE_FLAG_OFF");
        if exit_shell {
            // evalstring.c:618-619: the re-raise. The reader's pre-prompt
            // hook takes the jump and unwinds its read loop; the exit status
            // is already in the executor (exit N set it before raising).
            // parse.y:3021's restore is skipped, like the longjmp past it.
            self.exit_jump_pending.set(true);
        } else {
            // parse.y:7313/:7315 restore_parser_state: $? and PIPESTATUS
            // roll back to the pre-PC values on every normal return.
            // GNU's restore is restore_pipestatus_array (variables.c):
            // a wholesale copy of the saved ARRAY over the current
            // array cell, indices included (rubash#1364 R3). Only a
            // live-array current cell takes it — the other shapes are
            // the frozen/absent cells set_pipestatus_array's gate
            // already refuses, and routing the saved values through
            // the status writer preserves exactly that gate.
            self.exit_code = saved_exit_code;
            if self.shell_state.pipestatus_shape == crate::shell::state::PipestatusShape::LiveArray
            {
                self.shell_state.pipestatus = saved_pipestatus;
            } else {
                self.set_pipestatus(saved_pipestatus.iter().map(|(_, status)| *status));
            }
            // parse.y:3022-3023 bind_lastarg(last_lastarg): `$_` likewise
            // rolls back on the normal path only — the exit-jump longjmp
            // skips the restore, same skip rule as the status above.
            self.bind_underscore(saved_underscore.as_deref().unwrap_or(""));
        }
        status
    }
}

#[cfg(test)]
mod tests;
