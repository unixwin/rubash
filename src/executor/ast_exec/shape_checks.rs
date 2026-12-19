use super::super::*;

impl Executor {
    /// can_optimize_connection (evalstring.c:143-151) inspects the UNIT's
    /// top tree, whose `second` is directly cm_simple only when the whole
    /// unit is one and_or tree (`true && cmd`); in a multi-command unit
    /// (`true; true && cmd`) the top second is itself a connection
    /// (bash's compound_list grammar groups each and_or first, then joins
    /// with `;`), so no TRY lands and the tail keeps the forked face
    /// (GNU 5.3.20: `bash -c 'true; true && printenv SHLVL'` exports the
    /// live level, `bash -c 'true && printenv SHLVL'` live-1).
    pub(super) fn exec_replace_shape_ok(command: &CommandNode, single_command_unit: bool) -> bool {
        if let Some(list) = &command.and_or_list {
            return single_command_unit
                && !command.background
                && command.redirects.is_empty()
                && command.redirect_in.is_none()
                && command.redirect_out.is_none()
                && command.redirect_err.is_none()
                && command.append.is_none()
                && command.redirect_err_append.is_none()
                && command.heredoc.is_none()
                && command.here_string.is_none()
                && command.heredoc_redirects.is_empty()
                && list
                    .commands
                    .last()
                    .is_some_and(Self::exec_replace_simple_shape_ok);
        }
        Self::exec_replace_simple_shape_ok(command)
    }

    /// rubash#3932: should_optimize_fork's command shape
    /// (builtins/evalstring.c:106-117) — a plain simple command, no
    /// compound forms, no pipeline membership, not timed or inverted.
    /// `allow_redirects` is false for the paren/comsub faces
    /// (subshell==0: redirects==0 required) and true for the procsub face
    /// (should_suppress_fork passes the SUBSHELL_PROCSUB bit, which
    /// relaxes the redirect check) and the async face (execute_cmd.c:4553
    /// sets CMD_NO_FORK after the early fork without a shape consult).
    pub(in crate::executor) fn nofork_spawn_simple_shape_ok(
        command: &CommandNode,
        allow_redirects: bool,
    ) -> bool {
        let _redirects_absent = command.redirects.is_empty()
            && command.redirect_in.is_none()
            && command.redirect_out.is_none()
            && command.redirect_err.is_none()
            && command.append.is_none()
            && command.redirect_err_append.is_none()
            && command.heredoc.is_none()
            && command.heredoc_body.is_none()
            && command.here_string.is_none()
            && command.heredoc_redirects.is_empty();
        if allow_redirects {
            !command.words.is_empty()
                && command.pipeline_command.is_none()
                && command.and_or_list.is_none()
                && command.time_command.is_none()
                && command.background_command.is_none()
                && command.inverted_command.is_none()
                && command.coproc_command.is_none()
                && command.for_command.is_none()
                && command.arithmetic_command.is_none()
                && command.if_command.is_none()
                && command.loop_command.is_none()
                && command.conditional_command.is_none()
                && command.subshell_command.is_none()
                && command.case_command.is_none()
                && command.select_command.is_none()
                && command.function_command.is_none()
                && command.brace_group.is_none()
                && command.pipe.is_none()
                && command.and_or.is_none()
                && !command.background
                && !command.inverted
                && !command.subshell
                && !command.subshell_end
        } else {
            Self::exec_replace_simple_shape_ok(command)
        }
    }

    /// rubash#3932: the qualifying tail of a walk-armed body (paren,
    /// comsub, procsub). GNU's mark lands on the body tree's `second` —
    /// directly cm_simple only. A single-unit body resolves through its
    /// and_or tree (`( true && cmd )` marks the tail element — GNU
    /// optimize_connection_fork, execute_cmd.c:2886, via the SUBSHELL_PAREN
    /// arm), while a multi-unit body's last `;` unit must itself be the
    /// plain simple command (`( true; cmd )` marks, `( true; true && cmd )`
    /// does not — GNU 5.3.20 exports the live level there: the body tree's
    /// second is itself a connection, so optimize_subshell_command's
    /// else-branch sets no TRY and the connection arm cannot fire).
    pub(in crate::executor) fn nofork_spawn_body_tail_ok(
        body: &[CommandNode],
        allow_redirects: bool,
    ) -> bool {
        let Some(command) = body.last() else {
            return false;
        };
        if body.len() == 1 {
            if let Some(list) = &command.and_or_list {
                return !command.background
                    && list.commands.last().is_some_and(|element| {
                        Self::nofork_spawn_simple_shape_ok(element, allow_redirects)
                    });
            }
        }
        Self::nofork_spawn_simple_shape_ok(command, allow_redirects)
    }

    /// rubash#3932: the wrapper-respawn child's async face — GNU's forked
    /// async child marks CMD_NO_FORK unconditionally (execute_cmd.c:4553),
    /// so the shape gate only excludes non-simple forms (compounds,
    /// pipelines, nested async); redirects and the `!` invert travel
    /// (execute_simple_command applies the tempenv and runs
    /// execute_disk_command in the child, redirects already consumed into
    /// the fork's stdio).
    pub(in crate::executor) fn nofork_spawn_async_simple_shape_ok(command: &CommandNode) -> bool {
        !command.words.is_empty()
            && command.pipeline_command.is_none()
            && command.and_or_list.is_none()
            && command.time_command.is_none()
            && command.background_command.is_none()
            && command.inverted_command.is_none()
            && command.coproc_command.is_none()
            && command.for_command.is_none()
            && command.arithmetic_command.is_none()
            && command.if_command.is_none()
            && command.loop_command.is_none()
            && command.conditional_command.is_none()
            && command.subshell_command.is_none()
            && command.case_command.is_none()
            && command.select_command.is_none()
            && command.function_command.is_none()
            && command.brace_group.is_none()
            && command.pipe.is_none()
            && command.and_or.is_none()
            && !command.background
            && !command.subshell
            && !command.subshell_end
    }

    fn exec_replace_simple_shape_ok(command: &CommandNode) -> bool {
        !command.words.is_empty()
            && command.pipeline_command.is_none()
            && command.and_or_list.is_none()
            && command.time_command.is_none()
            && command.background_command.is_none()
            && command.inverted_command.is_none()
            && command.coproc_command.is_none()
            && command.for_command.is_none()
            && command.arithmetic_command.is_none()
            && command.if_command.is_none()
            && command.loop_command.is_none()
            && command.conditional_command.is_none()
            && command.subshell_command.is_none()
            && command.case_command.is_none()
            && command.select_command.is_none()
            && command.function_command.is_none()
            && command.brace_group.is_none()
            && command.pipe.is_none()
            && command.and_or.is_none()
            && !command.background
            && !command.inverted
            && !command.subshell
            && !command.subshell_end
            && command.redirects.is_empty()
            && command.redirect_in.is_none()
            && command.redirect_out.is_none()
            && command.redirect_err.is_none()
            && command.append.is_none()
            && command.redirect_err_append.is_none()
            && command.heredoc.is_none()
            && command.heredoc_body.is_none()
            && command.here_string.is_none()
            && command.heredoc_redirects.is_empty()
    }
}
