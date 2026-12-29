use super::command_registry::{cmd_late_dispatch_slot, LateSlot};
use super::*;

impl Executor {
    pub(in crate::executor) fn execute_command_without_aliases_late_builtin(
        &mut self,
        cmd: &CommandNode,
        word: &str,
    ) -> Result<(), ExecuteError> {
        // rubash#2036 S3: the name set is the registry's CmdLate
        // projection (command_registry::CMD_LATE_DISPATCH, carried in
        // the funnel's LateSlot shape since rubash#4204 slice 1); the
        // per-name BODIES are the simple dispatch's own
        // `execute_shared_late_slot` arms — one body set, two entry
        // points, no private replica switch here anymore. The
        // shared `test`/`[` disabled re-checks are inert on this
        // path: the `command` entry (command_no_alias.rs) already
        // routed a disabled word to `execute_external` before the
        // primary/late faces ran.
        match cmd_late_dispatch_slot(word) {
            Some(LateSlot::Jobs) => {
                // rubash#2397: inner roll (execute_cmd.c:4810-4813);
                // the outer `command` dispatch already rolled `Other`.
                // The funnel does this note in its pre-match gate, so
                // the shared body stays note-free.
                self.note_builtin_dispatch(crate::shell::BuiltinDispatchClass::Jobs);
                self.execute_shared_late_slot(cmd, LateSlot::Jobs)
            }
            Some(slot) => self.execute_shared_late_slot(cmd, slot),
            None => self.execute_external(cmd),
        }
    }
}
