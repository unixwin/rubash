use super::*;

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

/// rubash#2195: where one of a `>(...)` consumer's inherited fds
/// points when the consumer is spawned. GNU process_substitute
/// (subst.c:6362) forks the consumer while do_redirections
/// (redir.c:237) walks the owning command's redirect list in order —
/// each entry's word is expanded (redirection_expand, redir.c:298)
/// at its own turn — so the consumer inherits the fd table as the
/// entries BEFORE its own left it, not the shell's ambient table.
/// Rubash's deferred spawn (the consumer runs at command finish from
/// a temp carrier) captures that prefix state at materialization
/// time, before the command's redirects are applied and undone.
#[derive(Debug, Clone)]
pub(in crate::executor) enum ProcsubSpawnFd {
    /// Untouched by the prefix: inherit the shell's ambient state
    /// (stdio inherit for fds 1-2; nothing crosses for fds >= 3,
    /// matching the consumer spawn's existing transport).
    Inherit,
    /// A file a prefix redirect opened. The read/write slots hold the
    /// SAME open file descriptions the prefix walk opened (shared
    /// Rc), mirroring the description sharing of GNU's fork: a dup
    /// later in the prefix clones this whole value, so `> f 2>&1`
    /// leaves both consumer fds on one description.
    File {
        read: Option<Rc<FileFd>>,
        write: Option<Rc<FileFd>>,
    },
    /// A file a prefix redirect opened in TRUNCATE mode. GNU's
    /// consumer shares the open file description with the command
    /// child, so its writes continue at the description's offset —
    /// after the command's own writes. Rubash's deferred spawn
    /// cannot share that description (the command opens its own
    /// at application), so the spawn seeks this disposition's dup
    /// to end-of-file first: the closest faithful offset once the
    /// command has run. Append-mode captures use File (O_APPEND
    /// makes the offset moot).
    TruncatedFile(Rc<FileFd>),
    /// A prefix redirect bound this fd to an EARLIER output process
    /// substitution's carrier: the consumer's writes append to that
    /// carrier file (the deferred stand-in for GNU's pipe write end).
    CarrierWrite(PathBuf),
    /// A prefix redirect bound this fd to an input substitution's
    /// temp carrier: opened read-only at spawn.
    CarrierRead(PathBuf),
    /// The fd names the LIVE stdout capture scope: a dup2'd Stdout
    /// marker whose recorded generation (rubash#223) is the active
    /// capture — inside a pipeline stage, the stage's output stream
    /// itself. The consumer receives a duplicate of the capture
    /// scope's shared pipe write end (the BackgroundCapture pipe),
    /// and the scope's close drains it into the capture buffer —
    /// the one-open-description merge GNU's process_substitute fork
    /// gets from inheriting the stage pipe (subst.c:6362). The
    /// FileFd's handle is that write end; its path label mirrors
    /// the ambient standard backing's (rubash#2484).
    CaptureWrite(Rc<FileFd>),
    /// rubash#3149: the consumer's descriptor is a duplicate of the
    /// live capture stream's write end (the stage pipe) — NOT a
    /// BackgroundCapture writer. The consumer holds the stage pipe
    /// open until it exits; its bytes stream live to the downstream
    /// member (GNU subst.c:6362 process_substitute: the fork
    /// inherits the descriptor; execute_cmd.c:6373 do_piping: the
    /// pipe replaces fd 1). Never registered, never drained.
    StreamWrite(Rc<FileFd>),
    /// A prefix redirect closed this fd.
    Closed,
}

/// The prefix fd state for one output process substitution: a sparse
/// fd -> disposition map; fds absent from the map inherit.
/// rubash#3491: executor-visible, so the compound finish can carry
/// the same prefix plan to its in-process (persistent) consumers.
#[derive(Debug, Clone, Default)]
pub(in crate::executor) struct ProcsubSpawnPlan {
    fds: Vec<(u32, ProcsubSpawnFd)>,
}

impl ProcsubSpawnPlan {
    pub(in crate::executor) fn get(&self, fd: u32) -> Option<&ProcsubSpawnFd> {
        self.fds
            .iter()
            .find(|(candidate, _)| *candidate == fd)
            .map(|(_, disposition)| disposition)
    }

    /// rubash#3491: the plan's (fd, disposition) entries, for
    /// consumers outside this module (the compound finish derives
    /// its writer-before-reader order from them).
    pub(in crate::executor) fn fds(&self) -> &[(u32, ProcsubSpawnFd)] {
        &self.fds
    }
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

/// rubash#3491: snapshot of one fd's table entry plus its per-fd
/// ledger keys, for a temporary spawn-plan bind (see
/// `with_procsub_spawn_plan`): the field set is the union
/// `SavedDynamicClose` carries, because a plan bind may touch the
/// entry, the alias generation, and the ledger keys in both
/// directions.
struct PlanFdSave {
    fd: u32,
    entry: Option<crate::executor::fd_table::FdEntry>,
    alias_generation: Option<Option<usize>>,
    fd_stdin: Option<String>,
    fd_stdin_offset: Option<String>,
    fd_dynamic: Option<String>,
    fd_output: Option<String>,
    fd_procsub: Option<String>,
    fd_closed: Option<String>,
}

/// How a prefix redirect's file open went, for the spawn-plan
/// walk (rubash#2195): Captured carries the opened description;
/// Declined means the target's shape is not capturable (the entry
/// is skipped and the walk continues); Failed means the open was
/// attempted and errored — GNU's do_redirections aborts at that
/// entry, so the walk stops there too.
enum ProcsubPlanCapture {
    Captured(Rc<FileFd>),
    Declined,
    Failed,
}

/// The open mode a prefix redirect uses, for plan capture.
#[derive(Clone, Copy)]
enum ProcsubPlanMode {
    Read,
    WriteTruncate,
    WriteAppend,
    ReadWrite,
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

    if cmd.redirects.is_empty()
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
fn mapfile_drain_redirect_form(
    words: &[String],
    functions: &std::collections::HashMap<String, FunctionBody>,
) -> bool {
    let mut index = 0;
    while index < words.len() && assignment_shaped_word(&words[index]) {
        index += 1;
    }
    let Some(command_word) = words.get(index) else {
        return false;
    };
    let args_start = match command_word.as_str() {
        "mapfile" | "readarray" => {
            if functions.contains_key(command_word) {
                return false;
            }
            index + 1
        }
        // `builtin` / `command` suppress function lookup, so the
        // builtin runs under its own name.
        "builtin" | "command" => match words.get(index + 1).map(String::as_str) {
            Some("mapfile" | "readarray") => index + 2,
            _ => return false,
        },
        _ => return false,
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

#[cfg(test)]
mod mapfile_drain_redirect_form_tests {
    use super::mapfile_drain_redirect_form;
    use std::collections::HashMap;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|word| word.to_string()).collect()
    }

    fn drain(list: &[&str]) -> bool {
        mapfile_drain_redirect_form(&words(list), &HashMap::new())
    }

    #[test]
    fn plain_and_option_forms_drain() {
        assert!(drain(&["mapfile"]));
        assert!(drain(&["mapfile", "arr"]));
        assert!(drain(&["mapfile", "-t", "arr"]));
        assert!(drain(&["mapfile", "-t"]));
        assert!(drain(&["readarray", "-t", "arr"]));
        assert!(drain(&["mapfile", "-d", "x", "arr"]));
        assert!(drain(&["mapfile", "-s", "1", "-O", "1", "arr"]));
        assert!(drain(&["mapfile", "--", "arr"]));
        // The `-n` here is -d's delimiter argument, not a bound.
        assert!(drain(&["mapfile", "-d", "-n", "arr"]));
        assert!(drain(&["x=1", "mapfile", "arr"]));
        assert!(drain(&["builtin", "mapfile", "-t", "arr"]));
        assert!(drain(&["command", "mapfile", "arr"]));
    }

    #[test]
    fn zero_bound_and_fd0_forms_drain() {
        assert!(drain(&["mapfile", "-n", "0", "arr"]));
        assert!(drain(&["mapfile", "-n0", "arr"]));
        assert!(drain(&["mapfile", "-tn", "0", "arr"]));
        assert!(drain(&["mapfile", "-u", "0", "arr"]));
        assert!(drain(&["mapfile", "-u0", "arr"]));
    }

    #[test]
    fn bounded_and_foreign_forms_decline() {
        assert!(!drain(&["mapfile", "-n", "1", "arr"]));
        assert!(!drain(&["mapfile", "-n1", "arr"]));
        assert!(!drain(&["mapfile", "-n"]));
        assert!(!drain(&["mapfile", "-C", "cb", "arr"]));
        assert!(!drain(&["mapfile", "-C", "cb", "-c", "1", "arr"]));
        assert!(!drain(&["mapfile", "-c", "1", "arr"]));
        assert!(!drain(&["mapfile", "-u", "3", "arr"]));
        assert!(!drain(&["mapfile", "-x", "arr"]));
        assert!(!drain(&["cat"]));
        assert!(!drain(&["read", "x"]));
        assert!(!drain(&["builtin", "cat"]));
        assert!(!drain(&["x=1"]));
        assert!(!drain(&[]));
    }

    #[test]
    fn function_shadow_declines() {
        let mut functions = HashMap::new();
        functions.insert(
            "mapfile".to_string(),
            std::rc::Rc::new(crate::parser::Ast {
                commands: Vec::new(),
            }),
        );
        assert!(!mapfile_drain_redirect_form(
            &words(&["mapfile", "arr"]),
            &functions
        ));
    }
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
                    let Some((file, path)) = self.materialize_async_stdin_body(cmd, position)
                    else {
                        return None;
                    };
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
                            return Err(io::Error::new(
                                io::ErrorKind::Other,
                                format!("{fd}: Bad file descriptor"),
                            )
                            .into());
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
                if self.function_stdin_remaining().is_some()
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
                if is_con_device_path(&path) {
                    crate::fd::RedirectFile::from(File::open("CONIN$")?)
                } else {
                    crate::fd::RedirectFile::from(
                        OpenOptions::new()
                            .create(true)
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

    pub(in crate::executor) fn command_with_process_substitution_files(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(CommandNode, ProcessSubstitutionFiles), ExecuteError> {
        let mut rewritten = cmd.clone();
        let mut files = ProcessSubstitutionFiles::default();
        // rubash#1184 f4: every output substitution materialized here is
        // constructed by THIS command; its line is the body's diagnostic
        // attribution (see OutputProcessSubstitution::line).
        // rubash#3210: the body's diagnostic seed is the enclosing
        // command's first-element end line (execute_cmd.c:936), not
        // its start line — see procsub_body_seed_line.
        let cmd_line = super::command_text::procsub_body_seed_line(cmd, self.ambient_line.get());
        let mut redirect_target_rewrites = Vec::new();
        // GNU subst.c: an unquoted `name=<( )` word is an assignment whose
        // value is the process substitution (make_dev_fd_filename,
        // subst.c:6362+). The first parse splits that word into `name=` and
        // a procsub token when it appears as an eval argument, which turned
        // the materialized temp path into a command word and lost the
        // assignment (procsub.tests:25 `eval f=<(echo test4) "; cat \$f"`).
        // Re-merge the pair so the word materializes into the assignment
        // value the way a direct `name=<( )` statement parses.
        let mut merge_index = 0;
        while merge_index + 1 < rewritten.words.len() {
            let assignment_word = &rewritten.words[merge_index];
            let is_bare_assignment = assignment_word.ends_with('=')
                && !assignment_word.contains(' ')
                && is_shell_name(&assignment_word[..assignment_word.len() - 1]);
            let procsub_word = rewritten.words[merge_index + 1].clone();
            let is_whole_procsub = (procsub_word.starts_with("<(")
                || procsub_word.starts_with(">("))
                && procsub_word.ends_with(')');
            if is_bare_assignment && is_whole_procsub {
                // word_metadata is keyed by WordMetadata::word_index, not
                // by position (a process-substitution word may carry no
                // entry at all), so the absorbed word's entry is found and
                // dropped by key, the merged word takes it under its own
                // key, and every later key shifts down with its word
                // (rubash#2237).
                let next_metadata = rewritten
                    .word_metadata
                    .iter()
                    .find(|metadata| metadata.word_index == merge_index + 1)
                    .cloned();
                rewritten.words[merge_index].push_str(&procsub_word);
                // Drop the absorbed procsub word and hand its metadata to
                // the merged word so the loop below materializes the
                // substitution inside the assignment value.
                rewritten.words.remove(merge_index + 1);
                rewritten
                    .word_metadata
                    .retain(|metadata| metadata.word_index != merge_index + 1);
                if let Some(mut metadata) = next_metadata {
                    metadata.word_index = merge_index;
                    if let Some(slot) = rewritten
                        .word_metadata
                        .iter_mut()
                        .find(|metadata| metadata.word_index == merge_index)
                    {
                        *slot = metadata;
                    } else {
                        rewritten.word_metadata.push(metadata);
                    }
                }
                for metadata in &mut rewritten.word_metadata {
                    if metadata.word_index > merge_index + 1 {
                        metadata.word_index -= 1;
                    }
                }
                continue;
            }
            merge_index += 1;
        }
        for word_index in 0..rewritten.words.len() {
            // Keyed lookup, never positional: word_metadata carries no
            // entry for a process-substitution word (its record lives in
            // the node-level aggregate), so word_metadata[word_index]
            // would hand this word the NEXT word's metadata — whose raw
            // carries no substitution — and neither the recorded-entry
            // branch nor the no-metadata standalone branch below would
            // materialize the substitution (rubash#2237: `[ -r <( ) ]`
            // failed while `test -r <( )` — no trailing word — worked).
            let metadata = rewritten
                .word_metadata
                .iter()
                .find(|metadata| metadata.word_index == word_index)
                .cloned();
            let substitutions = metadata
                .as_ref()
                .map(|metadata| metadata.process_substitutions.clone())
                .unwrap_or_default();
            let substitutions = if substitutions.is_empty()
                && metadata.as_ref().is_some_and(|metadata| {
                    crate::parser::raw_word_has_unquoted_process_substitution(&metadata.raw)
                }) {
                WordMetadata::new(
                    word_index,
                    rewritten.words[word_index].clone(),
                    rewritten.words[word_index].clone(),
                )
                .process_substitutions
            } else {
                substitutions
            };
            if substitutions.is_empty() {
                // rubash#2410: the standalone arm re-scans the EXPANDED
                // word text, but GNU recognizes a process substitution
                // only while scanning the word's own characters at
                // expansion time (subst.c:11365-11385
                // expand_word_internal '<'/'>' cases, via
                // extract_process_subst, subst.c:1311); a value that
                // arrives through parameter expansion is appended as
                // data and never re-scanned. Expansion drops
                // word_metadata for most commands, so a data word whose
                // VALUE spells `<(...)` (e.g. `x='<(echo hi)'; echo
                // "$x"`) reached this arm with no metadata and was
                // materialized as if it were source syntax. Gate the
                // arm on parse provenance: the node's substitution
                // aggregate is cloned through expansion, and a genuine
                // word-position substitution is recorded there with no
                // redirect fd and either this word index or this exact
                // source word as its target. A data word has no record
                // and stays literal.
                if metadata.is_none()
                    && rewritten.process_substitutions.iter().any(|substitution| {
                        substitution.redirect_fd.is_none()
                            && (substitution.word_index == Some(word_index)
                                || substitution.target == rewritten.words[word_index])
                    })
                {
                    self.materialize_standalone_process_substitution_word(
                        &mut rewritten.words[word_index],
                        &mut files,
                        cmd_line,
                    )?;
                }
            } else {
                self.materialize_process_substitution_word(
                    &mut rewritten.words[word_index],
                    substitutions,
                    &mut files,
                    cmd_line,
                )?;
            }
        }
        // rubash#2195/#2196: redirect-derived substitutions are
        // tracked by their position in the ORDERED redirect list —
        // the sequence do_redirections (redir.c:237) walks in order,
        // expanding each entry's word at its own turn
        // (redirection_expand, redir.c:298), so a `>(...)` at
        // position p is forked (process_substitute, subst.c:6362)
        // with the fd state entries [0..p) leave behind. The
        // dedicated fields below are mirrors of individual entries;
        // materializing from them alone both duplicated a
        // substitution (the parser's `2>&1` mirror — see the
        // redirect_err_append arm) and never saw list-only entries
        // (numbered fds, #2196; {var} entries are list-only too but
        // belong to the dynamic-fd applier, not to this function).
        // Every materialization
        // records its list position; a list pass after the field
        // arms covers each entry no field served, and spawn plans
        // are computed from these positions at the end.
        let original_redirects = rewritten.redirects.clone();
        // (outputs index, list position, carrier path)
        let mut materialized_positions: Vec<(usize, usize, PathBuf)> = Vec::new();
        // (effective fd, original target text, carrier path)
        let mut materialized_by_fd_target: Vec<(u32, String, PathBuf)> = Vec::new();
        // (list position, carrier path) for the input substitution
        // the redirect_in arm materializes in collected form.
        let mut input_carrier_positions: Vec<(usize, PathBuf)> = Vec::new();
        // rubash#2235: every list position the redirect_in arm served
        // (either form) — the input list pass below must not
        // materialize the field's entry a second time — and the
        // streamed endpoints by position, so a later output
        // consumer's spawn plan can bind a dup of a prefix input
        // entry to the same live pipe (GNU's fork inherits the
        // description process_substitute bound, subst.c:6362).
        let mut input_served_positions: Vec<usize> = Vec::new();
        let mut input_streamed_positions: Vec<(usize, std::rc::Rc<FileFd>)> = Vec::new();
        let find_redirect_position = |fd: Option<u32>,
                                      input_side: bool,
                                      target: &str,
                                      kinds: &[crate::parser::RedirectKind]|
         -> Option<usize> {
            let want_fd = fd.unwrap_or(if input_side { 0 } else { 1 });
            original_redirects.iter().rposition(|entry| {
                entry
                    .fd
                    .unwrap_or(if entry.is_input_side() { 0 } else { 1 })
                    == want_fd
                    && entry.target == target
                    && kinds.contains(&entry.kind)
            })
        };
        let redirect_in_words_drain =
            mapfile_drain_redirect_form(&rewritten.words, &self.shell_state.functions);
        if let Some(redirect) = &mut rewritten.redirect_in {
            if let Some(source) = redirect
                .target
                .strip_prefix("<(")
                .and_then(|target| target.strip_suffix(')'))
                // rubash#1931: only a parser-recorded (unquoted) span
                // materializes; a quoted "<(...)" target is a literal
                // filename in GNU.
                .filter(|_| redirect_target_span_is_recorded(redirect))
            {
                // rubash#1952: stream first — name the spawned body's
                // pipe by its word fd (GNU subst.c:6362 hands the
                // consumer a /dev/fd/N); the downstream redirect
                // machinery resolves the alias to the live endpoint.
                // The collected temp-carrier form below is the
                // spawn-failure fallback.
                // rubash#4189: the producer forks at this entry's own
                // turn, so it spawns with the #2195 prefix plan for
                // its list position, fd 0 included (an input producer
                // keeps its fd 0). The carrier maps hold what the
                // faces before this arm have served so far; plain
                // prefix entries capture directly in the walk.
                let served_position = find_redirect_position(
                    redirect.fd,
                    true,
                    &redirect.target,
                    &[crate::parser::RedirectKind::Input],
                );
                let spawn_plan = served_position.map(|position| {
                    let carrier_by_position: std::collections::HashMap<usize, PathBuf> =
                        materialized_positions
                            .iter()
                            .map(|(_, position, carrier)| (*position, carrier.clone()))
                            .collect();
                    let input_carrier_by_position: std::collections::HashMap<usize, PathBuf> =
                        input_carrier_positions.iter().cloned().collect();
                    let input_streamed_by_position: std::collections::HashMap<
                        usize,
                        std::rc::Rc<FileFd>,
                    > = input_streamed_positions.iter().cloned().collect();
                    self.procsub_spawn_plan(
                        &original_redirects,
                        position,
                        &carrier_by_position,
                        &input_carrier_by_position,
                        &input_streamed_by_position,
                        true,
                    )
                });
                // A mapfile/readarray invocation in a form that
                // drains fd 0 to EOF (mapfile_drain_redirect_form)
                // is served through the text channel, which slurps
                // the whole stream by construction — streaming buys
                // it nothing, and the spawned producer's startup is
                // a fixed per-invocation toll every such read paid
                // (the shellbench mapfile family's flat ~4.3 ms/op
                // sat in that startup, not in the serve).
                // Materialize those bodies collected, in-process,
                // exactly as the spawn-failure fallback below
                // already does; bounded readers (external commands,
                // `read`, `-n`/`-C` forms) keep the streamed
                // producer, whose early-exit consumers a collected
                // body would starve.
                let prefer_collected = redirect.fd.unwrap_or(0) == 0 && redirect_in_words_drain;
                let streamed = if prefer_collected {
                    None
                } else {
                    self.process_substitution_child_fd_word_with_plan(
                        source,
                        cmd_line,
                        spawn_plan.as_ref(),
                    )
                };
                if let Some(streamed) = streamed {
                    let old_target = redirect.target.clone();
                    redirect.target = streamed;
                    // rubash#2235: record the served position and the
                    // live endpoint (see input_served_positions).
                    if let Some(position) = served_position {
                        input_served_positions.push(position);
                        if let Some(word_fd) = redirect
                            .target
                            .strip_prefix("/dev/fd/")
                            .and_then(|fd| fd.parse::<u32>().ok())
                        {
                            if let Some(FdReadEndpoint::File(file)) =
                                self.fd_table.read_endpoint(word_fd)
                            {
                                input_streamed_positions.push((position, file.clone()));
                            }
                        }
                    }
                    redirect_target_rewrites.push((old_target, redirect.target.clone()));
                } else if let Some((output, body_timing)) =
                    self.process_substitution_output_bytes_timed(source)
                {
                    let path = self.write_process_substitution_temp_bytes(&output)?;
                    // rubash#1141: the temp path is registered as a procsub
                    // stream by the write; attach the body's timing so the
                    // fd-0 bind (and literal-redirect readers) can judge
                    // TMOUT against the recorded arrival schedule.
                    self.procsub_stream_set_timing(&path, body_timing);
                    let old_target = redirect.target.clone();
                    redirect.target = shell_display_path(&path.to_string_lossy());
                    redirect_target_rewrites.push((old_target.clone(), redirect.target.clone()));
                    // rubash#2195: record the carrier's list
                    // position so a later consumer's spawn plan can
                    // bind a dup of this fd to the carrier.
                    if let Some(position) = find_redirect_position(
                        redirect.fd,
                        true,
                        &old_target,
                        &[crate::parser::RedirectKind::Input],
                    ) {
                        input_carrier_positions.push((position, path.clone()));
                        input_served_positions.push(position);
                    }
                    files.inputs.push(path);
                }
            }
            if redirect.fd.unwrap_or(0) == 0 {
                let (target, deferred_subscript_error) =
                    self.expand_redirect_target_deferring_subscript_error(redirect);
                if !deferred_subscript_error {
                    if let Some(fd) = redirect_target_fd(&target) {
                        // rubash#2502: an alias-SPELLING target (`< /dev/fd/N`)
                        // whose descriptor re-opens fresh must stay a
                        // spelling: the snapshot below materializes the
                        // endpoint's remaining bytes and consumes them —
                        // the dup model — but GNU's spelling is an open
                        // (redir.c:725), and a stage-0 materialized copy
                        // that remembers its origin file
                        // (FdReadEndpoint::bytes_with_origin) re-opens that
                        // file in the spawn layer's own alias dispatch
                        // instead. `&N` dup spellings keep the snapshot:
                        // they DO share the endpoint's stream.
                        let spelling_reopens_fresh = !target.starts_with('&')
                            && matches!(
                                self.fd_table.read_endpoint(fd),
                                Some(FdReadEndpoint::Text(_))
                            )
                            && self.fd_alias_reopen_path(fd).is_some();
                        if self.fd_table.is_open_for_read(fd) && !spelling_reopens_fresh {
                            if let Some(input) = self.virtual_fd_stdin_remaining_bytes(fd) {
                                let path = self.write_process_substitution_temp_bytes(&input)?;
                                let input_len = self.virtual_fd_stdin_len(fd);
                                self.fd_table.consume_all_text(fd);
                                self.shell_state
                                    .env_vars
                                    .insert(fd_stdin_offset_key(fd), input_len);
                                redirect.target = shell_display_path(&path.to_string_lossy());
                                files.inputs.push(path);
                            }
                            // File-backed fds keep `&N`: the spawn layer dups
                            // the real handle (shared offset) — a path rewrite
                            // would reopen the file at offset 0.
                        } else if let Some(input) = self.external_fd_heredoc_input(cmd, fd) {
                            let path = self.write_process_substitution_temp(&input)?;
                            redirect.target = shell_display_path(&path.to_string_lossy());
                            files.inputs.push(path);
                        }
                    }
                }
            }
        }
        let exec_words = rewritten.words.clone();
        if let Some(source) = shared_combined_output_process_substitution(
            rewritten.redirect_out.as_deref(),
            rewritten.redirect_err_append.as_deref(),
        ) {
            let combined_target = rewritten
                .redirect_out
                .as_ref()
                .map(|redirect| redirect.target.clone());
            let path = self.empty_process_substitution_temp()?;
            let display_path = shell_display_path(&path.to_string_lossy());
            if let Some(redirect) = &mut rewritten.redirect_out {
                let old_target = redirect.target.clone();
                redirect.target = display_path.clone();
                redirect_target_rewrites.push((old_target, redirect.target.clone()));
            }
            if let Some(redirect) = &mut rewritten.redirect_err_append {
                let old_target = redirect.target.clone();
                redirect.target = display_path;
                redirect_target_rewrites.push((old_target, redirect.target.clone()));
            }
            files.outputs.push(OutputProcessSubstitution {
                path,
                source,
                line: cmd_line,
                spawn_plan: ProcsubSpawnPlan::default(),
            });
            if let Some(position) = combined_target.as_deref().and_then(|target| {
                find_redirect_position(
                    None,
                    false,
                    target,
                    &[crate::parser::RedirectKind::CombinedOutput],
                )
            }) {
                let carrier = files.outputs.last().unwrap().path.clone();
                materialized_positions.push((files.outputs.len() - 1, position, carrier.clone()));
                if let Some(target) = &combined_target {
                    materialized_by_fd_target.push((1, target.clone(), carrier.clone()));
                    materialized_by_fd_target.push((2, target.clone(), carrier));
                }
            }
        }
        if let Some(source) = shared_combined_output_process_substitution(
            rewritten.append.as_deref(),
            rewritten.redirect_err_append.as_deref(),
        ) {
            let combined_target = rewritten
                .append
                .as_ref()
                .map(|redirect| redirect.target.clone());
            let path = self.empty_process_substitution_temp()?;
            let display_path = shell_display_path(&path.to_string_lossy());
            if let Some(redirect) = &mut rewritten.append {
                let old_target = redirect.target.clone();
                redirect.target = display_path.clone();
                redirect_target_rewrites.push((old_target, redirect.target.clone()));
            }
            if let Some(redirect) = &mut rewritten.redirect_err_append {
                let old_target = redirect.target.clone();
                redirect.target = display_path;
                redirect_target_rewrites.push((old_target, redirect.target.clone()));
            }
            files.outputs.push(OutputProcessSubstitution {
                path,
                source,
                line: cmd_line,
                spawn_plan: ProcsubSpawnPlan::default(),
            });
            if let Some(position) = combined_target.as_deref().and_then(|target| {
                find_redirect_position(
                    None,
                    false,
                    target,
                    &[crate::parser::RedirectKind::CombinedAppend],
                )
            }) {
                let carrier = files.outputs.last().unwrap().path.clone();
                materialized_positions.push((files.outputs.len() - 1, position, carrier.clone()));
                if let Some(target) = &combined_target {
                    materialized_by_fd_target.push((1, target.clone(), carrier.clone()));
                    materialized_by_fd_target.push((2, target.clone(), carrier));
                }
            }
        }
        if let Some(redirect) = &mut rewritten.redirect_out {
            if !exec_keeps_output_process_substitution(&exec_words, redirect) {
                if let Some(source) = redirect
                    .target
                    .strip_prefix(">(")
                    .and_then(|target| target.strip_suffix(')'))
                    // rubash#1931: recorded-span admission, as above.
                    .filter(|_| redirect_target_span_is_recorded(redirect))
                {
                    let source = source.to_string();
                    let path = self.empty_process_substitution_temp()?;
                    let old_target = redirect.target.clone();
                    redirect.target = shell_display_path(&path.to_string_lossy());
                    redirect_target_rewrites.push((old_target.clone(), redirect.target.clone()));
                    files.outputs.push(OutputProcessSubstitution {
                        path,
                        source,
                        line: cmd_line,
                        spawn_plan: ProcsubSpawnPlan::default(),
                    });
                    if let Some(position) = find_redirect_position(
                        redirect.fd,
                        false,
                        &old_target,
                        &[
                            crate::parser::RedirectKind::Output,
                            crate::parser::RedirectKind::ClobberOutput,
                        ],
                    ) {
                        let carrier = files.outputs.last().unwrap().path.clone();
                        materialized_positions.push((
                            files.outputs.len() - 1,
                            position,
                            carrier.clone(),
                        ));
                        materialized_by_fd_target.push((
                            redirect.fd.unwrap_or(1),
                            old_target.clone(),
                            carrier,
                        ));
                    }
                }
            }
        }
        if let Some(redirect) = &mut rewritten.append {
            if !exec_keeps_output_process_substitution(&exec_words, redirect) {
                if let Some(source) = redirect
                    .target
                    .strip_prefix(">(")
                    .and_then(|target| target.strip_suffix(')'))
                    // rubash#1931: recorded-span admission, as above.
                    .filter(|_| redirect_target_span_is_recorded(redirect))
                {
                    let source = source.to_string();
                    let path = self.empty_process_substitution_temp()?;
                    let old_target = redirect.target.clone();
                    redirect.target = shell_display_path(&path.to_string_lossy());
                    redirect_target_rewrites.push((old_target.clone(), redirect.target.clone()));
                    files.outputs.push(OutputProcessSubstitution {
                        path,
                        source,
                        line: cmd_line,
                        spawn_plan: ProcsubSpawnPlan::default(),
                    });
                    if let Some(position) = find_redirect_position(
                        redirect.fd,
                        false,
                        &old_target,
                        &[crate::parser::RedirectKind::Append],
                    ) {
                        let carrier = files.outputs.last().unwrap().path.clone();
                        materialized_positions.push((
                            files.outputs.len() - 1,
                            position,
                            carrier.clone(),
                        ));
                        materialized_by_fd_target.push((
                            redirect.fd.unwrap_or(1),
                            old_target.clone(),
                            carrier,
                        ));
                    }
                }
            }
        }
        if let Some(redirect) = &mut rewritten.redirect_err {
            if !exec_keeps_output_process_substitution(&exec_words, redirect) {
                if let Some(source) = redirect
                    .target
                    .strip_prefix(">(")
                    .and_then(|target| target.strip_suffix(')'))
                    // rubash#1931: recorded-span admission, as above.
                    .filter(|_| redirect_target_span_is_recorded(redirect))
                {
                    let source = source.to_string();
                    let path = self.empty_process_substitution_temp()?;
                    let old_target = redirect.target.clone();
                    redirect.target = shell_display_path(&path.to_string_lossy());
                    redirect_target_rewrites.push((old_target.clone(), redirect.target.clone()));
                    files.outputs.push(OutputProcessSubstitution {
                        path,
                        source,
                        line: cmd_line,
                        spawn_plan: ProcsubSpawnPlan::default(),
                    });
                    if let Some(position) = find_redirect_position(
                        redirect.fd,
                        false,
                        &old_target,
                        &[
                            crate::parser::RedirectKind::Output,
                            crate::parser::RedirectKind::ClobberOutput,
                        ],
                    ) {
                        let carrier = files.outputs.last().unwrap().path.clone();
                        materialized_positions.push((
                            files.outputs.len() - 1,
                            position,
                            carrier.clone(),
                        ));
                        materialized_by_fd_target.push((
                            redirect.fd.unwrap_or(2),
                            old_target.clone(),
                            carrier,
                        ));
                    }
                }
            }
        }
        if let Some(redirect) = &mut rewritten.redirect_err_append {
            if !exec_keeps_output_process_substitution(&exec_words, redirect) {
                // rubash#2195: the parser mirrors `2>&1` (fd 1 bound to
                // a substitution) into this field as a fabricated
                // `2>> <fd1's target>` — a spelling of the DUP, not a
                // second substitution (redirect_assign.rs
                // assign_redirect_err_target; the ordered list keeps
                // the faithful DuplicateOutput entry and has no fd-2
                // append entry for the target). Materializing the
                // mirror spawned a phantom second consumer on an
                // orphan carrier — the shell printed its empty read
                // as a spurious extra line, and when the phantom's
                // body redirected into the real consumer's output
                // file, its open truncated the payload. Alias the
                // mirror to the source fd's carrier instead: the
                // list's own `2>&1` entry then dups fd 2 onto the one
                // carrier at application time, which is exactly
                // GNU's single-pipe state.
                let dup_mirror_carrier = if redirect.target.starts_with(">(") {
                    procsub_dup_mirror_carrier(
                        &original_redirects,
                        &materialized_by_fd_target,
                        redirect,
                    )
                } else {
                    None
                };
                if let Some(carrier) = dup_mirror_carrier {
                    let old_target = redirect.target.clone();
                    redirect.target = shell_display_path(&carrier.to_string_lossy());
                    redirect_target_rewrites.push((old_target, redirect.target.clone()));
                } else if let Some(source) = redirect
                    .target
                    .strip_prefix(">(")
                    .and_then(|target| target.strip_suffix(')'))
                    // rubash#1931: recorded-span admission, as above.
                    .filter(|_| redirect_target_span_is_recorded(redirect))
                {
                    let source = source.to_string();
                    let path = self.empty_process_substitution_temp()?;
                    let old_target = redirect.target.clone();
                    redirect.target = shell_display_path(&path.to_string_lossy());
                    redirect_target_rewrites.push((old_target.clone(), redirect.target.clone()));
                    files.outputs.push(OutputProcessSubstitution {
                        path,
                        source,
                        line: cmd_line,
                        spawn_plan: ProcsubSpawnPlan::default(),
                    });
                    if let Some(position) = find_redirect_position(
                        redirect.fd,
                        false,
                        &old_target,
                        &[crate::parser::RedirectKind::Append],
                    ) {
                        let carrier = files.outputs.last().unwrap().path.clone();
                        materialized_positions.push((
                            files.outputs.len() - 1,
                            position,
                            carrier.clone(),
                        ));
                        materialized_by_fd_target.push((
                            redirect.fd.unwrap_or(2),
                            old_target.clone(),
                            carrier,
                        ));
                    }
                }
            }
        }
        // rubash#2195: rewrite the field-served list entries
        // positionally — their field mirrors were rewritten above,
        // and the generic string-match sync below would cross-wire
        // identical target texts on different entries (two
        // `>(...)` entries with the same body text) to the first
        // carrier, merging two consumers into one.
        for (_, position, carrier) in &materialized_positions {
            let entry = &mut rewritten.redirects[*position];
            if entry.target.starts_with(">(") {
                entry.target = shell_display_path(&carrier.to_string_lossy());
            }
        }
        // rubash#2196: the list pass — output substitutions no field
        // serves. Numbered fds (`3> >(...)`) are list-only (nodes.rs:
        // the dedicated mirrors carry only fds 0-2), so the field
        // arms never saw them and the consumer was never spawned.
        // Materialize each unserved entry keyed by position: an
        // identical target text on another entry is a distinct
        // substitution (GNU forks one consumer per redirect entry —
        // redir.c:237 with subst.c:6362).
        for position in 0..rewritten.redirects.len() {
            if materialized_positions
                .iter()
                .any(|(_, served, _)| *served == position)
            {
                continue;
            }
            let (source, old_target, effective_fd) = {
                let redirect = &rewritten.redirects[position];
                // Combined kinds are not served here: a combined
                // entry is field-served by construction (the
                // shared-combined arms above own it), so treating
                // it as unserved could only double-materialize it.
                // {var} entries are not unserved either: they are
                // list-only, but the dynamic-fd applier owns them —
                // apply_dynamic_fd_var_redirects runs on the original
                // node before materialization and binds the fd to a
                // persistent process-substitution endpoint whose body
                // runs at close (open_persistent_output_process_
                // substitution; GNU's redir_varassign, redir.c:1133).
                // Materializing one here as well spawned a second
                // consumer fed by an empty carrier, and the two
                // consumers raced on the body's output — the stream
                // was lost whenever the empty one wrote last
                // (rubash#1646 regression).
                if !matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Output
                        | crate::parser::RedirectKind::Append
                        | crate::parser::RedirectKind::ClobberOutput
                ) || redirect.fd_var.is_some()
                    || exec_keeps_output_process_substitution(&exec_words, redirect)
                {
                    continue;
                }
                let Some(source) = redirect
                    .target
                    .strip_prefix(">(")
                    .and_then(|target| target.strip_suffix(')'))
                    // rubash#1931: recorded-span admission, as above.
                    .filter(|_| redirect_target_span_is_recorded(redirect))
                else {
                    continue;
                };
                (
                    source.to_string(),
                    redirect.target.clone(),
                    redirect.fd.unwrap_or(1),
                )
            };
            let path = self.empty_process_substitution_temp()?;
            rewritten.redirects[position].target = shell_display_path(&path.to_string_lossy());
            redirect_target_rewrites.push((
                old_target.clone(),
                rewritten.redirects[position].target.clone(),
            ));
            files.outputs.push(OutputProcessSubstitution {
                path: path.clone(),
                source,
                line: cmd_line,
                spawn_plan: ProcsubSpawnPlan::default(),
            });
            materialized_positions.push((files.outputs.len() - 1, position, path.clone()));
            materialized_by_fd_target.push((effective_fd, old_target, path));
        }
        // rubash#2235: the input list pass — input substitutions no
        // field serves. The dedicated redirect_in mirror carries only
        // one fd-0 entry; a numbered entry (`3< <(...)`) is list-only,
        // so the field arm never saw it and its producer was never
        // spawned — the input-side sibling of #2196's output pass.
        // Materialize each unserved entry in list order, mirroring
        // the redirect_in arm exactly: stream first (the spawned
        // body's pipe, named by its word fd), the timed collection
        // as the spawn-failure fallback. Every entry materializes,
        // including one a later entry for the same fd overwrites:
        // GNU forks one producer per redirect entry (redir.c:237
        // do_redirections walks the list in order, expanding each
        // entry's word — process_substitute, subst.c:6362 — at its
        // own turn), so the losing entry's producer still runs.
        for position in 0..rewritten.redirects.len() {
            if input_served_positions.contains(&position)
                || materialized_positions
                    .iter()
                    .any(|(_, served, _)| *served == position)
            {
                continue;
            }
            let source = {
                let redirect = &rewritten.redirects[position];
                // {var} entries are not unserved either: the
                // dynamic-fd applier owns them (see the output list
                // pass above).
                if !matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
                ) || redirect.fd_var.is_some()
                {
                    continue;
                }
                let Some(source) = redirect
                    .target
                    .strip_prefix("<(")
                    .and_then(|target| target.strip_suffix(')'))
                    // rubash#1931: recorded-span admission, as above.
                    .filter(|_| redirect_target_span_is_recorded(redirect))
                else {
                    continue;
                };
                source.to_string()
            };
            // rubash#4189: the producer forks at this entry's own
            // turn — spawn it with the #2195 prefix plan for this
            // list position, fd 0 included, exactly like the
            // redirect_in field arm above.
            let spawn_plan = {
                let carrier_by_position: std::collections::HashMap<usize, PathBuf> =
                    materialized_positions
                        .iter()
                        .map(|(_, position, carrier)| (*position, carrier.clone()))
                        .collect();
                let input_carrier_by_position: std::collections::HashMap<usize, PathBuf> =
                    input_carrier_positions.iter().cloned().collect();
                let input_streamed_by_position: std::collections::HashMap<
                    usize,
                    std::rc::Rc<FileFd>,
                > = input_streamed_positions.iter().cloned().collect();
                self.procsub_spawn_plan(
                    &original_redirects,
                    position,
                    &carrier_by_position,
                    &input_carrier_by_position,
                    &input_streamed_by_position,
                    true,
                )
            };
            if let Some(streamed) = self.process_substitution_child_fd_word_with_plan(
                &source,
                cmd_line,
                Some(&spawn_plan),
            ) {
                let old_target = rewritten.redirects[position].target.clone();
                rewritten.redirects[position].target = streamed;
                redirect_target_rewrites
                    .push((old_target, rewritten.redirects[position].target.clone()));
                input_served_positions.push(position);
                if let Some(word_fd) = rewritten.redirects[position]
                    .target
                    .strip_prefix("/dev/fd/")
                    .and_then(|fd| fd.parse::<u32>().ok())
                {
                    if let Some(FdReadEndpoint::File(file)) = self.fd_table.read_endpoint(word_fd) {
                        input_streamed_positions.push((position, file.clone()));
                    }
                }
            } else if let Some((output, body_timing)) =
                self.process_substitution_output_bytes_timed(&source)
            {
                let path = self.write_process_substitution_temp_bytes(&output)?;
                self.procsub_stream_set_timing(&path, body_timing);
                let old_target = rewritten.redirects[position].target.clone();
                rewritten.redirects[position].target = shell_display_path(&path.to_string_lossy());
                redirect_target_rewrites
                    .push((old_target, rewritten.redirects[position].target.clone()));
                input_carrier_positions.push((position, path.clone()));
                input_served_positions.push(position);
                files.inputs.push(path);
            }
        }
        for redirect in &mut rewritten.redirects {
            if let Some((_, new_target)) = redirect_target_rewrites
                .iter()
                .find(|(old_target, _)| redirect.target == *old_target)
            {
                redirect.target = new_target.clone();
            }
        }
        // The rewritten command no longer carries process-substitution
        // syntax in its words or redirect targets. Clear the consumed
        // markers so a second pass over the same node (pipeline stage
        // helpers re-enter through their own materialization call) is a
        // no-op instead of re-running every substitution source.
        rewritten.process_substitutions.clear();
        for metadata in &mut rewritten.word_metadata {
            metadata.process_substitutions.clear();
        }
        sync_ordered_redirect_targets(&mut rewritten);
        // rubash#2195: with every carrier in place, compute each
        // redirect-derived consumer's spawn plan from the ORIGINAL
        // ordered list (field and list targets are rewritten by
        // now, so the walk reads the captured copy).
        let carrier_by_position: std::collections::HashMap<usize, PathBuf> = materialized_positions
            .iter()
            .map(|(_, position, carrier)| (*position, carrier.clone()))
            .collect();
        let input_carrier_by_position: std::collections::HashMap<usize, PathBuf> =
            input_carrier_positions.into_iter().collect();
        let input_streamed_by_position: std::collections::HashMap<usize, std::rc::Rc<FileFd>> =
            input_streamed_positions.into_iter().collect();
        for (output_index, position, _) in &materialized_positions {
            let plan = self.procsub_spawn_plan(
                &original_redirects,
                *position,
                &carrier_by_position,
                &input_carrier_by_position,
                &input_streamed_by_position,
                false,
            );
            files.outputs[*output_index].spawn_plan = plan;
        }
        Ok((rewritten, files))
    }

    /// rubash#2195: compute a redirect-derived `>(...)` consumer's
    /// spawn plan from the redirect entries preceding its own in
    /// the ordered list — the fd state do_redirections
    /// (redir.c:237) has established when process_substitute
    /// (subst.c:6362) forks the consumer at its entry's turn. File
    /// opens here mirror the opens GNU's command child performs
    /// before the fork (same descriptions, shared via Rc, so a dup
    /// later in the prefix clones the same description — `> f 2>&1`
    /// leaves both consumer fds on one description). An entry whose
    /// state cannot be captured faithfully is left Inherit (the
    /// pre-#2195 ambient behavior); an entry whose open fails stops
    /// the walk, matching do_redirections aborting at that entry.
    /// The plan never touches fd 0 for a `>(...)` consumer: GNU's
    /// process_substitute overrides the consumer's fd 0 with the
    /// substitution pipe. An input `<(...)` producer keeps its fd 0
    /// (only its fd 1 is overridden), so its faces pass
    /// `include_fd0` and fd 0 entries join the same prefix plan
    /// (rubash#4189); every pre-#4189 call site passes false and
    /// keeps the historical skips verbatim.
    /// rubash#3491: executor-visible — the compound materializer
    /// computes the same prefix plan for its persistent consumers.
    pub(in crate::executor) fn procsub_spawn_plan(
        &mut self,
        list: &[Redirect],
        position: usize,
        carrier_by_position: &std::collections::HashMap<usize, PathBuf>,
        input_carrier_by_position: &std::collections::HashMap<usize, PathBuf>,
        input_streamed_by_position: &std::collections::HashMap<usize, std::rc::Rc<FileFd>>,
        include_fd0: bool,
    ) -> ProcsubSpawnPlan {
        fn set(plan: &mut ProcsubSpawnPlan, fd: u32, disposition: ProcsubSpawnFd) {
            if let Some(slot) = plan.fds.iter_mut().find(|(candidate, _)| *candidate == fd) {
                slot.1 = disposition;
            } else {
                plan.fds.push((fd, disposition));
            }
        }
        let mut plan = ProcsubSpawnPlan::default();
        for (index, redirect) in list.iter().enumerate().take(position) {
            if redirect.fd_var.is_some() {
                continue;
            }
            match redirect.kind {
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => {
                    if let Some(carrier) = carrier_by_position.get(&index) {
                        set(&mut plan, 1, ProcsubSpawnFd::CarrierWrite(carrier.clone()));
                        set(&mut plan, 2, ProcsubSpawnFd::CarrierWrite(carrier.clone()));
                    } else {
                        let mode =
                            if matches!(redirect.kind, crate::parser::RedirectKind::CombinedAppend)
                            {
                                ProcsubPlanMode::WriteAppend
                            } else {
                                ProcsubPlanMode::WriteTruncate
                            };
                        match self.procsub_plan_capture(redirect, mode, index) {
                            ProcsubPlanCapture::Captured(file) => {
                                let first = match mode {
                                    ProcsubPlanMode::WriteTruncate => {
                                        ProcsubSpawnFd::TruncatedFile(file.clone())
                                    }
                                    _ => ProcsubSpawnFd::File {
                                        read: None,
                                        write: Some(file.clone()),
                                    },
                                };
                                let second = match mode {
                                    ProcsubPlanMode::WriteTruncate => {
                                        ProcsubSpawnFd::TruncatedFile(file)
                                    }
                                    _ => ProcsubSpawnFd::File {
                                        read: None,
                                        write: Some(file),
                                    },
                                };
                                set(&mut plan, 1, first);
                                set(&mut plan, 2, second);
                            }
                            ProcsubPlanCapture::Declined => {}
                            ProcsubPlanCapture::Failed => break,
                        }
                    }
                }
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::Append => {
                    let fd = redirect.fd.unwrap_or(1);
                    if fd == 0 && !include_fd0 {
                        continue;
                    }
                    if let Some(carrier) = carrier_by_position.get(&index) {
                        set(&mut plan, fd, ProcsubSpawnFd::CarrierWrite(carrier.clone()));
                    } else {
                        let mode = if matches!(redirect.kind, crate::parser::RedirectKind::Append) {
                            ProcsubPlanMode::WriteAppend
                        } else {
                            ProcsubPlanMode::WriteTruncate
                        };
                        match self.procsub_plan_capture(redirect, mode, index) {
                            ProcsubPlanCapture::Captured(file) => {
                                let disposition = match mode {
                                    ProcsubPlanMode::WriteTruncate => {
                                        ProcsubSpawnFd::TruncatedFile(file)
                                    }
                                    _ => ProcsubSpawnFd::File {
                                        read: None,
                                        write: Some(file),
                                    },
                                };
                                set(&mut plan, fd, disposition);
                            }
                            ProcsubPlanCapture::Declined => {}
                            ProcsubPlanCapture::Failed => break,
                        }
                    }
                }
                crate::parser::RedirectKind::Input => {
                    let fd = redirect.fd.unwrap_or(0);
                    if fd == 0 && !include_fd0 {
                        continue;
                    }
                    // rubash#2235: a streamed prefix entry binds the
                    // consumer's fd to the producer's live pipe — the
                    // same description GNU's fork inherits.
                    if let Some(file) = input_streamed_by_position.get(&index) {
                        set(
                            &mut plan,
                            fd,
                            ProcsubSpawnFd::File {
                                read: Some(file.clone()),
                                write: None,
                            },
                        );
                    } else if let Some(carrier) = input_carrier_by_position.get(&index) {
                        set(&mut plan, fd, ProcsubSpawnFd::CarrierRead(carrier.clone()));
                    } else {
                        match self.procsub_plan_capture(redirect, ProcsubPlanMode::Read, index) {
                            ProcsubPlanCapture::Captured(file) => {
                                set(
                                    &mut plan,
                                    fd,
                                    ProcsubSpawnFd::File {
                                        read: Some(file),
                                        write: None,
                                    },
                                );
                            }
                            ProcsubPlanCapture::Declined => {}
                            ProcsubPlanCapture::Failed => break,
                        }
                    }
                }
                crate::parser::RedirectKind::ReadWrite => {
                    let fd = redirect.fd.unwrap_or(0);
                    if fd == 0 && !include_fd0 {
                        continue;
                    }
                    match self.procsub_plan_capture(redirect, ProcsubPlanMode::ReadWrite, index) {
                        ProcsubPlanCapture::Captured(file) => {
                            set(
                                &mut plan,
                                fd,
                                ProcsubSpawnFd::File {
                                    read: Some(file.clone()),
                                    write: Some(file),
                                },
                            );
                        }
                        ProcsubPlanCapture::Declined => {}
                        ProcsubPlanCapture::Failed => break,
                    }
                }
                crate::parser::RedirectKind::DuplicateOutput
                | crate::parser::RedirectKind::DuplicateInput => {
                    let fd = redirect
                        .fd
                        .unwrap_or(if redirect.is_input_side() { 0 } else { 1 });
                    if fd == 0 && !include_fd0 {
                        continue;
                    }
                    if is_closed_redirect_target(&redirect.target) {
                        set(&mut plan, fd, ProcsubSpawnFd::Closed);
                    } else if redirect_target_is_dup_spelling(&redirect.target) {
                        if let Some((source_fd, move_fd)) =
                            redirect_target_fd_and_move(&redirect.target)
                        {
                            if (source_fd != 0 || include_fd0) && source_fd != fd {
                                let disposition = plan
                                    .get(source_fd)
                                    .cloned()
                                    .unwrap_or_else(|| self.ambient_procsub_spawn_fd(source_fd));
                                set(&mut plan, fd, disposition);
                                if move_fd {
                                    set(&mut plan, source_fd, ProcsubSpawnFd::Closed);
                                }
                            }
                        }
                    }
                }
                crate::parser::RedirectKind::CloseOutput
                | crate::parser::RedirectKind::CloseInput => {
                    let fd = redirect
                        .fd
                        .unwrap_or(if redirect.is_input_side() { 0 } else { 1 });
                    if fd != 0 || include_fd0 {
                        set(&mut plan, fd, ProcsubSpawnFd::Closed);
                    }
                }
                _ => {}
            }
        }
        plan
    }

    /// rubash#2195: try to open the file a prefix redirect names,
    /// for a spawn plan (see procsub_spawn_plan). Only
    /// expansion-free plain targets are captured — the stored
    /// target text is used as-is, so any character whose meaning
    /// expansion, globbing, tilde, or alias resolution would
    /// change declines, as do net targets (a connect is a side
    /// effect beyond an open) and fifos (whose open can block —
    /// the validation-open machinery carves them out for the same
    /// reason). No expansion is performed here on purpose: the
    /// command's own application expands each target at its turn,
    /// and expanding twice would double any side effect the
    /// target carries.
    fn procsub_plan_capture(
        &mut self,
        redirect: &Redirect,
        mode: ProcsubPlanMode,
        position: usize,
    ) -> ProcsubPlanCapture {
        let target = redirect.target.as_str();
        // rubash#3875: an output capture is one of this entry's
        // opens - adopt a parked handle when an earlier walk of
        // this list already performed it, and park a fresh capture
        // so the spawn gate adopts it in turn (GNU opens the entry
        // once in do_redirections and forks the consumer off that
        // description, redir.c:237; the probe-then-bind residual of
        // rubash#3828 was this planner re-opening by path and the
        // gate opening a third time). Admitted targets are literal
        // (the decline screen below), so the raw target text is
        // the key every other walk records.
        if matches!(
            mode,
            ProcsubPlanMode::WriteTruncate | ProcsubPlanMode::WriteAppend
        ) {
            if let Some(file_fd) = self.take_pending_preopened(position, target) {
                return ProcsubPlanCapture::Captured(file_fd);
            }
        }
        if target.is_empty()
            || target.chars().any(|c| {
                matches!(
                    c,
                    '$' | '`'
                        | '\''
                        | '"'
                        | '\\'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '~'
                        | '#'
                        | ' '
                        | '\t'
                        | '<'
                        | '>'
                        | '&'
                        | '|'
                        | ';'
                        | '('
                        | ')'
                )
            })
            || crate::special_paths::is_net_redirect_target(target)
            || target.starts_with("/dev/fd/")
            || target.starts_with("/proc/self/fd/")
        {
            return ProcsubPlanCapture::Declined;
        }
        let session_target =
            self.session_path(shell_path_to_windows(target, &self.shell_state.env_vars));
        if super::shell_options::redirect_path_is_fifo(&session_target) {
            return ProcsubPlanCapture::Declined;
        }
        // rubash#3286: the joined-path check above misses from a
        // deleted cwd — a FIFO there declines the capture the same way
        // (the capture open would otherwise block the planner on the
        // rendezvous, rubash#1820).
        #[cfg(unix)]
        {
            let fs_operand = self.redirect_target_filesystem_path(target);
            if fs_operand.is_relative() && self.anchor_operand_is_fifo(&fs_operand) == Some(true) {
                return ProcsubPlanCapture::Declined;
            }
        }
        let captured = match mode {
            ProcsubPlanMode::Read => match FileFd::open_read(session_target) {
                Ok(file) => ProcsubPlanCapture::Captured(file),
                Err(_) => ProcsubPlanCapture::Failed,
            },
            ProcsubPlanMode::WriteAppend => match open_redirect_append(&session_target) {
                Ok(file) => ProcsubPlanCapture::Captured(FileFd::from_file(file, session_target)),
                Err(_) => ProcsubPlanCapture::Failed,
            },
            ProcsubPlanMode::WriteTruncate => {
                match self.create_redirect_output_for(Some(redirect), target, redirect.clobber) {
                    Ok(file) => ProcsubPlanCapture::Captured(FileFd::from_redirect_file(
                        file,
                        session_target,
                    )),
                    Err(_) => ProcsubPlanCapture::Failed,
                }
            }
            ProcsubPlanMode::ReadWrite => {
                match std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&session_target)
                {
                    Ok(file) => {
                        ProcsubPlanCapture::Captured(FileFd::from_file(file, session_target))
                    }
                    Err(_) => ProcsubPlanCapture::Failed,
                }
            }
        };
        // rubash#3875: park a fresh output capture (see the adoption
        // at this function's head) - the spawn gate's walk adopts
        // the description instead of opening the path again.
        if matches!(
            mode,
            ProcsubPlanMode::WriteTruncate | ProcsubPlanMode::WriteAppend
        ) {
            if let ProcsubPlanCapture::Captured(file_fd) = &captured {
                self.store_pending_preopened(position, target, std::rc::Rc::clone(file_fd));
            }
        }
        captured
    }

    /// The plan value for an fd the prefix never bound, resolved
    /// from the shell's CURRENT fd table (rubash#2195): a dup in
    /// the prefix aimed at an ambient fd clones its endpoint the
    /// way GNU's fork would inherit it. Non-file endpoints (pipes,
    /// coproc streams, text inputs) cannot cross the consumer
    /// spawn's transport and stay Inherit.
    /// rubash#2484: when `fd`'s write endpoint is the Stdout marker
    /// and its dup record (rubash#223) names the LIVE stdout capture
    /// scope, the fd's object is that capture — resolve it to the
    /// scope's shared background-capture pipe write end, so a
    /// process-substitution consumer spawned under the scope writes
    /// into the capture the way GNU's forked consumer writes into
    /// the stage's pipe (subst.c:6362; the bats_tee shape: a stage
    /// function's `exec 3<&1` makes fd 3 name the inter-stage pipe).
    /// Records naming the process stdout (a dup made with no capture
    /// active) keep the ambient standard backing, as do records
    /// naming a PARKED scope — the shared-pipe contract covers the
    /// live scope only, the same stale-generation decline the
    /// external spawn face makes (external_redirects.rs). An fd
    /// with no record was bound directly rather than dup2'd, so it
    /// names the executor's current stdout object: the live capture
    /// when one is active.
    /// The shared preamble of the two capture-bound routes: a
    /// capture frame is active and fd's recorded stdout-alias
    /// generation (rubash#223) is the active one. Extracted so
    /// both routes adjudicate identically.
    fn capture_stdout_generation_matches(&self, fd: u32) -> bool {
        if !crate::executor::shell_options::stdout_capture_active() {
            return false;
        }
        match self.fd_table.stdout_alias_generation.get(&fd) {
            Some(Some(generation))
                if *generation == crate::executor::shell_options::stdout_capture_generation() => {}
            Some(_) => return false,
            None => {}
        }
        true
    }

    /// rubash#3149: when the live capture frame streams to a
    /// pipeline pipe, the consumer's fd gets a duplicate of the
    /// stream's write end itself (the stage pipe), not the
    /// BG_CAPTURE ordering pipe. Returns None unless the stream
    /// is armed (no stream under plain $(...) capture).
    fn capture_bound_stream_write_end(&self, fd: u32) -> Option<Rc<FileFd>> {
        if !self.capture_stdout_generation_matches(fd) {
            return None;
        }
        let stream = crate::executor::shell_options::active_capture_stream()?;
        let handle = crate::fd::duplicate_handle_cloexec(stream).ok()?;
        Some(Rc::new(crate::executor::fd_table::FileFd {
            handle,
            closed: std::cell::Cell::new(false),
            adopted: false,
            path: PathBuf::from("ambient:stdout"),
            is_socket: crate::fd::is_socket_handle(handle),
        }))
    }

    fn capture_bound_stdout_write_end(&self, fd: u32) -> Option<Rc<FileFd>> {
        if !self.capture_stdout_generation_matches(fd) {
            return None;
        }
        let file = crate::executor::shell_options::background_capture_write_end()?;
        Some(crate::executor::fd_table::FileFd::from_file(
            file,
            PathBuf::from("ambient:stdout"),
        ))
    }

    /// rubash#4518: materialize an ambient `FdReadEndpoint::Text(_)`
    /// (here-string / heredoc on fd >= 3) into a temp carrier file wrapped in
    /// a `FileFd` so process substitutions (`<(...)`, `>(...)`), background
    /// jobs (`&`), and `coproc` children inherit a real readable descriptor
    /// matching GNU's fork of `here_document_to_fd`.
    pub(in crate::executor) fn materialize_ambient_text_fd(
        &self,
        fd: u32,
    ) -> Option<Rc<crate::executor::fd_table::FileFd>> {
        if !matches!(
            self.fd_table.read_endpoint(fd),
            Some(FdReadEndpoint::Text(_))
        ) {
            return None;
        }
        let (text, offset) = self.fd_table.input_snapshot(fd)?;
        let body = text.get(offset.min(text.len())..).unwrap_or("");
        let carrier = self.write_process_substitution_temp(body).ok()?;
        self.shell_state
            .procsub_adhoc_carriers
            .borrow_mut()
            .push(carrier.clone());
        let file = std::fs::File::open(&carrier).ok()?;
        let handle = crate::fd::into_handle(file);
        Some(Rc::new(crate::executor::fd_table::FileFd {
            handle,
            closed: std::cell::Cell::new(false),
            adopted: false,
            path: carrier,
            is_socket: false,
        }))
    }

    pub(in crate::executor) fn ambient_procsub_spawn_fd(&self, fd: u32) -> ProcsubSpawnFd {
        let read = match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::File(file)) => Some(file),
            Some(FdReadEndpoint::Text(_)) if fd >= 3 && !self.fd_is_walk_save_slot(fd) => {
                self.materialize_ambient_text_fd(fd)
            }
            // rubash#2212: a standard-stream endpoint (an `N<&0` dup)
            // has no FileFd of its own; the process standard handle
            // backs it for delivery (see FdReadEndpoint::standard_backing).
            Some(endpoint) => endpoint.standard_backing().and_then(|(handle, label)| {
                // The synthesized FileFd owns its handle (FileFd's
                // Drop closes it) — wrap a DUPLICATE, never the raw
                // standard handle itself: dropping the verdict must
                // not close the shell's own stdin. Keep FD_CLOEXEC
                // set (duplicate_handle_cloexec, rubash#4252) so the
                // staging copy never leaks across exec; child wiring
                // re-duplicates it explicitly as inheritable/stdio.
                crate::fd::duplicate_handle_cloexec(handle).ok().map(|dup| {
                    Rc::new(crate::executor::fd_table::FileFd {
                        handle: dup,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: PathBuf::from(label),
                        is_socket: crate::fd::is_socket_handle(dup),
                    })
                })
            }),
            _ => None,
        };
        let write = match self.fd_table.write_endpoint(fd) {
            Some(FdWriteEndpoint::File(file)) => Some(file),
            Some(FdWriteEndpoint::ProcessSubstitution { path, .. }) => {
                return ProcsubSpawnFd::CarrierWrite(path);
            }
            // rubash#2484: a Stdout marker naming the LIVE capture
            // scope is the capture's own stream, not the process
            // stdout — hand the consumer the capture scope's shared
            // pipe write end (the CaptureWrite variant) so its bytes
            // merge into the stage output. Checked ahead of the
            // ambient backing below, which stays the answer for
            // records naming the process stdout or a parked scope.
            Some(FdWriteEndpoint::Stdout) => {
                // rubash#3149: when the live capture frame streams to
                // a pipeline pipe, the consumer's descriptor is a
                // duplicate of the stream's write end itself (the
                // stage pipe) — GNU subst.c:6362 / execute_cmd.c:6373.
                // Only then fall back to the BG_CAPTURE ordering pipe
                // (rubash#2484).
                if let Some(file) = self.capture_bound_stream_write_end(fd) {
                    return ProcsubSpawnFd::StreamWrite(file);
                }
                if let Some(file) = self.capture_bound_stdout_write_end(fd) {
                    return ProcsubSpawnFd::CaptureWrite(file);
                }
                FdWriteEndpoint::Stdout
                    .standard_backing()
                    .and_then(|(handle, label)| {
                        crate::fd::duplicate_handle_cloexec(handle).ok().map(|dup| {
                            Rc::new(crate::executor::fd_table::FileFd {
                                handle: dup,
                                closed: std::cell::Cell::new(false),
                                adopted: false,
                                path: PathBuf::from(label),
                                is_socket: crate::fd::is_socket_handle(dup),
                            })
                        })
                    })
            }
            // rubash#2212: same standard backing on the write side —
            // bats_tee's `exec 3<&1` binds fd 3 to the Stdout endpoint,
            // and the `>(cat >&3)` consumer fork (subst.c:6362)
            // inherits the descriptor under GNU.
            Some(endpoint) => endpoint.standard_backing().and_then(|(handle, label)| {
                // Duplicate before wrapping (see the read arm):
                // FileFd's Drop closes its handle, and the raw
                // standard handle is the shell's own stdout/stderr.
                // Keep FD_CLOEXEC set (rubash#4252) so staging
                // duplicates never leak onto fd >= 10 in children.
                crate::fd::duplicate_handle_cloexec(handle).ok().map(|dup| {
                    Rc::new(crate::executor::fd_table::FileFd {
                        handle: dup,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: PathBuf::from(label),
                        is_socket: crate::fd::is_socket_handle(dup),
                    })
                })
            }),
            _ => None,
        };
        if read.is_none() && write.is_none() {
            ProcsubSpawnFd::Inherit
        } else {
            ProcsubSpawnFd::File { read, write }
        }
    }

    /// Resolve one stdio slot (fd 1 or 2) of a `>(...)` consumer
    /// spawn from its plan (rubash#2195). File dispositions dup the
    /// plan's handle inheritable (the coproc_stderr_plan
    /// precedent); carriers open at spawn (append for a write
    /// binding, read for an input carrier); Closed maps to the
    /// null device — the same approximation the coproc stderr
    /// plan uses for a closed fd 2. Any resolution failure falls
    /// back to inherit rather than failing the spawn.
    pub(in crate::executor) fn procsub_plan_stdio(
        &self,
        disposition: Option<&ProcsubSpawnFd>,
    ) -> Stdio {
        match disposition {
            None | Some(ProcsubSpawnFd::Inherit) => Stdio::inherit(),
            Some(ProcsubSpawnFd::File { read, write }) => {
                let file = write.as_ref().or(read.as_ref());
                match file.and_then(|file| crate::fd::duplicate_handle_for_stdio(file.handle).ok())
                {
                    Some(handle) => Stdio::from(crate::fd::handle_to_file(handle)),
                    None => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::TruncatedFile(file)) => {
                match crate::fd::duplicate_handle_for_stdio(file.handle).ok() {
                    Some(handle) => {
                        let mut file = crate::fd::handle_to_file(handle);
                        // See the variant: continue where the
                        // command's writes ended.
                        use std::io::Seek as _;
                        let _ = file.seek(std::io::SeekFrom::End(0));
                        Stdio::from(file)
                    }
                    None => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::CarrierWrite(path)) => {
                match std::fs::OpenOptions::new().append(true).open(path) {
                    Ok(file) => Stdio::from(file),
                    Err(_) => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::CarrierRead(path)) => match std::fs::File::open(path) {
                Ok(file) => Stdio::from(file),
                Err(_) => Stdio::inherit(),
            },
            // rubash#2484: the consumer's own fd 1/2 bound to the
            // live capture scope rides the scope's pipe write end
            // directly as its stdio.
            Some(ProcsubSpawnFd::CaptureWrite(file)) => {
                match crate::fd::duplicate_handle_for_stdio(file.handle).ok() {
                    Some(handle) => Stdio::from(crate::fd::handle_to_file(handle)),
                    None => Stdio::inherit(),
                }
            }
            // rubash#3149: same delivery as CaptureWrite — the
            // disposition already names the stage pipe's write end.
            Some(ProcsubSpawnFd::StreamWrite(file)) => {
                match crate::fd::duplicate_handle_for_stdio(file.handle).ok() {
                    Some(handle) => Stdio::from(crate::fd::handle_to_file(handle)),
                    None => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::Closed) => Stdio::null(),
        }
    }

    /// rubash#3491: bind one spawn-plan disposition into the fd
    /// table for the duration of an in-process (persistent) consumer
    /// run, so the body sees the fd state GNU's process_substitute
    /// fork would have inherited (subst.c:6362: the consumer is
    /// forked mid-do_redirections, redir.c:237, with the prefix
    /// entries already applied). The spawned-child form needs no
    /// twin: it carries the same plan through the `__RUBASH_FD_*`
    /// env channel instead. Returns the pre-bind snapshot for
    /// `restore_procsub_spawn_plan_fd`. A disposition that cannot be
    /// materialized (an unopenable carrier, a failed dup of the NEW
    /// endpoint) leaves the fd untouched — the ambient behavior, not
    /// a spawn failure. (A failed dup of the SAVED entry is different:
    /// see the #3732 note below — it fails the bind.)
    ///
    /// rubash#3732 (same hazard as #3706): the pre-bind snapshot
    /// is a kernel dup (`FdTable::saved_entry`), never a bare Rc
    /// clone — every bind arm below retires the displaced descriptor
    /// (`FdTable::close` retires both arms; `set_fd_input_file` /
    /// `open_output` retire the arm they replace, rubash#3213), so
    /// a cloned save would restore a dead entry and the next spawn's
    /// pin pass would dup2 whatever recycled that kernel number.
    /// GNU's undo save IS that kernel dup (`fcntl (fd, F_DUPFD,
    /// SHELL_FD_BASE)`, redir.c:965/1082/1144; compound groups run
    /// `do_redirections (..., RX_ACTIVE|RX_UNDOABLE)`,
    /// execute_cmd.c:854). A dup failure fails the bind (GNU
    /// REDIRECTION_ERROR) before anything is mutated, so the caller
    /// can unwind the bindings already made.
    fn bind_procsub_spawn_plan_fd(
        &mut self,
        fd: u32,
        disposition: &ProcsubSpawnFd,
    ) -> Result<PlanFdSave, ExecuteError> {
        let saved = PlanFdSave {
            fd,
            entry: self.fd_table.saved_entry(fd)?,
            alias_generation: self.fd_table.stdout_alias_generation.get(&fd).cloned(),
            fd_stdin: self.shell_state.env_vars.get(&fd_stdin_key(fd)).cloned(),
            fd_stdin_offset: self
                .shell_state
                .env_vars
                .get(&fd_stdin_offset_key(fd))
                .cloned(),
            fd_dynamic: self
                .shell_state
                .env_vars
                .get(&fd_dynamic_input_key(fd))
                .cloned(),
            fd_output: self.shell_state.env_vars.get(&fd_output_key(fd)).cloned(),
            fd_procsub: self
                .shell_state
                .env_vars
                .get(&fd_output_process_substitution_key(fd))
                .cloned(),
            fd_closed: self.shell_state.env_vars.get(&fd_closed_key(fd)).cloned(),
        };
        match disposition {
            ProcsubSpawnFd::Inherit => {}
            ProcsubSpawnFd::Closed => {
                // GNU's close closes the whole descriptor (both
                // directions share it), not one side.
                self.fd_table.close(fd);
                self.shell_state
                    .env_vars
                    .insert(fd_closed_key(fd), "1".to_string());
            }
            ProcsubSpawnFd::File { read, write } => {
                // rubash#3655: when both arms are present they are
                // ONE description — a single open_readwrite install,
                // not an input bind followed by an output bind (the
                // second would retire the first). Either arm alone
                // keeps its single-direction install.
                match (read, write) {
                    (Some(read), Some(write)) => {
                        self.fd_table.open_readwrite(
                            fd,
                            // rubash#3655 fix: the enclosing match binds
                            // by reference (match ergonomics), so both
                            // arms need `.clone()` — the write side had
                            // it, the read side did not (E0308, CI run
                            // 43824819839).
                            FdReadEndpoint::File(read.clone()),
                            FdWriteEndpoint::File(write.clone()),
                            false,
                        );
                        self.shell_state.env_vars.remove(&fd_closed_key(fd));
                        self.shell_state.env_vars.remove(&fd_stdin_key(fd));
                        self.shell_state.env_vars.remove(&fd_stdin_offset_key(fd));
                        self.shell_state.env_vars.remove(&fd_dynamic_input_key(fd));
                        self.shell_state
                            .env_vars
                            .insert(fd_output_key(fd), write.path.to_string_lossy().into_owned());
                        self.shell_state
                            .env_vars
                            .remove(&fd_output_process_substitution_key(fd));
                    }
                    (Some(file), None) => {
                        self.set_fd_input_file(fd, file.clone(), false);
                    }
                    (None, Some(file)) => {
                        self.fd_table
                            .open_output(fd, FdWriteEndpoint::File(file.clone()), false);
                        self.shell_state.env_vars.remove(&fd_closed_key(fd));
                        self.shell_state
                            .env_vars
                            .insert(fd_output_key(fd), file.path.to_string_lossy().into_owned());
                        self.shell_state
                            .env_vars
                            .remove(&fd_output_process_substitution_key(fd));
                    }
                    (None, None) => {}
                }
            }
            ProcsubSpawnFd::TruncatedFile(file) => {
                if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                    // See the variant's offset note: continue where
                    // the command's writes ended.
                    let mut seeked = crate::fd::handle_to_file(dup);
                    use std::io::Seek as _;
                    let _ = seeked.seek(std::io::SeekFrom::End(0));
                    let handle = crate::fd::into_handle(seeked);
                    let bound = std::rc::Rc::new(crate::executor::fd_table::FileFd {
                        handle,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: file.path.clone(),
                        is_socket: file.is_socket,
                    });
                    self.fd_table
                        .open_output(fd, FdWriteEndpoint::File(bound), false);
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                    self.shell_state
                        .env_vars
                        .insert(fd_output_key(fd), file.path.to_string_lossy().into_owned());
                    self.shell_state
                        .env_vars
                        .remove(&fd_output_process_substitution_key(fd));
                }
            }
            ProcsubSpawnFd::CarrierWrite(path) => {
                if let Ok(file) = std::fs::OpenOptions::new().append(true).open(path) {
                    let bound = crate::executor::fd_table::FileFd::from_file(file, path.clone());
                    self.fd_table
                        .open_output(fd, FdWriteEndpoint::File(bound), false);
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                    self.shell_state
                        .env_vars
                        .insert(fd_output_key(fd), path.to_string_lossy().into_owned());
                    self.shell_state
                        .env_vars
                        .remove(&fd_output_process_substitution_key(fd));
                }
            }
            ProcsubSpawnFd::CarrierRead(path) => {
                if let Ok(file) = std::fs::File::open(path) {
                    let bound = crate::executor::fd_table::FileFd::from_file(file, path.clone());
                    self.set_fd_input_file(fd, bound, false);
                }
            }
            // rubash#2484/#3149: the capture scope's shared pipe
            // write end (or the stage pipe's) crosses as a plain
            // File endpoint — the bytes land in the pipe, and the
            // dup closes at restore, so no writer registration is
            // owed (there is no child pid to register).
            ProcsubSpawnFd::CaptureWrite(file) | ProcsubSpawnFd::StreamWrite(file) => {
                if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                    let bound = std::rc::Rc::new(crate::executor::fd_table::FileFd {
                        handle: dup,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: file.path.clone(),
                        is_socket: file.is_socket,
                    });
                    self.fd_table
                        .open_output(fd, FdWriteEndpoint::File(bound), false);
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                    self.shell_state
                        .env_vars
                        .insert(fd_output_key(fd), file.path.to_string_lossy().into_owned());
                    self.shell_state
                        .env_vars
                        .remove(&fd_output_process_substitution_key(fd));
                }
            }
        }
        Ok(saved)
    }

    fn restore_procsub_spawn_plan_fd(&mut self, saved: PlanFdSave) {
        match saved.entry {
            Some(entry) => {
                self.fd_table.entries.insert(saved.fd, entry);
            }
            None => {
                self.fd_table.entries.remove(&saved.fd);
            }
        }
        match saved.alias_generation {
            Some(record) => {
                self.fd_table
                    .stdout_alias_generation
                    .insert(saved.fd, record);
            }
            None => {
                self.fd_table.stdout_alias_generation.remove(&saved.fd);
            }
        }
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_stdin_key(saved.fd),
            saved.fd_stdin,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_stdin_offset_key(saved.fd),
            saved.fd_stdin_offset,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_dynamic_input_key(saved.fd),
            saved.fd_dynamic,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_output_key(saved.fd),
            saved.fd_output,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_output_process_substitution_key(saved.fd),
            saved.fd_procsub,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_closed_key(saved.fd),
            saved.fd_closed,
        );
    }

    /// rubash#3491: run `run` with every fd of `plan` bound as
    /// `bind_procsub_spawn_plan_fd` binds it; every binding is
    /// restored afterwards, even when `run` errors. Plan fds absent
    /// from the map inherit the ambient table — the in-process
    /// consumer already sees it, unlike a spawned child, which
    /// needs the ambient fds transported (see the #2212 loop in
    /// `spawn_output_process_substitution_child`). A dup failure
    /// while saving one fd's pre-bind snapshot (rubash#3732) fails
    /// the whole run before `run` starts — the bindings already made
    /// are restored in reverse first, the same unwind a redirect
    /// apply failure performs (GNU `undo_partial_redirects`).
    pub(in crate::executor) fn with_procsub_spawn_plan<T>(
        &mut self,
        plan: &ProcsubSpawnPlan,
        run: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, ExecuteError> {
        let mut saved = Vec::new();
        for (fd, disposition) in &plan.fds {
            match self.bind_procsub_spawn_plan_fd(*fd, disposition) {
                Ok(save) => saved.push(save),
                Err(error) => {
                    for save in saved.into_iter().rev() {
                        self.restore_procsub_spawn_plan_fd(save);
                    }
                    return Err(error);
                }
            }
        }
        let result = run(self);
        for save in saved.into_iter().rev() {
            self.restore_procsub_spawn_plan_fd(save);
        }
        Ok(result)
    }

    fn materialize_standalone_process_substitution_word(
        &mut self,
        word: &mut String,
        files: &mut ProcessSubstitutionFiles,
        line: Option<usize>,
    ) -> Result<(), ExecuteError> {
        if let Some(source) = word
            .strip_prefix("<(")
            .and_then(|word| word.strip_suffix(')'))
        {
            // rubash#1952: stream first — GNU process_substitute
            // (subst.c:6362) forks the body onto a pipe at expansion
            // time, so the consumer starts on the first bytes; the
            // collected form below starves it until the body exits
            // (forever for a non-terminating producer) and remains
            // only as the spawn-failure fallback.
            if let Some(streamed) = self.process_substitution_child_fd_word(source, line) {
                *word = streamed;
                return Ok(());
            }
            let Some(output) = self.process_substitution_output_bytes(source) else {
                return Ok(());
            };
            let path = self.write_process_substitution_temp_bytes(&output)?;
            *word = self.process_substitution_fd_word(&output);
            files.inputs.push(path);
        } else if let Some(source) = word
            .strip_prefix(">(")
            .and_then(|word| word.strip_suffix(')'))
        {
            let source = source.to_string();
            let path = self.empty_process_substitution_temp()?;
            *word = self.process_substitution_output_fd_word(&path);
            files.outputs.push(OutputProcessSubstitution {
                path,
                source,
                line: line,
                spawn_plan: ProcsubSpawnPlan::default(),
            });
        }
        Ok(())
    }

    fn materialize_process_substitution_word(
        &mut self,
        word: &mut String,
        substitutions: Vec<crate::parser::ProcessSubstitution>,
        files: &mut ProcessSubstitutionFiles,
        line: Option<usize>,
    ) -> Result<(), ExecuteError> {
        // rubash#3353: the recorded `target` is the RAW span spelling.
        // Word expansion rewrites the span interior before this runs —
        // quote removal always applies, and `$` / backquote evaluation
        // inside the body text follows the word's own quoting — so
        // `replacen(target)` misses on exactly the embedded mid-word
        // spans GNU splices (subst.c:11364-11378 expand_word_internal
        // '<'/'>' arms extract the span from the word being expanded,
        // subst.c:1311 extract_process_subst). When the recorded
        // spelling is absent, rescan the expanded word once and pair
        // spans by order; the recorded `source` still feeds the body,
        // so body quoting is untouched. A span-count mismatch (expansion
        // introduced or destroyed a `<(`/`>(` span) keeps the recorded
        // spelling — the pre-#3353 miss — rather than guessing a pairing.
        let recorded_count = substitutions.len();
        let mut expanded_span_targets: Option<Vec<String>> = None;
        for (substitution_index, substitution) in substitutions.into_iter().enumerate() {
            let splice_target = if word.contains(&substitution.target) {
                substitution.target.clone()
            } else {
                let targets = expanded_span_targets.get_or_insert_with(|| {
                    WordMetadata::new(0, word.clone(), word.clone())
                        .process_substitutions
                        .into_iter()
                        .map(|substitution| substitution.target)
                        .collect()
                });
                if targets.len() == recorded_count {
                    targets
                        .get(substitution_index)
                        .cloned()
                        .unwrap_or_else(|| substitution.target.clone())
                } else {
                    substitution.target.clone()
                }
            };
            if substitution.output {
                let path = self.empty_process_substitution_temp()?;
                files.outputs.push(OutputProcessSubstitution {
                    path: path.clone(),
                    source: substitution.source,
                    line,
                    spawn_plan: ProcsubSpawnPlan::default(),
                });
                let display_path = self.process_substitution_output_fd_word(&path);
                *word = word.replacen(&splice_target, &display_path, 1);
            } else {
                // rubash#1952: stream first (see
                // materialize_standalone_process_substitution_word);
                // the collected form below is the spawn-failure
                // fallback.
                if let Some(streamed) =
                    self.process_substitution_child_fd_word(&substitution.source, line)
                {
                    *word = word.replacen(&splice_target, &streamed, 1);
                    continue;
                }
                let Some((output, body_timing)) =
                    self.process_substitution_output_bytes_timed(&substitution.source)
                else {
                    continue;
                };
                let path = self.write_process_substitution_temp_bytes(&output)?;
                files.inputs.push(path.clone());
                // rubash#1141: the same production schedule serves both
                // carriers of the substitution's bytes — the fd-table
                // endpoint (word form) and the draining stream (temp
                // path form) share one virtual clock.
                self.procsub_stream_set_timing(&path, body_timing.clone());
                let display_path = self.process_substitution_fd_word_timed(&output, body_timing);
                *word = word.replacen(&splice_target, &display_path, 1);
            };
        }
        Ok(())
    }

    /// Materialize the process substitutions of an assignment RHS from its
    /// VERBATIM raw text.
    ///
    /// GNU subst.c:11349-11378 (`expand_word_internal`, cases '<'/'>'): an
    /// unquoted `<(`/`>(` in a word is extracted by `extract_process_subst`
    /// (subst.c:1311, via `xparse_dolparen` — the body keeps its own quoting
    /// because the span is pulled out of the word string before any quote
    /// removal) and executed by `process_substitute` (subst.c:6362), whose
    /// `/dev/fd/N` result replaces the span in the expanding word. This runs
    /// in assignment position exactly like argument position (W_NOPROCSUB is
    /// never set for assignment words).
    ///
    /// Rubash's lexer de-quotes the whole `name=<(...)` token at once
    /// (`finish_word_token`), so the executor's assignment value arrives with
    /// the substitution body's quotes already stripped; the parser keeps the
    /// verbatim RHS in `CommandNode::assignment_raws`. Running the body from
    /// the de-quoted text corrupts it (`x=<(printf '\377')` would execute
    /// `printf \377` and print `377`); this entry re-derives the body from
    /// the raw RHS so the substitution sees the same text GNU extracts.
    /// Everything outside the span keeps its raw quoting, which the normal
    /// assignment-expansion chain then processes as usual.
    /// Splice range for one assignment process substitution (rubash#1561).
    /// The metadata target is a token-join RE-PRINT that need not occur
    /// verbatim in the word (`>&2` re-prints as `>& 2`), so after the
    /// exact search the span is located VERBATIM — GNU subst.c:1311
    /// extract_process_subst pulls the span out of the word string —
    /// and verified against the metadata source re-print. The cursor
    /// search keeps identical spans in left-to-right order; the
    /// from-zero retry covers metadata order differing from word order
    /// (a token-shape span listed before an embedded span that sits
    /// earlier in the word).
    fn assignment_procsub_splice_range(
        word: &str,
        cursor: usize,
        target: &str,
        operator: &str,
        source: &str,
    ) -> Option<(usize, usize)> {
        let exact = |from: usize| {
            word[from..]
                .find(target)
                .map(|offset| (from + offset, from + offset + target.len()))
        };
        let verbatim = |from: usize| {
            crate::parser::verbatim_process_substitution_span(word, from, operator, source)
        };
        exact(cursor)
            .or_else(|| verbatim(cursor))
            .or_else(|| exact(0))
            .or_else(|| verbatim(0))
    }

    pub(in crate::executor) fn materialize_assignment_process_substitutions_from_raw(
        &mut self,
        raw: &str,
    ) -> Result<String, ExecuteError> {
        let substitutions = crate::parser::WordMetadata::new(0, raw.to_string(), raw.to_string())
            .process_substitutions;

        let mut word = raw.to_string();
        let mut cursor = 0usize;
        for substitution in substitutions {
            // rubash#1523: the metadata target is the RE-PRINTED span
            // (token join — `>&3` comes back as `>& 3`), which need
            // not occur verbatim in the raw word. Splicing by that
            // string then silently misses, the span survives into
            // expand_assignment_value_inner, and its cooked-pass
            // materialize registers the SAME substitution a second
            // time — the finish drained both carriers and the body
            // ran twice. Register only when the splice will land;
            // a missed span stays in the word for the cooked pass,
            // which materializes it exactly once from the re-printed
            // text its own scan produced.
            //
            // rubash#1561: the splice search now falls back to the
            // verbatim span (see assignment_procsub_splice_range), so
            // a re-print-divergent body (`>&2`, pipes, `;`) is spliced
            // here exactly once instead of surviving into the stored
            // value as literal text.
            let Some((start, end)) = Self::assignment_procsub_splice_range(
                &word,
                cursor,
                &substitution.target,
                &substitution.operator,
                &substitution.source,
            ) else {
                continue;
            };
            if substitution.output {
                let path = self.empty_process_substitution_temp()?;
                let word_form = self.process_substitution_output_fd_word(&path);
                self.insert_assignment_output_process_substitution(
                    word_form.clone(),
                    substitution.source,
                );
                word.replace_range(start..end, &word_form);
                cursor = start + word_form.len();
            } else {
                // rubash#1952: stream first (see
                // materialize_process_substitution_word); the collected
                // form below is the spawn-failure fallback.
                if let Some(word_form) =
                    self.process_substitution_child_fd_word(&substitution.source, None)
                {
                    word.replace_range(start..end, &word_form);
                    cursor = start + word_form.len();
                    continue;
                }
                let Some(output) = self.process_substitution_output_bytes(&substitution.source)
                else {
                    continue;
                };
                // rubash#1691: keep the carrier path — the per-command
                // finish removes it (see the field docs); discarding it
                // here leaked the file in $TMPDIR for good.
                let carrier = self.write_process_substitution_temp_bytes(&output)?;
                self.assignment_input_process_substitution_files
                    .push(carrier);
                let word_form = self.process_substitution_fd_word(&output);
                word.replace_range(start..end, &word_form);
                cursor = start + word_form.len();
            }
        }
        Ok(word)
    }

    pub(in crate::executor) fn materialize_assignment_process_substitutions(
        &mut self,
        value: &str,
    ) -> Result<String, ExecuteError> {
        if !value.contains("<(") && !value.contains(">(") {
            return Ok(value.to_string());
        }

        let mut word = value.to_string();
        let substitutions =
            crate::parser::WordMetadata::new(0, value.to_string(), value.to_string())
                .process_substitutions;

        let mut cursor = 0usize;
        for substitution in substitutions {
            // rubash#1561: same splice search as the raw channel — the
            // cooked word still carries the span verbatim while the
            // metadata target is the re-print, so a plain replacen
            // missed and the literal span survived into the stored
            // value. Registration still happens on a total miss (the
            // historical cooked-pass behavior); only the splice is
            // conditional on locating the span.
            let range = Self::assignment_procsub_splice_range(
                &word,
                cursor,
                &substitution.target,
                &substitution.operator,
                &substitution.source,
            );
            if substitution.output {
                let path = self.empty_process_substitution_temp()?;
                let word_form = self.process_substitution_output_fd_word(&path);
                self.insert_assignment_output_process_substitution(
                    word_form.clone(),
                    substitution.source,
                );
                if let Some((start, end)) = range {
                    word.replace_range(start..end, &word_form);
                    cursor = start + word_form.len();
                }
            } else {
                // rubash#1952: stream first (see
                // materialize_process_substitution_word); the
                // registration happens even when the splice misses,
                // mirroring the collected form below.
                if let Some(word_form) =
                    self.process_substitution_child_fd_word(&substitution.source, None)
                {
                    if let Some((start, end)) = range {
                        word.replace_range(start..end, &word_form);
                        cursor = start + word_form.len();
                    }
                    continue;
                }
                let Some(output) = self.process_substitution_output_bytes(&substitution.source)
                else {
                    continue;
                };
                // rubash#1691: same carrier bookkeeping as the raw
                // channel above.
                let carrier = self.write_process_substitution_temp_bytes(&output)?;
                self.assignment_input_process_substitution_files
                    .push(carrier);
                let word_form = self.process_substitution_fd_word(&output);
                if let Some((start, end)) = range {
                    word.replace_range(start..end, &word_form);
                    cursor = start + word_form.len();
                }
            }
        }
        Ok(word)
    }

    /// Materialize a for/select list word's process substitutions
    /// from the substitutions the PARSER recorded for the word (the
    /// quote-aware scan of the raw word text), splicing each span's
    /// produced pathname into the word BEFORE any cooked expansion
    /// runs on it.
    ///
    /// GNU subst.c:12582 expand_words expands each parser word on
    /// its own, and expand_word_internal's `<`/`>` case
    /// (subst.c:11369-11391) extracts the body verbatim
    /// (extract_process_subst) and materializes it during that one
    /// scan — a span inside double quotes never materializes, and a
    /// span that only appears in an expansion RESULT (a variable's
    /// value) is data, never a substitution. The for-list path used
    /// to run expand_word FIRST and then re-scan the cooked string
    /// with materialize_assignment_process_substitutions: quote
    /// removal had already stripped the span's quoting (a quoted
    /// `"<(...)"` materialized), the re-scan re-lexed the body and
    /// joined its de-escaped token values (backslashes eaten), and
    /// value-borne `<(...)` text materialized (rubash#2390). Splicing
    /// the recorded spans up front makes the word an opaque produced
    /// word for the cooked pass: its spans are already pathnames.
    ///
    /// Registration discipline mirrors
    /// materialize_assignment_process_substitutions_from_raw
    /// (rubash#1523): a span is registered and run only when its
    /// splice lands in THIS word — a recorded span whose text is not
    /// present (a brace-expansion sibling piece carries the other
    /// spans of the original word) is skipped untouched, and a
    /// duplicate record of an already-spliced span misses from the
    /// advanced cursor and is skipped, so no body ever runs twice.
    pub(in crate::executor) fn materialize_for_list_process_substitutions(
        &mut self,
        word: &str,
        substitutions: &[crate::parser::ProcessSubstitution],
    ) -> Result<String, ExecuteError> {
        let mut word = word.to_string();
        let mut cursor = 0usize;
        for substitution in substitutions {
            let Some((start, end)) = Self::assignment_procsub_splice_range(
                &word,
                cursor,
                &substitution.target,
                &substitution.operator,
                &substitution.source,
            ) else {
                continue;
            };
            if substitution.output {
                let path = self.empty_process_substitution_temp()?;
                let word_form = self.process_substitution_output_fd_word(&path);
                self.insert_assignment_output_process_substitution(
                    word_form.clone(),
                    substitution.source.clone(),
                );
                word.replace_range(start..end, &word_form);
                cursor = start + word_form.len();
            } else {
                // rubash#1952: stream first (see
                // materialize_process_substitution_word); the
                // collected form below is the spawn-failure fallback.
                if let Some(word_form) =
                    self.process_substitution_child_fd_word(&substitution.source, None)
                {
                    word.replace_range(start..end, &word_form);
                    cursor = start + word_form.len();
                    continue;
                }
                let Some(output) = self.process_substitution_output_bytes(&substitution.source)
                else {
                    continue;
                };
                // rubash#1691: keep the carrier path — the per-command
                // finish removes it (see the field docs); discarding
                // it here leaked the file in $TMPDIR for good.
                let carrier = self.write_process_substitution_temp_bytes(&output)?;
                self.assignment_input_process_substitution_files
                    .push(carrier);
                let word_form = self.process_substitution_fd_word(&output);
                word.replace_range(start..end, &word_form);
                cursor = start + word_form.len();
            }
        }
        Ok(word)
    }

    fn apply_default_external_stdin_file(
        &mut self,
        rewritten: &mut CommandNode,
        files: &mut ProcessSubstitutionFiles,
    ) -> Result<(), ExecuteError> {
        if rewritten.redirect_in.is_some()
            || rewritten.heredoc.is_some()
            || rewritten.here_string.is_some()
            || self.virtual_fd_stdin_remaining_bytes(0).is_none()
        {
            return Ok(());
        }

        let input = self.virtual_fd_stdin_remaining_bytes(0).unwrap_or_default();
        let path = self.write_process_substitution_temp_bytes(&input)?;
        let target = shell_display_path(&path.to_string_lossy());
        // rubash#2238: hand the child a duplicate of ONE open file
        // description for the carrier and measure what it reads (the
        // PendingStdinFold settle in execute_external) instead of
        // marking the whole endpoint consumed up front — GNU fd 0 is
        // a shared kernel description, so a child that reads nothing
        // (mkdir) or one line (head) leaves the rest for the next
        // reader.
        let folded = if self.pending_stdin_fold.is_none() {
            std::fs::File::open(&path)
                .ok()
                .map(|file| PendingStdinFold {
                    channel: PendingStdinChannel::FdText {
                        fd: 0,
                        base_offset: self.fd_table.input_offset(0).unwrap_or(0),
                    },
                    file,
                    temp_path: path.clone(),
                    target: Some(target.clone()),
                    handed_out: false,
                    pulled: false,
                })
        } else {
            None
        };
        if let Some(fold) = folded {
            self.pending_stdin_fold = Some(fold);
        } else {
            let input_len = self.virtual_fd_stdin_len(0);
            self.fd_table.consume_all_text(0);
            self.shell_state
                .env_vars
                .insert(fd_stdin_offset_key(0), input_len);
        }
        rewritten.redirect_in = Some(Box::new(Redirect {
            fd: Some(0),
            fd_var: None,
            operator: "<".to_string(),
            operator_metadata: Box::new(crate::parser::WordMetadata::new(
                0,
                "<".to_string(),
                "<".to_string(),
            )),
            kind: crate::parser::RedirectKind::Input,
            target_metadata: Box::new(crate::parser::WordMetadata::new(
                0,
                target.clone(),
                target.clone(),
            )),
            target,
            target_start_position: None,
            append: false,
            clobber: false,
        }));
        files.inputs.push(path);
        Ok(())
    }

    /// rubash#2238: the FUNCTION_STDIN mirror as a shared file
    /// description for one foreground external. Returns a duplicate
    /// of the fold's description for the child's stdin, or `None`
    /// when the materialization fails — the caller then falls back
    /// to the piped feed, whose pull performs the old accounting.
    /// Callers gate on the mirror being this command's effective
    /// stdin source (`function_stdin_is_command_source`, or the
    /// fd-0-alias predicate at the `< /dev/stdin` arm).
    fn inherited_mirror_stdin_dup(&mut self) -> Option<std::fs::File> {
        if let Some(fold) = self.pending_stdin_fold.as_mut() {
            if matches!(fold.channel, PendingStdinChannel::FunctionMirror { .. }) {
                let dup = fold.file.try_clone().ok()?;
                fold.handed_out = true;
                return Some(dup);
            }
            return None;
        }
        let remainder = self.function_stdin_remaining()?;
        let base_offset = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let raw = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&remainder);
        let path = self.process_substitution_temp_path().ok()?;
        fs::write(&path, &raw).ok()?;
        let file = std::fs::File::open(&path).ok()?;
        let dup = file.try_clone().ok()?;
        self.pending_stdin_fold = Some(PendingStdinFold {
            channel: PendingStdinChannel::FunctionMirror {
                base_offset,
                remainder,
            },
            file,
            temp_path: path,
            target: None,
            handed_out: true,
            pulled: false,
        });
        Some(dup)
    }

    /// rubash#2238: fold one foreground external's measured stdin
    /// consumption back onto the stream cursor it inherited. GNU
    /// keeps a single kernel offset for fd 0, shared by the shell
    /// and every child it forks (execute_cmd.c: the child inherits
    /// the description itself), so the cursor advances by exactly
    /// what the child read — no more (the old drain-to-EOF marking),
    /// no less.
    fn settle_pending_stdin_fold(&mut self) {
        use std::io::Seek;
        let Some(fold) = self.pending_stdin_fold.take() else {
            return;
        };
        let PendingStdinFold {
            channel,
            mut file,
            temp_path,
            handed_out,
            pulled,
            ..
        } = fold;
        let consumed = if handed_out {
            file.seek(std::io::SeekFrom::Current(0))
                .ok()
                .map(|pos| pos as usize)
        } else {
            None
        };
        match channel {
            PendingStdinChannel::FunctionMirror {
                base_offset,
                remainder,
            } => {
                if let Some(consumed) = consumed {
                    let delta =
                        crate::executor::substitution_metadata::shell_text_prefix_for_raw_len(
                            &remainder, consumed,
                        );
                    self.shell_state.env_vars.insert(
                        FUNCTION_STDIN_OFFSET.to_string(),
                        (base_offset + delta).to_string(),
                    );
                }
                // Not handed out: no spawn consumed the mirror, and
                // any in-process consumer accounted through its own
                // pull — leave the cursor as it stands.
            }
            PendingStdinChannel::FdText { fd, base_offset } => {
                if let Some(consumed) = consumed {
                    let offset = base_offset + consumed;
                    self.fd_table.set_input_offset(fd, offset);
                    self.shell_state
                        .env_vars
                        .insert(fd_stdin_offset_key(fd), offset.to_string());
                } else if pulled {
                    // No spawn took the description, but the
                    // command's own stdin pull resolved the carrier —
                    // an in-process emulation consumed the text
                    // through the pull (that face's pull-and-drain
                    // contract), or the spawn fell back to an
                    // unmeasurable fresh open of the carrier: keep
                    // the pre-#2238 drain accounting.
                    let input_len = self.virtual_fd_stdin_len(fd);
                    self.fd_table.consume_all_text(fd);
                    self.shell_state
                        .env_vars
                        .insert(fd_stdin_offset_key(fd), input_len);
                }
                // Neither handed out nor pulled: the command never
                // touched the stream (mkdir and the other non-reader
                // emulations) — the endpoint keeps its bytes, as
                // GNU's shared fd 0 leaves them for the next reader.
            }
        }
        let _ = fs::remove_file(&temp_path);
    }

    /// rubash#2590: settle the own-binding folds registered during
    /// this dispatch (see `OwnBindingFold`). Each fold's carrier
    /// position is the spawned child's true consumption of the bound
    /// stream, so the source endpoint's cursor lands at base +
    /// measured instead of the bind-time drain the materialization
    /// performed — GNU's dup shares the one open file description, so
    /// a partial reader leaves the shared offset mid-stream and a
    /// non-reader leaves it untouched (redir.c:1193 dup2). A carrier
    /// whose position cannot be read keeps the bind-time accounting.
    /// Called from `execute_external` and the external pipeline-stage
    /// funnel, the two dispatch points whose children receive the
    /// bindings.
    pub(in crate::executor) fn settle_own_binding_folds(&mut self) {
        if self.pending_own_binding_folds.is_empty() {
            return;
        }
        let folds = std::mem::take(&mut self.pending_own_binding_folds);
        for mut fold in folds {
            use std::io::Seek;
            let Ok(position) = fold.file.seek(std::io::SeekFrom::Current(0)) else {
                continue;
            };
            let target = fold.base_offset.saturating_add(position as usize);
            self.fd_table.set_input_offset(fold.source_fd, target);
            self.shell_state
                .env_vars
                .insert(fd_stdin_offset_key(fold.source_fd), target.to_string());
        }
    }

    pub(in crate::executor) fn finish_process_substitutions(
        &mut self,
        files: ProcessSubstitutionFiles,
    ) -> Result<(), ExecuteError> {
        // rubash#2234: pre-scan for live links — a later consumer whose
        // fd disposition is CarrierWrite naming an earlier output's
        // carrier in this same batch feeds that consumer live through a
        // pipe (see ProcsubLiveStdio). Pipes are created up front: the
        // outputs list is in materialization order, not redirect order,
        // so a writer may precede its reader in this loop, and the pipe
        // buffers its bytes until the reader spawns. A pipe that fails
        // to be created simply leaves that pair on the file-append
        // delivery — the pre-fix behavior, not an error.
        // rubash#3491: the scan covers EVERY fd in the spawn plan, not
        // just 1/2 — a numbered-fd chain (`3> >(wc) > >(wc >&3)`)
        // races exactly the way the fd-1/2 chain did before #2234
        // (the reader's input is snapshotted before the writer
        // appends), and the live link is the same cure.
        let mut live_pipes: std::collections::HashMap<std::path::PathBuf, ProcsubLivePipe> =
            std::collections::HashMap::new();
        {
            let carriers: std::collections::HashSet<&std::path::PathBuf> =
                files.outputs.iter().map(|output| &output.path).collect();
            for output in &files.outputs {
                for (_, disposition) in &output.spawn_plan.fds {
                    if let ProcsubSpawnFd::CarrierWrite(carrier) = disposition {
                        if *carrier != output.path
                            && carriers.contains(carrier)
                            && !live_pipes.contains_key(carrier)
                        {
                            if let Ok((read, write)) = crate::fd::create_capture_pipe() {
                                live_pipes.insert(
                                    carrier.clone(),
                                    ProcsubLivePipe {
                                        read: Some(crate::fd::handle_to_file(read)),
                                        write: crate::fd::handle_to_file(write),
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }
        let mut error = None;
        for output in &files.outputs {
            if error.is_none() {
                let mut live = ProcsubLiveStdio::default();
                if let Some(pipe) = live_pipes.get_mut(&output.path) {
                    if let Some(read) = pipe.read.take() {
                        if let Ok(sink) = pipe.write.try_clone() {
                            live.stdin = Some((read, sink));
                        } else {
                            // The snapshot feed has nowhere to go; fall
                            // back to the snapshot-fed stdin pipe below
                            // by handing the read end back.
                            pipe.read = Some(read);
                        }
                    }
                }
                for (fd, slot) in [(1u32, &mut live.stdout), (2u32, &mut live.stderr)] {
                    if let Some(ProcsubSpawnFd::CarrierWrite(carrier)) = output.spawn_plan.get(fd) {
                        if let Some(pipe) = live_pipes.get(carrier) {
                            if let Ok(write) = pipe.write.try_clone() {
                                *slot = Some(write);
                            }
                        }
                    }
                }
                // rubash#3491: the same live link for numbered fds —
                // the write end rides the `__RUBASH_FD_*` env channel
                // at spawn (see the `CarrierWrite` arm in
                // `spawn_output_process_substitution_child`).
                for (fd, disposition) in &output.spawn_plan.fds {
                    if *fd < 3 {
                        continue;
                    }
                    if let ProcsubSpawnFd::CarrierWrite(carrier) = disposition {
                        if let Some(pipe) = live_pipes.get(carrier) {
                            if let Ok(write) = pipe.write.try_clone() {
                                live.fd_writes.push((*fd, write));
                            }
                        }
                    }
                }
                if let Err(output_error) = self.execute_output_process_substitution(output, live) {
                    error = Some(output_error);
                }
            }
        }
        // Parent copies of the live write ends close here: a linked
        // reader sees EOF once its snapshot feed drains and every
        // writer child exits (or redirects its linked fd away).
        drop(live_pipes);
        self.cleanup_process_substitution_files(files);
        // rubash#1691: ad-hoc carriers written while this command's
        // redirects and fd endpoints were served (see
        // ShellState::procsub_adhoc_carriers) die at the same finish —
        // their consumers (a spawned child, an in-shell read) are done
        // by now. The opened File handles stay valid on unix even
        // after the unlink.
        let adhoc = std::mem::take(&mut *self.shell_state.procsub_adhoc_carriers.borrow_mut());
        for path in adhoc {
            let _ = fs::remove_file(path);
        }
        if let Some(error) = error {
            return Err(error);
        }
        Ok(())
    }

    /// rubash#545 (cell 3): run the `>(...)` bodies queued by `[[ ]]`
    /// operand realization — each reads its temp carrier as stdin, the way
    /// the simple-command finish path executes output process
    /// substitutions.
    pub(in crate::executor) fn finish_conditional_output_procsubs(
        &mut self,
    ) -> Result<(), ExecuteError> {
        for (path, source, line) in std::mem::take(&mut self.conditional_output_procsubs) {
            self.execute_output_process_substitution(
                &OutputProcessSubstitution {
                    path,
                    source,
                    line,
                    spawn_plan: ProcsubSpawnPlan::default(),
                },
                ProcsubLiveStdio::default(),
            )?;
        }
        Ok(())
    }

    /// Register one materialized assignment-RHS output process
    /// substitution for its finish (rubash#1523: the queue is in
    /// materialization order; re-registering a word form replaces
    /// its body instead of queueing a second run).
    fn insert_assignment_output_process_substitution(&mut self, word_form: String, source: String) {
        if let Some(entry) = self
            .assignment_output_process_substitutions
            .iter_mut()
            .find(|(key, _)| *key == word_form)
        {
            entry.1 = source;
        } else {
            self.assignment_output_process_substitutions
                .push((word_form, source));
        }
    }

    pub(in crate::executor) fn finish_assignment_output_process_substitutions_for_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        // rubash#1691: assignment-RHS INPUT procsub carriers die with
        // this command — GNU's substitution fd is closed when the
        // command finishes, so the stored /dev/fd/N word is dead from
        // the next command on (verified oracle); the payload bytes
        // stay readable through the in-memory stream registry for
        // in-shell consumers. This drain must run even when the
        // output queue below is empty (the common input-only case).
        if !self.assignment_input_process_substitution_files.is_empty() {
            let carriers = std::mem::take(&mut self.assignment_input_process_substitution_files);
            self.cleanup_process_substitution_files(ProcessSubstitutionFiles {
                inputs: carriers,
                outputs: Vec::new(),
            });
        }
        if self.assignment_output_process_substitutions.is_empty() {
            return Ok(());
        }

        // rubash#1523: the bodies are child processes in GNU
        // (subst.c process_substitute forks them at
        // materialization) — what they write is observable, their
        // statuses are not: running one must not move this
        // command's exit status (the drain previously overwrote
        // the enclosing command's $? with the body's).
        let saved_exit_code = self.exit_code;
        let targets = [
            cmd.redirect_out.as_deref(),
            cmd.append.as_deref(),
            cmd.redirect_err.as_deref(),
            cmd.redirect_err_append.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter_map(|redirect| {
            let target = self.expand_redirect_target(redirect);
            self.assignment_output_process_substitutions
                .iter()
                .any(|(key, _)| key == &target)
                .then_some(target)
        })
        .collect::<Vec<_>>();

        for target in targets {
            self.finish_assignment_output_process_substitution_target(&target)?;
        }

        let remaining_targets = self
            .assignment_output_process_substitutions
            .iter()
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for target in remaining_targets {
            self.finish_assignment_output_process_substitution_target(&target)?;
        }

        self.exit_code = saved_exit_code;
        Ok(())
    }

    fn finish_assignment_output_process_substitution_target(
        &mut self,
        target: &str,
    ) -> Result<(), ExecuteError> {
        let Some(position) = self
            .assignment_output_process_substitutions
            .iter()
            .position(|(key, _)| key == target)
        else {
            return Ok(());
        };
        let (_, source) = self
            .assignment_output_process_substitutions
            .remove(position);
        // rubash#355: the recorded key is the `/dev/fd/N` word form; the
        // bytes live in the fd's ProcessSubstitution write carrier (its
        // temp path), not at the word itself.
        let word_fd = target
            .strip_prefix("/dev/fd/")
            .and_then(|fd| fd.parse::<u32>().ok());
        let path = if let Some(fd) = word_fd {
            match self.fd_table.output_endpoint(fd) {
                Some(FdWriteEndpoint::ProcessSubstitution { path, .. }) => path,
                _ => return Ok(()),
            }
        } else {
            shell_path_to_windows(target, &self.shell_state.env_vars)
        };
        let input = fs::read_to_string(&path).unwrap_or_default();
        // rubash#1523: a failing body — including one that runs
        // `exit` — is the child process's business, not this
        // command's error; propagating it aborted the enclosing
        // script with the body's status. Diagnostics the body
        // itself prints still go out on its own stderr.
        let _ = self.execute_persistent_output_process_substitution(&source, input, None);
        let _ = fs::remove_file(path);
        // rubash#1871: the fd dies with the assignment command, exactly
        // like the input side's command-scoped close (#545 cell 2/3,
        // #1691): GNU closes a command's process-substitution fds when
        // the command finishes, so the stored `/dev/fd/N` word dangles
        // from the next command on and an open by that name fails
        // ENOENT. Leaving the fd-table entry behind let a later
        // `printf ... > "$p"` resolve in-shell to the dead carrier and
        // silently swallow the write (the carrier file recreated by
        // the flush open, the consumer never re-run).
        if let Some(fd) = word_fd {
            self.fd_table.entries.remove(&fd);
        }
        Ok(())
    }

    pub(in crate::executor) fn cleanup_process_substitution_files(
        &self,
        files: ProcessSubstitutionFiles,
    ) {
        for path in files.inputs {
            let _ = fs::remove_file(path);
        }
        for output in files.outputs {
            let _ = fs::remove_file(output.path);
        }
    }

    fn execute_output_process_substitution(
        &mut self,
        output: &OutputProcessSubstitution,
        live: ProcsubLiveStdio,
    ) -> Result<(), ExecuteError> {
        let input = fs::read(&output.path).unwrap_or_default();
        // GNU subst.c:6362 process_substitute runs the `>(...)` consumer as a
        // FORKED async child (FORK_ASYNC|FORK_PROCSUB): it reads the
        // substitution pipe as its fd 0 concurrently with the commands that
        // follow, and the parent never blocks on it — the child is reaped
        // only by `wait`/SIGCHLD (jobs.c procsub_add). Rubash's carrier is a
        // temp file rather than a live pipe, so the body runs as a detached
        // `rubash -c` child fed by an OS pipe carrying the captured bytes: a
        // slow or looping consumer (`sleep`, `while read`) can no longer
        // stall the parent's next command (rubash#1220), and the child's own
        // `exit`/traps/variables stay child-local by construction (subst.c
        // 6421 restore_original_signals, :6628 exit).
        self.spawn_output_process_substitution_child(
            &output.source,
            input,
            output.line,
            &output.spawn_plan,
            live,
        )
    }

    /// Spawn the `>(body)` consumer detached, the stand-in for GNU's
    /// process_substitute fork. `input` is the bytes the owning command
    /// wrote into the temp carrier; they stream to the child's fd 0 over an
    /// OS pipe from a writer thread, so a slow reader paces the writer
    /// exactly like GNU's pipe. Registration matches `cmd &` minus the job
    /// listing (GNU parks procsub children on a separate list — jobs.c
    /// procsub_add keeps them off `jobs`): the handle lands in
    /// `background_children` so `wait $!` and a bare `wait` reap it, and $!
    /// names the real child pid (subst.c:6478 procsub_add -> last_procsub_pid
    /// -> last_made_pid via execute_cmd.c).
    fn spawn_output_process_substitution_child(
        &mut self,
        body: &str,
        input: Vec<u8>,
        line: Option<usize>,
        spawn_plan: &ProcsubSpawnPlan,
        live: ProcsubLiveStdio,
    ) -> Result<(), ExecuteError> {
        let exe = test_rubash_binary_from_env()
            .or_else(test_rubash_binary_from_current_exe)
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| "rubash".into());
        // The forked child keeps the parent's functions
        // (background_function_prelude serializes them ahead of the body),
        // so `>(myfunc)` resolves the same definition GNU's fork would see.
        let mut source = self.background_function_prelude();
        // The body's first line sits this many lines into the `-c`
        // source; the line-offset seed below compensates for it.
        let prelude_newlines = source.matches('\n').count();
        source.push_str(body);
        // rubash#3300: mint the respawn proof FIRST, before any
        // carrier dup is created (the spawn-fds loop below takes the
        // lowest free fds; the mint's F_DUPFD_CLOEXEC >= 100 can never
        // collide with them). A mint failure is fail-open (None):
        // the spawn proceeds without proof keys, i.e. today's
        // behavior.
        #[cfg(unix)]
        let respawn_proof =
            crate::fd::mint_respawn_proof(&crate::signals::new_background_wrapper_nonce());
        // Same environment transport as the `cmd &` respawn
        // (compound_exec.rs execute_background_ast_command): the session's
        // environment view (rubash#4205) merged with the shell's env_vars,
        // `__RUBASH_*` keys crossing only
        // through the spawn-inherited whitelist, and the parent's caught
        // traps cancelled for the child (subst.c:6421).
        // rubash#2259: the process-env base crosses through the same
        // spawn-inherited adjudication as the env_vars loop below (the
        // contract the comment above already states) — pre-fix it
        // ingested the raw environ, so internal `__RUBASH_*` state
        // planted there by a foreign parent rode into the child
        // unadjudicated. Explicit stamps inserted after this merge are
        // unaffected.
        let mut env_map: std::collections::BTreeMap<String, String> = self
            .session_env_pairs()
            .into_iter()
            .filter(|(key, _)| !key.starts_with("__RUBASH_") || rubash_spawn_inherited_state(key))
            .collect();
        // rubash#2486: the snapshot, not the write-behind live table, so
        // the attribute markers (`__RUBASH_*_VARS`) ride to the respawned
        // child (same reason as the `cmd &` site in compound_exec.rs).
        for (key, value) in self.env_vars_snapshot() {
            if !key.starts_with("__RUBASH_") || rubash_spawn_inherited_state(&key) {
                env_map.insert(key, value);
            }
        }
        env_map.retain(|key, _| {
            !(key.starts_with("__RUBASH_TRAP") && key != crate::builtins::trap::TRAP_ORIG_IGNORES)
        });
        env_map.insert("__RUBASH_SHELL_PID".to_string(), self.shell_pid.to_string());
        // rubash#2136: the provenance stamp the child's init validates
        // against its actual parent (init.rs).
        env_map.insert(
            super::RESPAWN_SPAWNER_PID_KEY.to_string(),
            super::spawner_stamp_value(),
        );
        // rubash#3300: the per-spawn proof pair (fd number + nonce).
        // Per-spawn, never forwarded — NOT in FORK_TRANSPORT_KEYS /
        // rubash_spawn_inherited_state.
        #[cfg(unix)]
        if let Some((proof_fd, proof_nonce)) = &respawn_proof {
            env_map.insert(
                super::RESPAWN_PROOF_FD_KEY.to_string(),
                proof_fd.to_string(),
            );
            env_map.insert(super::RESPAWN_PROOF_KEY.to_string(), proof_nonce.clone());
        }
        // rubash#2032: process_substitute's consumer is a forked child
        // (subst.c:6362), so it inherits the parent's positional
        // parameters (POSITIONAL_PARAMS_TRANSPORT).
        env_map.insert(
            super::compound_exec::POSITIONAL_PARAMS_TRANSPORT.to_string(),
            self.positional_params_transport_value(),
        );
        // rubash#2058: the fork-context stamp (call-stack views,
        // PIPESTATUS cell, ARGV bottom state) — same fork, same
        // transport set (see fork_context_transport_entries).
        for (key, value) in self.fork_context_transport_entries() {
            env_map.insert(key, value);
        }
        // rubash#2456: the output form is the same process_substitute
        // fork as the input form (subst.c:6412-6445) — login_shell
        // crosses untouched, so stamp the parent's effective login
        // state exactly as spawn_input_process_substitution_child
        // does (see trap_exec.rs).
        if self.invocation_login() && !self.shell_state.subshell_login_cleared.get() {
            env_map.insert(
                super::compound_exec::FORK_LOGIN_SHELL_TRANSPORT.to_string(),
                "1".to_string(),
            );
        }
        // subst.c:6609 subshell_level++ — the procsub child runs one level
        // deeper than the parent for $BASH_SUBSHELL/$BASHPID.
        env_map.insert(
            "__RUBASH_SUBSHELL_DEPTH".to_string(),
            (self.shell_state.subshell_depth.get() + 1).to_string(),
        );
        env_map.insert(
            "__RUBASH_BG_BASHPID_BASE".to_string(),
            (self.shell_state.subshell_depth.get() + 1).to_string(),
        );
        // Script identity for the body's `script: line N:` diagnostics —
        // the same markers the `&` respawn forwards.
        if let Some(script_name) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
            env_map.insert("__RUBASH_SCRIPT_NAME".to_string(), script_name.clone());
            // rubash#2586: forward the top-level name with the script
            // identity, as the async respawn does (compound_exec.rs).
            if let Some(top_level_name) = self.shell_state.env_vars.get("__RUBASH_TOP_LEVEL_NAME") {
                env_map.insert(
                    "__RUBASH_TOP_LEVEL_NAME".to_string(),
                    top_level_name.clone(),
                );
            }
            env_map.insert(
                "__RUBASH_CURRENT_LINE".to_string(),
                self.shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_LINE")
                    .cloned()
                    .unwrap_or_else(|| "1".to_string()),
            );
        }
        // rubash#1184 f4: when the construction line was captured at
        // materialization, it overrides the finish-time current line —
        // GNU's fork inherits line_number when process_substitute runs
        // (subst.c:6362), not when the consumer is reaped. The offset
        // follows the `&` respawn's protocol (line - 1), less the
        // prelude's newlines, so the body's first line reports at the
        // construction line in the child's own parse.
        if let Some(line) = line {
            env_map.insert("__RUBASH_CURRENT_LINE".to_string(), line.to_string());
            let line_offset = line.saturating_sub(1).saturating_sub(prelude_newlines);
            env_map.insert("__RUBASH_LINE_OFFSET".to_string(), line_offset.to_string());
        }
        // GNU setup_async_signals (subst.c:6424): the async child ignores
        // SIGINT/SIGQUIT while job control is off — the entry-ignore marker
        // the `&` respawn stamps.
        #[cfg(unix)]
        if !self.shell_state.env_vars.shell_option_enabled("monitor") {
            env_map.insert(
                crate::signals::ASYNC_CHILD_ENV_KEY.to_string(),
                "1".to_string(),
            );
        }
        let mut spawn_args = vec!["-c".to_string(), source.clone()];
        if respawn_source_needs_file(&exe, &source) {
            if let Ok(path) = self.write_respawn_command_file(&source) {
                env_map.insert(
                    "__RUBASH_CMD_FILE".to_string(),
                    path.to_string_lossy().into_owned(),
                );
                spawn_args[1] = String::new();
            }
        }
        // rubash#2195: fds >= 3 in the consumer's spawn plan ride
        // the __RUBASH_FD_* env channel — the same transport the
        // background respawn uses (compound_exec.rs): each endpoint
        // is duplicated to a fresh inheritable handle and the child
        // learns the fd -> handle binding from the env keys its
        // init restores into its fd table (init.rs); the
        // parent-side dups are closed once the spawn lands. A
        // Closed plan fd needs no key: the child inherits nothing
        // at >= 3 except through this channel.
        let mut parent_side_dups: Vec<crate::fd::HANDLE> = Vec::new();
        // rubash#2212 (bats-core report-formatter case): GNU's
        // process_substitute fork (subst.c:6362) inherits the shell's
        // WHOLE ambient fd table, not just the owning command's
        // redirect prefix the plan captures — an `exec 3>file` fd
        // opened by an earlier command must reach a consumer whose
        // body writes `>&3` (bats' `tee >(cat >&3)`). Plan entries
        // win where present; every other open ambient fd >= 3 is
        // resolved through the same ambient adjudication the prefix
        // walk uses for dup sources. Virtual endpoints (text inputs,
        // pipes) cannot cross this transport and stay unforwarded,
        // matching ambient_procsub_spawn_fd's Inherit verdict.
        let mut spawn_fds: Vec<(u32, ProcsubSpawnFd)> = spawn_plan.fds.clone();
        for (fd, entry) in &self.fd_table.entries {
            if *fd < 3 || entry.closed || spawn_plan.get(*fd).is_some() {
                continue;
            }
            let disposition = self.ambient_procsub_spawn_fd(*fd);
            if !matches!(disposition, ProcsubSpawnFd::Inherit) {
                spawn_fds.push((*fd, disposition));
            }
        }
        // rubash#2484: set when any transported fd carries the live
        // capture scope's shared pipe write end — the consumer then
        // registers as a writer of that scope, so the scope's reap /
        // close drains its bytes into the capture buffer.
        let mut used_capture_write_end = false;
        for (fd, disposition) in &spawn_fds {
            if *fd < 3 {
                continue;
            }
            match disposition {
                ProcsubSpawnFd::File { read, write } => {
                    if let Some(file) = read {
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                            env_map.insert(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
                            env_map.insert(
                                format!("__RUBASH_FD_PATH_{fd}"),
                                file.path.to_string_lossy().into_owned(),
                            );
                            parent_side_dups.push(dup);
                        }
                    }
                    if let Some(file) = write {
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                            env_map
                                .insert(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                            env_map.insert(
                                format!("__RUBASH_FD_WPATH_{fd}"),
                                file.path.to_string_lossy().into_owned(),
                            );
                            parent_side_dups.push(dup);
                        }
                    }
                }
                ProcsubSpawnFd::TruncatedFile(file) => {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        // Seek the dup (the shared description) to
                        // end-of-file before it crosses: see the
                        // variant's offset note.
                        let mut seeked = crate::fd::handle_to_file(dup);
                        use std::io::Seek as _;
                        let _ = seeked.seek(std::io::SeekFrom::End(0));
                        let dup = crate::fd::into_handle(seeked);
                        env_map.insert(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        env_map.insert(
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        );
                        parent_side_dups.push(dup);
                    }
                }
                ProcsubSpawnFd::CarrierWrite(path) => {
                    // rubash#3491: a live-linked carrier rides the
                    // pipe write end (see ProcsubLiveStdio::fd_writes),
                    // not the carrier file — the reader's input is the
                    // pipe, so file-append bytes would land after it
                    // had read EOF (the #2234 race, at fd >= 3).
                    let live_delivered = live
                        .fd_writes
                        .iter()
                        .find(|(live_fd, _)| *live_fd == *fd)
                        .and_then(|(_, live_write)| live_write.try_clone().ok())
                        .map(|cloned| {
                            let handle = crate::fd::into_handle(cloned);
                            let delivered = crate::fd::duplicate_handle_inheritable(handle)
                                .ok()
                                .map(|dup| {
                                    env_map.insert(
                                        format!("__RUBASH_FD_WHANDLE_{fd}"),
                                        format!("{dup:#x}"),
                                    );
                                    env_map.insert(
                                        format!("__RUBASH_FD_WPATH_{fd}"),
                                        path.to_string_lossy().into_owned(),
                                    );
                                    parent_side_dups.push(dup);
                                });
                            crate::fd::close_handle(handle);
                            delivered.is_some()
                        })
                        .unwrap_or(false);
                    if !live_delivered {
                        if let Ok(file) = std::fs::OpenOptions::new().append(true).open(path) {
                            let handle = crate::fd::into_handle(file);
                            if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                                env_map.insert(
                                    format!("__RUBASH_FD_WHANDLE_{fd}"),
                                    format!("{dup:#x}"),
                                );
                                env_map.insert(
                                    format!("__RUBASH_FD_WPATH_{fd}"),
                                    path.to_string_lossy().into_owned(),
                                );
                                parent_side_dups.push(dup);
                            }
                            crate::fd::close_handle(handle);
                        }
                    }
                }
                ProcsubSpawnFd::CarrierRead(path) => {
                    if let Ok(file) = std::fs::File::open(path) {
                        let handle = crate::fd::into_handle(file);
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                            env_map.insert(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
                            env_map.insert(
                                format!("__RUBASH_FD_PATH_{fd}"),
                                path.to_string_lossy().into_owned(),
                            );
                            parent_side_dups.push(dup);
                        }
                        crate::fd::close_handle(handle);
                    }
                }
                // rubash#2484: the capture scope's shared pipe write
                // end crosses through the same env channel as a file
                // handle; the child's init restores it as a File
                // endpoint whose writes land in the pipe.
                ProcsubSpawnFd::CaptureWrite(file) => {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        env_map.insert(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        env_map.insert(
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        );
                        parent_side_dups.push(dup);
                        used_capture_write_end = true;
                    }
                }
                // rubash#3149: the stage pipe's write end crosses
                // through the same env channel; NOT a Background-
                // Capture writer (the pipe itself orders its bytes),
                // so used_capture_write_end stays clear.
                ProcsubSpawnFd::StreamWrite(file) => {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        env_map.insert(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        env_map.insert(
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        );
                        parent_side_dups.push(dup);
                    }
                }
                ProcsubSpawnFd::Inherit | ProcsubSpawnFd::Closed => {}
            }
        }
        // rubash#3221: this spawn carries fd>=3 through the
        // __RUBASH_FD_* env channel as inheritable dups — each extra
        // arrives in the child AT ITS STAMPED NUMBER. Unlike the
        // input form's ambient_pins (trap_exec.rs), this spawn runs
        // a plain Command::spawn with NO pre_exec pin pass, so the
        // child's init must restore the stamped handle, not adopt
        // whatever descriptor sits at slot `fd` (init.rs
        // restore_handle). Without this declaration the consumer
        // adopted the inherited outer file at slot 3: bats_tee's
        // `>(cat >&3)` — whose fd 3 the parent had rebound with
        // `exec 3<&1` to the live capture scope (sweep: CaptureWrite)
        // — wrote the whole stage output to the outer TAP file
        // instead of the capture pipe (direct-test6: tap.log 7
        // lines, comsub empty, INNER-RC=1). GNU's
        // process_substitute fork (subst.c:6362) inherits the
        // expansion-time table, which is what the stamped handle
        // carries. Declaring the delivery mode is the fix: the
        // #2521 key already means "delivered at stamped number".
        // rubash#3300: the parent's proof copy closes with the other
        // parent-side dups right after the spawn attempt (the loop
        // below runs on both the Ok and the Err path). No pre_exec
        // closure here: the mint already cleared CLOEXEC, and plain
        // Command::spawn inherits a non-CLOEXEC fd at its own number
        // (probe-verified on rustc 1.99.1 std).
        #[cfg(unix)]
        if let Some((proof_fd, _)) = respawn_proof {
            parent_side_dups.push(proof_fd);
        }
        env_map.insert(
            super::FD_DELIVERY_AT_STAMPED_KEY.to_string(),
            "1".to_string(),
        );
        // rubash#2356: same state-channel spill as the `&` respawn —
        // the composed environment can carry a single entry past
        // MAX_ARG_STRLEN (the fork-context stamp scales with the
        // function table); oversized entries ride the state file and
        // the child's import splices them back.
        let argv_bytes =
            exe.as_os_str().len() + spawn_args.iter().map(|arg| arg.len() + 1).sum::<usize>();
        let (env_entries, state_temp) =
            self.spill_respawn_env_entries(env_map.into_iter().collect(), argv_bytes);
        // rubash#2234: a linked reader/writer overrides the plan stdio
        // with the live pipe ends (see ProcsubLiveStdio); anything
        // unlinked keeps the #2195 plan delivery below.
        let (stdin_stdio, feed_sink) = match live.stdin {
            Some((read, sink)) => (Stdio::from(read), Some(sink)),
            None => (Stdio::piped(), None),
        };
        // rubash#4129: GNU's process_substitute fork (subst.c:6362)
        // inherits the shell's whole ambient fd table — the spawn plan
        // (rubash#2195) only records the consuming command's own
        // redirect prefix, so a plan-untouched fd 1/2 is the AMBIENT
        // binding of that fd (a live capture scope, an enclosing group
        // redirection, an `exec >`), not the process standard handle
        // `Stdio::inherit()` delivers. Resolve plan-untouched fds 1/2
        // through the same ambient adjudication the fd >= 3 pass above
        // uses (ambient_procsub_spawn_fd, rubash#2212); a CaptureWrite
        // verdict registers this consumer as a writer of the capture
        // scope, like the fd >= 3 transport's CaptureWrite arm.
        // StreamWrite needs no registration (the stage pipe orders its
        // own bytes, rubash#3149).
        let ambient_stdout = if live.stdout.is_none() && spawn_plan.get(1).is_none() {
            let disposition = self.ambient_procsub_spawn_fd(1);
            if matches!(disposition, ProcsubSpawnFd::CaptureWrite(_)) {
                used_capture_write_end = true;
            }
            Some(disposition)
        } else {
            None
        };
        let ambient_stderr = if live.stderr.is_none() && spawn_plan.get(2).is_none() {
            let disposition = self.ambient_procsub_spawn_fd(2);
            if matches!(disposition, ProcsubSpawnFd::CaptureWrite(_)) {
                used_capture_write_end = true;
            }
            Some(disposition)
        } else {
            None
        };
        let stdout_stdio = match live.stdout {
            Some(write) => Stdio::from(write),
            None => self.procsub_plan_stdio(spawn_plan.get(1).or(ambient_stdout.as_ref())),
        };
        let stderr_stdio = match live.stderr {
            Some(write) => Stdio::from(write),
            None => self.procsub_plan_stdio(spawn_plan.get(2).or(ambient_stderr.as_ref())),
        };
        let mut process = std::process::Command::new(&exe);
        // rubash#4205: the entries below layer over this session's
        // environment view, not over the inherited process block (see
        // apply_session_env_base).
        self.apply_session_env_base(&mut process);
        process
            .args(&spawn_args)
            // rubash#3965 (captain graft of #4010): respawn state channel —
            // the same contract as the coproc site in compound_exec.rs:
            // stored spellings ride verbatim and the validated-respawn
            // import restores them; raw bytes here would be dropped
            // wholesale by the child's process_env_pairs import
            // (rubash#2064), losing the variable.
            .envs(env_entries)
            // rubash#2195: fds 1-2 follow the spawn plan (the
            // prefix state at the substitution's own redirect);
            // fd 0 stays the payload pipe — GNU's
            // process_substitute overrides it with the pipe read
            // end (subst.c:6362).
            .stdin(stdin_stdio)
            .stdout(stdout_stdio)
            .stderr(stderr_stdio);
        self.stamp_spawn_cwd(&mut process);
        suppress_orphan_console(&mut process);
        // rubash#3219: a process-substitution child born inside an
        // in-process fork region takes the region's recorded ulimit
        // pairs at birth (see spawn_external_process's arm). No-op
        // when no emulated-limit cells exist.
        crate::builtins::ulimit::arm_emulated_limits(&mut process, &self.shell_state.env_vars);
        let spawn_result = crate::fault_injection::spawn_command(&mut process);
        for dup in parent_side_dups {
            crate::fd::close_handle(dup);
        }
        let mut child = match spawn_result {
            Ok(child) => child,
            Err(error) => {
                if let Some(path) = &state_temp {
                    let _ = std::fs::remove_file(path);
                }
                return Err(error.into());
            }
        };
        let pid = child.id();
        // rubash#2484: a consumer holding the capture scope's pipe
        // write end is one of the scope's writers — registering it
        // lets the reap path drain its bytes at the point the shell
        // observes its exit, and the scope close drain to EOF.
        if used_capture_write_end {
            crate::executor::shell_options::register_background_capture_writer(pid);
        }
        adopt_orphan_console(pid);
        // rubash#2234: a linked reader has no stdin pipe — its snapshot
        // bytes ride the feed sink (a dup of the live pipe write end)
        // instead, so the reader sees its carrier bytes first and the
        // writer's live output after them.
        let feed_target: Option<Box<dyn std::io::Write + Send>> = match feed_sink {
            Some(sink) => Some(Box::new(sink)),
            None => child.stdin.take().map(|stdin| Box::new(stdin) as _),
        };
        if let Some(mut stdin) = feed_target {
            let feed = std::thread::spawn(move || {
                use std::io::Write as _;
                // A child that exits early leaves a broken pipe; the
                // feed must end as EPIPE, not kill the shell (SIGPIPE is
                // SIG_DFL process-wide since rubash#1333).
                #[cfg(unix)]
                crate::signals::block_sigpipe_on_this_thread();
                let _ = stdin.write_all(&input);
            });
            // rubash#2179: the feed thread is not fire-and-forget. The
            // payload it carries is the shell's half of the
            // substitution rendezvous, and the shell's process lifetime
            // can end (script exit, image replacement) before an
            // unscheduled thread ever runs — the consumer then reads
            // EOF with the payload never sent. Keep the handle so
            // drain_procsub_feeds can complete the transfer at the
            // lifetime boundary; prune finished handles so a
            // long-lived shell does not accumulate them.
            self.procsub_feed_handles
                .retain(|handle| !handle.is_finished());
            self.procsub_feed_handles.push(feed);
        }
        self.background_children
            .insert(pid, crate::fd::SpawnedChild::from(child));
        self.shell_state.last_background_pid = Some(pid);
        // rubash#2560: GNU subst.c procsub_add records the child as
        // last_procsub_child — a bare `wait` settles it when it is
        // still $! (jobs.c wait_for_background_pids tail).
        self.shell_state.last_procsub_pid = Some(pid);
        Ok(())
    }

    /// rubash#2179: complete every outstanding output-procsub feed.
    /// Joining a feed thread blocks until its `write_all` returns —
    /// the payload is then in the consumer's stdin pipe (or the
    /// consumer closed it), which is the state GNU is in at the same
    /// boundary by construction: process_substitute (subst.c:6362)
    /// forks the consumer at materialization and the producer's own
    /// writes fill the pipe during the command. The consumer itself
    /// is NOT waited for — it keeps running detached, exactly like
    /// GNU's async child; only the shell's own transfer completes.
    /// Called at every end of this executor's process lifetime: Drop,
    /// and the image-replacement paths (the nofork tail exec and the
    /// `exec` builtin), where the process image is about to be
    /// replaced and a still-pending feed would die with it.
    pub(crate) fn drain_procsub_feeds(&mut self) {
        for handle in std::mem::take(&mut self.procsub_feed_handles) {
            let _ = handle.join();
        }
    }

    /// GNU subst.c:6362 process_substitute(): the substituted word is
    /// `/dev/fd/N` — the parent's end of the substitution pipe, moved to a
    /// high fd below 64 (move_to_high_fd, the same band the coproc fds
    /// 63/60 come from). Windows has no /dev/fd filesystem, but the
    /// shell's virtual fd table can carry the stream: every `/dev/fd/N`
    /// consumer already resolves through it — redirects via
    /// execution_misc::dev_stdio_redirect_fd -> open_fd_read_endpoint
    /// (FdReadEndpoint::ProcessSubstitution), external argv via
    /// dev_fd_operands::materialize_dev_fd_operands ->
    /// dev_fd_table_operand, in-shell reads via the endpoint itself
    /// (rubash#355: `case <(echo c) in /dev/fd/*` and `echo <(cmd)` are
    /// script-visible and GNU prints the /dev/fd form).
    ///
    /// The temp file stays the backing store for Windows child processes
    /// (registered in the stream table under its path and deleted by
    /// ProcessSubstitutionFiles::drop); the fd-table endpoint owns its own
    /// copy so the shared-offset drain semantics (procsub.tests
    /// count_lines 1,0,0,0,0) survive word-form changes. The fd stays
    /// registered for the shell's lifetime — GNU marks the real fd
    /// close-on-exec but keeps it in the parent, so a variable carrying
    /// `/dev/fd/N` remains resolvable later.
    fn register_process_substitution_fd(&mut self, output: &[u8]) -> u32 {
        let fd = self.allocate_process_substitution_word_fd();
        self.fd_table.open_input(
            fd,
            FdReadEndpoint::process_substitution_bytes(output.to_vec()),
            true,
        );
        fd
    }

    /// The fd a word-form input process substitution binds.
    /// move_to_high_fd (general.c:681) is dup2-backed in GNU — it scans
    /// downward from maxfd-1 via fcntl F_GETFD and dup2()s into the
    /// first free slot — a different mechanism from the fcntl F_DUPFD
    /// that backs {var} allocation (redir.c:942). The limit-aware
    /// fallback below is bounded by the same RLIMIT_NOFILE soft limit
    /// as every other dynamic allocation (rubash#773); its low-first
    /// pick order is a pre-existing simplification of GNU's high-side
    /// scan.
    fn allocate_process_substitution_word_fd(&mut self) -> u32 {
        let mut fd = 63u32;
        while fd > 3 && !self.fd_table_fd_free(fd) {
            fd -= 1;
        }
        if fd <= 3 {
            return self.allocate_dynamic_fd().unwrap_or(63);
        }
        fd
    }

    /// rubash#4189: register with the producer's entry-time spawn
    /// plan (see procsub_producer_stdio_disposition in trap_exec.rs).
    fn register_process_substitution_child_with_plan(
        &mut self,
        source: &str,
        line: Option<usize>,
        spawn_plan: Option<&ProcsubSpawnPlan>,
    ) -> Option<u32> {
        let file_fd =
            self.spawn_input_process_substitution_child(source, line, &[], 0, spawn_plan)?;
        let fd = self.allocate_process_substitution_word_fd();
        self.fd_table
            .open_input(fd, FdReadEndpoint::File(file_fd), true);
        self.command_scoped_procsub_input_fds.push(fd);
        Some(fd)
    }

    /// The word form of a streamed input process substitution:
    /// `/dev/fd/N` per GNU subst.c:6362, naming the pipe read end
    /// bound by register_process_substitution_child.
    pub(in crate::executor) fn process_substitution_child_fd_word(
        &mut self,
        source: &str,
        line: Option<usize>,
    ) -> Option<String> {
        self.process_substitution_child_fd_word_with_plan(source, line, None)
    }

    /// rubash#4189: the word form with the producer's entry-time
    /// spawn plan (see register_process_substitution_child_with_plan).
    pub(in crate::executor) fn process_substitution_child_fd_word_with_plan(
        &mut self,
        source: &str,
        line: Option<usize>,
        spawn_plan: Option<&ProcsubSpawnPlan>,
    ) -> Option<String> {
        self.register_process_substitution_child_with_plan(source, line, spawn_plan)
            .map(|fd| format!("/dev/fd/{fd}"))
    }

    fn fd_table_fd_free(&self, fd: u32) -> bool {
        match self.fd_table.entries.get(&fd) {
            // No entry = free (GNU move_to_high_fd skips only fds the
            // shell actually holds open).
            None => true,
            Some(entry) => entry.closed || (entry.read.is_none() && entry.write.is_none()),
        }
    }

    /// The word form of a materialized input process substitution:
    /// `/dev/fd/N` per GNU subst.c:6362, with the payload registered under
    /// that fd (see register_process_substitution_fd). rubash#545 (cell
    /// 2): the fd is command-scoped — execute_materialized_command closes
    /// every fd recorded here when the creating command finishes, matching
    /// GNU's reap (`a=(<(echo p9)); cat "${a[0]}"` reports `No such file`).
    pub(in crate::executor) fn process_substitution_fd_word(&mut self, output: &[u8]) -> String {
        self.process_substitution_fd_word_timed(output, None)
    }

    /// rubash#1141: `process_substitution_fd_word` with the substitution
    /// body's production schedule attached to the registered endpoint,
    /// so reads through the fd observe GNU's pipe arrival times.
    pub(in crate::executor) fn process_substitution_fd_word_timed(
        &mut self,
        output: &[u8],
        timing: Option<super::timed_input::SharedTimedInput>,
    ) -> String {
        let fd = self.register_process_substitution_fd(output);
        if let Some(timing) = timing {
            self.fd_table.set_input_timing(fd, timing);
        }
        self.command_scoped_procsub_input_fds.push(fd);
        format!("/dev/fd/{fd}")
    }

    /// rubash#545 (cell 2): close the input-procsub word fds the command
    /// created (every fd recorded at or after `base`). GNU closes a
    /// command's process-substitution fds and reaps its processes when the
    /// command ends (subst.c process_substitute bookkeeping), so a stored
    /// `/dev/fd/N` string names a dead path afterwards.
    pub(in crate::executor) fn close_command_scoped_procsub_input_fds_from(&mut self, base: usize) {
        for fd in self.command_scoped_procsub_input_fds.drain(base..) {
            self.fd_table.entries.remove(&fd);
        }
    }

    /// The word form of a materialized output process substitution
    /// (`>(cmd)`): `/dev/fd/N` naming an fd whose write side feeds the
    /// substitution's temp carrier (the finish path reads the temp by
    /// path and runs the body with it as stdin).
    pub(in crate::executor) fn process_substitution_output_fd_word(
        &mut self,
        temp: &PathBuf,
    ) -> String {
        let mut fd = 63u32;
        while fd > 3 && !self.fd_table_fd_free(fd) {
            fd -= 1;
        }
        if fd <= 3 {
            return shell_display_path(&temp.to_string_lossy());
        }
        self.fd_table.open_output(
            fd,
            FdWriteEndpoint::ProcessSubstitution {
                path: temp.to_path_buf(),
                command: String::new(),
                procsub_pid: None,
            },
            true,
        );
        format!("/dev/fd/{fd}")
    }

    pub(in crate::executor) fn empty_process_substitution_temp(
        &self,
    ) -> Result<PathBuf, ExecuteError> {
        let path = self.process_substitution_temp_path()?;
        File::create(&path)?;
        // rubash#3875: the carrier is the shell's own scratch (the
        // stand-in for GNU's /dev/fd pipe, which has no mode bits):
        // a restrictive umask must not strip the permissions the
        // shell's own later opens of the carrier need, or every
        // process substitution dies under e.g. `umask 777` even
        // though no user redirect target is involved.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(path)
    }

    pub(in crate::executor) fn process_substitution_temp_path(
        &self,
    ) -> Result<PathBuf, ExecuteError> {
        self.shell_temp_path("rubash-process-subst", ".tmp")
    }

    /// Unique path in the shell's temp dir for the niubash#362 out-of-band
    /// `-c` transport: a serialized async-child script too large for the OS
    /// command line / a single argv entry. The child removes the file after
    /// reading it (rubash::invocation::materialize_command_file).
    pub(in crate::executor) fn respawn_command_temp_path(&self) -> Result<PathBuf, ExecuteError> {
        self.shell_temp_path("rubash-respawn-cmd", ".sh")
    }

    pub(in crate::executor) fn respawn_state_temp_path(&self) -> Result<PathBuf, ExecuteError> {
        self.shell_temp_path("rubash-respawn-state", ".bin")
    }

    /// rubash#2356: move oversized respawn-environment entries out of
    /// the execve-bound environment into the state-file transport
    /// (`crate::invocation::RESPAWN_STATE_FILE_ENV_KEY`). Applied by
    /// every fork-shaped respawn builder (background `&`, coproc,
    /// both process-substitution forms) to its fully composed entry
    /// list, so NO state payload — function spans, positional
    /// windows, attribute lists, exported values — rides a single
    /// argv/env string past the OS per-string cap, and the aggregate
    /// stays inside a conservative share of ARG_MAX. Two spill rules
    /// by size class, plus — on Windows only — a third rule by
    /// case-collision class (rubash#4127, see the body); never a rule
    /// by key identity:
    ///
    /// * an entry whose `key=value` rendering exceeds
    ///   [`RESPAWN_ENV_ENTRY_LIMIT`] bytes spills (MAX_ARG_STRLEN is
    ///   128 KiB on Linux and CreateProcessW caps the whole
    ///   environment block at 32767 units on Windows, so 8 KiB keeps
    ///   every inline entry far from either cap);
    /// * while the remaining inline total (plus `argv_bytes`)
    ///   exceeds [`RESPAWN_ENV_TOTAL_LIMIT`], the largest remaining
    ///   entry spills — many medium entries must not reassemble the
    ///   same wall in aggregate.
    ///
    /// Returns the entries to spawn with (the state-file pointer
    /// appended last, so it wins over any ambient copy) and the temp
    /// file path when a file was written. The child removes the file
    /// after reading it (Executor::new import); on spawn failure the
    /// CALLER removes it, exactly the `__RUBASH_CMD_FILE` contract.
    /// If the temp file cannot be written the entries go inline
    /// unchanged — the pre-transport behavior — rather than failing a
    /// spawn that might still fit.
    ///
    /// Ordering: spilled entries are spliced into the child's table
    /// after the inline ones at import, in their original relative
    /// order. Duplicate-key adjudication therefore still resolves to
    /// the last writer for every pattern the builders produce: a
    /// key's instances are either all inline (stamps and overrides
    /// are small) or the oversized tail instance rides the file. The
    /// Windows case-collision rule splits a fold group instead (first
    /// spelling inline, later variants in the file); because the
    /// variants keep their relative order in the splice and each
    /// spelling's own last instance still lands after its earlier
    /// ones, last-writer-per-spelling is preserved there too.
    pub(in crate::executor) fn spill_respawn_env_entries(
        &self,
        entries: Vec<(String, String)>,
        argv_bytes: usize,
    ) -> (Vec<(String, String)>, Option<PathBuf>) {
        const RESPAWN_ENV_ENTRY_LIMIT: usize = 8192;
        const RESPAWN_ENV_TOTAL_LIMIT: usize = 1 << 20;
        fn entry_size(entry: &(String, String)) -> usize {
            // key + '=' + value + NUL, as execve accounts it.
            entry.0.len() + entry.1.len() + 2
        }
        // A stale pointer never rides: the only legitimate value is
        // the one this call is about to mint.
        let entries: Vec<(String, String)> = entries
            .into_iter()
            .filter(|entry| entry.0 != crate::invocation::RESPAWN_STATE_FILE_ENV_KEY)
            .collect();
        let mut spilled_indexes: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry_size(entry) > RESPAWN_ENV_ENTRY_LIMIT)
            .map(|(index, _)| index)
            .collect();
        // rubash#4127 (Windows only): a third spill rule, by key class
        // rather than size. The std Command environment block is keyed
        // case-insensitively, so two entries whose keys differ only by
        // case (`V` / `v`) collapse into one block entry — the first
        // spelling survives carrying the LAST value, and both
        // variables are silently corrupted in the child. Shell
        // variable names are case-sensitive, so such pairs are
        // legitimate. Route every entry whose key case-folds to an
        // earlier entry's key — without being that key — through the
        // state file: the import splice restores it verbatim after
        // the inline entries, in original relative order, so each
        // spelling reaches the child with its own last value. The
        // first occurrence of each fold group stays inline (alone in
        // the block it carries exactly its own entry until a later
        // exact duplicate overrides it, as today), and exact
        // duplicates never spill under this rule: the block's
        // last-writer collapse and the import's agree on those. With
        // no collision nothing spills and the common path is unchanged.
        #[cfg(windows)]
        {
            let mut seen: Vec<(&str, String)> = Vec::new();
            for (index, entry) in entries.iter().enumerate() {
                let folded = entry.0.to_uppercase();
                let collides = seen
                    .iter()
                    .any(|(raw, seen_folded)| *seen_folded == folded && *raw != entry.0);
                if collides && !spilled_indexes.contains(&index) {
                    spilled_indexes.push(index);
                }
                seen.push((entry.0.as_str(), folded));
            }
        }
        let spilled_bytes: usize = spilled_indexes
            .iter()
            .map(|&index| entry_size(&entries[index]))
            .sum();
        let mut inline_total =
            argv_bytes + entries.iter().map(entry_size).sum::<usize>() - spilled_bytes;
        while inline_total > RESPAWN_ENV_TOTAL_LIMIT {
            let Some((index, _)) = entries
                .iter()
                .enumerate()
                .filter(|(index, _)| !spilled_indexes.contains(index))
                .max_by_key(|(_, entry)| entry_size(entry))
            else {
                break;
            };
            inline_total -= entry_size(&entries[index]);
            spilled_indexes.push(index);
        }
        if spilled_indexes.is_empty() {
            return (entries, None);
        }
        spilled_indexes.sort_unstable();
        let spilled: Vec<(String, String)> = spilled_indexes
            .iter()
            .map(|&index| entries[index].clone())
            .collect();
        let file = self.respawn_state_temp_path().ok().and_then(|path| {
            Self::write_respawn_transport_file(
                &path,
                &crate::invocation::encode_respawn_state_entries(&spilled),
            )
            .ok()
            .map(|()| path)
        });
        let Some(path) = file else {
            return (entries, None);
        };
        let mut kept: Vec<(String, String)> = entries
            .into_iter()
            .enumerate()
            .filter(|(index, _)| !spilled_indexes.contains(index))
            .map(|(_, entry)| entry)
            .collect();
        kept.push((
            crate::invocation::RESPAWN_STATE_FILE_ENV_KEY.to_string(),
            path.to_string_lossy().into_owned(),
        ));
        (kept, Some(path))
    }

    /// rubash#4442: write a respawn transport file (the `-c` command
    /// script, the spilled state entries) with owner-only permissions
    /// pinned at creation. A plain `fs::write` inherits 0666 & ~umask,
    /// and a session running under a restrictive umask (the modernish
    /// test harness runs `umask 777`) produced mode-000 files: the
    /// respawned child could not read its own command file,
    /// materialized an empty `-c` operand and exited 0 without ever
    /// running the payload — background jobs silently did nothing.
    /// These files carry the full command string and shell state, so
    /// 0600 is the right mode on privacy grounds as well.
    pub(in crate::executor) fn write_respawn_transport_file(
        path: &std::path::Path,
        bytes: &[u8],
    ) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                // CWE-377: request owner-only at creation so the
                // file never exists, even briefly, with the ambient
                // 0666 & ~umask mode a bare create would give it.
                .mode(0o600)
                .open(path)?;
            // The creation mode is still masked by the session
            // umask (umask 777 yields 000), and `.mode` does not
            // apply to a pre-existing file, so pin the bits to
            // exactly 0600 with an explicit chmod on the open file
            // as well: creation mode keeps the window closed, the
            // chmod guarantees the final bits.
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
            file.write_all(bytes)
        }
        #[cfg(not(unix))]
        {
            fs::write(path, bytes)
        }
    }

    /// Resolve `$TMPDIR` (or the platform default) into a unique,
    /// Windows-form path in an existing directory. Shared by the process
    /// substitution materialization and the niubash#362 respawn transport so
    /// the TMPDIR resolution and existence handling live in one place.
    ///
    /// Writability probe (not just existence): a present-but-unwritable
    /// directory (Android's /tmp) must fall through to the next candidate.
    /// Probe files carry pid + counter so parallel spawns never share one.
    fn dir_usable_for_scratch(dir: &std::path::Path) -> bool {
        use std::sync::atomic::{AtomicU64, Ordering};
        static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);
        if std::fs::create_dir_all(dir).is_err() {
            return false;
        }
        let probe = dir.join(format!(
            ".rubash-write-probe-{}-{}",
            std::process::id(),
            PROBE_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let usable = std::fs::write(&probe, b"").is_ok();
        let _ = std::fs::remove_file(&probe);
        usable
    }
    fn shell_temp_path(&self, prefix: &str, suffix: &str) -> Result<PathBuf, ExecuteError> {
        let dir_value = self
            .shell_state
            .env_vars
            .get("TMPDIR")
            .cloned()
            .unwrap_or_else(safe_temp_dir_string);
        let mut dir = shell_path_to_windows(&dir_value, &self.shell_state.env_vars);
        if !Self::dir_usable_for_scratch(&dir) {
            // The configured/platform directory may exist but be
            // unwritable (Android ships an unwritable /tmp) or
            // uncreatable: fall back to the process temp dir instead of
            // failing the transport (whose only fallback is an inline
            // -c string that dies E2BIG past MAX_ARG_STRLEN —
            // background_command_with_large_function_table_runs).
            // std::env::temp_dir honors TMPDIR/TEMP/TMP first, so an
            // explicitly configured value still wins. As a last resort
            // use the shell cwd (uniquely named file, removed after the
            // child reads it) — an airtight test env may leave no temp
            // variable set at all.
            let fallback = std::env::temp_dir();
            if Self::dir_usable_for_scratch(&fallback) {
                dir = fallback;
            } else {
                // G-02: "the shell cwd" (the pre-G-02 code's last-resort
                // process cwd) is the session cwd field.
                dir = self.shell_state.cwd.clone();
            }
        }
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default();
        dir.push(format!("{prefix}-{}-{nanos}{suffix}", std::process::id()));
        Ok(dir)
    }

    pub(in crate::executor) fn write_process_substitution_temp(
        &self,
        output: &str,
    ) -> Result<PathBuf, ExecuteError> {
        self.write_process_substitution_temp_bytes(output.as_bytes())
    }

    /// Fork the rubash#1022 `$!` placeholder: a child that exits at once
    /// with the already-recorded procsub status. Only async-signal-safe
    /// work happens post-fork (`_exit`), so forking a multithreaded shell
    /// is safe — the child never touches locks, allocators, or Rust
    /// destructors (the process ends via `_exit`, not return).
    #[cfg(unix)]
    pub(in crate::executor) fn fork_procsub_placeholder(status: i32) -> Option<u32> {
        // SAFETY: the child calls only `_exit`, which is async-signal-safe;
        // no heap or lock state is consulted between fork and exit.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return None;
        }
        if pid == 0 {
            unsafe { libc::_exit(status) };
        }
        Some(pid as u32)
    }

    /// GNU subst.c:6362 process_substitute forks an asynchronous child for
    /// every process substitution; jobs.c adds that fork to the job list so
    /// `$!` expands to its pid (execute_cmd.c) and `wait $!` reports the
    /// child's exit status (procsub.tests: `cat <(exit 123); wait $!` ->
    /// 123). Rubash evaluates `<(...)` substitutions inline while
    /// materializing the containing command; the already-finished status is
    /// recorded under a forked placeholder pid (rubash#1022).
    ///
    /// The placeholder is a real child that exits at once with the recorded
    /// status: it is born a zombie, so `kill -0` and signal delivery behave
    /// exactly like GNU's just-exited procsub, while the recorded status
    /// (not the placeholder's own, though they agree) stays the source of
    /// truth for `wait` — immune to the fork/exit race. An explicit `wait`
    /// (or the bare `wait`) reaps it; output-form placeholders otherwise
    /// stay signallable across commands the way GNU's pipe-held procsub
    /// children outlive the creating command.
    pub(in crate::executor) fn register_process_substitution_status(&mut self, status: i32) -> u32 {
        const PROCSUB_SEQ_KEY: &str = "RUBASH_INTERNAL_PROCSUB_SEQ";
        let seq = self
            .shell_state
            .env_vars
            .get(PROCSUB_SEQ_KEY)
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0);
        self.shell_state
            .env_vars
            .insert(PROCSUB_SEQ_KEY.to_string(), seq.wrapping_add(1).to_string());
        #[cfg(unix)]
        let pid = match Self::fork_procsub_placeholder(status) {
            Some(pid) => {
                self.shell_state.job_table.procsub_placeholders.insert(pid);
                pid
            }
            None => self.shell_pid.wrapping_add(0x4000_0000).wrapping_add(seq),
        };
        // Without fork (non-unix) or when the fork fails, keep the previous
        // synthetic pid in the dedicated high range that cannot collide with
        // a real OS child pid; it carries the status for `wait` exactly as
        // before, only without signal reachability.
        #[cfg(not(unix))]
        let pid = self.shell_pid.wrapping_add(0x4000_0000).wrapping_add(seq);
        self.shell_state
            .job_table
            .completed_statuses
            .insert(pid, status);
        self.shell_state.last_background_pid = Some(pid);
        // rubash#2560: a placeholder is still the most recent
        // procsub child (GNU last_procsub_child); its status is
        // already recorded, so the bare-wait tail finds nothing to
        // block on and the placeholder sweep settles it.
        self.shell_state.last_procsub_pid = Some(pid);
        pid
    }

    pub(in crate::executor) fn write_process_substitution_temp_bytes(
        &self,
        output: &[u8],
    ) -> Result<PathBuf, ExecuteError> {
        let path = self.process_substitution_temp_path()?;
        fs::write(&path, output)?;
        // rubash#3875: same carrier hygiene as
        // empty_process_substitution_temp - the shell's own
        // scratch keeps owner read/write regardless of umask.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        // subst.c:7143 command_substitute — the `<(cmd)` word names a
        // pipe-like stream: every open shares one offset that drains on
        // read. The temp file is only the argv carrier for external
        // children; in-shell opens must consult the registered stream
        // instead (procsub.tests count_lines: `wc -l < $1` x5 ->
        // 1,0,0,0,0).
        self.shell_state.procsub_streams.borrow_mut().insert(
            path.clone(),
            Rc::new(RefCell::new(crate::shell::state::ProcSubStream {
                data: output.to_vec(),
                offset: 0,
                timing: None,
            })),
        );
        Ok(path)
    }

    /// Serve the remaining bytes of a process-substitution stream opened
    /// through its temp-path carrier, advancing the shared offset to EOF
    /// (GNU: the word is a `/dev/fd/N` pipe dup — redir.c:1183
    /// open_redir_file hands every consumer the same draining stream).
    /// Returns `None` when `path` is not a registered substitution.
    fn procsub_stream_key(&self, path: &std::path::Path) -> Option<PathBuf> {
        let streams = self.shell_state.procsub_streams.borrow();
        if streams.contains_key(path) {
            return Some(path.to_path_buf());
        }
        let canon = path.canonicalize().ok()?;
        streams
            .keys()
            .find(|key| key.canonicalize().ok().as_deref() == Some(canon.as_path()))
            .cloned()
    }

    pub(in crate::executor) fn procsub_stream_take(
        &self,
        path: &std::path::Path,
    ) -> Option<Vec<u8>> {
        self.procsub_stream_take_timed(path)
            .map(|(rest, _timing, _base)| rest)
    }

    /// rubash#1141: `procsub_stream_take` plus the stream's production
    /// schedule and the offset the returned bytes start at, so a timed
    /// consumer can judge the records it serves from the drained bytes.
    pub(in crate::executor) fn procsub_stream_take_timed(
        &self,
        path: &std::path::Path,
    ) -> Option<(Vec<u8>, Option<super::timed_input::SharedTimedInput>, usize)> {
        let key = self.procsub_stream_key(path)?;
        let stream = self.shell_state.procsub_streams.borrow().get(&key)?.clone();
        let mut stream = stream.borrow_mut();
        let base = stream.offset;
        let rest = stream.data[stream.offset..].to_vec();
        stream.offset = stream.data.len();
        Some((rest, stream.timing.clone(), base))
    }

    /// rubash#1141: snapshot of a registered stream (bytes, shared
    /// offset, production schedule) without draining it — the fd-0
    /// binding for a compound `< <(...)` redirect serves the stream
    /// through an fd-table endpoint and writes the consumed offset
    /// back on restore.
    pub(in crate::executor) fn procsub_stream_lookup(
        &self,
        path: &std::path::Path,
    ) -> Option<(Vec<u8>, usize, Option<super::timed_input::SharedTimedInput>)> {
        let key = self.procsub_stream_key(path)?;
        let stream = self.shell_state.procsub_streams.borrow().get(&key)?.clone();
        let stream = stream.borrow();
        Some((stream.data.clone(), stream.offset, stream.timing.clone()))
    }

    /// rubash#1141: write back a stream's shared offset (fd-0 binding
    /// restore — see procsub_stream_lookup).
    pub(in crate::executor) fn procsub_stream_set_offset(
        &self,
        path: &std::path::Path,
        offset: usize,
    ) {
        if let Some(key) = self.procsub_stream_key(path) {
            if let Some(stream) = self.shell_state.procsub_streams.borrow().get(&key) {
                stream.borrow_mut().offset = offset;
            }
        }
    }

    /// rubash#1141: attach a substitution body's production schedule to
    /// its registered stream (the temp file is written before the
    /// schedule is attached — see materialize_process_substitution_word).
    pub(in crate::executor) fn procsub_stream_set_timing(
        &self,
        path: &std::path::Path,
        timing: Option<super::timed_input::SharedTimedInput>,
    ) {
        if let Some(key) = self.procsub_stream_key(path) {
            if let Some(stream) = self.shell_state.procsub_streams.borrow().get(&key) {
                stream.borrow_mut().timing = timing;
            }
        }
    }

    pub(in crate::executor) fn virtual_fd_stdin_remaining_bytes(&self, fd: u32) -> Option<Vec<u8>> {
        match self.fd_table.materialize_for_child().remove(&fd)?.read? {
            MaterializedRead::Bytes(input) => Some(input),
            MaterializedRead::InheritedProcessStdin => None,
            _ => None,
        }
    }

    pub(in crate::executor) fn virtual_fd_stdin_remaining(&self, fd: u32) -> Option<String> {
        self.virtual_fd_stdin_remaining_bytes(fd)
            .map(|bytes| crate::executor::substitution_metadata::bytes_to_shell_text(&bytes))
    }

    fn virtual_fd_stdin_len(&self, fd: u32) -> String {
        if let Some((input, _)) = self.fd_table.input_snapshot_bytes(fd) {
            return input.len().to_string();
        }
        "0".to_string()
    }

    pub(in crate::executor) fn external_fd_heredoc_input(
        &mut self,
        cmd: &CommandNode,
        fd: u32,
    ) -> Option<String> {
        let redirect = cmd
            .heredoc_redirects
            .iter()
            .rev()
            .find(|redirect| redirect.fd == Some(fd))?;
        if redirect.body_carrier.is_none() {
            redirect.body.as_ref()?;
        }
        Some(self.expand_heredoc_redirect_text(redirect))
    }
}

/// stdin for a child whose fd 0 is closed (rubash#1102): GNU leaves the
/// descriptor closed in the forked child, so its reads fail EBADF instead
/// of reporting EOF (coreutils: `cat: -: Bad file descriptor`, exit 1).
/// A write-only /dev/null reproduces that observable contract on Unix —
/// read(2) on a write-only descriptor fails EBADF. Elsewhere fall back to
/// the plain null device (EOF).
pub(in crate::executor) fn closed_stdin() -> Stdio {
    #[cfg(unix)]
    {
        if let Ok(file) = OpenOptions::new().write(true).open("/dev/null") {
            return Stdio::from(file);
        }
    }
    Stdio::null()
}

fn sync_ordered_redirect_targets(command: &mut CommandNode) {
    for redirect in &mut command.redirects {
        if !redirect.target.starts_with(">(") {
            continue;
        }
        let source = if redirect.fd.unwrap_or(1) == 2 {
            command
                .redirect_err_append
                .as_deref()
                .or(command.redirect_err.as_deref())
        } else {
            command
                .redirect_out
                .as_deref()
                .or(command.append.as_deref())
        };
        if let Some(source) = source {
            redirect.target = source.target.clone();
            redirect.target_metadata = source.target_metadata.clone();
        }
    }
}

// The "raw word carries an unquoted process substitution" scan lives
// solely in the parser (crate::parser::
// raw_word_has_unquoted_process_substitution); this file used to carry a
// verbatim copy of the same DFA.

#[cfg(test)]
mod respawn_state_spill_tests {
    use super::Executor;

    fn entry(key: &str, value_len: usize) -> (String, String) {
        (key.to_string(), "v".repeat(value_len))
    }

    #[test]
    fn small_entries_stay_inline() {
        let executor = Executor::new();
        let entries = vec![entry("A", 10), entry("B", 100)];
        let (kept, file) = executor.spill_respawn_env_entries(entries.clone(), 100);
        assert_eq!(kept, entries);
        assert!(file.is_none());
    }

    #[test]
    fn oversized_entry_rides_the_state_file() {
        let executor = Executor::new();
        let entries = vec![entry("SMALL", 10), entry("HUGE", 200_000)];
        let (kept, file) = executor.spill_respawn_env_entries(entries, 100);
        let path = file.expect("a state file must be written");
        assert_eq!(kept.len(), 2, "small entry + pointer: {kept:?}");
        assert_eq!(kept[0].0, "SMALL");
        assert_eq!(
            kept[1].0,
            crate::invocation::RESPAWN_STATE_FILE_ENV_KEY,
            "the pointer is appended last"
        );
        let bytes = std::fs::read(&path).expect("state file readable");
        let _ = std::fs::remove_file(&path);
        let decoded =
            crate::invocation::decode_respawn_state_entries(&bytes).expect("state file decodes");
        assert_eq!(decoded, vec![entry("HUGE", 200_000)]);
    }

    #[test]
    fn transport_files_are_owner_only() {
        // rubash#4442: respawn transport files must be readable by
        // the respawned child even under a session umask that strips
        // the read bits (the modernish harness runs `umask 777`, and
        // background jobs silently ran an empty `-c`). The writer
        // pins owner-only permissions explicitly instead of relying
        // on the umask-masked creation mode.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let executor = Executor::new();
            let entries = vec![entry("HUGE", 200_000)];
            let (_kept, file) = executor.spill_respawn_env_entries(entries, 100);
            let path = file.expect("a state file must be written");
            let mode = std::fs::metadata(&path)
                .expect("state file metadata")
                .permissions()
                .mode()
                & 0o777;
            let _ = std::fs::remove_file(&path);
            assert_eq!(mode, 0o600, "state transport file is owner-only");
        }
    }

    #[test]
    fn aggregate_budget_spills_largest_first() {
        let executor = Executor::new();
        // 300 entries of ~7 KiB each: none crosses the per-entry
        // limit, but together they cross the aggregate budget.
        let entries: Vec<(String, String)> = (0..300)
            .map(|i| (format!("K{i:03}"), "v".repeat(7000)))
            .collect();
        let (kept, file) = executor.spill_respawn_env_entries(entries, 0);
        let path = file.expect("a state file must be written");
        let inline: usize = kept.iter().map(|(k, v)| k.len() + v.len() + 2).sum();
        assert!(
            inline <= (1 << 20),
            "inline env stays within the aggregate budget: {inline}"
        );
        let bytes = std::fs::read(&path).expect("state file readable");
        let _ = std::fs::remove_file(&path);
        let decoded =
            crate::invocation::decode_respawn_state_entries(&bytes).expect("state file decodes");
        assert_eq!(kept.len() - 1 + decoded.len(), 300, "no entry is lost");
    }

    // rubash#4127: on Windows the std Command environment block keys
    // entries case-insensitively, so a later case-variant of an
    // earlier key must ride the state file instead of collapsing
    // into the earlier spelling's block entry.
    #[cfg(windows)]
    #[test]
    fn case_colliding_entries_ride_the_state_file_on_windows() {
        let executor = Executor::new();
        let entries = vec![
            ("V".to_string(), "upper".to_string()),
            ("v".to_string(), "lower".to_string()),
            ("FOO".to_string(), "1".to_string()),
        ];
        let (kept, file) = executor.spill_respawn_env_entries(entries, 0);
        let path = file.expect("a state file must be written");
        assert_eq!(kept.len(), 3, "first spelling + FOO + pointer: {kept:?}");
        assert_eq!(kept[0], ("V".to_string(), "upper".to_string()));
        assert_eq!(kept[1].0, "FOO");
        assert_eq!(
            kept[2].0,
            crate::invocation::RESPAWN_STATE_FILE_ENV_KEY,
            "the pointer is appended last"
        );
        let bytes = std::fs::read(&path).expect("state file readable");
        let _ = std::fs::remove_file(&path);
        let decoded =
            crate::invocation::decode_respawn_state_entries(&bytes).expect("state file decodes");
        assert_eq!(decoded, vec![("v".to_string(), "lower".to_string())]);
    }

    // rubash#4127: exact duplicates are NOT collisions — the block's
    // last-writer collapse already matches shell semantics for them,
    // so they stay inline and no state file is minted.
    #[cfg(windows)]
    #[test]
    fn exact_duplicates_stay_inline_on_windows() {
        let executor = Executor::new();
        let entries = vec![entry("A", 10), entry("A", 20)];
        let (kept, file) = executor.spill_respawn_env_entries(entries.clone(), 0);
        assert_eq!(kept, entries);
        assert!(file.is_none());
    }

    #[test]
    fn stale_pointer_is_dropped_not_carried() {
        let executor = Executor::new();
        let entries = vec![
            (
                crate::invocation::RESPAWN_STATE_FILE_ENV_KEY.to_string(),
                "/planted/path".to_string(),
            ),
            entry("A", 10),
        ];
        let (kept, file) = executor.spill_respawn_env_entries(entries, 0);
        assert!(file.is_none());
        assert_eq!(kept, vec![entry("A", 10)]);
    }
}
