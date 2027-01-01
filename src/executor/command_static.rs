use super::command_execute::ThisCommandNameGuard;
use super::fd_table::{FdWriteEndpoint, FileFd, LentOutput};
use super::*;
use crate::parser::{PlannedFiles, Redirect, RedirectKind, SimpleCommandPlan};

/// Options whose per-command work exists only in the general path.
const GENERAL_PATH_OPTIONS: u64 =
    crate::builtins::set::shell_option_mask(&["xtrace", "keyword", "restricted"]);

/// The text a word made of inert bytes and literal quotes expands to, or
/// `None` when a byte could make its expansion depend on shell state.
fn static_word_text(raw: &str) -> Option<String> {
    let literal = |c: char| matches!(c, ' '..='~' | '\t' | '\n' | '\u{a1}'..='\u{d7ff}' | '\u{f900}'..='\u{fffd}');
    let mut text = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\'' | '"' => loop {
                match chars.next()? {
                    end if end == c => break,
                    '$' | '`' | '\\' if c == '"' => return None,
                    inner if literal(inner) => text.push(inner),
                    _ => return None,
                }
            },
            'a'..='z' | 'A'..='Z' | '0'..='9' => text.push(c),
            '_' | '.' | '/' | ':' | ',' | '-' | '+' | '%' | '@' | '=' => text.push(c),
            _ => return None,
        }
    }
    Some(text)
}

/// Builtins the short path may run: in-process, no descriptor or image
/// replacement of their own.
fn short_path_builtin(word: &str) -> bool {
    matches!(
        word,
        "declare"
            | "typeset"
            | "local"
            | "export"
            | "readonly"
            | "unset"
            | "set"
            | "shift"
            | "eval"
            | "let"
            | "return"
            | "break"
            | "continue"
            | "true"
            | "false"
            | ":"
            | "echo"
            | "printf"
            | "getopts"
            | "shopt"
            | "hash"
            | "alias"
            | "unalias"
            | "umask"
            | "type"
            | "pwd"
            | "cd"
            | "builtin"
    )
}

/// Builtins that only write to fd 1 and 2: nothing they do can observe or
/// replace the descriptor a redirect borrowed for them.
fn output_only_builtin(word: &str) -> bool {
    matches!(
        word,
        "echo"
            | "printf"
            | "declare"
            | "typeset"
            | "local"
            | "export"
            | "readonly"
            | "unset"
            | "shift"
            | "let"
            | "true"
            | "false"
            | ":"
            | "pwd"
            | "type"
            | "shopt"
            | "alias"
            | "unalias"
            | "hash"
    )
}

/// The shape of `cmd`'s redirect list, when it is one the short path
/// realizes. Target words are judged separately.
fn planned_files(cmd: &CommandNode) -> Option<PlannedFiles> {
    let (file, rest) = cmd.redirects.split_first()?;
    let plain = |redirect: &Redirect| {
        redirect.fd_var.is_none() && !support_names::is_injected_group_redirect(redirect)
    };
    let fd = file.fd.unwrap_or(1);
    if !plain(file)
        || !matches!(
            file.kind,
            RedirectKind::Output | RedirectKind::ClobberOutput | RedirectKind::Append
        )
        || !matches!(fd, 1 | 2)
        || cmd.redirect_in.is_some()
        || cmd.heredoc.is_some()
        || cmd.heredoc_body.is_some()
        || !cmd.heredoc_redirects.is_empty()
        || cmd.here_string.is_some()
        || cmd.here_string_carrier.is_some()
    {
        return None;
    }
    let dup_stderr = match rest {
        [] => false,
        [dup]
            if fd == 1
                && plain(dup)
                && dup.kind == RedirectKind::DuplicateOutput
                && dup.fd == Some(2)
                && dup.target == "&1" =>
        {
            true
        }
        _ => return None,
    };
    Some(PlannedFiles::Direct { fd, dup_stderr })
}

/// GNU execute_cmd.c:4617 expands argv separately from the ordered opens
/// at :5606. For literal output lists we can reuse argv and the unmodified
/// redirects. No word can require a process substitution or assignment
/// merge (subst.c:11229 expand_word_internal). Check the mirrors too.
fn literal_output_list(cmd: &CommandNode) -> bool {
    cmd.words
        .iter()
        .all(|word| assignment_helpers::is_expand_fast_literal_word(word))
        && cmd
            .redirects
            .iter()
            .chain(
                [
                    cmd.redirect_out.as_deref(),
                    cmd.append.as_deref(),
                    cmd.redirect_err.as_deref(),
                    cmd.redirect_err_append.as_deref(),
                ]
                .into_iter()
                .flatten(),
            )
            .all(|r| {
                r.is_output_side()
                    && r.fd_var.is_none()
                    && !support_names::is_injected_group_redirect(r)
                    && r.target_metadata.process_substitutions.is_empty()
                    && r.target_metadata.raw == r.target
                    && assignment_helpers::is_expand_fast_literal_word(
                        r.target.strip_prefix('&').unwrap_or(&r.target),
                    )
            })
}

/// The redirect fields of a node, set aside while its builtin runs.
struct NodeRedirects {
    list: Vec<Redirect>,
    mirrors: [Option<Box<Redirect>>; 4],
}

fn take_redirects(cmd: &mut CommandNode) -> NodeRedirects {
    NodeRedirects {
        list: std::mem::take(&mut cmd.redirects),
        mirrors: [
            cmd.redirect_out.take(),
            cmd.append.take(),
            cmd.redirect_err.take(),
            cmd.redirect_err_append.take(),
        ],
    }
}

fn put_redirects(cmd: &mut CommandNode, taken: NodeRedirects) {
    cmd.redirects = taken.list;
    let [out, append, err, err_append] = taken.mirrors;
    cmd.redirect_out = out;
    cmd.append = append;
    cmd.redirect_err = err;
    cmd.redirect_err_append = err_append;
}

/// What an admitted command word resolves to.
#[derive(Clone, Copy)]
pub(in crate::executor) enum ShortDispatch {
    Function,
    Builtin,
}

impl Executor {
    /// Decide, on a node's second run, what later runs may skip.
    pub(in crate::executor) fn note_simple_command_plan(cmd: &CommandNode, expanded: &CommandNode) {
        if cmd.cached_command_text.wants_plan() {
            cmd.cached_command_text
                .set_plan(Self::simple_command_plan(cmd, expanded));
        }
    }

    /// `None` unless the node is a literal command word plus arguments:
    /// no prefix assignment, substitution record or connector.
    fn simple_command_plan(cmd: &CommandNode, expanded: &CommandNode) -> Option<SimpleCommandPlan> {
        let word = cmd.words.first()?;
        let files = if cmd.redirects.is_empty() {
            None
        } else {
            if !output_only_builtin(word) {
                return None;
            }
            if let Some(files) = planned_files(cmd) {
                let target = &cmd.redirects[0];
                if static_word_text(&target.target_metadata.raw).as_ref() != Some(&target.target) {
                    return None;
                }
                Some(files)
            } else if literal_output_list(cmd) {
                Some(PlannedFiles::Ordered)
            } else {
                return None;
            }
        };
        // Everything below judges the command without its redirects.
        let stripped = files.map(|_| {
            let mut stripped = cmd.clone();
            take_redirects(&mut stripped);
            stripped
        });
        let shape = stripped.as_ref().unwrap_or(cmd);
        if !assignment_helpers::is_expand_fast_literal_word(word)
            || cmd.word_metadata.first()?.raw != *word
            || matches!(word.as_str(), "[" | "]" | "=" | "test")
            || word.starts_with('%')
            || !command_execute::hot_test_command_is_fast(shape)
            // Bare `:` and `D:` have entries of their own further down.
            || command_prepare::bare_colon_command_is_fast(shape)
            || windows_drive::bare_windows_drive_command_root(cmd).is_some()
            || Self::command_has_expandable_structure(shape)
            || command_is_shell_control_structure(shape)
            || cmd.arithmetic_command.is_some()
            || cmd.conditional_command.is_some()
            || cmd.function_command.is_some()
            || cmd.coproc_command.is_some()
            || cmd.brace_group.is_some()
            || !cmd.static_diag_clean.is_clean()
            || cmd.word_metadata.len() != cmd.words.len()
            || cmd
                .word_metadata
                .iter()
                .any(|metadata| !metadata.process_substitutions.is_empty())
        {
            return None;
        }
        let same_in_every_state = expanded.words.len() == cmd.words.len()
            && cmd
                .word_metadata
                .iter()
                .zip(&expanded.words)
                .all(|(metadata, word)| static_word_text(&metadata.raw).as_ref() == Some(word));
        let prepared = same_in_every_state.then(|| {
            let mut prepared = expanded.clone();
            if files != Some(PlannedFiles::Ordered) {
                take_redirects(&mut prepared);
            }
            Box::new(prepared)
        });
        Some(SimpleCommandPlan {
            builtin: short_path_builtin(word),
            expanded: prepared.filter(|prepared| {
                files == Some(PlannedFiles::Ordered)
                    || Self::expansion_needs_no_general_step(prepared, short_path_builtin(word))
            }),
            files,
        })
    }

    /// Whether nothing in the expanded words themselves calls for a step
    /// the short path leaves out.
    fn expansion_needs_no_general_step(expanded: &CommandNode, builtin: bool) -> bool {
        let Some(word) = expanded.words.first() else {
            return false;
        };
        if external_setup::command_needs_process_substitution_materialization(expanded) {
            return false;
        }
        !builtin
            || (builtin_table::builtin_table_row(word)
                .is_none_or(|row| !builtin_opt::help_opt_requested(row, &expanded.words[1..]))
                // `export -f` keeps its (empty) temporary-environment frame,
                // and PIPESTATUS's shape is tracked through that frame.
                && (!matches!(word.as_str(), "export" | "readonly" | "declare" | "typeset")
                    || (!expanded.words.iter().any(|word| word.contains("PIPESTATUS"))
                        && (!matches!(word.as_str(), "export" | "readonly")
                            || Self::attribute_builtin_absorbs_named_tempenv(expanded)))))
    }

    /// The prepared expansion of `cmd`, when this run may use it.
    pub(in crate::executor) fn static_simple_command<'a>(
        &self,
        cmd: &'a CommandNode,
    ) -> Option<(&'a CommandNode, ShortDispatch)> {
        let plan = cmd.cached_command_text.plan()?;
        let expanded = plan.expanded.as_deref()?;
        // A stored trap action has its lines rebased in place at each
        // firing, and a redirect can be spliced into a node the same way.
        let unchanged = match plan.files {
            None => command_execute::hot_test_command_is_fast(cmd),
            Some(PlannedFiles::Ordered) => {
                cmd.redirects == expanded.redirects
                    && cmd.redirect_out == expanded.redirect_out
                    && cmd.append == expanded.append
                    && cmd.redirect_err == expanded.redirect_err
                    && cmd.redirect_err_append == expanded.redirect_err_append
                    && cmd.redirect_in.is_none()
                    && cmd.heredoc.is_none()
                    && cmd.heredoc_body.is_none()
                    && cmd.heredoc_delimiter.is_none()
                    && cmd.heredoc_redirects.is_empty()
                    && cmd.here_string.is_none()
                    && cmd.here_string_carrier.is_none()
            }
            Some(files) => planned_files(cmd) == Some(files),
        };
        if expanded.line != cmd.line || !unchanged {
            return None;
        }
        let route = self.short_dispatch(expanded, plan.builtin)?;
        Some((expanded, route))
    }

    /// How a command whose words were just expanded may skip the rest of
    /// the general path.
    pub(in crate::executor) fn expanded_simple_command(
        &self,
        cmd: &CommandNode,
        expanded: &CommandNode,
    ) -> Option<ShortDispatch> {
        let plan = cmd.cached_command_text.plan()?;
        if expanded.words.first() != cmd.words.first() {
            return None;
        }
        let route = self.short_dispatch(expanded, plan.builtin)?;
        let builtin = matches!(route, ShortDispatch::Builtin);
        Self::expansion_needs_no_general_step(expanded, builtin).then_some(route)
    }

    /// `None` when anything in the current shell state needs the general
    /// simple-command path for this command word.
    fn short_dispatch(&self, expanded: &CommandNode, builtin: bool) -> Option<ShortDispatch> {
        let word = expanded.words.first()?;
        let state = &self.shell_state;
        let route = if state.functions.contains_key(word) {
            ShortDispatch::Function
        } else if builtin
            && !crate::builtins::dynamic::is_loaded(word)
            && !crate::builtins::enable::is_disabled(&state.env_vars, word)
        {
            ShortDispatch::Builtin
        } else {
            return None;
        };
        let admitted = !state.env_vars.any_shell_option(GENERAL_PATH_OPTIONS)
            && !self.posix_mode_enabled()
            && self.aliases_inactive()
            && !super::exec_profile::P_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
            // Latches and records an earlier command left for the next
            // general-path command to consume.
            && !state.arithmetic_expansion_error.get()
            && !state.arithmetic_nonfatal_error.get()
            && !state.arithmetic_nounset_error.get()
            && !state.parameter_bad_substitution.get()
            && !self.no_closing_brace_failure.get()
            && !self.parameter_assignment_failure.get()
            && !self.last_command_substitution_parse_error.get()
            && self.current_shell_substitution_exit.get().is_none()
            && self.pipeline_stage_word_memo.borrow().is_none()
            && self.deferred_locale_assignment_binds.is_empty()
            && !self.preopened_pending_preserved_once.get()
            && self.pending_preopened_redirects.borrow().is_empty();
        admitted.then_some(route)
    }

    /// `expanded_simple_command`'s run step. `None` leaves `expanded` as it
    /// was, for the general path.
    pub(in crate::executor) fn execute_expanded_short(
        &mut self,
        cmd: &CommandNode,
        expanded: &mut CommandNode,
    ) -> Option<Result<(), ExecuteError>> {
        let Some(files) = cmd.cached_command_text.plan()?.files else {
            let route = self.expanded_simple_command(cmd, expanded)?;
            return Some(self.execute_short_dispatch(expanded, route));
        };
        if files == PlannedFiles::Ordered || planned_files(expanded) != Some(files) {
            return None;
        }
        // The verdicts below are about the command without its redirects.
        let taken = take_redirects(expanded);
        let result = self
            .expanded_simple_command(cmd, expanded)
            .and_then(|route| self.execute_short_files(cmd, expanded, route, files));
        if result.is_none() {
            put_redirects(expanded, taken);
        }
        result
    }

    /// Ordered plans keep the normal redirect walk. Direct plans lend one
    /// open to fd 1/2 around the builtin. Returning `None` leaves the
    /// command untouched for the general path.
    pub(in crate::executor) fn execute_short_files(
        &mut self,
        cmd: &CommandNode,
        expanded: &CommandNode,
        route: ShortDispatch,
        files: PlannedFiles,
    ) -> Option<Result<(), ExecuteError>> {
        if !matches!(route, ShortDispatch::Builtin) {
            return None;
        }
        let PlannedFiles::Direct { fd, dup_stderr } = files else {
            return Some(self.execute_short_dispatch(expanded, route));
        };
        let endpoint = FdWriteEndpoint::File(self.open_planned_file(cmd.redirects.first()?)?);
        let dup = dup_stderr.then(|| self.fd_table.lend_output(2, endpoint.clone()));
        let lent = [Some(self.fd_table.lend_output(fd, endpoint)), dup];
        Some(self.run_short_dispatch(cmd, expanded, route, lent))
    }

    fn open_planned_file(&self, redirect: &Redirect) -> Option<std::rc::Rc<FileFd>> {
        let target = redirect.target.as_str();
        if redirect.kind == RedirectKind::Output
            && self.shell_state.env_vars.shell_option_enabled("noclobber")
        {
            return None;
        }
        let path = self.session_path(self.redirect_target_filesystem_path_for(redirect, target));
        if target != "/dev/null" {
            // Devices, FIFOs, sockets, links and /proc each have rules of
            // their own; only a regular or absent file is taken here.
            if target.starts_with("/dev/") || target.starts_with("/proc/") {
                return None;
            }
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_file() => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return None,
            }
        }
        let file = if redirect.kind == RedirectKind::Append {
            self.open_append_target_for(Some(redirect), target)
        } else {
            self.create_redirect_output_for(Some(redirect), target, redirect.clobber)
        };
        Some(FileFd::from_redirect_file(file.ok()?, path))
    }

    /// Run an admitted command: the general path without the steps that
    /// only a redirect, a prefix assignment or an expansion can need.
    pub(in crate::executor) fn execute_short_dispatch(
        &mut self,
        cmd: &CommandNode,
        route: ShortDispatch,
    ) -> Result<(), ExecuteError> {
        self.run_short_dispatch(cmd, cmd, route, [None, None])
    }

    /// `node` is the command as written (verdicts and diagnostics read it);
    /// `cmd` is what runs.
    fn run_short_dispatch(
        &mut self,
        node: &CommandNode,
        cmd: &CommandNode,
        route: ShortDispatch,
        lent: [Option<LentOutput>; 2],
    ) -> Result<(), ExecuteError> {
        let Some(word) = cmd.words.first() else {
            return Ok(());
        };
        let _this_command_name_guard = ThisCommandNameGuard {
            slot: self.shell_state.this_command_name.clone(),
        };
        self.alias_introduced_words.set(0);
        self.record_empty_fd_var_walk();
        let enclosing_name = self
            .shell_state
            .this_command_name
            .borrow_mut()
            .replace(word.clone());
        *self.shell_state.expansion_command_name.borrow_mut() = enclosing_name;
        let result = match route {
            ShortDispatch::Function => self.execute_function_command_invocation(cmd),
            // Only Ordered plans retain redirects. Recheck every fd, open
            // and error on every run (GNU redir.c:237 do_redirections).
            ShortDispatch::Builtin if !cmd.redirects.is_empty() => {
                Some(self.execute_materialized_command(cmd, ProcessSubstitutionFiles::default()))
            }
            ShortDispatch::Builtin => None,
        };
        let dispatch_result = match result {
            Some(result) => result,
            None => self.dispatch_admitted_builtin(node, cmd, word, lent),
        };
        self.finish_simple_dispatch(node, dispatch_result)
    }

    fn dispatch_admitted_builtin(
        &mut self,
        node: &CommandNode,
        cmd: &CommandNode,
        word: &str,
        lent: [Option<LentOutput>; 2],
    ) -> Result<(), ExecuteError> {
        let previous_command_name = self.assignment_command_name.replace(word.to_string());
        // apply_temporary_assignments for an empty list: builtins look at
        // the innermost frame, so this command still opens its own.
        self.tempenv_marks.push(self.tempenv_names.len());
        self.tempenv_bound_frames.push(TempenvBoundFrame::default());
        self.tempenv_promoted_names.clear();
        self.pipeline_stage_pre_traced.set(false);
        self.special_builtin_failed.set(false);
        let saved_external_marker = self.external_dispatch_ran.replace(false);
        let result = {
            let _profiler_command = super::profiler::enter_prepared_command(word);
            self.note_simple_command_dispatch(word);
            match self.execute_primary_builtin_command(cmd, word) {
                Ok(Some(result)) => result,
                Ok(None) => self.execute_late_builtin_command(cmd, word),
                Err(error) => Err(error),
            }
        };
        if self.take_builtin_write_failed() && self.exit_code == 0 {
            self.exit_code = 1;
        }
        super::shell_options::flush_process_stdout();
        // Before any trap or verdict: the redirect ends with the builtin.
        // Reverse order of lending.
        let [file, dup] = lent;
        for borrowed in [file, dup].into_iter().flatten() {
            self.fd_table.return_output(borrowed);
        }
        self.external_dispatch_ran.set(saved_external_marker);
        if !self.shell_state.procsub_adhoc_carriers.borrow().is_empty() {
            self.finish_process_substitutions(ProcessSubstitutionFiles::default())?;
        }
        self.finish_assignment_output_process_substitutions_for_command(cmd)?;
        self.restore_temporary_assignments(Vec::new());
        self.update_underscore_parameter(cmd);
        self.simple_command_outcome(node, result, previous_command_name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(source: &str) -> crate::parser::Ast {
        crate::parser::parse(&crate::lexer::tokenize(source))
    }

    #[test]
    fn plan_admits_only_state_independent_words() {
        let cases = [
            ("declare x=1", true),
            ("declare -i x=5 y", true),
            ("declare x='a b' y=\"c d\" z=e'f'\"g\"", true),
            ("eval 'x=$y; echo `z`'", true),
            ("set -- a 'b c' ''", true),
            ("declare x=$y", false),
            ("declare x=\"$y\"", false),
            ("declare x=~", false),
            ("echo {a,b}", false),
            ("echo *", false),
            ("echo $'a'", false),
            ("echo a\\ b", false),
            ("unset a[1]", false),
            ("declare --help", false),
            ("export -f f", false),
            ("export PIPESTATUS", false),
        ];
        for (source, admitted) in cases {
            let ast = parsed(source);
            let cmd = &ast.commands[0];
            let mut executor = Executor::new();
            for _ in 0..3 {
                let _ = executor.execute_command(cmd);
            }
            assert_eq!(
                executor.static_simple_command(cmd).is_some(),
                admitted,
                "{source}"
            );
        }
        for source in [
            "echo a >/dev/null",
            "x=1 declare y=2",
            "[ a = a ]",
            "%1",
            "ls",
        ] {
            let ast = parsed(source);
            let cmd = &ast.commands[0];
            let expanded = cmd.clone();
            let plan = Executor::simple_command_plan(cmd, &expanded);
            assert!(!plan.is_some_and(|plan| plan.builtin), "{source}");
        }
    }

    #[test]
    fn prepared_words_equal_a_fresh_expansion() {
        for source in [
            "declare x=1",
            "typeset -u x='a b' \"y=c d\"",
            "eval 'x=$y'",
            "printf '%s\\n' a",
            "local v=''",
        ] {
            let ast = parsed(source);
            let cmd = &ast.commands[0];
            let mut executor = Executor::new();
            let expanded = executor.expand_command_words(cmd).unwrap();
            let plan = Executor::simple_command_plan(cmd, &expanded);
            // The first run marks the node clean; without it there is no plan.
            assert!(plan.is_none(), "{source}");
            let _ = executor.execute_command(cmd);
            let plan = Executor::simple_command_plan(cmd, &expanded).unwrap();
            for ifs in [" ", "x", "", "a:"] {
                executor
                    .shell_state
                    .env_vars
                    .insert("IFS".to_string(), ifs.to_string());
                let fresh = executor.expand_command_words(cmd).unwrap();
                let prepared = plan.expanded.as_deref().unwrap();
                assert_eq!(prepared.words, fresh.words, "{source} IFS={ifs:?}");
                assert_eq!(prepared.word_metadata, fresh.word_metadata, "{source}");
            }
        }
    }

    #[test]
    fn shell_state_changes_withdraw_the_short_path() {
        let ast = parsed("declare x=1");
        let cmd = &ast.commands[0];
        let mut executor = Executor::new();
        for _ in 0..3 {
            executor.execute_command(cmd).unwrap();
        }
        assert!(matches!(
            executor.static_simple_command(cmd),
            Some((_, ShortDispatch::Builtin))
        ));
        for (toggle, undo) in [
            ("set -x", "set +x"),
            ("set -k", "set +k"),
            ("set -o posix", "set +o posix"),
            ("enable -n declare", "enable declare"),
        ] {
            executor.execute_ast(&parsed(toggle)).unwrap();
            assert!(executor.static_simple_command(cmd).is_none(), "{toggle}");
            executor.execute_ast(&parsed(undo)).unwrap();
            assert!(executor.static_simple_command(cmd).is_some(), "{undo}");
        }
        executor.execute_ast(&parsed("declare() { :; }")).unwrap();
        assert!(matches!(
            executor.static_simple_command(cmd),
            Some((_, ShortDispatch::Function))
        ));
        // A clone starts over: it may be mutated before it runs.
        assert!(executor.static_simple_command(&cmd.clone()).is_none());
    }

    #[test]
    fn a_node_rebased_in_place_leaves_the_prepared_expansion() {
        let mut ast = parsed("declare x=1");
        let mut executor = Executor::new();
        for _ in 0..3 {
            executor.execute_command(&ast.commands[0]).unwrap();
        }
        assert!(executor.static_simple_command(&ast.commands[0]).is_some());
        ast.commands[0].line = ast.commands[0].line.map(|line| line + 7);
        assert!(executor.static_simple_command(&ast.commands[0]).is_none());
    }

    #[test]
    fn literal_file_redirects_are_planned() {
        for (source, admitted) in [
            ("echo a >/dev/null", true),
            ("echo a >>/dev/null", true),
            ("declare x=1 2>/dev/null", true),
            ("true >/dev/null 2>&1", true),
            ("echo a 2>&1 >/dev/null", false),
            ("echo a >$f", false),
            ("echo a >/dev/n*", false),
            ("echo a 3>/dev/null", false),
            ("echo a {v}>/dev/null", false),
            ("echo a >/dev/null >/dev/null", false),
            ("eval : >/dev/null", false),
        ] {
            let ast = parsed(source);
            let cmd = &ast.commands[0];
            let mut executor = Executor::new();
            for _ in 0..3 {
                let _ = executor.execute_command(cmd);
            }
            let planned = executor
                .static_simple_command(cmd)
                .is_some_and(|(expanded, _)| expanded.redirects.is_empty())
                && cmd
                    .cached_command_text
                    .plan()
                    .is_some_and(|plan| plan.files.is_some());
            assert_eq!(planned, admitted, "{source}");
        }
    }

    #[test]
    fn ordered_output_plans_keep_the_redirects_and_recheck_the_node() {
        for source in [
            "echo a &>/dev/null",
            "echo a 2>&1 >/dev/null",
            "echo a >&- >/dev/null",
            "echo a 3>&1 >/dev/null",
        ] {
            let mut ast = parsed(source);
            let cmd = &mut ast.commands[0];
            let mut executor = Executor::new();
            for _ in 0..3 {
                executor.execute_command(cmd).unwrap();
            }
            let (prepared, _) = executor.static_simple_command(cmd).expect(source);
            assert_eq!(prepared.redirects, cmd.redirects, "{source}");
            cmd.redirects[0].fd = Some(9);
            assert!(executor.static_simple_command(cmd).is_none(), "{source}");
        }
        for source in [
            "echo a &>$file",
            "echo a 2>&$fd >/dev/null",
            "echo a {fd}>out",
            "echo a > >(cat)",
            "echo a <in >out",
        ] {
            assert!(
                !literal_output_list(&parsed(source).commands[0]),
                "{source}"
            );
        }
    }

    #[test]
    fn bare_colon_keeps_its_own_entry() {
        let ast = parsed(":");
        let cmd = &ast.commands[0];
        let mut executor = Executor::new();
        for _ in 0..3 {
            executor.execute_command(cmd).unwrap();
        }
        assert!(cmd.cached_command_text.plan().is_none());
    }
}
