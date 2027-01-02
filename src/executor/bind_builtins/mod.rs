//! `bind` builtin execution and the host-facing bind -x runner.
//!
//! GNU ownership: builtins/bind.def bind_builtin (option grammar and
//! dispatch order) + bashline.c:4593 bash_execute_unix_command (the
//! READLINE_LINE/READLINE_POINT/READLINE_MARK protocol around the
//! command execution) + bashline.c:4850 bind_keyseq_to_unix_command
//! (registration). The pure parsing/listing half lives in
//! [`crate::builtins::bind`]; this file holds the stateful half.
//!
//! reedline-upstream list (wt100 matrix rows that stay open because the
//! HOST line editor must implement the behavior — the engine side of
//! each is done here): multi-key sequences beyond what a host's key
//! parser accepts; and APPLYING the readline variable table's behavior
//! inside an editor (`editing-mode`/`keymap` are consumed by hosts
//! today; the rest of the 48-variable table is a data plane hosts read,
//! not an emulation). The `-p`/`-P`/`-l`/`-q` faces report GNU's full
//! tables (rubash#2338: the 176-name funmap and the per-keymap default
//! binding tables in [`crate::builtins::bind`]) over the effective map
//! the registry computes — what a host can DELIVER for a given function
//! stays the host's own concern, exactly as a GNU shell with a
//! different readline build would report its own map.

use std::io::Write;

use crate::parser::CommandNode;
use crate::shell::bind_registry::{BindEntry, BindKind};

use super::{ExecuteError, Executor};

/// Result of running a `bind -x` command on a keypress
/// (bashline.c:4593-4707). `line`/`point`/`mark` are the READLINE_*
/// variables read back after the command; `None` means the command left
/// them unset, which GNU treats as "keep the editor state as it was"
/// (bashline.c:4692-4700 only consults the variables when present).
/// READLINE_POINT/READLINE_MARK are CHARACTER offsets
/// (bashline.c:4540 readline_get_char_offset uses MB_STRLEN), clamped to
/// [0, buffer length] on read-back (readline_set_char_offset).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BindXRunOutcome {
    pub line: Option<String>,
    pub point: Option<usize>,
    pub mark: Option<usize>,
    /// The command's exit status. GNU redraws the edit line
    /// unconditionally when it is 124 (bashline.c:4701-4706 comment);
    /// hosts that always repaint after a widget can ignore it.
    pub status: i32,
    /// niubash#977: true when this run was unwound by an UNTRAPPED
    /// SIGINT — the foreground job died by SIGINT and the list
    /// threw to the top-level reader, discarding the rest of the
    /// command (GNU jobs.c:3316 waitchld ADDINTERRUPT). The
    /// verdict is recorded by the engine at the unit's
    /// unwind-capture point (the Q6 arm B unit signal-discard
    /// record, noted where the source driver classifies the
    /// unwind); `status` alone cannot carry it, because a discard
    /// and an ordinary failure share statuses. A trapped SIGINT
    /// (the trap runs and the list continues) and an ignored one
    /// (a no-op) both leave this false, as does normal completion
    /// and an `exit` jump. Hosts discard the edit line when it is
    /// true (and settle `$?` from the status per their own
    /// contract).
    pub interrupted: bool,
}

#[derive(Debug, Default, Clone)]
struct BindFlags {
    list_functions: bool,
    dump_readable: bool,
    dump_plain: bool,
    vars_readable: bool,
    vars_plain: bool,
    macros_readable: bool,
    macros_plain: bool,
    register_execute: bool,
    list_execute: bool,
    file: Option<String>,
    query: Option<String>,
    unbind_function: Option<String>,
    keymap: Option<String>,
    remove: Option<String>,
    execute_spec: Option<String>,
}

impl Executor {
    pub(in crate::executor) fn execute_bind(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let args: Vec<String> = cmd.words[1..].to_vec();
        // bind.def:122-123 warns before the listings and query_bindings.
        // Keep both descriptors in write order when the caller merges them.
        let log = super::trap_stack_builtins::OrderedOutputLog::new();
        let prefix = self.diagnostic_prefix();
        let line_editing_enabled = self.invocation_interactive();
        let status = self.bind_dispatch(
            &args,
            line_editing_enabled,
            &prefix,
            &mut log.stdout_writer(),
            &mut log.stderr_writer(),
        );
        self.write_buffered_builtin_output_chunks(cmd, &log)?;
        Ok(status)
    }

    /// bind.def:122-131 — the bind prologue, shared by the handler
    /// and the `--help` gate (rubash#3340): the line-editing warning
    /// prints first, then initialize_readline runs ONCE per process
    /// (bashline.c:278 bash_readline_initialized) — on the first
    /// `bind` invocation in ANY shell mode, which is what makes
    /// $INPUTRC/~/.inputrc apply to `bind -v` even under `-c` (GNU
    /// probe: INPUTRC + `bash --norc -c 'bind -v'` shows the file's
    /// variables). Both run BEFORE the option scan (CASE_HELPOPT at
    /// bind.def:191), so the gate replays this prologue before the
    /// long help — otherwise `bind --help` in a non-interactive
    /// shell loses its warning.
    pub(in crate::executor) fn bind_pre_help_prologue(
        &mut self,
        line_editing_enabled: bool,
        prefix: &str,
        stderr: &mut impl Write,
    ) {
        if !line_editing_enabled {
            let _ = writeln!(stderr, "{prefix}bind: warning: line editing not enabled");
        }
        if !self.bind_registry().borrow().readline_initialized {
            self.initialize_readline();
        }
    }

    /// internal_getopt port for bind's option string
    /// `"lvpVPsSXf:q:u:m:r:x:"` (bind.def:164). Bundled short options are
    /// allowed; option arguments may be attached (`-x'...'`) or separate.
    fn parse_bind_options(
        &self,
        args: &[String],
        flags: &mut BindFlags,
        stderr: &mut impl Write,
    ) -> Result<(), i32> {
        let prefix = self.diagnostic_prefix();
        let mut index = 0;
        while let Some(arg) = args.get(index) {
            if arg == "--" {
                return Ok(());
            }
            if !arg.starts_with('-') || arg == "-" {
                return Ok(());
            }
            let chars: Vec<char> = arg[1..].chars().collect();
            let mut offset = 0;
            while offset < chars.len() {
                let option = chars[offset];
                let takes_value = matches!(option, 'f' | 'q' | 'u' | 'm' | 'r' | 'x');
                match option {
                    'l' => flags.list_functions = true,
                    'p' => flags.dump_readable = true,
                    'P' => flags.dump_plain = true,
                    'v' => flags.vars_readable = true,
                    'V' => flags.vars_plain = true,
                    's' => flags.macros_readable = true,
                    'S' => flags.macros_plain = true,
                    'X' => flags.list_execute = true,
                    'f' | 'q' | 'u' | 'm' | 'r' => {}
                    // -x both sets the flag and takes a value; the value
                    // consumption below handles the argument.
                    'x' => flags.register_execute = true,
                    other => {
                        let _ = writeln!(stderr, "{prefix}bind: -{other}: invalid option");
                        let _ = crate::builtins::bind::write_usage(stderr);
                        return Err(2);
                    }
                }
                if takes_value {
                    let rest: String = chars[offset + 1..].iter().collect();
                    let value = if !rest.is_empty() {
                        rest
                    } else {
                        index += 1;
                        match args.get(index) {
                            Some(value) => value.clone(),
                            None => {
                                let _ = writeln!(
                                    stderr,
                                    "{prefix}bind: -{option}: option requires an argument"
                                );
                                let _ = crate::builtins::bind::write_usage(stderr);
                                return Err(2);
                            }
                        }
                    };
                    match option {
                        'f' => flags.file = Some(value),
                        'q' => flags.query = Some(value),
                        'u' => flags.unbind_function = Some(value),
                        'm' => flags.keymap = Some(value),
                        'r' => flags.remove = Some(value),
                        'x' => flags.execute_spec = Some(value),
                        _ => unreachable!("takes_value set covers these"),
                    }
                    break;
                }
                offset += 1;
            }
            index += 1;
        }
        Ok(())
    }
}

mod dispatch;
mod registry_and_runner;
use registry_and_runner::{bind_kind_of, collect_positional, same_keymap};
