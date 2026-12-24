//! The one position of the shared fd-0 stream held in the FUNCTION_STDIN
//! mirror.
//!
//! In GNU the position belongs to the open file description, so a shell and
//! the children it forks always agree (subst.c:7143 command_substitute,
//! execute_cmd.c:1576 execute_in_subshell). The mirror is a text buffer
//! plus an offset in the variable table, and fork-like children work on a
//! copy of that table. A `read` that splits a multibyte character rewrites
//! the buffer at its cursor, after which its offset indexes its own buffer
//! only. So a child hands back its offset alone while the buffers are still
//! the same, and its buffer together with the offset once it has rewritten
//! it. Function calls need none of this: they run on the caller's table
//! (execute_cmd.c execute_function inherits fd 0 unchanged).

use std::rc::Rc;

use super::markers::{RAW_BYTE_MARKER_ESCAPE, RAW_BYTE_MARKER_FIRST, RAW_BYTE_MARKER_LAST};
use super::shell_options::fd0_stdin_redirect_winner;
use super::substitution_metadata::{bytes_to_shell_text, shell_text_to_raw_bytes};
use super::types::{FUNCTION_STDIN, FUNCTION_STDIN_OFFSET};
use super::*;
use crate::shell::var_table::VarTable;

/// A command substitution's consumption, waiting for the next `&mut`
/// consumer: the substitution runs on `&self` and cannot write it back.
#[derive(Debug)]
pub(in crate::executor) struct StdinWriteback {
    /// The parent's buffer the position was recorded against.
    pub(in crate::executor) fingerprint: u64,
    pub(in crate::executor) offset: usize,
    /// The buffer `offset` indexes, when the child rewrote its copy.
    pub(in crate::executor) rewritten: Option<Rc<String>>,
}

/// Where a child left the stream. `buffer` is present when the child
/// rewrote its copy, and `offset` then indexes that buffer.
pub(in crate::executor) struct ChildStdin {
    pub(in crate::executor) buffer: Option<String>,
    pub(in crate::executor) offset: usize,
    canonical: bool,
}

/// The buffer and cursor the next consumer sees. `rewritten` replaces
/// `input` when a pending write-back carries a rewritten copy.
pub(in crate::executor) struct StdinView<'a> {
    pub(in crate::executor) input: &'a str,
    pub(in crate::executor) offset: usize,
    pub(in crate::executor) rewritten: Option<Rc<String>>,
}

impl StdinView<'_> {
    pub(in crate::executor) fn buffer(&self) -> &str {
        self.rewritten.as_deref().map_or(self.input, String::as_str)
    }
}

fn stdin_offset(env: &VarTable) -> usize {
    env.get(FUNCTION_STDIN_OFFSET)
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0)
}

/// True when the unread bytes of `child` are a tail of those of `parent`:
/// a rewritten copy of this stream, not some other input the child bound.
///
/// A rewrite only respells the unit at the cursor as raw-byte marker
/// pairs, so the text behind those pairs is normally a tail of the parent's
/// text as it stands: one memory compare. Decoding both streams costs a
/// walk of the whole buffer for every child and is left for text that the
/// compare cannot settle.
fn continues_stream(parent: &str, child: &str) -> bool {
    parent.ends_with(skip_raw_byte_pairs(child))
        || shell_text_to_raw_bytes(parent).ends_with(&shell_text_to_raw_bytes(child))
}

fn skip_raw_byte_pairs(mut text: &str) -> &str {
    loop {
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(escape), Some(byte))
                if escape as u32 == RAW_BYTE_MARKER_ESCAPE
                    && (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(byte as u32)) =>
            {
                text = chars.as_str();
            }
            _ => return text,
        }
    }
}

/// The position a forked child (`child` started as a copy of `parent`)
/// reached on the parent's stream, or `None` when there is nothing to hand
/// back.
pub(in crate::executor) fn child_stdin_position(
    parent: &VarTable,
    child: &VarTable,
) -> Option<ChildStdin> {
    if child.stdin_rebound() {
        return None;
    }
    let parent_input = parent.get(FUNCTION_STDIN)?;
    let child_input = child.get(FUNCTION_STDIN)?;
    let offset = stdin_offset(child).min(child_input.len());
    let buffer = if child.stdin_rewrites() == parent.stdin_rewrites() {
        // Comparing the buffers costs the whole stream: only do it when
        // the cursor moved.
        if offset == stdin_offset(parent) || parent_input != child_input {
            return None;
        }
        None
    } else {
        let unread = parent_input.get(stdin_offset(parent)..)?;
        if !continues_stream(unread, child_input.get(offset..)?) {
            return None;
        }
        Some(child_input.clone())
    };
    Some(ChildStdin {
        buffer,
        offset,
        canonical: child.canonical_stdin(),
    })
}

/// Move `env` to the position `child_stdin_position` found.
pub(in crate::executor) fn adopt_child_stdin(env: &mut VarTable, child: ChildStdin) {
    if let Some(buffer) = child.buffer {
        let Some(input) = env.get_mut(FUNCTION_STDIN) else {
            return;
        };
        *input = buffer;
        if child.canonical {
            env.mark_stdin_canonical();
        }
    }
    env.insert(FUNCTION_STDIN_OFFSET.to_string(), child.offset.to_string());
}

/// The text offset `consumed` bytes past `from`, and, when that falls
/// inside a character, the replacement that spells the unread bytes there.
fn byte_position(
    input: &str,
    from: usize,
    consumed: usize,
    canonical: bool,
) -> (usize, Option<(usize, String)>) {
    let Some(slice) = input.get(from..) else {
        return (input.len(), None);
    };
    match read_helpers::byte_resume(slice, consumed) {
        read_helpers::ByteResume::At(end) => (from + end, None),
        read_helpers::ByteResume::Inside { end, rest } if canonical => {
            (from, Some((from + end, bytes_to_shell_text(&rest))))
        }
        read_helpers::ByteResume::Inside { .. } => {
            let bytes = shell_text_to_raw_bytes(slice);
            let left = &bytes[consumed.min(bytes.len())..];
            (from, Some((input.len(), bytes_to_shell_text(left))))
        }
    }
}

impl Executor {
    /// The mirror's cursor and the rewrite count it belongs to.
    pub(in crate::executor) fn stdin_cursor(&self) -> (usize, u64) {
        let env = &self.shell_state.env_vars;
        (stdin_offset(env), env.stdin_rewrites())
    }

    /// True when a function call reads the caller's FUNCTION_STDIN stream:
    /// nothing on the call rebinds fd 0. The body then runs on the same
    /// buffer and cursor, with nothing to copy in or fold back.
    pub(in crate::executor) fn function_call_shares_stdin(&self, cmd: &CommandNode) -> bool {
        self.function_stdin_is_command_source(cmd)
            && fd0_stdin_redirect_winner(cmd).is_none()
            && cmd.heredoc.is_none()
            && cmd.heredoc_body.is_none()
            && cmd.here_string.is_none()
            && cmd.here_string_carrier.is_none()
            && !cmd.heredoc_redirects.iter().any(|redirect| {
                redirect.fd_var.is_none() && (redirect.fd.is_none() || redirect.fd == Some(0))
            })
            && self.virtual_fd_stdin_remaining(0).is_none()
            && !matches!(
                self.fd_table.read_endpoint(0),
                Some(FdReadEndpoint::File(_))
            )
    }

    /// Report a pipeline stage's consumption to the driver, which indexes
    /// its own buffer (fold_stage0_stdin). `rewrites` is the table's
    /// rewrite count when the stage started; `rebound` says it left a
    /// descriptor on fd 0, so a buffer it rewrote is not the shell's.
    pub(in crate::executor) fn report_stage_stdin(
        &self,
        rewrites: u64,
        stage: &VarTable,
        rebound: bool,
    ) {
        let mut consumed = stdin_offset(stage);
        let mut rewritten = (stage.stdin_rewrites() != rewrites)
            .then(|| stage.get(FUNCTION_STDIN).cloned())
            .flatten();
        if rebound && rewritten.take().is_some() {
            consumed = 0;
        }
        self.pipeline_stdin_consumed.set(Some(consumed));
        self.pipeline_stdin_rewritten.replace(rewritten);
    }

    /// Fold what stage 0 read, of the stream staged from `base` on, into
    /// the shell's own cursor.
    pub(in crate::executor) fn fold_stage0_stdin(&mut self, base: usize) {
        let consumed = self.pipeline_stdin_consumed.take().unwrap_or(0);
        if let Some(stage) = self.pipeline_stdin_rewritten.take() {
            let same_stream = self
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN)
                .and_then(|input| input.get(base..))
                .zip(stage.get(consumed..))
                .is_some_and(|(unread, left)| continues_stream(unread, left));
            if same_stream {
                if let Some(input) = self.shell_state.env_vars.get_mut(FUNCTION_STDIN) {
                    input.truncate(base);
                    input.push_str(&stage);
                }
            }
        }
        self.shell_state.env_vars.insert(
            FUNCTION_STDIN_OFFSET.to_string(),
            (base + consumed).to_string(),
        );
    }

    /// The buffer and cursor the next consumer sees, counting a command
    /// substitution's pending write-back.
    pub(in crate::executor) fn function_stdin_view(&self) -> Option<StdinView<'_>> {
        let input = self.shell_state.env_vars.get(FUNCTION_STDIN)?;
        let mut view = StdinView {
            input,
            offset: stdin_offset(&self.shell_state.env_vars).min(input.len()),
            rewritten: None,
        };
        if let Some(writeback) = self.comsub_stdin_writeback.borrow().as_ref() {
            if writeback.fingerprint == Self::function_stdin_fingerprint(input) {
                match &writeback.rewritten {
                    Some(buffer) => {
                        view.offset = writeback.offset.min(buffer.len());
                        view.rewritten = Some(buffer.clone());
                    }
                    None => view.offset = view.offset.max(writeback.offset.min(input.len())),
                }
            }
        }
        Some(view)
    }

    /// Record that a substitution consumed the stream up to `offset` of
    /// the buffer `function_stdin_view` showed it.
    pub(in crate::executor) fn record_stdin_writeback(
        &self,
        offset: usize,
        rewritten: Option<Rc<String>>,
    ) {
        if let Some(input) = self.shell_state.env_vars.get(FUNCTION_STDIN) {
            self.comsub_stdin_writeback.replace(Some(StdinWriteback {
                fingerprint: Self::function_stdin_fingerprint(input),
                offset,
                rewritten,
            }));
        }
    }

    /// A substitution drained the whole stream.
    pub(in crate::executor) fn record_stdin_drained(&self) {
        if let Some(view) = self.function_stdin_view() {
            self.record_stdin_writeback(view.buffer().len(), view.rewritten.clone());
        }
    }

    /// Mark `consumed` bytes, counted from `from`, as read: the count a
    /// byte reader reports. A position inside a character can only be
    /// spelled by rewriting the buffer there (as read_function_stdin does
    /// per record).
    pub(in crate::executor) fn commit_stdin_bytes(&mut self, from: usize, consumed: usize) {
        let canonical = self.shell_state.env_vars.canonical_stdin();
        let Some(input) = self.shell_state.env_vars.get(FUNCTION_STDIN) else {
            return;
        };
        let (offset, splice) = byte_position(input, from, consumed, canonical);
        if let Some((end, replacement)) = splice {
            if let Some(input) = self.shell_state.env_vars.get_mut(FUNCTION_STDIN) {
                input.replace_range(offset..end, &replacement);
                self.shell_state.env_vars.mark_stdin_canonical();
            }
        }
        self.shell_state
            .env_vars
            .insert(FUNCTION_STDIN_OFFSET.to_string(), offset.to_string());
    }
}
