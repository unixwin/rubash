use super::*;

impl Executor {
    /// The definition-site source recorded for a function definition
    /// (rubash#2732). GNU make_cmd.c:746-762 `make_function_def`: the
    /// recorded `source_file` is BASH_SOURCE[0] at definition time when
    /// the array is non-empty; when it is empty the default runs
    /// "environment" (before shell initialization — unreachable here,
    /// environment imports never pass through `define_function`),
    /// then `"main"` for an interactive shell, then `dollar_vars[0]`
    /// for the `-c` form. The engine's stack top is BASH_SOURCE[0]
    /// whenever a frame exists (a script file, a sourced file, the
    /// `-c` seed), so only the empty-stack interactive case diverges:
    /// a function defined at the interactive top level records
    /// `"main"`, not the shell-name seed `current_bash_source`
    /// falls back to. `current_bash_source` itself is left alone —
    /// its other consumer (the call-frame fallback for imported
    /// functions) and the diagnostic name faces share it.
    pub(in crate::executor) fn definition_source(&self) -> String {
        if self.shell_state.bash_source_stack.is_empty() && self.invocation_interactive() {
            return "main".to_string();
        }
        self.current_bash_source()
    }

    pub(in crate::executor) fn define_function(
        &mut self,
        cmd: &CommandNode,
        function: &FunctionCommand,
    ) -> Result<(), ExecuteError> {
        // GNU parse.y:3249 alias_expand_token expands aliases in the READER
        // — including inside a function body — so an alias supplying a
        // compound opener (`alias forever='while :;'` → `while :; do`)
        // parses structurally. The token-level body parse is alias-blind;
        // when it produced a parse error the verbatim body text is kept on
        // FunctionCommand::unparsed_body_source for ONE alias-aware retry
        // here before the diagnostic stands (modernish `forever do` loops
        // inside sourced .mm module bodies).
        let function_storage;
        let mut function = function;
        let mut body_alias_expanded = false;
        if let Some((source, base_line)) = function.unparsed_body_source.clone() {
            if let Some(mut body) = self.retry_function_body_with_aliases(&source, base_line) {
                // rubash#3209: the retried body never passed the
                // function parser, so apply the definition-line
                // restamp it would have received there (bare `name()`
                // definitions only).
                if !function.keyword && function.has_parentheses {
                    if let Some(definition_line) = cmd.line {
                        crate::parser::restamp_function_body_first_command(
                            &mut body,
                            definition_line,
                        );
                    }
                }
                function_storage = FunctionCommand {
                    body,
                    unparsed_body_source: None,
                    ..function.clone()
                };
                function = &function_storage;
                body_alias_expanded = true;
            }
        }
        // rubash#131: GNU parses a function definition as one unit — a
        // syntax error anywhere in the body aborts the reader at the
        // definition (parse.y parse_command -> report_syntax_error; e.g. an
        // extglob case pattern with the shopt off). The parser bubbles the
        // body's marker onto this node (support.rs
        // propagate_subtree_parse_error); the compound dispatch reaches
        // this point before the generic preamble, so report the
        // near-token diagnostic here.
        if let Some(spec) = cmd.get_assignment("__RUBASH_PARSE_ERROR_NEAR__") {
            self.mark_parse_error();
            let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);
            let token = fields.next().unwrap_or_default();
            let line = fields
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            eprintln!(
                "{}syntax error near unexpected token `{token}'",
                self.parser_error_prefix_for_line(line)
            );
            self.record_run_diagnostic(
                format!("syntax error near unexpected token `{token}'"),
                Some(line),
            );
            // parse.y:6865: no offending-line echo in an interactive shell.
            if self.offending_line_echo_enabled() {
                if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                    eprintln!("{}`{source}'", self.parser_error_prefix_for_line(line));
                }
            }
            self.exit_code = 2;
            return Err(ExecuteError::ExitCode(2));
        }
        // TODO(parse.y/execute_cmd.c): Bash stores a COMMAND tree plus source
        // metadata and function attributes. Keep the parsed body in a small
        // function table until the command representation is complete.
        // GNU execute_cmd.c::execute_intern_function -> general.c::
        // valid_function_word: a function name that contains `$', was quoted
        // or escaped, or is a `<(...)'/`>(...)' process-substitution-like
        // word is rejected with err_invalidid (non-fatal, rc=1, in default
        // mode). Under POSIX mode, special-builtin names are rejected as
        // "is a special builtin" and non-identifiers with err_invalidid;
        // both are fatal (EX_BADUSAGE=2, aborting the current subshell or
        // script via jump_to_top_level(ERREXIT)).
        let name_raw = function.name_metadata.raw.clone();
        let name_quoted = name_raw != function.name
            && (name_raw.contains('\'') || name_raw.contains('"') || name_raw.contains('\\'));
        let procsubst_like = name_raw.starts_with("<(") || name_raw.starts_with(">(");
        // rubash#462: an unquoted backquote span is part of the name WORD the
        // same way `$( ... )' is; GNU valid_function_word rejects the word
        // (`` `echo f`': not a valid identifier').
        let invalid_identifier =
            function.name.contains('$') || name_quoted || procsubst_like || name_raw.contains('`');
        let posix_mode = self.posix_mode_enabled();
        // The definition executes as a command under the ambient line
        // (execute_cmd.c: the definition's diagnostics use the global
        // line_number, which the reader/enclosing frame pinned — a
        // top-level definition reports its own parse-end line, one
        // inside `( ... )' the subshell's `)' line, rubash#3183). The
        // body's own end line is only the last-resort fallback for
        // frames that pinned nothing.
        let name_error_line = self
            .ambient_line
            .get()
            .or(cmd.end_line)
            .or(cmd.line)
            .or(function.body_end_line);
        let name_error_prefix = |executor: &Self| {
            name_error_line.map_or_else(
                || executor.diagnostic_prefix(),
                |line| executor.diagnostic_prefix_for_line(line),
            )
        };
        if invalid_identifier {
            // GNU error.c report_error writes to fd 2 as bound by the
            // enclosing redirections — `eprintln!` leaked this through
            // `( f(){ :; } ) 2>/dev/null` and `case $(...) esac 2>/dev/null`
            // (modernish ROFUNC.t).
            self.write_diagnostic_fd2(
                format!(
                    "{}`{}': not a valid identifier\n",
                    name_error_prefix(self),
                    name_raw
                )
                .as_bytes(),
            );
            if posix_mode {
                self.exit_code = 2;
                return Err(ExecuteError::FatalFunctionError(2));
            }
            self.exit_code = 1;
            return Ok(());
        }
        if posix_mode && is_posix_special_builtin(&function.name) {
            self.write_diagnostic_fd2(
                format!(
                    "{}`{}': is a special builtin\n",
                    name_error_prefix(self),
                    function.name
                )
                .as_bytes(),
            );
            self.exit_code = 2;
            return Err(ExecuteError::FatalFunctionError(2));
        }
        // GNU 5.3 builds with POSIX_RESTRICT_FUNCNAME undefined
        // (config-top.h:211), so posix mode does NOT reject non-identifier
        // function names (execute_cmd.c execute_intern_function only sets
        // pflags&1 under that ifdef). `!! () { fc -s "$@"; }` under
        // `set -o posix` defines the function (func.tests func5.sub).
        // GNU execute_cmd.c:6325-6331 (execute_intern_function): the
        // `readonly function' error fires only when find_function()
        // returns an EXISTING function and that function is readonly —
        // the guard protects a redefinition, never a first definition.
        // rubash#2543: a respawned `&`/`>(...)` child receives the
        // `__RUBASH_READONLY_FUNCTIONS` attribute transport at env import
        // (init.rs) BEFORE its `-c` prelude defines the inherited
        // functions (background_function_prelude — GNU's fork-inheritance
        // stand-in; a real fork copies the table by memory,
        // execute_cmd.c make_child, and defines nothing). Checking the
        // mark alone made every prelude definition of a readonly
        // function fail, printing a `name: readonly function' noise wall
        // and dropping the function entirely from the child (modernish:
        // 40 lines per async respawn). Gate on the function EXISTING as
        // GNU does: the prelude's first definition is admitted, and a
        // redefinition of the now-existing readonly function (by the
        // child's body) still errors.
        if self.shell_state.functions.contains_key(&function.name)
            && marked_env_names(&self.shell_state.env_vars, READONLY_FUNCTIONS)
                .iter()
                .any(|name| name == &function.name)
        {
            self.write_diagnostic_fd2(
                format!(
                    "{}{}: readonly function\n",
                    self.diagnostic_prefix(),
                    function.name
                )
                .as_bytes(),
            );
            self.exit_code = 1;
            return Ok(());
        }
        // rubash#2202: in a respawned child this body was re-parsed
        // from the prelude's collapsed re-render, so its node lines
        // name the prelude, not the original source. When the spawn
        // stamped the function's source span, re-seed the stored
        // body's lines from it (consumed once: a later redefinition
        // in this shell keeps its own parse lines). GNU needs no
        // such step — its forked child executes the parent's parsed
        // tree directly (execute_cmd.c:5351ff).
        let mut body_commands = function.body.clone();
        if let Some(spans) = self
            .shell_state
            .respawn_function_line_spans
            .remove(&function.name)
        {
            crate::parser::apply_command_line_spans(&mut body_commands, &spans);
        }
        self.shell_state.functions.insert(
            function.name.clone(),
            Rc::new(crate::executor::function_body::FunctionAst::new(
                body_commands,
            )),
        );
        // GNU expands aliases in the reader while the definition is
        // parsed (parse.y:3013 alias_expand_token), so the stored body is
        // already expanded. lexer::alias_stream does that for streamed
        // input; a body parsed from executor-level input (sourced `.`
        // file, eval) keeps raw words, so flag it — execute_function
        // suspends the ambient streamed marker for the body's duration
        // and the executor-level expand_aliases does the work then
        // (modernish `alias not='! '` inside sourced .mm function bodies).
        // A body that just succeeded through the alias-aware retry above
        // is already expanded like reader input — flag it as streamed.
        if self.alias_streamed() || body_alias_expanded {
            unmark_env_name(
                &mut self.shell_state.env_vars,
                UNSTREAMED_FUNCTION_BODIES,
                &function.name,
            );
        } else {
            mark_env_name(
                &mut self.shell_state.env_vars,
                UNSTREAMED_FUNCTION_BODIES,
                &function.name,
            );
        }
        if let Some(line) = cmd.line {
            self.shell_state.function_definition_locations.insert(
                function.name.clone(),
                FunctionDefinitionLocation {
                    line,
                    source: self.definition_source(),
                    body_open_line: function.body_open_line,
                },
            );
        } else {
            self.shell_state
                .function_definition_locations
                .remove(&function.name);
        }
        if command_has_input_or_output_redirects(cmd) {
            let mut redirects = CommandNode::new();
            redirects.redirect_in = cmd.redirect_in.clone();
            redirects.redirect_out = cmd.redirect_out.clone();
            redirects.append = cmd.append.clone();
            redirects.redirect_err = cmd.redirect_err.clone();
            redirects.redirect_err_append = cmd.redirect_err_append.clone();
            redirects.heredoc = cmd.heredoc.clone();
            redirects.heredoc_body = cmd.heredoc_body.clone();
            redirects.here_string = cmd.here_string.clone();
            redirects.here_string_carrier = cmd.here_string_carrier.clone();
            // rubash#1867: the numbered heredoc/herestring bodies live
            // in the parallel store — without them the call-time bind
            // sees the redirect nodes but no bodies to stage.
            redirects.heredoc_redirects = cmd.heredoc_redirects.clone();
            // GNU execute_cmd.c:5205 binds the definition's BODY command
            // (function_cell), whose `redirects' list carries the numbered
            // entries (`} 5</dev/null'); execute_command re-applies them
            // whenever the function runs (execute_cmd.c:854). Keep the
            // ordered list so the call-time wrap can bind the numbered fds
            // (fatal.sh FTL_FNREDIR: `fn 5<&-' must not close what the
            // definition opened for the body).
            redirects.redirects = cmd.redirects.clone();
            self.shell_state
                .function_definition_redirects
                .insert(function.name.clone(), redirects);
        } else {
            self.shell_state
                .function_definition_redirects
                .remove(&function.name);
        }
        // Print/roundtrip metadata: body kind plus the definition-level
        // redirect list (the generic `redirects` field collects `} >&2`
        // style trailing redirections at parse time).
        self.shell_state.function_def_infos.insert(
            function.name.clone(),
            FunctionDefInfo {
                body_kind: Some(function.body_kind),
                def_redirects: crate::parser::ast_print::collected_redirects(cmd),
            },
        );
        self.exit_code = 0;
        Ok(())
    }

    /// Retry a function body whose token-level parse produced a parse-error
    /// node, this time through the alias text stream (`expand_aliases_in_
    /// source` — parse.y:3249 alias_expand_token/push_string). Returns the
    /// re-parsed body only when it is parse-error-free; otherwise the
    /// original diagnostic stands.
    pub(in crate::executor) fn retry_function_body_with_aliases(
        &self,
        source: &str,
        base_line: usize,
    ) -> Option<Vec<CommandNode>> {
        let expanded = self.comsub_body_alias_splice(source);
        if expanded == source {
            return None;
        }
        let mut tokens = crate::lexer::tokenize(&expanded);
        if base_line > 1 {
            for token in &mut tokens {
                token.position += base_line - 1;
                // rubash#3605: end_position shares position's line space.
                token.end_position += base_line - 1;
                // rubash#3605: the gather end line shifts in lockstep
                // (see script_driver.rs).
                token.heredoc_end_line = token.heredoc_end_line.map(|line| line + base_line - 1);
            }
        }
        let body = crate::parser::parse_with_options(
            &tokens,
            crate::parser::ParseLoopOptions {
                stray_close_is_error: true,
                source_text: Some(expanded.into()),
                ..Default::default()
            },
        )
        .commands;
        crate::parser::find_body_parse_error(&body)
            .is_none()
            .then_some(body)
    }

    pub(in crate::executor) fn function_name_for_command_word(&self, word: &str) -> Option<String> {
        if self.shell_state.functions.contains_key(word) {
            return Some(word.to_string());
        }
        let unescaped = word.replace("\\=", "=");
        if unescaped != word && self.shell_state.functions.contains_key(&unescaped) {
            Some(unescaped)
        } else {
            None
        }
    }

    pub(in crate::executor) fn execute_function(
        &mut self,
        name: &str,
        args: &[String],
        call_cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        // rubash#815 profiler: the function entry/exit seam (GNU
        // execute_cmd.c:5200 execute_function). The Drop guard attributes
        // every exit form — normal return, `return`, `exit`, and the
        // expansion-failure / exit-code aborts — exactly once, so abort
        // shapes land on the function boundary like GNU's unwind-protected
        // frame restore does. Off path: one relaxed AtomicBool load.
        let _profiler_frame = super::profiler::enter_function(name);
        // GNU execute_cmd.c:5242 unwind_protect_int(line_number_for_err_trap):
        // a function body's leaf stamps are per-frame — on return the tracker
        // restores to the CALL's value, so an enclosing compound's redirect
        // failure reports the call line (rubash#3553).
        let saved_err_trap_line = self.err_trap_line.get();
        let result = self.execute_function_dispatch(name, args, call_cmd);
        self.err_trap_line.set(saved_err_trap_line);
        // rubash#846: a function call is a call boundary (GNU
        // execute_cmd.c:5200 execute_function runs the body as a fresh
        // frame) — an inner compound's own redirect failure arrives here
        // as plain status, never flipped. Discard the mark; the caller
        // judges by status only (`! f` with a failing redirect inside f
        // flips normally).
        self.compound_redirect_failed.set(false);
        result
    }
}

mod dispatch;
mod redirects;

use redirects::function_redirects_affect_body;
pub(in crate::executor) use redirects::FunctionCallStdinBinding;
