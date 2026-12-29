//! Direct route for `declare -p NAME...` over plain table variables.
//!
//! WHITELIST: every condition the full path would act on beyond printing
//! declines here, before anything is written or changed.

use super::*;

/// Names whose value, cell or listing is owned by something other than the
/// variable table; the full path renders them through dynamic views.
fn is_provider_name(name: &str) -> bool {
    name.starts_with("BASH")
        || name.starts_with("EPOCH")
        || matches!(
            name,
            "DIRSTACK"
                | "FUNCNAME"
                | "GROUPS"
                | "HISTCMD"
                | "LINENO"
                | "PIPESTATUS"
                | "RANDOM"
                | "SECONDS"
                | "SHELLOPTS"
                | "SRANDOM"
        )
}

impl Executor {
    /// `declare|typeset -p NAME...`. None = not provably a plain print.
    pub(super) fn try_declare_print_fast(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<Option<i32>, ExecuteError> {
        let [_, option, names @ ..] = cmd.words.as_slice() else {
            return Ok(None);
        };
        if option != "-p"
            || names.is_empty()
            || !names.iter().all(|name| self.prints_from_table(name))
            // The full path's allexport post-pass marks bare operands too.
            || self
                .shell_state
                .env_vars
                .shell_option_enabled("allexport")
        {
            return Ok(None);
        }
        let log = super::super::trap_stack_builtins::OrderedOutputLog::new();
        if !crate::builtins::declare::print_named_declarations(
            names,
            &self.shell_state.env_vars,
            &mut log.stdout_writer(),
        )? {
            return Ok(None);
        }
        self.write_buffered_builtin_output_chunks(cmd, &log)?;
        Ok(Some(0))
    }

    /// Whether the full path would only print this name: an identifier the
    /// table owns, no nameref (function scope localizes its target), and a
    /// typed cell the attribute sync would leave exactly as it is.
    fn prints_from_table(&self, name: &str) -> bool {
        if !is_shell_name(name) || is_provider_name(name) {
            return false;
        }
        let attrs = self.shell_state.env_vars.attr_of(name);
        let Some(cell) = self.shell_state.variables.get(name) else {
            return false;
        };
        let shape_settled = match cell.value {
            crate::shell::ShellValue::IndexedArray(_) => attrs.array,
            crate::shell::ShellValue::AssociativeArray(_) => attrs.assoc && !attrs.array,
            _ => !attrs.array && !attrs.assoc,
        };
        shape_settled
            && !attrs.nameref
            && cell.nameref.is_none()
            && cell.exported == attrs.exported
            && cell.readonly == attrs.readonly
            && cell.integer == attrs.integer
            && cell.uppercase == attrs.uppercase
            && cell.lowercase == attrs.lowercase
    }
}
