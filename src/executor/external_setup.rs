use super::*;

mod procsub_fds;
mod procsub_materialize;
mod procsub_output;
mod procsub_plan;
mod respawn_transport;
pub(in crate::executor) use procsub_fds::closed_stdin;
use procsub_fds::sync_ordered_redirect_targets;
pub(in crate::executor) use procsub_plan::{ProcsubSpawnFd, ProcsubSpawnPlan};

/// rubash#2329: the verdict of `Executor::in_list_binding` — what
/// one fd is bound to by a command's own redirect list at a given
/// position (GNU's single ordered walk, redir.c:237
/// do_redirections).
#[derive(Debug)]
pub(in crate::executor) enum InListBinding {
    /// Bound to a plain on-disk file at this session path; a
    /// `/dev/fd/N` spelling open is a FRESH open of that path.
    File(PathBuf),
    /// Bound, but not to a plain file (heredoc body, process
    /// substitution, socket, or a dup chain ending at a non-file
    /// endpoint): the ambient table must NOT be consulted for
    /// this fd — it holds a different binding.
    Other,
    /// Bound by a close entry: the descriptor dangles at this
    /// position and a spelling open fails like an open of a
    /// closed descriptor.
    Closed,
    /// Bound by a dup/spelling chain that ends at this fd, which
    /// the list itself does not bind: resolve against the
    /// ambient table for THAT fd.
    AmbientOf(u32),
    /// No list entry binds the fd: the ambient table governs.
    NotBound,
}

#[derive(Debug, Default)]
pub(in crate::executor) struct ProcessSubstitutionFiles {
    inputs: Vec<PathBuf>,
    outputs: Vec<OutputProcessSubstitution>,
    /// For a command GNU forks before its redirections: how many of
    /// `outputs` come from its words, which the shell itself expands.
    forked_after_outputs: Option<usize>,
}

/// rubash#2238: one foreground external command's shared stdin
/// description, held between spawn preparation and the settle in
/// `execute_external`. GNU gives the child the shell's own fd 0 —
/// one open file description whose kernel offset every reader
/// shares (lib/sh/zread.c:99 zread: the shell's own reads take
/// exactly the requested bytes off that offset). Rubash's virtual
/// stdin channels (the FUNCTION_STDIN mirror, a virtual fd-0 text
/// endpoint) have no kernel descriptor, so the unread remainder is
/// materialized to a temp file once and the child is handed a
/// duplicate of the SAME open description (`File::try_clone` — dup /
/// DuplicateHandle, shared offset on both platforms); the parent's
/// kept handle then measures the child's true consumption at settle
/// time, replacing the drain-to-EOF accounting that marked the whole
/// remainder consumed no matter what the child actually read.
#[derive(Debug)]
pub(in crate::executor) struct PendingStdinFold {
    pub(in crate::executor) channel: PendingStdinChannel,
    /// The parent's handle on the shared description; its position
    /// after the child exits is the raw byte count the child read.
    pub(in crate::executor) file: std::fs::File,
    /// Temp carrier for the materialized remainder; removed at
    /// settle (the FdText channel's carrier is also registered in
    /// the command's ProcessSubstitutionFiles and cleaned there —
    /// removing twice is harmless).
    pub(in crate::executor) temp_path: PathBuf,
    /// The rewritten `redirect_in` target string, for the FdText
    /// channel: the spawn wiring hands out the duplicate only to
    /// the command this fold was materialized for.
    pub(in crate::executor) target: Option<String>,
    /// Set when the spawn wiring actually handed a duplicate of the
    /// shared description to a spawned child. When no spawn consumed
    /// it (an in-process emulation arm or the in-process ENOEXEC
    /// fallback ran the command instead), the settle falls back to
    /// the pre-#2238 accounting for the FdText channel and to no
    /// accounting for the mirror (whose drain always ran through the
    /// consumer's own pull).
    pub(in crate::executor) handed_out: bool,
    /// FdText channel only: set when the command's own stdin pull
    /// (stdin_string_for_command_mut) resolved the rewritten carrier
    /// redirect — an in-process emulation took the carrier text
    /// through the pull, which is that face's consumption contract
    /// (the same pull-and-drain the FUNCTION_STDIN tail performs).
    /// An emulation that never pulls (mkdir and the other non-reader
    /// file builtins) leaves this clear, and the endpoint then keeps
    /// its bytes — the rubash#2239 R5 mechanism, where mkdir inside
    /// the frame drained a parked call heredoc it never read.
    pub(in crate::executor) pulled: bool,
}

#[derive(Debug)]
pub(in crate::executor) enum PendingStdinChannel {
    /// The FUNCTION_STDIN mirror: `base_offset` is the mirror cursor
    /// (a byte index into the shell text) when the fold was created;
    /// `remainder` is the text that was materialized, kept so the
    /// settle can convert the child's raw-byte consumption back to
    /// transport units.
    FunctionMirror {
        base_offset: usize,
        remainder: String,
    },
    /// A virtual fd-table text endpoint (Text / ProcessSubstitution)
    /// on `fd`: offsets are raw bytes of the endpoint's data, the
    /// same units `FdTable::input_offset` reports.
    FdText { fd: u32, base_offset: usize },
}

/// rubash#2590: a pending consumption fold for an own input binding
/// (see `Executor::endpoint_as_own_input_binding`). Resolving a
/// numbered dup chain (`3<&6 <&3`) against a buffered endpoint
/// materializes the endpoint's remainder into a carrier file; the
/// spawn hands the child a duplicate of that ONE description, so the
/// carrier's file position after the child exits is the child's true
/// consumption — the PendingStdinFold measurement contract (#2238),
/// one seam over (a numbered chain instead of fd 0). `base_offset`
/// is the source endpoint's cursor when the binding was resolved,
/// in the raw-byte units `FdTable::input_offset` reports; the settle
/// (`Executor::settle_own_binding_folds`) replaces the bind-time
/// drain with base + measured.
/// rubash#4924: shared-description temp file for measuring how many raw bytes
/// a spawned child actually reads from a buffered stdin channel (`FUNCTION_STDIN`
/// or a virtual fd-table text endpoint), matching GNU bash's shared open file
/// description (`subst.c` / `execute_cmd.c` / `redir.c`).
#[derive(Debug)]
pub(in crate::executor) struct MeasuredStdinFile {
    file: Option<std::fs::File>,
    temp_path: PathBuf,
}

impl MeasuredStdinFile {
    /// Read the child's final shared-description offset (raw bytes consumed),
    /// close the parent handle, and remove the temp file.
    pub(in crate::executor) fn finish(mut self) -> Option<usize> {
        use std::io::Seek;
        let consumed = self
            .file
            .as_mut()
            .and_then(|file| file.stream_position().ok())
            .map(|pos| pos as usize);
        // Close the handle before removing the file (Windows requires no open handles).
        self.file.take();
        let _ = fs::remove_file(&self.temp_path);
        consumed
    }
}

impl Drop for MeasuredStdinFile {
    fn drop(&mut self) {
        self.file.take();
        let _ = fs::remove_file(&self.temp_path);
    }
}

#[derive(Debug)]
pub(in crate::executor) struct OwnBindingFold {
    pub(in crate::executor) source_fd: u32,
    pub(in crate::executor) base_offset: usize,
    pub(in crate::executor) file: crate::fd::RedirectFile,
}

#[derive(Debug)]
struct OutputProcessSubstitution {
    path: PathBuf,
    source: String,
    /// Line of the command that constructed the substitution, captured
    /// at materialization time. The body runs later (at finish, in a
    /// spawned child), when the shell's current line has moved on, so
    /// the construction line must ride along — GNU's process_substitute
    /// fork (subst.c:6362) inherits the parent's line_number at fork
    /// time (rubash#1184 f4).
    line: Option<usize>,
    /// rubash#2195: the consumer's spawn-time fd plan (see
    /// ProcsubSpawnPlan). The empty default inherits everything — the
    /// pre-#2195 behavior, and the correct one for word-form
    /// substitutions: GNU forks those during word expansion in the
    /// parent shell, before any of the command's redirects apply.
    spawn_plan: ProcsubSpawnPlan,
}

/// rubash#2234: live stdio overrides for one output-process-substitution
/// consumer, wiring a chained `> >(A) > >(B)` pair with a live pipe
/// instead of the carrier file.
///
/// GNU forks the later consumer mid-do_redirections (redir.c:237,
/// subst.c:6362), so the later consumer inherits the earlier
/// substitution's pipe write end as its fd 1/2: its output streams
/// live into the earlier consumer's stdin. Rubash's carrier model
/// delivers a `CarrierWrite` disposition as an append-open of the
/// carrier FILE (procsub_plan_stdio), but the earlier consumer's input
/// was already snapshotted from that file at finish time — the later
/// consumer's bytes land after the earlier consumer has read EOF.
/// A live link replaces both halves for one batch: the earlier
/// consumer's fd 0 becomes the pipe read end (its snapshot bytes are
/// fed into the pipe first, by the same feed thread), and the later
/// consumer's fd 1/2 becomes the pipe write end. Only dispositions
/// naming a carrier owned by another output of the SAME finish batch
/// are linked; anything else keeps the file-append delivery.
#[derive(Default)]
struct ProcsubLiveStdio {
    /// Live pipe read end for the child's fd 0, plus the snapshot
    /// feed sink: the feed thread writes this consumer's carrier
    /// snapshot into the sink (a dup of the pipe write end) instead
    /// of the child's stdin pipe.
    stdin: Option<(std::fs::File, std::fs::File)>,
    /// Live pipe write end for the child's fd 1.
    stdout: Option<std::fs::File>,
    /// Live pipe write end for the child's fd 2.
    stderr: Option<std::fs::File>,
    /// rubash#3491: live pipe write ends for numbered fds (>= 3)
    /// whose disposition names another output's carrier in this
    /// batch — the same live link as stdout/stderr above, delivered
    /// through the `__RUBASH_FD_*` env channel instead of stdio
    /// (see the `CarrierWrite` arm in
    /// `spawn_output_process_substitution_child`).
    fd_writes: Vec<(u32, std::fs::File)>,
}

/// rubash#2234: one live pipe for a chained pair (see ProcsubLiveStdio):
/// the parent's read end is handed to the reader consumer at spawn;
/// the parent's write end is dropped at the end of the finish, after
/// every writer has taken its own dup — so the reader sees EOF once
/// its snapshot feed drains and every writer child exits (or
/// redirects its linked fd away, as a file-sink body does).
struct ProcsubLivePipe {
    read: Option<std::fs::File>,
    write: std::fs::File,
}

/// rubash#2195: if `field` is the parser's fabricated mirror of a
/// dup (redirect_assign.rs assign_redirect_err_target turns
/// `2>&1` with fd 1 bound to a substitution into a `2>> <target>`
/// field that has NO entry in the ordered redirect list), return
/// the carrier the dup's source fd materialized for the same
/// target text. The mirror is a spelling of the dup, not a second
/// substitution, so it aliases the source's carrier instead of
/// materializing a phantom consumer on an orphan one. Returns
/// None for a genuine redirect (a matching list entry exists) and
/// for mirrors whose source never materialized — those follow
/// the normal materialization path, today's behavior.
fn procsub_dup_mirror_carrier(
    list: &[Redirect],
    materialized: &[(u32, String, PathBuf)],
    field: &Redirect,
) -> Option<PathBuf> {
    let field_fd = field.fd.unwrap_or(2);
    // A genuine entry for this field exists in the list.
    if list.iter().any(|entry| {
        entry
            .fd
            .unwrap_or(if entry.is_input_side() { 0 } else { 1 })
            == field_fd
            && entry.target == field.target
            && matches!(entry.kind, crate::parser::RedirectKind::Append)
    }) {
        return None;
    }
    // The list holds the dup itself, aimed at a source fd that
    // materialized the same target text.
    let source_fd = list.iter().find_map(|entry| {
        (matches!(entry.kind, crate::parser::RedirectKind::DuplicateOutput)
            && entry.fd.unwrap_or(field_fd) == field_fd)
            .then(|| redirect_target_fd(&entry.target))
            .flatten()
    })?;
    materialized
        .iter()
        .find(|(fd, target, _)| *fd == source_fd && target == &field.target)
        .map(|(_, _, carrier)| carrier.clone())
}

fn exec_keeps_output_process_substitution(words: &[String], redirect: &Redirect) -> bool {
    if !redirect
        .target
        .strip_prefix(">(")
        .is_some_and(|target| target.ends_with(')'))
    {
        return false;
    }
    matches!(words, [command] if command == "exec")
        || matches!(words, [command, fd] if command == "exec" && dynamic_fd_word(fd).is_some())
}

/// A single literal stdout redirect and its identical mirror need no
/// rewrite. Only admit plain expanded arguments (in particular no
/// assignment / substitution pair to merge). The caller still checks
/// word metadata, substitutions and the remaining redirect slots.
/// The normal ordered walk owns the open, including failures and
/// noclobber (GNU redir.c:237 do_redirections, :725 redir_open).
fn has_plain_builtin_stdout(cmd: &CommandNode) -> bool {
    let [entry] = cmd.redirects.as_slice() else {
        return false;
    };
    let mirror = match (cmd.redirect_out.as_deref(), cmd.append.as_deref()) {
        (Some(out), None) | (None, Some(out)) => out,
        _ => return false,
    };
    matches!(
        cmd.words.first().map(String::as_str),
        Some("echo" | "printf")
    ) && super::command_execute::is_literal_stdout_redirect(entry)
        && mirror == entry
        && cmd
            .words
            .iter()
            .all(|word| super::assignment_helpers::is_expand_fast_literal_word(word))
}

#[cfg(test)]
thread_local! {
    // Test-only count of command_with_process_substitution_files calls on
    // this thread, pinning that plain function invocations skip the
    // clone-and-rewrite pass.
    pub(crate) static PROCSUB_MATERIALIZATIONS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// True when `command_with_process_substitution_files` is provably the
/// identity on `cmd`: no redirect of any kind, no recorded substitution
/// (node aggregate or per-word metadata), no raw word spelling an unquoted
/// substitution, and no word that begins like one (which also rules out
/// the `name=` + `<(..)` re-merge). Stricter than
/// `command_needs_process_substitution_materialization`, whose `read` /
/// `exec` early-outs are right for the builtin funnel but not for a
/// function that happens to carry those names.
pub(in crate::executor) fn command_has_no_process_substitution_work(cmd: &CommandNode) -> bool {
    cmd.redirects.is_empty()
        && cmd.redirect_in.is_none()
        && cmd.redirect_out.is_none()
        && cmd.append.is_none()
        && cmd.redirect_err.is_none()
        && cmd.redirect_err_append.is_none()
        && cmd.heredoc.is_none()
        && cmd.heredoc_redirects.is_empty()
        && cmd.here_string.is_none()
        && cmd.process_substitutions.is_empty()
        && !cmd
            .word_metadata
            .iter()
            .any(word_metadata_needs_process_substitution_materialization)
        && !cmd
            .words
            .iter()
            .any(|word| word.starts_with("<(") || word.starts_with(">("))
}

/// GNU redir.c:237 do_redirections applies numbered files and closes
/// in order. When all targets are literal, no subst.c:6362
/// process_substitute call can rewrite them. Keep the original list for
/// the descriptor walk, including repeated opens and persistent exec.
/// As with plain stdout, the caller checks word metadata and aggregates.
fn has_plain_numbered_redirects(cmd: &CommandNode) -> bool {
    use crate::parser::RedirectKind;
    !cmd.redirects.is_empty()
        && cmd.redirect_out.is_none()
        && cmd.append.is_none()
        && cmd.redirects.iter().all(|r| {
            matches!(r.fd, Some(2..))
                && r.fd_var.is_none()
                && r.memo_source.is_none()
                && r.target_metadata.process_substitutions.is_empty()
                && r.target_metadata.raw == r.target
                && match r.kind {
                    RedirectKind::Input | RedirectKind::Output | RedirectKind::Append => {
                        super::assignment_helpers::is_expand_fast_literal_word(&r.target)
                    }
                    RedirectKind::CloseInput | RedirectKind::CloseOutput => r.target == "&-",
                    _ => false,
                }
        })
        && [
            cmd.redirect_err.as_deref(),
            cmd.redirect_err_append.as_deref(),
        ]
        .into_iter()
        .flatten()
        .all(|mirror| cmd.redirects.contains(mirror))
        && cmd
            .words
            .iter()
            .all(|word| super::assignment_helpers::is_expand_fast_literal_word(word))
}

pub(in crate::executor) fn command_needs_process_substitution_materialization(
    cmd: &CommandNode,
) -> bool {
    // Shell-owned `read` must consume virtual descriptors directly. Its
    // ordinary `<&N` redirects are not process substitutions; materializing
    // them into a temporary file would advance or replace the descriptor on
    // every loop iteration.
    if cmd.words.first().map(String::as_str) == Some("read")
        && cmd.process_substitutions.is_empty()
        && !cmd
            .redirects
            .iter()
            .any(|redirect| redirect.target.starts_with("<(") || redirect.target.starts_with(">("))
    {
        return false;
    }
    // Persistent fd-prefixed output substitutions are opened by the exec
    // builtin and must retain their backing file across later commands.
    if cmd.words.first().map(String::as_str) == Some("exec")
        && cmd.redirects.iter().any(|redirect| {
            matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
            ) && redirect.target.starts_with(">(")
                && redirect.target.ends_with(')')
        })
    {
        return false;
    }

    let plain_stdio = cmd.redirect_err.is_none()
        && cmd.redirect_err_append.is_none()
        && ((cmd.redirects.is_empty() && cmd.redirect_out.is_none() && cmd.append.is_none())
            || has_plain_builtin_stdout(cmd));
    if (plain_stdio || has_plain_numbered_redirects(cmd))
        && cmd.redirect_in.is_none()
        && cmd.heredoc.is_none()
        && cmd.heredoc_redirects.is_empty()
        && cmd.here_string.is_none()
        && cmd.process_substitutions.is_empty()
        && !cmd
            .word_metadata
            .iter()
            .any(word_metadata_needs_process_substitution_materialization)
    {
        return cmd.words.iter().enumerate().any(|(index, word)| {
            // word_metadata is keyed by WordMetadata::word_index, not by
            // position: a process-substitution word carries no entry (its
            // record lives in the node-level aggregate), so a positional
            // get() would read the NEXT word's entry and mask the bare
            // substitution this check looks for (rubash#2237).
            if cmd
                .word_metadata
                .iter()
                .any(|metadata| metadata.word_index == index)
            {
                return false;
            }
            word.strip_prefix("<(")
                .or_else(|| word.strip_prefix(">("))
                .is_some_and(|word| word.ends_with(')'))
        });
    }

    true
}

fn word_metadata_needs_process_substitution_materialization(metadata: &WordMetadata) -> bool {
    !metadata.process_substitutions.is_empty()
        || crate::parser::raw_word_has_unquoted_process_substitution(&metadata.raw)
}

pub(in crate::executor) fn shared_combined_output_process_substitution(
    first: Option<&Redirect>,
    second: Option<&Redirect>,
) -> Option<String> {
    let first = first?;
    let second = second?;
    if first.target != second.target
        || !matches!(first.operator.as_str(), "&>" | "&>>")
        || first.operator != second.operator
    {
        return None;
    }
    if !redirect_target_span_is_recorded(first) && !redirect_target_span_is_recorded(second) {
        return None;
    }
    first
        .target
        .strip_prefix(">(")
        .and_then(|target| target.strip_suffix(')'))
        .map(str::to_string)
}

/// rubash#1931: whether a redirect target whose VALUE text is one
/// whole process-substitution span is a REAL span — the parser
/// recorded it (unquoted) in the target's own metadata. The
/// materialization arms in `command_with_process_substitution_files`
/// match on the target's quote-stripped value, where a double-quoted
/// `"<(cmd)"` / `">(cmd)"` is indistinguishable from a live span;
/// GNU creates the substitution only for a span the parser saw
/// unquoted (parse.y read_token_word) and treats the quoted form as
/// a literal filename. Admission therefore consults the recorded
/// spans, with the same raw-gated re-derivation the word loop in
/// that function uses when a word's metadata carries none.
pub(in crate::executor) fn redirect_target_span_is_recorded(redirect: &Redirect) -> bool {
    let metadata = &redirect.target_metadata;
    let recorded = if !metadata.process_substitutions.is_empty() {
        metadata.process_substitutions.as_slice()
    } else if crate::parser::raw_word_has_unquoted_process_substitution(&metadata.raw) {
        return crate::parser::WordMetadata::new(
            0,
            redirect.target.clone(),
            redirect.target.clone(),
        )
        .process_substitutions
        .iter()
        .any(|substitution| substitution.target == redirect.target);
    } else {
        return false;
    };
    recorded
        .iter()
        .any(|substitution| substitution.target == redirect.target)
}

/// Whether an all-zero option argument names the unlimited / fd-0
/// form (GNU mapfile.def: `-n 0` reads every line; `-u 0` names
/// fd 0 itself — see mapfile_input_for_command).
fn mapfile_zero_argument(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|byte| byte == b'0')
}

fn assignment_shaped_word(word: &str) -> bool {
    let Some((name, _)) = word.split_once('=') else {
        return false;
    };
    !name.is_empty()
        && !name.as_bytes()[0].is_ascii_digit()
        && name
            .bytes()
            .all(|byte| byte == b'_' || byte.is_ascii_alphanumeric())
}

/// The unit tests' view of mapfile_drain_form, over a plain table.
#[cfg(test)]
fn mapfile_drain_redirect_form(
    words: &[String],
    functions: &std::collections::HashMap<String, std::rc::Rc<Ast>>,
) -> bool {
    mapfile_drain_form(words, |name| functions.contains_key(name))
}

/// The index of the first argument when `words` invoke the
/// mapfile/readarray builtin itself: assignment prefixes and a
/// `builtin`/`command` prefix are skipped, and a function shadowing
/// the name declines.
fn mapfile_args_start(words: &[String], shadowed: impl Fn(&str) -> bool) -> Option<usize> {
    let mut index = 0;
    while index < words.len() && assignment_shaped_word(&words[index]) {
        index += 1;
    }
    let command_word = words.get(index)?;
    match command_word.as_str() {
        "mapfile" | "readarray" => {
            if shadowed(command_word) {
                return None;
            }
            Some(index + 1)
        }
        // `builtin` / `command` suppress function lookup, so the
        // builtin runs under its own name.
        "builtin" | "command" => match words.get(index + 1).map(String::as_str) {
            Some("mapfile" | "readarray") => Some(index + 2),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `words` invoke the mapfile/readarray builtin in a form
/// that drains fd 0 to EOF: no `-n` bound (other than the unlimited
/// `-n 0`), no `-C` callback (whose early return can stop the read
/// before EOF), no `-u` naming a descriptor other than fd 0, and no
/// function shadowing the builtin name. GNU mapfile.def's zgetline
/// loop reads until EOF for exactly these forms, so their fd-0 serve
/// through the text channel (stdin_string_for_command) consumes the
/// whole stream by construction — the property the redirect_in
/// materialization arm relies on when it prefers the collected
/// substitution form for them. The option walk mirrors bash's
/// internal_getopt: option parsing stops at the first non-option
/// word (the array operand), and an option argument is the rest of
/// its cluster or the next word. Anything unrecognized declines, so
/// the preference can only ever fire on a plainly draining form.
fn mapfile_drain_form(words: &[String], shadowed: impl Fn(&str) -> bool) -> bool {
    let Some(args_start) = mapfile_args_start(words, shadowed) else {
        return false;
    };
    let args = &words[args_start..];
    let mut i = 0;
    while i < args.len() {
        let word = &args[i];
        if word == "--" {
            return true;
        }
        let Some(cluster) = word.strip_prefix('-').filter(|cluster| !cluster.is_empty()) else {
            // The array operand: option parsing stops here.
            return true;
        };
        let chars: Vec<char> = cluster.chars().collect();
        let mut j = 0;
        let mut advance = 1;
        let mut cluster_done = false;
        while j < chars.len() && !cluster_done {
            match chars[j] {
                't' => j += 1,
                'd' | 'O' | 's' => {
                    if j + 1 == chars.len() {
                        advance = 2;
                    }
                    cluster_done = true;
                }
                'n' | 'u' => {
                    let value = if j + 1 < chars.len() {
                        Some(chars[j + 1..].iter().collect::<String>())
                    } else {
                        args.get(i + 1).cloned()
                    };
                    match value {
                        Some(value) if mapfile_zero_argument(&value) => {
                            if j + 1 == chars.len() {
                                advance = 2;
                            }
                            cluster_done = true;
                        }
                        _ => return false,
                    }
                }
                // -C: the callback may stop the read before EOF.
                // -c only tunes that callback; decline with it.
                'C' | 'c' => return false,
                _ => return false,
            }
        }
        i += advance;
    }
    true
}

fn dynamic_fd_word(word: &str) -> Option<&str> {
    let name = word.strip_prefix('{')?.strip_suffix('}')?;
    (!name.is_empty()
        && name
            .chars()
            .all(|ch| ch == '_' || ch.is_ascii_alphanumeric()))
    .then_some(name)
}

impl Executor {
    /// rubash#2235: resolve an fd-0 dup source (`<&N`) against the
    /// command's OWN ordered redirect list when the ambient fd table
    /// has no binding for N. GNU's do_redirections (redir.c:237)
    /// walks ONE list in the forked child, so an entry binding N
    /// earlier in the same list is exactly what the dup copies;
    /// rubash's spawn composition splits that walk (the numbered
    /// bindings are opened by `spawn_external_process` while the
    /// fd-0 dup is resolved in `apply_external_stdin_redirect`), so
    /// this scan replays the entries preceding the dup and opens
    /// the winning input binding. The opened description is stashed
    /// in `own_input_bindings` so the spawn stamps/pins the SAME
    /// rubash#2329: what an fd is bound to by the entries of THIS
    /// command's own redirect list before a given position. GNU
    /// resolves a `/dev/fd/N` path spelling against the descriptor
    /// as bound AT THAT LIST POSITION: do_redirections
    /// (redir.c:237) is one ordered walk, and the spelling's
    /// r_instruction performs an open of the aliased descriptor
    /// (the RF_DEVFD spelling class, redir.c:603; the
    /// non-HAVE_DEV_FD dup special case, redir.c:629). Appliers
    /// that resolve a spelling must therefore consult the list
    /// before the ambient fd table — the ambient table only knows
    /// bindings installed by EARLIER commands.
    pub(in crate::executor) fn in_list_binding(
        &self,
        cmd: &CommandNode,
        before: usize,
        fd: u32,
    ) -> InListBinding {
        self.in_list_binding_depth(cmd, before, fd, 0)
    }

    /// rubash#2479: whether the winning entry binding `fd` in cmd's own
    /// list before `before` is an fd-alias PATH spelling open (Input or
    /// ReadWrite kind over `/dev/fd/N`, `/dev/std*`, `/proc/self/fd/N`).
    /// Such a binding's description is the OPEN of the aliased
    /// descriptor — fresh for a regular-file target (rubash#2256) — not
    /// the aliased fd's own description, so a later `<&fd` dup in the
    /// same list shares the open, never the ambient fd the spelling
    /// names. Only the winning entry's kind and target class are
    /// judged; the scan mirrors in_list_binding_depth's binding walk.
    pub(in crate::executor) fn in_list_entry_is_alias_open(
        &self,
        cmd: &CommandNode,
        before: usize,
        fd: u32,
    ) -> bool {
        for position in (0..before).rev() {
            let entry = &cmd.redirects[position];
            // {var} bindings land in the fd table before dispatch;
            // the ambient table is their service face.
            if entry.fd_var.is_some() {
                continue;
            }
            let binds_fd = match entry.kind {
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => matches!(fd, 1 | 2),
                crate::parser::RedirectKind::Input
                | crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::CloseInput
                | crate::parser::RedirectKind::HereDoc
                | crate::parser::RedirectKind::HereString
                | crate::parser::RedirectKind::ReadWrite => entry.fd.unwrap_or(0) == fd,
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::DuplicateOutput
                | crate::parser::RedirectKind::CloseOutput => entry.fd.unwrap_or(1) == fd,
                _ => false,
            };
            if !binds_fd {
                continue;
            }
            if !matches!(
                entry.kind,
                crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
            ) {
                return false;
            }
            let target = self.expand_redirect_target(entry);
            return !is_closed_redirect_target(&target)
                && !super::execution_misc::redirect_target_is_dup_spelling(&target)
                && redirect_target_fd(&target).is_some();
        }
        false
    }

    fn in_list_binding_depth(
        &self,
        cmd: &CommandNode,
        before: usize,
        fd: u32,
        depth: u32,
    ) -> InListBinding {
        if depth > 32 {
            return InListBinding::Other;
        }
        for position in (0..before).rev() {
            let entry = &cmd.redirects[position];
            // {var} bindings land in the fd table before dispatch;
            // the ambient table is their service face.
            if entry.fd_var.is_some() {
                continue;
            }
            let binds_fd = match entry.kind {
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => matches!(fd, 1 | 2),
                crate::parser::RedirectKind::Input
                | crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::CloseInput
                | crate::parser::RedirectKind::HereDoc
                | crate::parser::RedirectKind::HereString
                | crate::parser::RedirectKind::ReadWrite => entry.fd.unwrap_or(0) == fd,
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::DuplicateOutput
                | crate::parser::RedirectKind::CloseOutput => entry.fd.unwrap_or(1) == fd,
                _ => false,
            };
            if !binds_fd {
                continue;
            }
            match entry.kind {
                crate::parser::RedirectKind::CloseInput
                | crate::parser::RedirectKind::CloseOutput => return InListBinding::Closed,
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString => {
                    return InListBinding::Other
                }
                crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::DuplicateOutput => {
                    let target = self.expand_redirect_target(entry);
                    if is_closed_redirect_target(&target) {
                        return InListBinding::Closed;
                    }
                    let Some((source_fd, _)) = redirect_target_fd_and_move(&target) else {
                        return InListBinding::Other;
                    };
                    if source_fd == fd {
                        return InListBinding::Other;
                    }
                    return match self.in_list_binding_depth(cmd, position, source_fd, depth + 1) {
                        InListBinding::NotBound => InListBinding::AmbientOf(source_fd),
                        verdict => verdict,
                    };
                }
                _ => {
                    let target = self.expand_redirect_target(entry);
                    if is_closed_redirect_target(&target) {
                        return InListBinding::Closed;
                    }
                    if let Some(alias_fd) = redirect_target_fd(&target) {
                        // This entry itself spells another fd: the
                        // binding is that fd's binding at THIS
                        // entry's position.
                        if alias_fd == fd {
                            return InListBinding::Other;
                        }
                        return match self.in_list_binding_depth(cmd, position, alias_fd, depth + 1)
                        {
                            InListBinding::NotBound => InListBinding::AmbientOf(alias_fd),
                            verdict => verdict,
                        };
                    }
                    if crate::special_paths::is_net_redirect_target(&target)
                        || target.starts_with("<(")
                        || target.starts_with(">(")
                    {
                        return InListBinding::Other;
                    }
                    let path = self.session_path(self.redirect_target_filesystem_path(&target));
                    return InListBinding::File(path);
                }
            }
        }
        InListBinding::NotBound
    }

    /// description at N — one description, shared offset, like
    /// GNU's dup2. Returns None when no earlier entry binds N
    /// readably (the caller keeps its EBADF error).
    fn own_numbered_input_binding(
        &mut self,
        cmd: &CommandNode,
        fd: u32,
        dup_target: &str,
    ) -> Option<std::rc::Rc<FileFd>> {
        // The dup entry itself: the last fd-0 DuplicateInput entry
        // whose expanded target is the field's target (the
        // association the field arms established).
        let dup_position = cmd.redirects.iter().rposition(|entry| {
            entry.fd.unwrap_or(0) == 0
                && matches!(entry.kind, crate::parser::RedirectKind::DuplicateInput)
                && self.expand_redirect_target(entry) == dup_target
        })?;
        self.own_input_binding_before(cmd, fd, dup_position)
    }

    pub(in crate::executor) fn own_input_binding_before(
        &mut self,
        cmd: &CommandNode,
        fd: u32,
        before: usize,
    ) -> Option<std::rc::Rc<FileFd>> {
        if let Some(stashed) = self.own_input_bindings.get(&fd) {
            return Some(stashed.clone());
        }
        for position in (0..before).rev() {
            let entry = &cmd.redirects[position];
            // {var} bindings land in the fd table before dispatch
            // (the dynamic-fd applier); the ambient lookup the
            // caller already ran is their service face.
            if entry.fd_var.is_some() {
                continue;
            }
            let entry_fd = entry
                .fd
                .unwrap_or(if entry.is_input_side() { 0 } else { 1 });
            if entry_fd != fd {
                continue;
            }
            match entry.kind {
                crate::parser::RedirectKind::CloseInput
                | crate::parser::RedirectKind::CloseOutput => return None,
                // rubash#2562: a dup binds its target to the source's
                // description whichever spelling wrote it — GNU's
                // walk is one ordered pass (redir.c:237) and
                // in_list_binding_depth already treats the two dup
                // kinds symmetrically. Without the DuplicateOutput
                // arm, a source bound by `10>&9` was invisible here
                // and `cat 9<f 10>&9 <&10` failed EBADF at setup.
                crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::DuplicateOutput => {
                    let target = self.expand_redirect_target(entry);
                    if is_closed_redirect_target(&target) {
                        return None;
                    }
                    let (source_fd, _) = redirect_target_fd_and_move(&target)?;
                    if source_fd == fd {
                        return None;
                    }
                    if let Some(endpoint) = self.fd_table.read_endpoint(source_fd) {
                        return self
                            .endpoint_as_own_input_binding(fd, source_fd, endpoint, &target);
                    }
                    return self.own_input_binding_before(cmd, source_fd, position);
                }
                crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite => {
                    let target = self.expand_redirect_target(entry);
                    if is_closed_redirect_target(&target)
                        || redirect_target_is_dup_spelling(&target)
                    {
                        return None;
                    }
                    if let Some(alias_fd) = redirect_target_fd(&target) {
                        // An fd-alias PATH spelling (/dev/fd/M):
                        // GNU services it with an open over the
                        // alias layer (rubash#1963). For a regular
                        // file that open is FRESH (rubash#2256 wave
                        // 2): the binding must be a new FileFd on the
                        // resolver's path, not M's own endpoint —
                        // binding the shared endpoint made the
                        // child's reads consume M's offset in the
                        // parent, and a second identical command
                        // found M drained. The fresh binding is
                        // stashed like every other own binding, so
                        // the spawn stamps this one description at
                        // N and a same-list `<&N` dup shares it,
                        // exactly GNU's open-then-dup2 shape.
                        //
                        // rubash#2329: the descriptor GNU opens is
                        // the one bound AT THIS LIST POSITION
                        // (redir.c:237) — when this command's own
                        // earlier entries bound M, the in-list
                        // binding decides and the ambient table
                        // (which holds other commands' bindings)
                        // must not be consulted for M.
                        let ambient_fd = match self.in_list_binding(cmd, position, alias_fd) {
                            InListBinding::File(path) => {
                                if let Ok(fresh) = FileFd::open_read(path) {
                                    self.own_input_bindings.insert(fd, fresh.clone());
                                    return Some(fresh);
                                }
                                return None;
                            }
                            InListBinding::Closed => return None,
                            InListBinding::Other => {
                                // Bound in-list to a materialized
                                // endpoint (heredoc body, procsub):
                                // the replay resolves it directly.
                                return self.own_input_binding_before(cmd, alias_fd, position);
                            }
                            InListBinding::AmbientOf(source_fd) => source_fd,
                            InListBinding::NotBound => alias_fd,
                        };
                        if let Some(path) = self.fd_alias_reopen_path(ambient_fd) {
                            if let Ok(fresh) = FileFd::open_read(path) {
                                self.own_input_bindings.insert(fd, fresh.clone());
                                return Some(fresh);
                            }
                        }
                        let endpoint = self.fd_table.read_endpoint(ambient_fd)?;
                        return self
                            .endpoint_as_own_input_binding(fd, ambient_fd, endpoint, &target);
                    }
                    let path = self.session_path(
                        if entry.kind == crate::parser::RedirectKind::ReadWrite {
                            self.redirect_target_filesystem_path_for_write(&target)
                        } else {
                            self.redirect_target_filesystem_path(&target)
                        },
                    );
                    let opened = if entry.kind == crate::parser::RedirectKind::ReadWrite {
                        std::fs::OpenOptions::new()
                            .read(true)
                            .write(true)
                            .create(true)
                            .truncate(false)
                            .open(&path)
                            .map(crate::fd::RedirectFile::from)
                    } else {
                        self.open_input_redirect(&target)
                    };
                    let file = opened.ok()?;
                    let bound = FileFd::from_redirect_file(file, path);
                    self.own_input_bindings.insert(fd, bound.clone());
                    return Some(bound);
                }
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString => {
                    // rubash#2292: a heredoc / here-string entry binds
                    // its redirector to a text body at this list
                    // position (GNU here_document_to_fd, redir.c:423,
                    // dup2'd onto the redirector at redir.c:1065-1072),
                    // so a later `<&N` dup in the same list copies
                    // THAT body — the replay used to kind-skip these
                    // entries and the dup failed EBADF. Materialize
                    // the body into a carrier file with the
                    // position-exact ordinal correlation the async
                    // stdin face uses (materialize_async_stdin_body)
                    // and stash it as the own binding, so the spawn
                    // stamps this one description at N and the dup
                    // shares it — GNU's open-then-dup2 shape.
                    let (file, path) = self.materialize_async_stdin_body(cmd, position)?;
                    let bound = FileFd::from_file(file, path);
                    self.own_input_bindings.insert(fd, bound.clone());
                    return Some(bound);
                }
                _ => continue,
            }
        }
        None
    }

    /// The own-binding form of a resolved endpoint: a File endpoint
    /// is shared as-is; any other endpoint materializes through the
    /// same temp-file service the ambient fd-0 dup arm uses, and the
    /// parent's copy is consumed (the child drains the stream —
    /// shared-offset semantics).
    fn endpoint_as_own_input_binding(
        &mut self,
        fd: u32,
        source_fd: u32,
        endpoint: FdReadEndpoint,
        target: &str,
    ) -> Option<std::rc::Rc<FileFd>> {
        match endpoint {
            FdReadEndpoint::File(file) => {
                self.own_input_bindings.insert(fd, file.clone());
                Some(file)
            }
            _ => {
                // rubash#2530: an own-input binding feeds a dup
                // replay (a `<&N` resolution), so it takes the
                // stream serve like the fd-0 dup arm in
                // apply_external_stdin_redirect — never the
                // alias-spelling reopen, which would hand the dup a
                // fresh description at offset 0 instead of the
                // endpoint's own.
                // rubash#2590: snapshot the source cursor BEFORE the
                // stream serve drains it, and keep a duplicate of the
                // carrier description as a consumption fold: the
                // child is handed a dup of this one description, so
                // its position at child exit is the child's true
                // consumption, and the settle replaces the bind-time
                // drain below with base + measured (GNU's dup shares
                // the one description — a partial reader like
                // `head -n 1 3<&6 <&3` leaves the shared offset
                // mid-stream, redir.c:1193 dup2). Only buffered
                // endpoints report a cursor; handle-backed serves
                // (InheritedProcessStdin, coproc pipes) keep the
                // bind-time accounting, as before.
                let base_offset = self.fd_table.input_offset(source_fd);
                let file = self.open_fd_read_endpoint_stream(source_fd, target).ok()?;
                self.fd_table.consume_all_text(source_fd);
                if let Some(base_offset) = base_offset {
                    if let Ok(meter) = file.try_clone() {
                        self.pending_own_binding_folds.push(OwnBindingFold {
                            source_fd,
                            base_offset,
                            file: meter,
                        });
                    }
                }
                let bound = FileFd::from_redirect_file(file, target.to_string().into());
                self.own_input_bindings.insert(fd, bound.clone());
                Some(bound)
            }
        }
    }

    /// rubash#3792: a duplicate of fd `fd`'s write endpoint for the
    /// `<&N` dup arm, when the fd carries no read endpoint (a
    /// write-only descriptor, `exec 3>f`). GNU dup2 (redir.c:1193)
    /// dups any open descriptor regardless of access mode, so the
    /// child inherits the write-only description and its own reads
    /// fail EBADF. Returns None when the fd has no write endpoint
    /// either (truly absent/closed — the caller's EBADF stands) or
    /// when the write endpoint is symbolic (no handle to dup).
    fn dup_write_only_fd_for_stdin(&self, fd: u32) -> Option<crate::fd::HANDLE> {
        match self.fd_table.write_endpoint(fd) {
            Some(FdWriteEndpoint::File(file_fd)) => {
                crate::fd::duplicate_handle(file_fd.handle).ok()
            }
            Some(FdWriteEndpoint::CoprocStdin { fd: file_fd, .. }) => {
                crate::fd::duplicate_handle_inheritable(file_fd.handle).ok()
            }
            Some(endpoint @ (FdWriteEndpoint::Stdout | FdWriteEndpoint::Stderr)) => {
                let (handle, _) = endpoint.standard_backing()?;
                crate::fd::duplicate_handle_inheritable(handle).ok()
            }
            _ => None,
        }
    }

    pub(in crate::executor) fn apply_external_stdin_redirect(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
    ) -> Result<(), ExecuteError> {
        // fd-0 stdin source obeys GNU left-to-right redirect order
        // (redir.c do_redirections): the last fd-0 input redirect wins,
        // so `cat <<A <file` must NOT pipe heredoc bytes over the file.
        let stdin_body_wins = match crate::executor::shell_options::fd0_stdin_redirect_winner(cmd) {
            Some(kind) => matches!(
                kind,
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString
            ),
            // No ordered redirect info: legacy field checks.
            None => {
                cmd.heredoc.is_some()
                    || cmd.here_string.is_some()
                    || cmd
                        .heredoc_redirects
                        .iter()
                        .any(|redirect| redirect.fd == Some(0))
            }
        };
        if stdin_body_wins {
            // GNU applies every redirection in order (redir.c
            // do_redirections): an earlier fd-0 `< file` still runs its
            // open even though a later `<<` overrides fd 0, so a missing
            // file aborts the command rather than silently yielding the
            // heredoc body. `<> file` runs its O_RDWR|O_CREAT open
            // (make_cmd.c:682) the same way (rubash#264).
            for (position, redirect) in cmd.redirects.iter().enumerate() {
                if redirect.fd.unwrap_or(0) == 0
                    && matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
                    )
                {
                    let target = self.expand_redirect_target(redirect);
                    // rubash#2098: net targets are skipped — the
                    // reject gate already settled a losing net entry's
                    // one connect (and reported its failure); probing
                    // a ReadWrite net target here would connect a
                    // second time.
                    if redirect_target_fd(&target).is_none()
                        && !is_closed_redirect_target(&target)
                        && !crate::special_paths::is_net_redirect_target(&target)
                    {
                        if redirect.kind == crate::parser::RedirectKind::ReadWrite {
                            // rubash#3875: the reject gate's probe
                            // already performed this entry's one
                            // O_RDWR|O_CREAT open and parked the
                            // handle — probing again would open the
                            // path a second time and fail EACCES on
                            // a target created without owner-write.
                            let already_parked = self
                                .pending_preopened_redirects
                                .borrow()
                                .get(&position)
                                .is_some_and(|(recorded, _, _)| recorded == &target);
                            if !already_parked {
                                self.probe_input_redirect_readwrite(&target)?;
                            }
                        } else {
                            self.probe_input_redirect(&target)?;
                        }
                    }
                }
            }
            process.stdin(Stdio::piped());
        } else if let Some(ref redirect) = cmd.redirect_in {
            let target = self.expand_redirect_target(redirect);
            if redirect.fd.unwrap_or(0) == 0 {
                // rubash#2238: this redirect is the carrier
                // apply_default_external_stdin_file rewrote for a
                // virtual fd-0 endpoint — hand the child a duplicate
                // of the fold's shared description instead of a fresh
                // open, so the settle can measure its reads (GNU:
                // dup of the one fd-0 description, shared offset).
                if let Some(fold) = self.pending_stdin_fold.as_mut() {
                    if fold.target.as_deref() == Some(redirect.target.as_str()) {
                        match fold.file.try_clone() {
                            Ok(dup) => {
                                fold.handed_out = true;
                                process.stdin(Stdio::from(dup));
                                return Ok(());
                            }
                            // The duplicate could not be made: the
                            // fresh open below serves the child from
                            // an unmeasurable description — settle
                            // with the pre-#2238 drain instead.
                            Err(_) => fold.pulled = true,
                        }
                    }
                }
                // `<&N` and the move form `<&N-` (make_cmd.c:704-718) both
                // hand the child a dup of fd N's open file description; the
                // move's close of fd N is scoped to the command in the
                // parent (GNU RX_UNDOABLE) and the child's dup survives
                // independently (redir.c:1153-1166). Only `&`-prefixed
                // operands take this arm — /dev/stdin-style fd-alias NAMES
                // keep their dedicated piped-stdin handling below
                // (niubash#118).
                if let Some((fd, _move_fd)) =
                    redirect_target_fd_and_move(&target).filter(|_| target.starts_with('&'))
                {
                    match self.fd_table.read_endpoint(fd) {
                        Some(FdReadEndpoint::CoprocStdout { fd: pipe, .. }) => {
                            let dup = crate::fd::duplicate_handle_inheritable(pipe.handle)
                                .map_err(|_| {
                                    io::Error::new(
                                        io::ErrorKind::BrokenPipe,
                                        "coprocess output is closed",
                                    )
                                })?;
                            process.stdin(Stdio::from(crate::fd::handle_to_file(dup)));
                            return Ok(());
                        }
                        // `<&N` on a file-backed fd dups the open file
                        // into the child's stdin (GNU redir.c dup2
                        // semantics): DuplicateHandle keeps the shared
                        // file offset, so a partially-read fd feeds the
                        // child only the rest. (The `< /dev/fd/N` spelling
                        // is an open, not this arm — it takes the
                        // open_input_redirect path below, whose alias
                        // dispatch re-opens regular files fresh,
                        // rubash#2256.)
                        Some(FdReadEndpoint::File(file_fd)) => {
                            let dup = crate::fd::duplicate_handle(file_fd.handle)?;
                            process.stdin(Stdio::from(crate::fd::handle_to_file(dup)));
                            return Ok(());
                        }
                        // Text/process-substitution endpoints materialize to
                        // a temp file; inherited stdin dups the real handle.
                        // The child drains the stream, so consume the
                        // parent's copy too (shared-offset semantics).
                        // rubash#2530: this arm services a DESCRIPTOR dup
                        // (`<&N`, redir.c:1193 dup2), so it takes the
                        // stream serve — the endpoint's own description,
                        // shared offset. The reopen wrapper
                        // (open_fd_read_endpoint) is the alias-SPELLING
                        // model (`< /dev/fd/N`, redir.c:603/:629) and
                        // must not serve a dup: for an inherited stdin
                        // over a regular file it re-opened the path,
                        // and the child's reads then advanced a private
                        // offset while its `>&0` writes used the true
                        // inherited description — the two directions of
                        // one `<>` binding diverged.
                        Some(_) => {
                            let file = self.open_fd_read_endpoint_stream(fd, &target)?;
                            self.fd_table.consume_all_text(fd);
                            process.stdin(Stdio::from(file));
                            return Ok(());
                        }
                        // `cmd <&N` with N closed/absent in the
                        // ambient table — but an earlier entry of the
                        // command's OWN list may bind N (GNU's one
                        // ordered walk, redir.c:237; rubash#2235).
                        // Only when no own entry binds it either is
                        // the fd truly absent: GNU's dup2 then fails
                        // EBADF and the open never happens.
                        None => {
                            // rubash#2503: a SELF-dup of a closed fd
                            // (`cat <&0` with fd 0 closed) never
                            // reaches GNU's dup2 — redir.c:1151
                            // gates the whole dup apply on
                            // redir_fd != redirector — so it is not
                            // a redirection failure: the child keeps
                            // fd 0's closed state and its own reads
                            // fail (coreutils cat reports the EBADF
                            // itself, exit 1).
                            if fd == redirect.fd.unwrap_or(0) && self.fd_table.is_closed(fd) {
                                process.stdin(closed_stdin());
                                return Ok(());
                            }
                            if let Some(file_fd) = self.own_numbered_input_binding(cmd, fd, &target)
                            {
                                let dup = crate::fd::duplicate_handle(file_fd.handle)?;
                                process.stdin(Stdio::from(crate::fd::handle_to_file(dup)));
                                return Ok(());
                            }
                            // rubash#3792: no READ endpoint, but the
                            // descriptor may still be open write-only
                            // (`exec 3>f`). GNU's dup2 (redir.c:1193)
                            // takes no access-mode argument — it dups
                            // ANY open descriptor onto the redirector,
                            // and the access-mode failure surfaces
                            // later, in the child's own read (EBADF).
                            // The read-endpoint match above must not
                            // turn that into a redirection failure:
                            // dup the write endpoint's own handle into
                            // the child's stdin, so the child inherits
                            // the write-only description and reports
                            // the failure itself, with its own
                            // diagnostic and exit status. Only
                            // handle-backed write endpoints can cross
                            // (a symbolic one — process substitution,
                            // /dev/full, a pipe channel — has no
                            // descriptor to dup and keeps the EBADF
                            // below; see REPORT).
                            if let Some(dup) = self.dup_write_only_fd_for_stdin(fd) {
                                process.stdin(Stdio::from(crate::fd::handle_to_file(dup)));
                                return Ok(());
                            }
                            return Err(
                                io::Error::other(format!("{fd}: Bad file descriptor")).into()
                            );
                        }
                    }
                }
            }
            if is_closed_redirect_target(&target) {
                if redirect.fd.unwrap_or(0) == 0 {
                    process.stdin(closed_stdin());
                }
                return Ok(());
            }
            // `< /dev/stdin` / `<&0` duplicate fd 0 — GNU dup2 keeps the
            // stage's *current* stdin, which here lives in the virtual
            // FUNCTION_STDIN/fd-table channel, not the process's own stdin
            // handle (niubash#118: piping into `cat < /dev/stdin` must feed
            // the pipe, not block on the console).
            if redirect.fd.unwrap_or(0) == 0
                && redirect_target_fd(&target) == Some(0)
                && (self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
                    || self.virtual_fd_stdin_remaining(0).is_some())
            {
                // rubash#2238: when the aliased fd 0 IS the
                // FUNCTION_STDIN mirror, the alias dups the shared
                // stream (GNU: `< /dev/stdin` is a dup2 of fd 0) —
                // hand the fold's duplicate so the child's reads
                // advance the mirror cursor measurably.
                if self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
                    && self.virtual_fd_stdin_remaining(0).is_none()
                    && !matches!(
                        self.fd_table.read_endpoint(0),
                        Some(FdReadEndpoint::File(_))
                    )
                    && !self.fd_table.is_closed(0)
                {
                    if let Some(file) = self.inherited_mirror_stdin_dup() {
                        process.stdin(Stdio::from(file));
                        return Ok(());
                    }
                }
                process.stdin(Stdio::piped());
                return Ok(());
            }
            if redirect.fd.unwrap_or(0) == 0 && self.input_fd_redirects_to_process_stdin(&target) {
                return Ok(());
            }
            // rubash#3875: a `<>` mirror adopts the reject gate's
            // parked open (its O_RDWR|O_CREAT probe is the entry's
            // one open, GNU redir.c r_input_output) instead of
            // re-opening the path below, which fails EACCES on a
            // target created without owner-write (umask masking
            // 0200, rubash#3828).
            let preopened_readwrite = if redirect.kind == crate::parser::RedirectKind::ReadWrite {
                cmd.redirects
                    .iter()
                    .position(|entry| {
                        entry.kind == crate::parser::RedirectKind::ReadWrite
                            && entry.fd.unwrap_or(0) == redirect.fd.unwrap_or(0)
                            && self.expand_redirect_target(entry) == target
                    })
                    .and_then(|position| self.take_pending_preopened(position, &target))
            } else {
                None
            };
            let file = if let Some(file_fd) = preopened_readwrite {
                file_fd.duplicate_redirect_file()?
            } else if redirect.append && crate::special_paths::is_net_redirect_target(&target) {
                // rubash#2091: a net target has no filesystem path — the
                // raw open below reported a bare ENOENT (no target
                // named) and the connection never happened. redir.c
                // netopen connects once; the socket serves the `<>`
                // open in both directions (the plain `<` arm reaches
                // the same class through open_input_redirect's registry
                // walk).
                self.open_net_redirect(&target)?
            } else if redirect.append {
                let path =
                    self.session_path(self.redirect_target_filesystem_path_for_write(&target));
                // niubash#519: CON has no read+write handle; a child's fd 0
                // only needs the console input half (FileFd::
                // open_readwrite_pair splits the fd-table binds).
                // rubash#4470: with no controlling terminal the console
                // device cannot stand for /dev/tty — ENXIO, the same
                // verdict the shell-side bind's gate produced.
                if is_con_device_path(&path) {
                    if crate::fd::controlling_terminal_missing() {
                        return Err(ExecuteError::IoError(
                            crate::executor::shell_options::enxio_error(),
                        ));
                    }
                    crate::fd::RedirectFile::from(File::open("CONIN$")?)
                } else {
                    crate::fd::RedirectFile::from(
                        OpenOptions::new()
                            .create(true)
                            .truncate(false)
                            .read(true)
                            .write(true)
                            .open(&path)?,
                    )
                }
            } else {
                self.open_input_redirect(&target)?
            };
            if redirect.fd.unwrap_or(0) == 0 {
                process.stdin(file.into_stdio());
            }
        } else if self.fd_table.is_closed(0)
            || (self.fd_table.has_entry(0) && !self.fd_table.is_open_for_read(0))
        {
            // rubash#1102: an exec-installed closed/write-only fd 0 shadows
            // the ambient stage buffer — the forked stage simply has no
            // readable fd 0 (GNU: `exec <&-` in a group makes its readers
            // fail with EBADF, not see the pipe bytes).
            process.stdin(closed_stdin());
        } else if let Some(
            FdReadEndpoint::File(file_fd) | FdReadEndpoint::CoprocStdout { fd: file_fd, .. },
        ) = self.fd_table.read_endpoint(0)
        {
            // GNU: fd 0 is a real descriptor and the child inherits the open
            // file description, file offset included (`exec 0<f; tr ...`
            // reads f from the current position). DuplicateHandle shares the
            // file pointer just like dup2. rubash#1102/#1103: this arm must
            // win over the FUNCTION_STDIN buffer below — inside a pipeline
            // stage an `exec <file` rebinds fd 0 to the file, and only the
            // readers that ran BEFORE the exec keep the pipe bytes.
            let file = file_fd.duplicate_redirect_file()?;
            process.stdin(file.into_stdio());
        } else if self.function_stdin_is_command_source(cmd) {
            // rubash#2238: the child inherits the FUNCTION_STDIN
            // stream itself — GNU hands it the shell's fd 0
            // description, so its reads advance the same cursor the
            // shell's `read` uses. Give it the fold's duplicate of
            // the materialized remainder and let the settle in
            // execute_external advance the mirror cursor by the
            // measured consumption; the piped feed (whose pull
            // drains the mirror to EOF) is the fallback when the
            // fold cannot be armed.
            if let Some(file) = self.inherited_mirror_stdin_dup() {
                process.stdin(Stdio::from(file));
            } else {
                process.stdin(Stdio::piped());
            }
        } else if self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
            || self.virtual_fd_stdin_remaining(0).is_some()
        {
            process.stdin(Stdio::piped());
        }

        Ok(())
    }

    pub(in crate::executor) fn execute_external(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        // rubash#1525: record the disk-command dispatch class for
        // the enclosing simple command's PIPESTATUS completion
        // write (see execute_materialized_command).
        self.external_dispatch_ran.set(true);
        // rubash#815 profiler: the external-spawn seam (GNU execute_cmd.c
        // dispatches disk commands through execute_command_internal's
        // simple-command tail; this is the fork face of the attribution
        // three-way split). Drop guard covers every exit form; the off path
        // is one relaxed AtomicBool load.
        let _profiler_external =
            super::profiler::enter_external(cmd.words.first().map(String::as_str).unwrap_or("?"));
        // rubash#2238: a stdin fold created during THIS dispatch is
        // settled below; a fold already pending belongs to an outer
        // dispatch (a re-entrant call from a trap body) and is left
        // for that dispatch's own settle.
        let fold_is_ours = self.pending_stdin_fold.is_none();
        // rubash#2590: the same ownership rule for own-binding folds.
        let own_folds_ours = self.pending_own_binding_folds.is_empty();
        let (mut cmd, mut process_substitutions) =
            self.command_with_process_substitution_files(cmd)?;
        // rubash#2396: GNU execute_cmd.c:4909-4917 — with autocd set,
        // an interactive simple command whose first word names a
        // directory (and which resolved to neither a builtin nor a
        // function, or every dispatch funnel would have claimed it
        // before reaching the disk-command entry) is rewritten to
        // `cd -- <words...>` and run through the builtin path. The
        // attempt sits after process-substitution materialization so
        // the rewritten command's words are final.
        if let Some(status) = self.try_autocd(&cmd)? {
            self.exit_code = status;
            if fold_is_ours {
                self.settle_pending_stdin_fold();
            }
            if own_folds_ours {
                self.settle_own_binding_folds();
            }
            self.undo_child_fd_var_redirects();
            self.finish_process_substitutions(process_substitutions)?;
            return Ok(());
        }
        self.apply_default_external_stdin_file(&mut cmd, &mut process_substitutions)?;
        let result = self.execute_external_inner(&cmd);
        if fold_is_ours {
            self.settle_pending_stdin_fold();
        }
        if own_folds_ours {
            self.settle_own_binding_folds();
        }
        // GNU execute_cmd.c: external commands fork before do_redirections
        // — a `{var}` bind happened only in the child, so the parent's
        // variable is untouched and the allocated descriptor dies there.
        self.undo_child_fd_var_redirects();
        self.finish_process_substitutions(process_substitutions)?;
        result
    }

    /// GNU execute_cmd.c:4909-4917 (autocd): when the shopt is set
    /// and the shell is interactive (the same `interactive`
    /// projection as the exit banner/check), a first word that
    /// `is_dirname` accepts rewrites the command to `cd -- <words>`
    /// and dispatches it as a builtin — a `cd` FUNCTION wins over
    /// the builtin (`func = find_function ("cd")`, goto run_builtin).
    /// The `cd -- ...` line is printed to stderr through
    /// xtrace_print_word_list (words, 0) at the transform site,
    /// whether or not xtrace is on. Returns the cd dispatch's status
    /// when the transform fired. The command's leading assignments
    /// were classified for a disk command by the materializer and are
    /// not re-bound as the builtin's tempenv — a known residual.
    pub(in crate::executor) fn try_autocd(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<Option<i32>, ExecuteError> {
        if !crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "autocd") {
            return Ok(None);
        }
        // GNU's condition is the C `interactive` global; reuse the
        // exit path's projection of it (job_builtins).
        if !self.exit_job_check_applies() {
            return Ok(None);
        }
        let Some(word) = cmd.words.first() else {
            return Ok(None);
        };
        if word.is_empty() || !self.autocd_is_dirname(word) {
            return Ok(None);
        }
        let mut cd_cmd = cmd.clone();
        let mut words = Vec::with_capacity(cmd.words.len() + 2);
        words.push("cd".to_string());
        words.push("--".to_string());
        words.extend(cmd.words.iter().cloned());
        cd_cmd.words = words;
        let rendered = cd_cmd
            .words
            .iter()
            .map(|word| super::prompt_expansion::xtrace_quote_word(word))
            .collect::<Vec<_>>()
            .join(" ");
        eprintln!("{rendered}");
        // The rewritten command is a builtin dispatch, not a disk
        // command: undo the disk-class marks execute_external set on
        // entry, and roll this/last like run_builtin (the cd builtin
        // or, for a cd function, GNU's NULL — both project to Other).
        self.external_dispatch_ran.set(false);
        self.note_builtin_dispatch(crate::shell::BuiltinDispatchClass::Other);
        if self.shell_state.functions.contains_key("cd") {
            self.execute_function("cd", &cd_cmd.words[1..], &cd_cmd)?;
            Ok(Some(self.exit_code))
        } else {
            Ok(Some(self.execute_cd(&cd_cmd)?))
        }
    }

    /// GNU execute_cmd.c:4451-4462 `is_dirname`: the PATH search
    /// result is tested when the search finds one (findcmd.c
    /// search_for_command — a word containing a slash is its own
    /// search result); otherwise the raw word, resolved against the
    /// shell's cwd, is tested with file_isdir.
    fn autocd_is_dirname(&self, word: &str) -> bool {
        if !word.contains('/') {
            if let Some(found) =
                crate::executor::path::find_user_command(word, &self.shell_state.env_vars)
            {
                return std::fs::metadata(&found)
                    .map(|md| md.is_dir())
                    .unwrap_or(false);
            }
        }
        let anchored = self.session_path(shell_path_to_windows(word, &self.shell_state.env_vars));
        std::fs::metadata(&anchored)
            .map(|md| md.is_dir())
            .unwrap_or(false)
    }
}
