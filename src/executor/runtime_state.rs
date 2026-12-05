use std::cell::Cell;

use super::{read_helpers, timed_input};

/// Transient state owned by one `read` builtin acquisition, plus the
/// staged-input timing shared with pipeline/input consumers.
#[derive(Debug, Default)]
pub(in crate::executor) struct ReadRuntimeState {
    /// builtins/read.def read_timeout: absolute deadline for `read -t N`
    /// (and the TMOUT default). Set only while a `read` builtin call is
    /// active; consulted by the genuinely blocking endpoints (inherited
    /// process stdin, coproc pipes) — buffered endpoints never wait.
    pub(in crate::executor) read_deadline: Option<std::time::Instant>,
    /// A bounded read expired mid-line: GNU assigns the partial input and
    /// returns 128+SIGALRM=142 (read.def:539-562 `goto assign_vars`).
    pub(in crate::executor) read_timed_out: bool,
    /// rubash#1250: an untrapped SIGINT aborted a blocking `read` — the
    /// ForegroundBuiltinSigintGuard routed it to the pending-signal
    /// mailbox and the read loop's slice poll consumed it. GNU read.def:
    /// the interrupted read assigns NOTHING and returns 128+SIGINT.
    /// Reset by arm_read_deadline at every `read` entry.
    pub(in crate::executor) read_interrupted_signal: Option<i32>,
    /// True while a `read` input acquisition holds the foreground
    /// SIGINT guard (external_inner::ForegroundBuiltinSigintGuard), so
    /// the blocking read loops know their slice polls may consume an
    /// untrapped SIGINT from the mailbox.
    pub(in crate::executor) read_sigint_guard_armed: bool,
    /// GNU read.def:949 `retval = eof ? EXECUTION_FAILURE : SUCCESS`: the
    /// record read exhausted its input before the delimiter (`read -d ''`
    /// over a NUL-free stream, `read v` without a trailing newline). The
    /// partial record is still assigned; only the status becomes 1. Merged
    /// with the fd-table copy by `take_read_eof_no_delimiter`.
    pub(in crate::executor) read_eof_no_delimiter: bool,
    /// niubash#684: the armed inherited-stdin transport read fd 0 itself
    /// and hit a genuine EOF (zero-length read) with no record to serve.
    /// GNU builtin_read reads exactly ONE descriptor
    /// (builtins/read.def:294) and a zread EOF ends the builtin
    /// (read.def:767 `eof = 1`; :949 `retval = eof ? EXECUTION_FAILURE`)
    /// — EOF is a verdict, not a "try the next transport" signal. The
    /// read builtin's None cascade consults this flag so an EOF on the
    /// process stdin is never re-asked of a second blocking reader
    /// (which swallowed the EOF and consumed the NEXT input line as the
    /// record). Reset beside read_eof_no_delimiter at every acquisition;
    /// set only by read_inherited_process_stdin's EOF-with-nothing
    /// return, never by a timeout/interrupt break.
    pub(in crate::executor) read_process_stdin_eof: bool,
    /// rubash#3944: the `-d` option word's FIRST RAW BYTE (read.def:385
    /// `delim = (unsigned char)*list_optarg`). The delimiter char widened
    /// from a byte word (`-d $'\351'`, `-d $'\377'`) is indistinguishable
    /// from the same typed Latin-1 character, whose UTF-8 encoding starts
    /// with a DIFFERENT byte — the record scanners key on the word's byte,
    /// never on the char's encoding. `None` unless `-d` was given (a
    /// fresh `read` clears it beside the `delimiter` init).
    pub(in crate::executor) read_delim_word_byte: Option<u8>,
    /// rubash#2339: `read -e`/`-E` was given (builtins/read.def:321-328:
    /// both set `edit`; -E adds bash's completion flavor). Derived from
    /// the option words in execute_read beside the `silent` derivation
    /// and consulted by the editor hook in read_input_for_command_inner:
    /// the editor engages only when the read descriptor is a real
    /// terminal, mirroring read.def:489-497 (on a non-terminal, edit is
    /// cleared and the plain scanner runs).
    pub(in crate::executor) read_edit_armed: bool,
    /// The `-i` text for the armed editor (read.def:334 itext, inserted
    /// by edit_line's startup hook). Captured in execute_read BEFORE
    /// the legacy `initial_text = None` discipline, which the plain
    /// scanner paths must keep: without an editor the text never
    /// reaches the variable (rubash#270).
    pub(in crate::executor) read_edit_initial_text: Option<String>,
    /// The expanded `-p` prompt for the armed editor's repaints
    /// (edit_line receives the prompt, read.def:697; when editing, the
    /// prompt is the editor's to show — read.def:670 prints it directly
    /// only when edit == 0).
    pub(in crate::executor) read_edit_prompt: Option<String>,
    /// rubash#1141: production timing of the input currently staged on
    /// FUNCTION_STDIN (a pipeline stage's captured producer output), so
    /// `read`/`select` can judge an armed deadline against the stream's
    /// real arrival schedule instead of its materialization instant.
    /// Installed/restored by the sequential pipeline driver alongside
    /// the FUNCTION_STDIN pair; substitution clones inherit it (their
    /// reads draw on the same stream). See timed_input.rs.
    pub(in crate::executor) timed_stdin: Option<timed_input::SharedTimedInput>,
}

/// Transient state owned by pipeline dispatch and stage stream routing.
///
/// None of this is shell semantic state: fork copies start empty unless a
/// constructor explicitly documents otherwise.
#[derive(Debug, Default)]
pub(in crate::executor) struct PipelineRuntimeState {
    /// GNU parse.y builds `time` [`!`] pipeline — the timing and the
    /// inversion bind to the WHOLE pipeline (execute_cmd.c
    /// execute_pipeline under CMD_TIMED). Rubash's compound parse parks
    /// the TimeCommand on pipeline element 0 instead; while the pipeline
    /// executor runs that element it raises this flag so the stage
    /// executor defers both effects to pipeline scope (rubash#1263).
    pub(in crate::executor) defer_stage_time_report: bool,
    /// A deferred time report's (start, posix_format), stashed by the
    /// stage executor for the pipeline executor (rubash#1263).
    pub(in crate::executor) pending_stage_time_report:
        Option<(read_helpers::TimeCommandStart, bool)>,
    /// GNU execute_cmd.c execute_pipeline gives the first pipeline element
    /// the shell's own fd 0: the shared open-file cursor advances only by
    /// what the element actually read. Stage helpers run on subshell clones
    /// or real child processes, so the measured consumption is reported back
    /// through this cell and folded into FUNCTION_STDIN_OFFSET by the
    /// pipeline driver (initial_pipeline_input must not eagerly drain).
    pub(in crate::executor) pipeline_stdin_consumed: Cell<Option<usize>>,
    /// Set by a sequential pipeline stage that wired the child's fd 1/fd 2
    /// DIRECTLY onto their ordered targets (both fds sharing one open file
    /// description — `>f 2>&1`, `>f |&`): the driver then skips
    /// route_pipeline_stage_streams for the stage, because the routing
    /// walk re-opens `>f` and would truncate the bytes the child already
    /// wrote live through the shared description (niubash#144).
    pub(in crate::executor) pipeline_stage_fds_pre_wired: Cell<bool>,
    /// rubash#2293: payloads a sequential pipeline stage's numbered
    /// output dups wrote into their own carrier pipes — a dup of fd 1
    /// or 2 whose source slot a later list entry rebinds (`3>&1
    /// 1>f.txt`) keeps the stage channel, which the child's single
    /// per-slot capture cannot represent (the routing walk places
    /// that capture whole at the source's FINAL target). The stage
    /// spawner drains the carriers and stashes the payloads here,
    /// keyed by the dup's target fd; route_pipeline_stage_streams
    /// takes the stash and places each payload at the target the
    /// ordered walk resolved for that fd at its own position.
    pub(in crate::executor) stage_dup_channel_payloads: std::cell::RefCell<Vec<(u32, String)>>,
    /// rubash#3324: ordered (fd, text) chunks a sequential pipeline
    /// stage's inline arm produced (trap/printf via OrderedOutputLog).
    /// The stage result is a (stdout_text, stderr_text) split, which
    /// cannot represent the production order across the two streams,
    /// so an arm that writes both streams records its chunks here and
    /// route_pipeline_stage_streams takes the log and interleaves
    /// them when both streams resolve to the same target (`2>&1`,
    /// `1>&2`, `>f 2>&1`). The dispatcher clears it at the start of
    /// every stage so a stale log can never leak into the next
    /// stage's routing; the route takes it exactly once.
    /// rubash#3453: the u32 is the rendering pass the chunk belongs to
    /// (printf.def:819's ferror abort is pass-granular; non-printf
    /// producers tag pass 0).
    pub(in crate::executor) pipeline_stage_ordered_chunks:
        std::cell::RefCell<Option<Vec<(u8, String, u32)>>>,
    /// rubash#1454: set by the sequential pipeline driver around the LAST
    /// stage's dispatch only. The stage spawner may then hand an external
    /// final member the shell's own stdout (Stdio::inherit) instead of a
    /// capture pipe when final_member_stdout_streams_to_host agrees —
    /// GNU execute_cmd.c:2620 leaves the rightmost element's fd 1 on the
    /// shell's stdout, so a pager there sees the terminal. Non-final
    /// stages never observe this flag: their fd 1 is the inter-member
    /// pipe whose payload the driver routes onward.
    pub(in crate::executor) pipeline_final_stage: Cell<bool>,
    /// rubash#1342: set on the throwaway subshell clone in
    /// execute_builtin_pipeline_stage, whose stage command the pipeline
    /// driver already traced (execute_pipeline_stage_inner prints every
    /// element's line once, execute_cmd.c:4649). The clone's re-dispatch
    /// through execute_command would print the same line a second time
    /// for every builtin routed there (set/export/declare/umask/...),
    /// while inline stage arms never re-dispatch and traced once. The
    /// dispatch trace site consumes the flag (replace(false)) so exactly
    /// one trace — the driver's — survives; nested commands inside the
    /// builtin (an eval body, say) trace normally.
    pub(in crate::executor) pipeline_stage_pre_traced: Cell<bool>,
    /// Set by `restricted_command_error` when a sequential pipeline stage is
    /// refused (#804): the driver then skips `route_pipeline_stage_streams`
    /// for the stage, because the routing walk would OPEN the refused
    /// redirect's target (`>& f`) and materialize the very file the
    /// restricted shell must never create — GNU refuses the member inside
    /// its subshell before do_redirections, so nothing opens.
    pub(in crate::executor) pipeline_stage_restricted_refused: Cell<bool>,
    /// rubash#3499: set by the stage wrapper's bad-substitution harvest:
    /// a bad substitution in the element's words DISCARDs the element
    /// (subst.c:10277-10288), and GNU runs expand_words before
    /// do_redirections, so the element's redirects never apply — the
    /// driver then skips `route_pipeline_stage_streams` for the stage,
    /// because the routing walk would OPEN the `>file` target and
    /// materialize the very file the discarded element must never
    /// create. Same shape as `pipeline_stage_restricted_refused` above.
    pub(in crate::executor) pipeline_stage_bad_substitution_discarded: Cell<bool>,
    /// rubash#4305/#4311/#4312/#4313: one-shot per-stage memo of expanded
    /// element words, keyed by (word index, cooked word, raw word). GNU
    /// execute_simple_command expands every word once (execute_cmd.c:4617
    /// before do_redirections at :5518), so the stage must never run a
    /// command substitution twice for the same word while the preflight,
    /// the inline arms and the routed spawner all consult the expansion.
    /// Armed for one stage dispatch and restored afterwards.
    pub(in crate::executor) pipeline_stage_word_memo: std::cell::RefCell<
        Option<std::collections::HashMap<(usize, String, Option<String>), Vec<String>>>,
    >,
    /// rubash#4310: true while the pipeline driver's speculative admission
    /// expansion added the +1 errexit suppression level. A resolved function
    /// stage inherits the pipeline's actual suppression depth, so the extra
    /// level the probe added is undone before the body runs.
    pub(in crate::executor) pipeline_stage_added_errexit_suppression: Cell<bool>,
    /// niubash#345: while a shell-side pipeline producer (compound `while`/
    /// `for`/`until`, ...) streams its fd 1 into the NEXT stage's OS pipe
    /// instead of the in-memory capture. Set by
    /// `execute_shell_writer_pipeline` around the producing stage; inherited
    /// by the stage's subshell (command_substitution_executor). Default fd-1
    /// writes go to this raw handle; a broken pipe (the downstream consumer
    /// exited) terminates the producing stage with the SIGPIPE status (141)
    /// so an unbounded shell-side writer stops exactly like GNU's
    /// SIGPIPE-killed pipeline element, instead of buffering forever.
    pub(in crate::executor) pipeline_stdout_stream: Option<crate::fd::HANDLE>,
    /// rubash#761: while a shell-side pipeline CONSUMER (a builtin tail such
    /// as `true`/`:`/`read`/`echo`) reads the NEXT upstream external
    /// producer's stream from a real OS pipe instead of the in-memory
    /// FUNCTION_STDIN mirror. Set by
    /// `execute_external_prefix_streaming_tail` around the consuming stage;
    /// the stage's readers (`read`, ...) then pull fd 0 = this raw pipe
    /// handle, so an unbounded producer (`yes`, ...) is closed/terminated the
    /// moment the consumer stops reading, exactly like GNU's forked element
    /// whose read end closes when the rightmost command exits. Without it the
    /// sequential loop materialized the producer's whole stream and never
    /// reached the consumer (`yes | true` drained into RAM forever).
    /// Mirrors `pipeline_stdout_stream` for the consumer side.
    pub(in crate::executor) pipeline_stdin_stream: Option<crate::fd::HANDLE>,
    /// rubash#2483: while a concurrent pipeline driver (the shell-writer
    /// path, the streaming sandwich) runs a shell-side stage whose fd 2
    /// disposition is the ambient live stderr, the function/compound stage
    /// funnels leave the stage clone's stderr UNCAPTURED, so the body's
    /// diagnostics write the live descriptor as produced — GNU forks the
    /// element with the shell's own fd 2 (execute_cmd.c:2620
    /// execute_pipeline), so its writes land in real time alongside the
    /// other elements' streams. The default (captured) mode assembles the
    /// stage's stderr into its result and the driver emits it only when
    /// the stage completes, which reorders it against every stream the
    /// stage was supposed to interleave with. Set/restored by the driver
    /// around the stage call; never set for a stage whose own redirects
    /// claim fd 2, nor while an enclosing stderr capture is armed.
    pub(in crate::executor) pipeline_stage_stderr_live: bool,
    /// rubash#2693: the just-finished stage's stdin feed ended on a
    /// broken pipe — the consumer closed the inter-member pipe early.
    /// In GNU the feed's bytes are the PREVIOUS element's own writes:
    /// a producer whose consumer goes away dies by SIGPIPE
    /// (execute_cmd.c:1670 reset_signal_handlers leaves it SIG_DFL)
    /// and reports 141, never the completed status the emulation
    /// recorded. The stage's writer thread sets the flag; the pipeline
    /// driver consumes it to rewrite the preceding status. Set only by
    /// a feed carrying an upstream stage's output (never a stage-0
    /// heredoc/FUNCTION_STDIN payload — the flag lands on
    /// `statuses[..]`, which stage 0's feed predates).
    pub(in crate::executor) pipeline_stage_feed_sigpipe: Cell<bool>,
    /// rubash#3091: the stage just executed was a member that died
    /// without running (command lookup miss, exec classification, or
    /// a failed spawn — GNU's forked child reporting shell_execve's
    /// verdict and exiting 126/127). Its inter-member pipe read end
    /// was closed before the upstream element wrote, so the stage
    /// loop's producer-SIGPIPE verdict applies the dead-reader
    /// branch: any produced payload dies on EPIPE unless the
    /// producer was an in-process simple builtin whose write beat
    /// the dead child's exit.
    pub(in crate::executor) pipeline_stage_spawn_dead: Cell<bool>,
}
