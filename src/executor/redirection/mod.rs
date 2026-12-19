//! redirection module.
//!
//! GNU Bash source ownership:

mod buffered_output;
mod output_open;
mod stage_streams;
mod validate;

use buffered_output::{
    builtin_output_write_is_unchecked, is_broken_pipe_output_error, is_closed_output_error,
};

// - redir.c
// - redir.h

use super::*;

/// How a redirect-list rejection classifies, decided by the walker and
/// consumed by the dispatch sites (rubash#535).
/// rubash#1930: mask the parts of a RAW redirect target the nounset
/// gate must not judge: single-quoted spans (and `$'...'`) carry no
/// expansion at all, and a backslash-escaped character is literal —
/// GNU's check rides the real expansion (redir.c:298
/// redirection_expand -> expand_words_no_vars), where those bytes
/// never produce a parameter reference. The gate scans the raw target
/// text (the word faces present carrier-encoded text instead), so
/// present the same contract here: quoted spans collapse to one
/// space, escaped characters are neutralized, and substitution units
/// (`$(...)`, `${...}`, backticks) pass through verbatim — the
/// scanner owns their interiors. Double-quoted spans stay live: a
/// `$name` inside them IS a parent reference the gate must judge.
pub(in crate::executor) fn mask_redirect_target_quoted_spans(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut masked = String::with_capacity(raw.len());
    let mut i = 0usize;
    let mut single = false;
    let mut double = false;
    // Consume a quoted span starting at the opening quote chars[i],
    // appending the single replacement space. Returns the index just
    // past the closing quote (or the end of input).
    fn quoted_span_end(chars: &[char], mut i: usize) -> usize {
        i += 1;
        while i < chars.len() && chars[i] != '\'' {
            i += 1;
        }
        i.saturating_add(1).min(chars.len())
    }
    while i < chars.len() {
        let ch = chars[i];
        if single {
            if ch == '\'' {
                single = false;
            }
            i += 1;
            continue;
        }
        if ch == '\\' {
            // Escaped character: literal in both the bare and the
            // double-quoted state (in double quotes only before
            // $ ` " \ — before anything else the backslash itself is
            // literal and the next character keeps its own meaning,
            // which for the scanner only matters for those four).
            let escapable = !double || matches!(chars.get(i + 1), Some('$' | '`' | '"' | '\\'));
            if escapable && i + 1 < chars.len() {
                masked.push(' ');
                masked.push(' ');
                i += 2;
            } else {
                masked.push(ch);
                i += 1;
            }
            continue;
        }
        if double {
            match ch {
                '"' => {
                    double = false;
                    masked.push(ch);
                    i += 1;
                }
                '$' if chars.get(i + 1) == Some(&'(') => {
                    if let Some(end) =
                        crate::lexer::skip_parenthesized_unit_corrected(&chars, i + 1)
                    {
                        masked.extend(chars[i..end].iter());
                        i = end;
                    } else {
                        masked.push(ch);
                        i += 1;
                    }
                }
                '$' if chars.get(i + 1) == Some(&'{') => {
                    let rest: String = chars[i + 2..].iter().collect();
                    if let Some(end) = super::parameter_ops::matching_parameter_brace(&rest) {
                        masked.extend(chars[i..i + 2 + end + 1].iter());
                        i += 2 + end + 1;
                    } else {
                        masked.push(ch);
                        i += 1;
                    }
                }
                '`' => {
                    masked.push(ch);
                    i += 1;
                    while i < chars.len() {
                        let bt = chars[i];
                        masked.push(bt);
                        i += 1;
                        if bt == '\\' && i < chars.len() {
                            masked.push(chars[i]);
                            i += 1;
                            continue;
                        }
                        if bt == '`' {
                            break;
                        }
                    }
                }
                _ => {
                    masked.push(ch);
                    i += 1;
                }
            }
            continue;
        }
        match ch {
            '\'' => {
                masked.push(' ');
                single = true;
                i += 1;
            }
            '"' => {
                double = true;
                masked.push(ch);
                i += 1;
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                // $'...': ANSI-C quoting — no parameter expansion
                // inside, so the span masks like a single-quoted one.
                masked.push('$');
                masked.push(' ');
                i = quoted_span_end(&chars, i + 1);
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                if let Some(end) = crate::lexer::skip_parenthesized_unit_corrected(&chars, i + 1) {
                    masked.extend(chars[i..end].iter());
                    i = end;
                } else {
                    masked.push(ch);
                    i += 1;
                }
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                let rest: String = chars[i + 2..].iter().collect();
                if let Some(end) = super::parameter_ops::matching_parameter_brace(&rest) {
                    masked.extend(chars[i..i + 2 + end + 1].iter());
                    i += 2 + end + 1;
                } else {
                    masked.push(ch);
                    i += 1;
                }
            }
            '`' => {
                masked.push(ch);
                i += 1;
                while i < chars.len() {
                    let bt = chars[i];
                    masked.push(bt);
                    i += 1;
                    if bt == '\\' && i < chars.len() {
                        masked.push(chars[i]);
                        i += 1;
                        continue;
                    }
                    if bt == '`' {
                        break;
                    }
                }
            }
            _ => {
                masked.push(ch);
                i += 1;
            }
        }
    }
    masked
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::executor) enum RedirectRejection {
    /// A dup/ambiguous/open failure: the command is abandoned with status 1
    /// (GNU redirection_error), the script keeps running.
    Command,
    /// An unbound variable in a redirect word: a fatal word expansion error
    /// whose containment follows the target dispatch — the main shell for
    /// builtin/function targets (the noninteractive script ends with the
    /// mode's fatal status), a forked child for external targets (the
    /// script keeps running). The diagnostic is already reported and the
    /// status already set when the walker returns this.
    FatalNounset,
    /// An arithmetic error inside a redirect target word, non-fatal class
    /// (plain evalerror): GNU evalerror jumps DISCARD — the current
    /// command's list is abandoned with status 1 and the script
    /// continues at the next line (the -c string ends instead, per the
    /// run_one_command DISCARD catch). The diagnostic is already
    /// printed at expansion time.
    ArithDiscard,
    /// The fatal class of the same error (nounset, or POSIX-mode
    /// non-interactive): GNU subst.c:4296 exp_jump_to_top_level
    /// (FORCE_EOF) — the non-interactive shell ends with the mode's
    /// fatal status. In interactive mode the same error is a DISCARD,
    /// never this variant.
    ArithFatal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::executor) enum OutputTarget {
    Stdout,
    Stderr,
    /// GNU dup2 snapshot (rubash#170): an fd_table `Stdout` endpoint on any
    /// fd OTHER than 1 means "the process stdout / active capture object as
    /// bound" — a later rebinding of fd 1 (`exec > f` inside
    /// `( ... ) 2>&1`) must NOT move it, exactly as a dup2'd descriptor
    /// keeps pointing at the original open file description. Resolves at
    /// write time to the active capture or the raw process stdout, never
    /// through the live fd_table[1].
    ProcessStdout,
    /// ProcessStdout bound to the snapshot recorded at dup time
    /// (FdTable::stdout_alias_generation): the capture generation's buffer
    /// while a NESTED command substitution owns the active slot — the pipe
    /// the fd actually holds — or `None` for the real process stdout when
    /// it was bound outside any capture (rubash#223).
    ProcessStdoutAt(Option<usize>),
    /// The stderr twin of ProcessStdout (rubash#279): GNU
    /// redir.c:237 do_redirections applies `3>&2` left to right — the dup2
    /// copies fd 2's open file description AT THAT MOMENT, so a later
    /// `2>/dev/null` in the same list never moves fd 3 (ble.sh's
    /// `... 3>&2 ... &>/dev/null` init guard prints its diagnostic through
    /// exactly this). An fd_table `Stderr` endpoint on any fd OTHER than 2
    /// means "the process stderr object as bound" and must resolve to the
    /// raw stderr channel, never through the live fd_table[2].
    ProcessStderr,
    Null,
    /// rubash#1898: a /dev/full target — GNU's open succeeds and
    /// every write fails ENOSPC, reported by the builtin through
    /// sh_chkwrite (`<name>: write error: No space left on device`).
    /// There is no Windows handle with that failure profile, so the
    /// target is its own class and the write faces produce the
    /// failure themselves.
    FullDevice,
    /// rubash#2042: a 0644-class synthetic /proc content target —
    /// GNU's open succeeds (procfs 0644) and every write fails
    /// EINVAL (`<name>: write error: Invalid argument`, same
    /// sh_chkwrite channel). Same Windows-handle ceiling as
    /// FullDevice: the target is its own class and the write faces
    /// produce the failure.
    ProcContentWrite,
    CoprocStdin(u32),
    Path(String),
    /// GNU dup2 semantics: a write endpoint carried by fd_table refers to
    /// the same open file description — writes go through the live handle
    /// at the shared offset, not a fresh append-mode reopen. `N<>file`
    /// writes at offset 0 and `1>&6` shares fd 6's offset.
    SharedFile(Rc<FileFd>),
    /// rubash#2385: the complementary end of an in-memory byte
    /// channel — the walk-level twin of
    /// `FdWriteEndpoint::PipeChannel`. A write-mode spelling open of
    /// a pipe read end whose stream the fd model materialized
    /// resolves here; flushes append to the shared queue the read
    /// endpoint serves.
    PipeChannel(PipeChannelEnd),
    Closed,
}

/// rubash#2562: what one entry of the command's OWN redirect list
/// bound an fd to, recorded by the ordered walk at the entry's list
/// position for the binding classes the output graph does not model
/// (input-side entries). GNU resolves a dup against the descriptor
/// as bound AT THE DUP'S POSITION in its single ordered walk
/// (redir.c:237 do_redirections; the dup arms of
/// do_redirection_internal, redir.c:1139-1275, require only an open
/// descriptor — direction is irrelevant to dup2, redir.c:1193).
/// OutputFdState is seeded from the AMBIENT fd table, so without
/// this record a dup whose source an earlier entry of the same
/// list bound input-side was invisible and the walk rejected it
/// with EBADF (`echo hi 9<f 10>&9`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum ListBound {
    /// An open read description (a `<` file, a heredoc body, an
    /// exotic `<>` target the walk does not open): a dup of it
    /// succeeds and clones the write-less model —
    /// OutputTarget::Closed, the same model the ambient seeding
    /// gives an entry with no write endpoint.
    ReadOnly,
    /// An open description with a walk-level write model (a `<>`
    /// plain file's shared read/write description, the null
    /// device): a dup clones this target.
    Target(OutputTarget),
    /// Closed at this walk position (a `<&-`/`>&-` entry, a dup's
    /// move source): a dup of it fails EBADF, however the ambient
    /// table describes the fd.
    Closed,
}

#[derive(Debug, Clone)]
struct OutputFdState {
    fds: HashMap<u32, OutputTarget>,
    /// rubash#2562: positional record of this walk's own list
    /// bindings for the classes `fds` does not model (see
    /// ListBound). An output-binding arm clears the fd's record
    /// (the output graph then owns the newest model); a close arm
    /// sets it to Closed so a list close dominates a still-open
    /// ambient entry.
    list_binds: HashMap<u32, ListBound>,
    saw_output_redirect: bool,
    redirect_failed: bool,
    /// Pipeline-routing mode: `OutputTarget::Stdout` stands for the pipe
    /// channel, not the process stdout. Diagnostics issued while resolving
    /// the element's redirects (a failed `>&N` dup after `2>&1`, say) are
    /// written to fd 2 — whose target may be the pipe — so writes to the
    /// Stdout target are captured here and merged into the routed pipe
    /// stream instead of escaping to real stdout.
    defer_stdout_writes: bool,
    deferred_stdout: std::cell::RefCell<Vec<u8>>,
    /// True only for the buffered-builtin route (a builtin running in
    /// THIS shell): GNU redir.c add_undo_redirect registers a move's
    /// source close for undo only when the target fd was open at apply
    /// time; when the target was closed the close is NOT undone, so
    /// `echo x 5>&3-` with fd 5 closed leaves fd 3 closed after the
    /// builtin (rubash#1235). Probe/diagnostic walks and pipeline-stage
    /// routing leave this false — their state is discarded or belongs to
    /// a child shell, so nothing may persist from them.
    persist_move_closes: bool,
    /// rubash#3991: whether this walk runs with RX_UNDOABLE, so a
    /// fixed entry's undo saves are real descriptors a later entry
    /// can dup from (see fd_walk_register_saves). True for the
    /// buffered-builtin route (the command ran in THIS shell); the
    /// fork-child walks — pipeline-stage routing, the external
    /// admission judges, the post-external drain — are RX_ACTIVE in
    /// GNU (execute_cmd.c:5522) and leave this false: no saves exist
    /// there, so a dup naming a would-be save slot fails exactly as
    /// the child's own walk fails.
    undoable_walk: bool,
    /// Speculative admission probes (pipeline_stage_stdio_targets)
    /// walk the same list only to resolve fd targets; the state is
    /// discarded and the executing path owns the failure report, so
    /// diagnostic writes through this state are muted — an unmuted
    /// probe reported a stage's failed open once speculatively and
    /// the real execution then reported it again (rubash#1844).
    diagnostics_muted: bool,
    /// Buffered-builtin route mode: a failed open is recorded in
    /// first_open_error and handed back through the ExecuteError::
    /// IoError channel (whose top-level handler renders and routes
    /// it — the route's long-standing behaviour) instead of being
    /// written through this walk state (rubash#1844).
    open_failure_via_error: bool,
    /// Pipeline-routing mode (route_pipeline_stage_streams, including
    /// the materialized-stage routing in execute_pipeline_stage): the
    /// walk runs AFTER the element executed, and the element's own
    /// setup already realized every numbered (fd > 2) binding — an
    /// external stage's child held a real descriptor
    /// (apply_external_fd_delivery) and wrote through it; an in-shell
    /// stage wrote through its installed fd-table binding. This walk
    /// only RESOLVES the ordered list so fds 1/2 — whose captures it
    /// does place — see the ordered dup resolutions. Re-opening a
    /// numbered target here (the plain arm's create/truncate
    /// validation open, the /dev/fd arm's fresh reopen) truncates the
    /// file the element just wrote and silently drops its bytes:
    /// the rubash#2255 output face (mid/last-stage `3>f` content
    /// landed, then routing re-truncated it to empty; a stage-0
    /// producer declined to this loop hit the same wall). Numbered
    /// entries therefore resolve to their target records with no
    /// filesystem open; fds 1/2 keep full apply semantics because
    /// this walk IS their realization (their opens are validated
    /// pre-run by pipeline_stage_stdio_targets and their payloads
    /// are flushed by the routing caller, never written by the
    /// element through a delivered descriptor).
    resolve_only_numbered: bool,
    /// Post-external drain mode (the same routes that set
    /// resolve_only_numbered): the bytes being routed were produced by
    /// a FOREIGN child that already executed with real descriptors.
    /// GNU never reports a foreign child's failed writes — with a
    /// closed target fd the child's own write fails inside the child
    /// (redir.c r_close_this leaves it closed) and the shell keeps the
    /// child's exit status; the sh_chkwrite verdict
    /// (builtins/common.c:320-334) folds only a BUILTIN's flush
    /// failure. A Closed target in this mode therefore DISCARDS the
    /// drained bytes silently instead of manufacturing the builtin
    /// verdict in the parent (rubash#2378).
    foreign_drain: bool,
    /// Pipeline-stage preflight mode (pipeline_stage_output_redirect_
    /// fails): the walk stands in for the element's do_redirections,
    /// which GNU runs AFTER execute_pipeline bound the element's
    /// stdio fds (fd 1 is the stage pipe). A spelling naming a stdio
    /// fd (source fd 0/1/2) is therefore judged against the stage
    /// binding — dup semantics, never a reopen of whatever the
    /// shell's ambient stdio points at — while numbered fds keep the
    /// ambient resolver judgment (rubash#2359).
    preflight_stage_stdio: bool,
    first_open_error: std::cell::RefCell<Option<(std::io::ErrorKind, String)>>,
    /// rubash#2121: dup/clone aliasing recorded by the ordered walk —
    /// alias fd → the fd whose binding it cloned (`2>&1` after
    /// `> target` records 2 → 1). GNU's `2>&1` is a dup2 of ONE open
    /// file description, so two fds aliasing the same Path binding
    /// share a single flush open; without this record the flush opened
    /// the target once per fd (a net target connected twice for
    /// `> /dev/tcp/... 2>&1`). Cleared whenever an fd is rebound to a
    /// non-clone target.
    shared_with: HashMap<u32, u32>,
    /// rubash#2121: flush-open cache keyed by the sharing ROOT fd (the
    /// fd an alias chain resolves to): the handle the first alias's
    /// flush opened, reused by every other alias of the same binding.
    /// rubash#4469: the entry carries the binding's Path string so a
    /// FIFO binding's flushes can share one open too — the path is
    /// re-verified on every lookup, so a rebind to another target
    /// opens fresh instead of reusing the stale handle.
    path_handle_cache:
        std::cell::RefCell<HashMap<u32, (String, std::rc::Rc<crate::fd::RedirectFile>)>>,
    /// rubash#3828: the walk's own opens, by redirect-list position —
    /// the FileFd each plain-file output entry opened (the SharedFile
    /// arm below). GNU opens each redirect target exactly once per
    /// entry (redir.c do_redirections); a consumer that must bind the
    /// target a second time (the external spawn, whose preflight IS
    /// this walk) takes the description from here instead of
    /// re-opening by path — a target created with a mode lacking
    /// owner-write fails the second open with EACCES although the
    /// single open succeeds. Only plain filesystem targets record
    /// here (fd-alias / synthetic / device arms keep their own
    /// opens); routing walks ignore the map (their state is
    /// discarded).
    preopened: HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
}

// Redirector side only. A {var} redirect receives a fresh descriptor.
// Own no handles or target strings here: the ordered gate below remains
// responsible for every open, diagnostic and fd-table mutation.
fn redirect_bound_fds(redirect: &Redirect) -> [Option<u32>; 2] {
    use crate::parser::RedirectKind::*;
    if redirect.fd_var.is_some() {
        return [None, None];
    }
    match redirect.kind {
        CombinedOutput | CombinedAppend => [Some(1), Some(2)],
        Input | DuplicateInput | CloseInput | HereDoc | HereString | ReadWrite => {
            [Some(redirect.fd.unwrap_or(0)), None]
        }
        Output | Append | ClobberOutput | DuplicateOutput | CloseOutput => {
            [Some(redirect.fd.unwrap_or(1)), None]
        }
        Unknown => [None, None],
    }
}

// The suffix after position i binds fd iff the last real binder has
// position > i. If there is no ordered list, the mirrors ARE the list.
fn last_redirect_binds(candidates: &[&Redirect], real_count: usize) -> HashMap<u32, usize> {
    let entries = if real_count == 0 {
        candidates
    } else {
        &candidates[..real_count]
    };
    let mut last = HashMap::new();
    for (index, redirect) in entries.iter().enumerate() {
        for fd in redirect_bound_fds(redirect).into_iter().flatten() {
            last.insert(fd, index);
        }
    }
    last
}

impl Executor {
    /// A redirect injected from an enclosing compound
    /// (GROUP_REDIRECT_INJECTED_MARK) mirrors a redirection GNU applies once
    /// to the compound's real descriptors (redir.c:767-955
    /// do_redirection_internal). When the fd table already carries an entry
    /// for that fd — the group scope's binding, or a body `exec` mutation
    /// such as `exec 1>&-` (`redir.c:1239 r_close_this`,
    /// `builtins/exec.def:132-136`) — the live `fd_table` entry is
    /// authoritative, and the leaf must never re-open the outer compound's
    /// target on top of it. Returns true when `redirect` is an injected
    /// group redirect whose descriptor already has an entry in `fd_table`.
    pub(in crate::executor) fn injected_redirect_fd_is_bound(
        &self,
        redirect: &Redirect,
        fd: u32,
    ) -> bool {
        crate::executor::support_names::is_injected_group_redirect(redirect)
            && self.fd_table.entries.contains_key(&fd)
    }

    /// RESTRICTED_SHELL scan for a COMPOUND command's own redirects (#804).
    /// GNU applies a compound's redirects before its body runs
    /// (execute_cmd.c:5606 for the builtin/function class,
    /// do_redirection_internal for the group class), so a restricted shell
    /// refuses before anything is created or spliced. Returns the full
    /// diagnostic (prefix included) for the FIRST restricted write form in
    /// parse order; the caller writes it, sets status 1 and skips the body.
    /// The ordered `redirects` list is the authority; the stdio mirror
    /// slots duplicate list entries and are deduped away. Message shapes
    /// mirror redirection_error: a `{var}>` redirector names the VARIABLE
    /// (redir.c:137-138), a command/process-substitution target reports
    /// the LITERAL word (redir.c:186-190 re-expands with
    /// W_NOCOMSUB|W_NOPROCSUB), everything else the expanded filename
    /// (redir.c:210).
    pub(in crate::executor) fn restricted_compound_redirect_error(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<Option<Vec<u8>>, ExecuteError> {
        if !self.shell_state.env_vars.shell_option_enabled("restricted") {
            return Ok(None);
        }
        let semantic_key = |redirect: &Redirect| {
            format!(
                "{:?}\x1f{}\x1f{:?}\x1f{}",
                redirect.kind, redirect.operator, redirect.fd, redirect.target
            )
        };
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut candidates: Vec<&Redirect> = Vec::new();
        for redirect in cmd.redirects.iter() {
            if seen.insert(semantic_key(redirect)) {
                candidates.push(redirect);
            }
        }
        for redirect in [
            cmd.redirect_out.as_deref(),
            cmd.append.as_deref(),
            cmd.redirect_err.as_deref(),
            cmd.redirect_err_append.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if seen.insert(semantic_key(redirect)) {
                candidates.push(redirect);
            }
        }
        for redirect in candidates {
            if !is_restricted_write_redirect(&redirect.kind)
                && !is_raw_err_and_out_redirect(redirect)
            {
                continue;
            }
            // The per-entry order lives in one place: ambiguity resolves
            // before the restricted refusal, with redirection_error's word
            // rules (redir.c:911-919 + :137-138 + :186-190).
            return Ok(Some(self.restricted_write_entry_diagnostic(redirect)?));
        }
        Ok(None)
    }

    /// rubash#4300: the verdict of an arithmetic error latched while
    /// expanding `redirect`'s target word — the arithmetic diagnostic
    /// is already printed through the fd-2 dispatch at expansion time
    /// (write_diagnostic_fd2), so the caller must not classify the
    /// failed word a second time: GNU redir.c stops after the
    /// expansion error. The verdict is the same one the argument
    /// position raises through abort_on_expansion_errors — a DISCARD
    /// for the plain evalerror class, a FORCE_EOF for the fatal
    /// class (nounset, or POSIX-mode non-interactive; in interactive
    /// mode the same error is a DISCARD, never fatal). The entry's
    /// verdict is recorded in the per-command memo so a later site
    /// for the SAME entry (the restricted diagnostic, the exec fd-var
    /// re-apply, the gate itself) still sees it after the first site
    /// consumed the latch; a command substitution's own arithmetic
    /// failure never reaches this latch (the comsub boundary
    /// snapshots and restores ShellState), so its empty result still
    /// reports `ambiguous redirect` exactly like GNU. The latch is
    /// consumed here in every class (the #3287 discipline — the site
    /// that owns the error clears it, so the latch cannot leak into
    /// the next command and discard it); the gate raises the recorded
    /// verdict, so nothing downstream needs the latch standing. The
    /// evalerror exemptions are armed either way (rubash#439 no ERR
    /// trap, rubash#1518 no errexit promotion), so the failed
    /// command reads as an arithmetic evalerror rather than a plain
    /// redirect failure. Returns the verdict when an arithmetic error
    /// is pending for this entry, None otherwise.
    pub(in crate::executor) fn redirect_target_arithmetic_error(
        &mut self,
        redirect: &Redirect,
    ) -> Option<RedirectRejection> {
        let key = Self::redirect_target_memo_key(redirect);
        if self.shell_state.arithmetic_expansion_error.get() {
            let fatal = !self.invocation_interactive()
                && (self.shell_state.arithmetic_nounset_error.get() || self.posix_mode_enabled());
            let verdict = if fatal {
                RedirectRejection::ArithFatal
            } else {
                RedirectRejection::ArithDiscard
            };
            self.redirect_target_arith_error
                .borrow_mut()
                .insert(key, verdict);
            // rubash#439: an expansion error, not a failed command.
            self.command_expansion_failed.set(true);
            // rubash#1518: the arithmetic evalerror class — the
            // reader's errexit promotion skips it.
            self.evalerror_arith_pending.set(true);
            self.shell_state.arithmetic_expansion_error.set(false);
            self.shell_state.arithmetic_fatal_error.set(false);
            self.shell_state.arithmetic_nonfatal_error.set(false);
            return Some(verdict);
        }
        self.redirect_target_arith_error.borrow().get(&key).copied()
    }

    /// rubash#4303: the [`ExecuteError`] form of the verdict above —
    /// the compound prepare arms and the compound binder raise it
    /// directly (the simple-command gate converts through its own
    /// rejection channel; same values, same classes: a plain
    /// evalerror DISCARDs the command's list at status 1, the fatal
    /// class ends the non-interactive shell with the mode's fatal
    /// status).
    pub(in crate::executor) fn redirect_target_arithmetic_error_as_execute_error(
        &mut self,
        redirect: &Redirect,
    ) -> Option<ExecuteError> {
        self.redirect_target_arithmetic_error(redirect)
            .map(|verdict| {
                if verdict == RedirectRejection::ArithFatal {
                    ExecuteError::ExitCode(self.expansion_fatal_status())
                } else {
                    ExecuteError::ExpansionFailure(1)
                }
            })
    }

    /// GNU redir.c:911-919 for ONE restricted-write entry: ambiguity
    /// resolves BEFORE the restricted refusal — redirection_expand yields
    /// zero fields without an anchored quoted span, or more than one
    /// field, and the entry reports `{raw}: ambiguous redirect` (a
    /// varassign entry reports under the VARIABLE name, redir.c:137-138).
    /// The expansion side effects GNU would have run stay run. Returns the
    /// full diagnostic (prefix included) for the caller to route and to
    /// skip the command with.
    pub(in crate::executor) fn restricted_write_entry_diagnostic(
        &mut self,
        redirect: &Redirect,
    ) -> Result<Vec<u8>, ExecuteError> {
        let var_name = redirect.fd_var.as_deref().unwrap_or_default();
        let target = self.expand_redirect_target(redirect);
        // rubash#4300: an arithmetic error inside this word was already
        // reported at expansion time; GNU redir.c:911-919 never runs the
        // ambiguity classification on it. No diagnostic to return (the
        // caller still refuses the entry with status 1).
        if self.redirect_target_arithmetic_error(redirect).is_some() {
            return Ok(Vec::new());
        }
        let raw_word = redirect
            .target_metadata
            .raw
            .strip_prefix('&')
            .unwrap_or(&redirect.target_metadata.raw);
        let expanded_word = target.strip_prefix('&').unwrap_or(&target);
        let mut stderr = Vec::new();
        // redir.c:911-914: the ambiguity class, worded like
        // redirection_error — the RAW word for a plain entry, the variable
        // for a varassign entry.
        if expanded_word.is_empty() {
            if self.redirect_operand_ambiguous(redirect, &redirect.target_metadata.raw, &target)
                || !raw_word_has_quoted_span(raw_word)
            {
                writeln!(
                    &mut stderr,
                    "{}{}: ambiguous redirect",
                    self.error_prefix(),
                    if redirect.fd_var.is_some() {
                        var_name
                    } else {
                        raw_word
                    }
                )?;
                return Ok(stderr);
            }
            // One anchored quoted-empty field is NOT ambiguous: GNU's
            // restricted check (redir.c:919) still fires before the
            // open("") ENOENT, and the message names the (empty) filename.
            write!(
                &mut stderr,
                "{}: restricted: cannot redirect output",
                self.error_prefix()
            )?;
            return Ok(stderr);
        }
        if self.redirect_operand_ambiguous(redirect, &redirect.target_metadata.raw, &target) {
            writeln!(
                &mut stderr,
                "{}{}: ambiguous redirect",
                self.error_prefix(),
                if redirect.fd_var.is_some() {
                    var_name
                } else {
                    raw_word
                }
            )?;
            return Ok(stderr);
        }
        // redir.c:210 with redirection_error's word rules: a varassign
        // names the variable, a command/process-substitution target the
        // LITERAL word (redir.c:186-190), everything else the expanded
        // filename.
        if redirect.fd_var.is_some() {
            writeln!(
                &mut stderr,
                "{}{var_name}: restricted: cannot redirect output",
                self.error_prefix()
            )?;
        } else {
            let message_word: String =
                if raw_word.contains("$(") || raw_word.contains("<(") || raw_word.contains(">(") {
                    raw_word.to_owned()
                } else {
                    expanded_word.to_owned()
                };
            writeln!(
                &mut stderr,
                "{}{message_word}: restricted: cannot redirect output",
                self.error_prefix()
            )?;
        }
        Ok(stderr)
    }

    pub(in crate::executor) fn reject_restricted_write_redirect_entry(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        if !self.shell_state.env_vars.shell_option_enabled("restricted") {
            return Ok(false);
        }
        let Some((index, redirect)) = cmd
            .redirects
            .iter()
            .enumerate()
            .find(|(_, redirect)| is_restricted_write_redirect(&redirect.kind))
        else {
            return Ok(false);
        };
        let stderr = self.restricted_write_entry_diagnostic(redirect)?;
        self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
        self.exit_code = 1;
        Ok(true)
    }

    /// rubash#2121: whether the funnel that will apply `cmd`'s
    /// redirects is one whose apply LOSES superseded output entries —
    /// the deferred binding model (the buffered builtin routes and,
    /// for a pipeline stage, the stage stdio wiring): those funnels
    /// validate net output targets without connecting and open only
    /// the final binding at flush/wiring time, so the reject gate must
    /// settle a fully superseded net output entry's open itself.
    /// Funnels with a real ordered apply open every entry already and
    /// must not be settled for (a second connect): external commands
    /// outside a pipeline (plan_external_stdio walks the list with
    /// real handles), function calls (apply_function_call_redirects),
    /// and the builtins whose semantics ARE a redirect apply or a
    /// re-dispatch under one (exec, eval, source/. — they open every
    /// entry through the builtin-redirect / inherited-apply paths).
    /// `command` and `builtin` are transparent prefixes — the
    /// effective word classifies. The lookup order mirrors the
    /// dispatcher's own: a function shadows a builtin of the same
    /// name, except that POSIX mode precludes the function for a
    /// special builtin's name (execute_function_command_invocation).
    /// `in_pipeline_stage` flips only the external arm: a pipeline
    /// stage's wiring is the deferred model even for disk commands,
    /// while a plain external command goes through the planner.
    pub(in crate::executor) fn superseded_net_output_settlement_applies(
        &self,
        cmd: &CommandNode,
        in_pipeline_stage: bool,
    ) -> bool {
        let Some(first) = cmd.words.first() else {
            // A redirect-only command has no downstream apply at all.
            return true;
        };
        let mut word = first.as_str();
        let mut index = 0usize;
        loop {
            match word {
                "command" => {
                    let mut next = index + 1;
                    let mut query_only = false;
                    while let Some(arg) = cmd.words.get(next) {
                        if arg == "--" {
                            next += 1;
                            break;
                        }
                        if !arg.starts_with('-') || arg.len() == 1 {
                            break;
                        }
                        // `command -v` / `-V` only query; the command
                        // builtin itself is what runs (buffered route).
                        if arg[1..].chars().any(|ch| ch == 'v' || ch == 'V') {
                            query_only = true;
                        }
                        next += 1;
                    }
                    if query_only {
                        break;
                    }
                    match cmd.words.get(next) {
                        Some(effective) => {
                            index = next;
                            word = effective.as_str();
                        }
                        None => break,
                    }
                }
                "builtin" => match cmd.words.get(index + 1) {
                    Some(effective) => {
                        index += 1;
                        word = effective.as_str();
                    }
                    None => break,
                },
                _ => break,
            }
        }
        let posix_precludes_function = self.posix_mode_enabled() && is_posix_special_builtin(word);
        if !posix_precludes_function && self.function_name_for_command_word(word).is_some() {
            return false;
        }
        if matches!(word, "exec" | "eval" | "source" | ".") {
            return false;
        }
        if is_shell_builtin_name(word) {
            return true;
        }
        in_pipeline_stage
    }

    /// The one per-entry nounset query for redirect words (rubash#535):
    /// the bare name of the first unbound parameter reference in this
    /// entry's target, or None. The judgment runs on the raw target text
    /// with the recorded process-substitution spans masked (rubash#1915:
    /// a span is child text, subst.c:6362 process_substitute — the
    /// command node's own span records are consumed by materialization
    /// before redirects apply, but the target word's metadata keeps its
    /// recordings) and the single-quoted spans masked (rubash#1930: a
    /// `$name` inside single quotes is literal filename text in GNU,
    /// `echo hi > '$NOPE'` creates the file; the recorded-span masking
    /// runs first because a span's own text may carry quotes the quote
    /// masker must not reinterpret). Here-document and here-string
    /// targets are exempt — their bodies are judged by the heredoc
    /// expansion gates. Every redirect-word nounset verdict goes through
    /// this query — the reject walker's arm, the compound list scan
    /// (rubash#3454), and the #2701 pre-scan's deferral check
    /// (rubash#4001) — so the three can never disagree about whether an
    /// entry carries the verdict.
    pub(in crate::executor) fn redirect_word_nounset_hit(
        &self,
        redirect: &Redirect,
    ) -> Option<String> {
        if !self.shell_state.env_vars.shell_option_enabled("nounset") {
            return None;
        }
        if matches!(
            redirect.kind,
            crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString
        ) {
            return None;
        }
        let masked_target = Self::mask_recorded_process_substitutions(
            &redirect.target_metadata.raw,
            &redirect.target_metadata.process_substitutions,
        );
        let masked_target = mask_redirect_target_quoted_spans(&masked_target);
        self.nounset_unbound_parameter(&masked_target)
    }

    /// The redirect-word expansion-error verdict as one query, for
    /// redirect walks that must know whether the ordered do_redirections
    /// expansion point is reachable without performing that expansion
    /// (`preexpand_redirect_targets`, `resolve_background_stdio`'s stdio
    /// resolution, `apply_coproc_redirects`): the same two checks
    /// `reject_invalid_redirects` runs at an entry's ordered
    /// do_redirections point — the masked `nounset` query above,
    /// then the `:?` / bad-substitution / bad-subscript scan whose
    /// own nounset arm is skipped (the query just covered it), with
    /// the walker's exemptions (here-document entries, process-
    /// substitution words). The verdict is a property of the WORD,
    /// not of which walk expands it (GNU redir.c:298
    /// redirection_expand -> expand_words_no_vars): a walk that
    /// expands an erroring word through the silent
    /// `expand_redirect_target` instead manufactures a bogus target
    /// (the `:?` message text, or the empty string) and the error
    /// GNU's forked child reports is lost (rubash#4099).
    pub(in crate::executor) fn redirect_word_expansion_error(
        &self,
        redirect: &Redirect,
    ) -> Option<(String, String, i32)> {
        if let Some(name) = self.redirect_word_nounset_hit(redirect) {
            return Some((
                name,
                "unbound variable".to_string(),
                Self::FATAL_PARAMETER_EXPANSION_STATUS,
            ));
        }
        if redirect.kind == crate::parser::RedirectKind::HereDoc {
            return None;
        }
        let target_word = redirect.target.as_str();
        if (target_word.starts_with(">(") || target_word.starts_with("<("))
            && target_word.ends_with(')')
        {
            return None;
        }
        let raw_target = (!redirect.target_metadata.raw.is_empty())
            .then_some(redirect.target_metadata.raw.as_str());
        self.parameter_expansion_error_in_redirect_word_with_raw(target_word, raw_target)
    }

    // Equivalent to the gate's old joined key (kind, operator, fd, target).
    // Metadata, fd_var and source positions deliberately do not participate.
    pub(super) fn same_redirect_gate_key(left: &Redirect, right: &Redirect) -> bool {
        if left.kind != right.kind {
            return false;
        }
        if left.operator == right.operator {
            return left.fd == right.fd && left.target == right.target;
        }
        // A synthetic operator can itself contain the legacy key separator.
        // Keep even ambiguous encodings identical for callers building ASTs.
        if left.operator.contains('\x1f') || right.operator.contains('\x1f') {
            let tail = |r: &Redirect| format!("{}\x1f{:?}\x1f{}", r.operator, r.fd, r.target);
            return tail(left) == tail(right);
        }
        false
    }

    /// GNU redir.c:237 do_redirections walks every list entry in order,
    /// including repeated identical entries. Only the five legacy mirrors
    /// can add a duplicate projection. Compare each against the preceding
    /// entries directly instead of formatting and hashing every target.
    fn redirect_gate_candidates(cmd: &CommandNode) -> Vec<&Redirect> {
        let mut candidates: Vec<_> = cmd.redirects.iter().collect();
        for redirect in [
            cmd.redirect_in.as_deref(),
            cmd.redirect_out.as_deref(),
            cmd.append.as_deref(),
            cmd.redirect_err.as_deref(),
            cmd.redirect_err_append.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if !candidates
                .iter()
                .any(|entry| Self::same_redirect_gate_key(entry, redirect))
            {
                candidates.push(redirect);
            }
        }
        candidates
    }

    /// rubash#4036: GNU execute_simple_command expands the command's
    /// words (execute_cmd.c:4617 expand_words — command words first, then
    /// do_assignment_statements binds the prefix assignments into the
    /// still-invisible temporary_env, subst.c:13219/13141) and prints the
    /// xtrace head (execute_cmd.c:4648-4649 xtrace_print_word_list)
    /// BEFORE any do_redirections call (execute_builtin_or_function
    /// execute_cmd.c:5606, execute_disk_command execute_cmd.c:4938+,
    /// execute_null_command execute_cmd.c:4268). Redirect words expand
    /// inside that later do_redirections walk (redir.c:298
    /// redirection_expand) with expanding_redir set, which hides the
    /// temporary environment from the expansion (redir.c:310-315,
    /// variables.c:1978) — so `a=9 echo hi > f$a` still names the OUTER
    /// a's file.
    ///
    /// Rubash reaches the same invisibility by ordering instead of a
    /// flag: when the command carries prefix assignments, this pre-pass
    /// expands tempenv-sensitive redirect targets — in the gate's own
    /// left-to-right candidate order — BEFORE apply_temporary_assignments
    /// binds those assignments. The results ride the redirect_target_memo,
    /// so the gate's later expand_redirect_target calls (redirection.rs
    /// reject walk) are memo hits and never re-expand against the bound
    /// tempenv. With no prefix assignments there is no temporary
    /// environment to hide (subst.c:13270-13275 do_assignment_statements,
    /// redir.c:310-315 expanding_redir, variables.c:1978), so the pre-pass
    /// is a no-op and the gate expands at its own post-xtrace
    /// do_redirections position (execute_cmd.c:4648-4649, :5606).
    ///
    /// The walk must cover only expansions the gate can actually reach.
    /// reject_invalid_redirects diagnoses a redirect-word expansion error
    /// and returns BEFORE its expand_redirect_target call for that entry,
    /// so it never expands the erroring entry or any later entry. Mirroring
    /// that invariant here is what keeps the diagnostic single and at the
    /// gate's ordered fd-2 position: expanding the erroring word in this
    /// pre-pass both emits the expansion's own early diagnostic and arms
    /// the bad-substitution latch, after which the gate reports the same
    /// word again. Here-document delimiters and process-substitution
    /// operands are opaque to expand_redirect_target (no tempenv-sensitive
    /// word expansion exists to snapshot), and a here-string target is not
    /// expanded by the gate at all.
    pub(in crate::executor) fn preexpand_redirect_targets(&self, cmd: &CommandNode) {
        if cmd.assignments.is_empty() {
            return;
        }
        let operand_is_procsub =
            |text: &str| (text.starts_with(">(") || text.starts_with("<(")) && text.ends_with(')');
        for redirect in Self::redirect_gate_candidates(cmd) {
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString
            ) {
                continue;
            }
            if operand_is_procsub(&redirect.target)
                || operand_is_procsub(&redirect.target_metadata.raw)
            {
                continue;
            }
            // This query is verdict-only here: the gate's own ordered scan
            // is the evaluation that may keep writes queued on an error
            // (rubash#2558), so roll back even an erroring window. Without
            // the bracket the same subscript write could be queued once by
            // this pre-pass and again by the gate.
            let writes_mark = Self::scan_pending_writes_mark();
            let expansion_error = self.redirect_word_expansion_error(redirect).is_some();
            Self::scan_pending_writes_rollback(writes_mark);
            if expansion_error {
                break;
            }
            let _ = self.expand_redirect_target(redirect);
        }
    }

    /// rubash#3429 (rework) + rubash#3454: whether THIS compound node's
    /// own redirect list carries an unbound variable under `set -u`.
    /// The compound prologue arms (`prepare_compound_output_redirects`
    /// / `prepare_brace_group_redirects` / `prepare_case_command_redirects`
    /// / `with_command_input_redirects` / the `[[ ]]` bind) expand the
    /// target word with no nounset gate, so `$nope` silently becomes
    /// the empty string and the compound reports an empty-name
    /// diagnostic (`: Is a directory` / `: No such file or directory`)
    /// and continues — while GNU's compound prologue (execute_cmd.c:854
    /// `do_redirections`, shared by every compound kind) fails the
    /// expansion with `name: unbound variable` (error.c:447
    /// err_unboundvar) and aborts the script. The scan is the walker's
    /// own nounset arm (reject_invalid_redirects above):
    /// process-substitution spans and single-quoted spans masked,
    /// heredoc / here-string targets skipped, the first hit in list
    /// order reported through the fd-2 bindings in force at its
    /// position. Only a main-shell-dispatched compound fires:
    /// backgrounded (`&`) and pipelined stages keep the fork-first
    /// containment (the classifier's guard in
    /// heredoc_error_command_runs_in_main_shell). Subshell `( )` and
    /// coproc run their redirects in the spawned child — GNU reports
    /// the unbound name there but lets the parent continue — so they
    /// are deliberately NOT in this gate's node set.
    pub(in crate::executor) fn compound_redirect_nounset_fatal(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        if (cmd.brace_group.is_none()
            && cmd.if_command.is_none()
            && cmd.loop_command.is_none()
            && cmd.for_command.is_none()
            && cmd.case_command.is_none()
            && cmd.conditional_command.is_none()
            && cmd.select_command.is_none())
            || cmd.background
            || cmd.background_command.is_some()
            || cmd.pipe.is_some()
            || cmd.pipeline_command.is_some()
        {
            return Ok(false);
        }
        self.redirect_list_nounset_fatal(cmd)
    }

    /// The list-scan half of `compound_redirect_nounset_fatal` without
    /// the compound-kind gate — called directly by the word-sequence
    /// loop/if executors (`execute_simple_loop` /
    /// `builtins::source::execute_simple_if`), where the redirects live
    /// on the synthetic `done`/`fi` node rather than a parsed compound.
    /// rubash#3454 covers those reparsed paths too: GNU aborts
    /// `time while ... done > $nope` under `set -u` the same way.
    /// `pub(crate)` rather than `pub(in crate::executor)` because one
    /// caller lives under `crate::builtins::source`.
    pub(crate) fn redirect_list_nounset_fatal(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        let candidates = Self::redirect_gate_candidates(cmd);
        for (index, redirect) in candidates.iter().enumerate() {
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString
            ) {
                continue;
            }
            // rubash#1915/#1930: the shared per-entry query judges the
            // raw target with the recorded process-substitution spans
            // and the single-quoted spans masked, exactly like the
            // walker's arm.
            if let Some(name) = self.redirect_word_nounset_hit(redirect) {
                let mut stderr = Vec::new();
                writeln!(
                    &mut stderr,
                    "{}{name}: unbound variable",
                    self.compound_redirect_error_prefix(cmd)
                )?;
                self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
                self.exit_code = 1;
                return Ok(true);
            }
            let target_word = redirect.target.as_str();
            if !((target_word.starts_with(">(") || target_word.starts_with("<("))
                && target_word.ends_with(')'))
            {
                let raw_target = (!redirect.target_metadata.raw.is_empty())
                    .then_some(redirect.target_metadata.raw.as_str());
                if let Some((name, message, status)) = self
                    .parameter_expansion_error_in_redirect_word_with_raw(target_word, raw_target)
                {
                    if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                        let mut stderr = Vec::new();
                        writeln!(
                            &mut stderr,
                            "{}{}: {}",
                            self.compound_redirect_error_prefix(cmd),
                            name,
                            message
                        )?;
                        self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
                        self.exit_code = status;
                        return Ok(true);
                    }
                    break;
                }
                self.apply_parameter_assignment_expansions_in_word(target_word);
            }
        }
        Ok(false)
    }

    /// The dup bad-fd rejection. GNU `>&7-`/`<&7-` with fd 7 closed fails
    /// in TWO steps when the walk is undoable AND the move's redirector
    /// is open (verified against WSL GNU 5.3.x, rubash#263/#266/#4028):
    /// redir.c:1171-1175's second add_undo_redirect of the moved SOURCE
    /// fd sys_errors `script: redirection error: cannot duplicate fd:
    /// ...` (error.c get_name_for_error prolog, no line segment) — its
    /// fcntl(F_DUPFD) fails EBADF on the closed source — then
    /// REDIRECTION_ERROR returns EBADF and redirection_error
    /// (redir.c:149-158) prints the fd with the full prefix. The save
    /// is gated on `fcntl(redirector, F_GETFD)` (redir.c:1173), so a
    /// closed redirector or an RX_ACTIVE-only walk (forked child,
    /// pipeline stage, subshell head — no undo list exists,
    /// execute_cmd.c:5522/1761) reports only the second line, and a
    /// plain dup (`>&7`, redir.c:1215 dup2) never earns the first.
    /// `cannot_duplicate` carries that whole verdict from the caller,
    /// which owns the walk's undoable classification and the
    /// redirector's at-position openness.
    fn reject_with_dup_bad_fd(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        fd: u32,
        cannot_duplicate: bool,
        raw_word: &str,
        redirector: u32,
    ) -> Result<(), ExecuteError> {
        let mut stderr = Vec::new();
        if cannot_duplicate {
            writeln!(
                &mut stderr,
                "{}redirection error: cannot duplicate fd: Bad file descriptor",
                self.script_name_prefix()
            )?;
        }
        let name = dup_bad_fd_name(raw_word, redirector, fd);
        // rubash#3406: this second line is GNU's redirection_error for
        // the same entry (redir.c), so it carries the same class prefix
        // as every other walk rejection — see reject_redirect_at.
        writeln!(
            &mut stderr,
            "{}{name}: Bad file descriptor",
            self.compound_redirect_error_prefix(cmd)
        )?;
        self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
        self.exit_code = 1;
        Ok(())
    }

    /// rubash#4046: the structural+respawn-face half of the RX_UNDOABLE
    /// verdict, shared by the simple-command output walk
    /// (`output_walk_is_undoable`) and the compound preflight/bind walks
    /// (`compound_dup_bad_fd`, `with_command_input_redirects_scoped`) so
    /// every redirect walk of one command agrees. False — GNU's
    /// RX_ACTIVE-only pass, no undo saves, no `cannot duplicate fd`
    /// first line — for:
    /// - pipeline elements (execute_cmd.c:5522; the stage node carries
    ///   `.pipe`),
    /// - a `( )` subshell head's own list (execute_in_subshell,
    ///   execute_cmd.c:1761),
    /// - an async command's own list — the same execute_in_subshell
    ///   pass for the forked `cmd &` child, whether the node still
    ///   carries its background marking or executes as the respawned
    ///   payload root (face 1 simple / face 4 compound).
    ///   True for the ordinary in-shell walks: face 0 (the main shell),
    ///   face 2 (inside a respawned `( ... ) &` body) and face 3 (inside
    ///   a respawned `<(...)` / `>(...)` body), whose commands run
    ///   do_redirections with RX_ACTIVE|RX_UNDOABLE exactly like the
    ///   parent shell would (execute_cmd.c:854/4268/5606) — the fork
    ///   already happened, so nothing inside the child replays the
    ///   RX_ACTIVE head pass. Face 4 is the one-shot async-compound
    ///   root: it reads false here and is consumed before the root's
    ///   body executes (with_command_input_redirects_inner), so nested
    ///   commands inside `{ ...; } &` are ordinary undoable walks.
    pub(in crate::executor) fn move_walk_is_undoable(&self, cmd: &CommandNode) -> bool {
        if cmd.pipe.is_some()
            || cmd.pipeline_command.is_some()
            || cmd.subshell_command.is_some()
            || cmd.background
            || cmd.background_command.is_some()
        {
            return false;
        }
        !matches!(self.respawn_payload_face.get(), 1 | 4)
    }

    /// Whether `cmd`'s redirect list is applied with GNU's RX_UNDOABLE
    /// saves — the only walks where add_undo_redirect (redir.c:1296)
    /// runs and can sys_error `redirection error: cannot duplicate fd`
    /// (rubash#4028). RX_ACTIVE-only applications register no undo list
    /// at all, so a failing move reports only the `N: Bad file
    /// descriptor` line:
    /// - the structural/respawn-face exclusions of
    ///   `move_walk_is_undoable` (rubash#4046),
    /// - disk/external commands apply redirects in the forked child
    ///   (execute_cmd.c:5884) — classified by the effective command
    ///   word exactly like command_word_runs_in_current_shell.
    ///   Everything else — builtins, functions, `exec`, null commands,
    ///   arithmetic/conditional commands — runs do_redirections with
    ///   RX_UNDOABLE in the current shell (execute_cmd.c:854/4268/5606).
    fn output_walk_is_undoable(&self, cmd: &CommandNode) -> bool {
        if !self.move_walk_is_undoable(cmd) {
            return false;
        }
        if cmd.arithmetic_command.is_some() || cmd.conditional_command.is_some() {
            return true;
        }
        match Self::effective_command_word(&cmd.words) {
            // execute_null_command applies a wordless command's
            // redirections in the current shell, undoable
            // (execute_cmd.c:4203-4278).
            None => true,
            Some(word) => self.command_word_runs_in_current_shell(word),
        }
    }

    fn reject_redirect_at(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        text: &str,
    ) -> Result<(), ExecuteError> {
        let mut stderr = Vec::new();
        // rubash#3406: the validation walk IS GNU's do_redirections
        // moment for these entries (execute_cmd.c:854 runs before the
        // dispatch stamps any line), so its rejections carry the same
        // class prefix the post-dispatch paths already use: ambient
        // line for plain compounds, the node's completion line for
        // cm_arith / cm_cond, the command's own line otherwise
        // (compound_redirect_error_prefix, rubash#3183). Rendering with
        // the plain funnel prefix reported a multi-line (( )) command's
        // failing input open at its FIRST line where GNU reports the
        // completion line.
        writeln!(
            &mut stderr,
            "{}{text}",
            self.compound_redirect_error_prefix(cmd)
        )?;
        self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
        self.exit_code = 1;
        Ok(())
    }

    /// Keep the output half of the redirect prefix that GNU has already
    /// applied when array_expand_index longjmps out of do_redirections
    /// (arrayfunc.c:1381-1388). The failing simple command's undo records
    /// have not yet been put under an unwind protect, so the DISCARD path
    /// leaves those descriptor bindings installed. Dropping the saved scope
    /// here is intentional: this is the one path that must not undo them.
    fn persist_discard_output_redirect_prefix(
        &mut self,
        cmd: &CommandNode,
        index: usize,
    ) -> Result<(), ExecuteError> {
        if index == 0 {
            return Ok(());
        }
        let mut prefix_cmd = cmd.clone();
        prefix_cmd.redirects.truncate(index);
        if prefix_cmd.redirects.is_empty() {
            return Ok(());
        }
        let _leaked_redirect_state = self.open_compound_output_redirects(&prefix_cmd)?;
        self.compound_binder_saves = None;
        Ok(())
    }

    /// Order-routed redirect diagnostic (issue #250 semantics): only the
    /// redirects strictly BEFORE the failing one have applied when GNU
    /// reports, so their fd-2 binding routes this message —
    /// `cmd 2>/dev/null > /missing` is silent, the reversed order leaks.
    fn write_redirect_diagnostic_at(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        message: &[u8],
    ) -> Result<(), ExecuteError> {
        let mut state = self.command_output_fd_state();
        let mut prefix_cmd = cmd.clone();
        prefix_cmd.redirects.truncate(index);
        let _ = self.apply_ordered_output_redirects(&prefix_cmd, &mut state)?;
        state.write_to_fd(self, 2, message)
    }

    /// niubash#144: the ordered final fd-1/fd-2 targets of a pipeline
    /// element, with the element's fd 1 seeded as the stage pipe (GNU
    /// execute_cmd.c execute_pipeline binds the pipe first, then
    /// do_redirections runs — redir.c:1169-1170 dup2 order). Drives the
    /// sequential stage executor's child wiring: both targets Stdout means
    /// the element's bytes flow through ONE shared pipe so they interleave
    /// in true write order (never two pipes concatenated stdout-first);
    /// fd 2 on a file or fd 1/fd 2 sharing one file description tell the
    /// spawner which streams to wire directly. Returns None when the walk
    /// fails (the caller keeps its legacy per-redirect handling).
    pub(in crate::executor) fn pipeline_stage_stdio_targets(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<Option<(OutputTarget, OutputTarget)>, ExecuteError> {
        let mut state = self.command_output_fd_state();
        state.fds.insert(1, OutputTarget::Stdout);
        // rubash#3991: a pipeline element's walk is the fork child's
        // RX_ACTIVE walk — no undo saves exist in it.
        state.undoable_walk = false;
        // Same defer as route_pipeline_stage_streams: a diagnostic the walk
        // emits against the seeded Stdout must not leak to the real stdout.
        state.defer_stdout_writes = true;
        // This walk is an admission probe — it only resolves targets
        // and its state is discarded. The executing path reports a
        // failed open itself; a report here double-prints (rubash#1844).
        state.diagnostics_muted = true;
        // rubash#3308: apply_ordered_output_redirects reports whether
        // the LIST held an output redirect — a stage with none returns
        // false, which this probe read as "unresolvable" and answered
        // None, so the spawner defaulted fd 2 to the ambient Stderr and
        // an enclosing `2>file` / `2>/dev/null` / `exec 2>...` / `2>&1`
        // binding was silently dropped (the child inherited the process
        // stderr). The seeded state already carries the fd-table
        // ambient bindings, so no list redirect means the seeded
        // targets stand; only a failed open declines.
        self.apply_ordered_output_redirects(cmd, &mut state)?;
        // rubash#3875: this probe's state is discarded, but its
        // opens are real — park them in the pending channel so the
        // next walk of this list (a second admission probe, the
        // stage gate, the routing walk) adopts the descriptions
        // instead of opening each target a second time (the
        // probe-then-bind residual of rubash#3828: two admission
        // probes run before the stage gate, and the second probe's
        // by-path open failed EACCES on a target the first created
        // without owner-write).
        self.park_preopened_redirects(cmd, &state.preopened);
        // A stage whose own output open failed is not routable from the
        // resolved targets (the failed fd never bound): decline so the
        // sequential stage executor reports the failure per element
        // (rubash#1844).
        if state.redirect_failed {
            return Ok(None);
        }
        let stdout = state.fd_target(1).cloned().unwrap_or(OutputTarget::Stdout);
        let stderr = state.fd_target(2).cloned().unwrap_or(OutputTarget::Stderr);
        Ok(Some((stdout, stderr)))
    }

    /// rubash#3828: the external spawn's preflight walk, handing
    /// back the walk's own opens, by redirect-list position (see
    /// `OutputFdState::preopened`): the external spawn's preflight
    /// IS this walk, so the spawn binds these descriptions instead
    /// of re-opening each target by path — a target created with a
    /// mode lacking owner-write fails the second open with EACCES
    /// although the single open succeeds (GNU redir.c
    /// do_redirections opens once per entry).
    pub(in crate::executor) fn command_output_redirect_fails_with_preopened(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<
        (
            bool,
            HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        ),
        ExecuteError,
    > {
        self.command_output_redirect_fails_impl(cmd, false)
    }

    /// rubash#3875: the stage gate's preopened map rides along, like
    /// the plain funnel's gate — the stage's spawn delivery and the
    /// routing walks bind these descriptions instead of re-opening
    /// each target by path (GNU opens each entry once, redir.c
    /// do_redirections). Discarding the map was the pipeline face of
    /// the probe-then-bind double-open (rubash#3828).
    pub(in crate::executor) fn pipeline_stage_output_redirect_fails_with_preopened(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<
        (
            bool,
            HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        ),
        ExecuteError,
    > {
        // rubash#2613: judge this walk in the descriptor space the
        // dynamic-fd applier binds — a stage list may reference the
        // descriptor a `{var}` entry allocated by number later in the
        // same list, and the applier's bindings are the only place
        // that slot exists (see the routing walk's bracket in
        // route_pipeline_stage_streams). The stage executors run
        // their own applier pass when they execute, so this preflight
        // applies, judges, and undoes — the same order the plain
        // funnel's gates see (applier first, gate second).
        if !command_has_dynamic_fd_var_redirects(cmd) {
            let result = self.command_output_redirect_fails_impl(cmd, true);
            return result;
        }
        // rubash#2629: this bracket is a verdict-only pass on the
        // PARENT executor — the stage element's own applier run is
        // the list's real evaluation (in the forked child, GNU's
        // model), so the deferred writes this pass's expansions
        // queue must not survive it (the #2558 pre-scan discipline):
        // mark the queue and roll it back on every exit.
        let writes_mark = Self::scan_pending_writes_mark();
        let fd_var_walk_undoable = self.fd_var_walk_undoable(cmd);
        let verdict = match self.apply_dynamic_fd_var_redirects(cmd, true, fd_var_walk_undoable) {
            Ok(false) => {
                let result = self.command_output_redirect_fails_impl(cmd, true);
                self.undo_child_fd_var_redirects();
                result
            }
            // The applier itself failed the list and already placed
            // its diagnostic: the stage dies at do_redirections,
            // exactly as a plain command whose applier run fails.
            Ok(true) => {
                self.undo_child_fd_var_redirects();
                Ok((true, HashMap::new()))
            }
            Err(error) => Err(error),
        };
        Self::scan_pending_writes_rollback(writes_mark);
        verdict
    }

    /// rubash#3875: park a gate walk's preopened map in the pending
    /// channel so the walks that run after the gate on this executor
    /// (the pipeline routing walk, a builtin stage's clone gate)
    /// adopt the entries' one open instead of re-opening by path —
    /// the same carry the prepare-phase retains use (rubash#3828).
    /// Consumers verify the recorded target before adopting.
    pub(in crate::executor) fn park_preopened_redirects(
        &self,
        cmd: &CommandNode,
        preopened: &HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
    ) {
        for (position, file_fd) in preopened {
            if let Some(redirect) = cmd.redirects.get(*position) {
                let target = self.expand_redirect_target(redirect);
                self.store_pending_preopened(*position, &target, std::rc::Rc::clone(file_fd));
            }
        }
    }

    fn command_output_redirect_fails_impl(
        &mut self,
        cmd: &CommandNode,
        pipeline_stage: bool,
    ) -> Result<
        (
            bool,
            HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        ),
        ExecuteError,
    > {
        let mut state = self.command_output_fd_state();
        // rubash#3991: this judge stands in for the fork child's
        // (external command's or pipeline stage's) own walk, which
        // is RX_ACTIVE — no undo saves exist in it.
        state.undoable_walk = false;
        if pipeline_stage {
            state.defer_stdout_writes = true;
            // rubash#2359: arm the stage judgment in
            // dev_stdio_target_reopens_disk — without this the flag
            // stayed at its constructor default and the gate's
            // preflight arm was dead code (see the gate).
            state.preflight_stage_stdio = true;
        }
        if !self.apply_ordered_output_redirects(cmd, &mut state)? {
            return Ok((false, state.preopened));
        }
        Ok((state.redirect_failed, state.preopened))
    }

    /// The redirect in `cmd`'s parse-order list whose open(2) failure
    /// produced `message` — GNU redirection_error (redir.c:149-176)
    /// reports the redirectee's word, so the diagnostic head `{target}: `
    /// names the failing entry. Output-side opens match exactly like the
    /// input side (rubash#940: `cmd 2>cap.txt > /missing` reports through
    /// the fd-2 binding `2>cap.txt` already established). Pure fd-dup
    /// (`>&N`), closed (`>&-`) and fd-var entries cannot be the failing
    /// open and are skipped. An fd-alias PATH spelling (`/dev/fd/N`,
    /// `/dev/stdout`, `/proc/self/fd/N`) CAN be the failing open: GNU
    /// services it with redir_open over the filename, not a dup (the
    /// #1963 shape distinction), so its open fails like a plain path's
    /// (ENOENT for a closed fd, the noclobber refusal for a regular
    /// file) and the entry must match here — skipping it made the
    /// routing walk below re-apply the failing redirect and print the
    /// verdict a second time (rubash#2359).
    pub(in crate::executor) fn failing_open_redirect_index(
        &mut self,
        cmd: &CommandNode,
        message: &[u8],
    ) -> Option<usize> {
        let prefix = self.error_prefix();
        self.failing_open_redirect_index_with_prefix(cmd, message, &prefix)
    }

    /// `failing_open_redirect_index` with the diagnostic prefix given
    /// explicitly: the identification strips the prefix from `message`
    /// before matching the `{target}: ` head, so a caller that composed
    /// the message under a different line's prefix (a compound's own
    /// redirect errors report the ambient line, rubash#3183) must hand
    /// that same prefix over, or the strip misses and the entry is
    /// never located.
    pub(in crate::executor) fn failing_open_redirect_index_with_prefix(
        &mut self,
        cmd: &CommandNode,
        message: &[u8],
        prefix: &str,
    ) -> Option<usize> {
        use crate::parser::RedirectKind;
        let by_target = cmd.redirects.iter().position(|redirect| {
            let opens_path = match redirect.kind {
                RedirectKind::Input | RedirectKind::DuplicateInput => {
                    redirect.fd.is_none_or(|fd| fd == 0)
                }
                RedirectKind::ReadWrite
                | RedirectKind::Output
                | RedirectKind::Append
                | RedirectKind::ClobberOutput
                | RedirectKind::CombinedOutput
                | RedirectKind::CombinedAppend
                | RedirectKind::DuplicateOutput => true,
                _ => false,
            };
            if !opens_path {
                return false;
            }
            let target = self.expand_redirect_target(redirect);
            if super::execution_misc::is_closed_redirect_target(&target)
                || super::execution_misc::redirect_target_is_dup_spelling(&target)
            {
                return false;
            }
            let head = format!("{}: ", target.strip_prefix('&').unwrap_or(&target));
            std::str::from_utf8(message).is_ok_and(|text| {
                text.strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with(&head))
            })
        });
        if by_target.is_some() {
            return by_target;
        }
        // rubash#2635: a redirector-limit failure is rendered with the
        // FD NUMBER, not a target path (`16: Bad file descriptor` —
        // file arms name the redirector, dup arms name the source,
        // redir.c:149-176), so the target-head match above can never
        // locate it. Locate it by the number instead: the first entry
        // whose effective redirector equals the named number (file
        // arms), or whose dup source does (dup arms).
        let text = std::str::from_utf8(message).ok()?;
        let rest = text.strip_prefix(prefix)?;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() || !rest[digits.len()..].starts_with(": Bad file descriptor") {
            return None;
        }
        let named: u32 = digits.parse().ok()?;
        cmd.redirects.iter().position(|redirect| {
            let effective = redirect
                .fd
                .unwrap_or(if redirect.is_input_side() { 0 } else { 1 });
            match redirect.kind {
                RedirectKind::Output
                | RedirectKind::Append
                | RedirectKind::ClobberOutput
                | RedirectKind::CombinedOutput
                | RedirectKind::CombinedAppend
                | RedirectKind::ReadWrite
                // rubash#3195: a heredoc / here-string limit failure
                // names its redirector exactly like a file arm
                // (redir.c:1120's dup2 onto the redirector) — without
                // this arm the routing walk above ran the FULL list
                // for such a message and the ordered walk's own limit
                // gate fired a second time inside the routing pass.
                | RedirectKind::HereDoc
                | RedirectKind::HereString
                | RedirectKind::Input => effective == named,
                RedirectKind::DuplicateOutput | RedirectKind::DuplicateInput => {
                    let target = self.expand_redirect_target(redirect);
                    redirect_target_fd_and_move(&target)
                        .is_some_and(|(source_fd, _)| source_fd == named && source_fd != effective)
                }
                _ => false,
            }
        })
    }

    /// GNU redir.c:135 redirection_error, reached from redir.c:260
    /// do_redirections: the redirection list applies left-to-right, and a
    /// failed open reports through the fd 2 binding the redirects BEFORE
    /// the failing one already installed — `cat 2>/dev/null < /missing` is
    /// silent (fd 2 already points at /dev/null) while the reversed
    /// `< /missing 2>/dev/null` leaks (the open fails before the `2>`
    /// applies). `message` is the already-prefixed diagnostic; when its
    /// `{target}: ` head matches an input-side redirect of `cmd`, the fd
    /// state resolves only the redirects preceding it, otherwise the full
    /// ordered state is used (the failing step is not an input open, so
    /// every redirection is applied by then). Issue #250: rubash used to
    /// write these diagnostics to the shell default stderr (eprintln /
    /// write_default_stderr), bypassing an applied `2>/dev/null` /
    /// `2>file` / comsub-captured fd 2.
    pub(in crate::executor) fn write_redirect_diagnostic_routed(
        &mut self,
        cmd: &CommandNode,
        message: &[u8],
    ) -> Result<(), ExecuteError> {
        let prefix = self.error_prefix();
        self.write_redirect_diagnostic_routed_with_prefix(cmd, message, &prefix)
    }

    /// `write_redirect_diagnostic_routed` with the diagnostic prefix
    /// given explicitly, for messages composed under a different
    /// line's prefix than the funnel-stamped one (rubash#3183 ambient
    /// redirect reports): the failing-entry identification inside must
    /// strip the same prefix the message was composed with.
    pub(in crate::executor) fn write_redirect_diagnostic_routed_with_prefix(
        &mut self,
        cmd: &CommandNode,
        message: &[u8],
        prefix: &str,
    ) -> Result<(), ExecuteError> {
        let failed_index = self.failing_open_redirect_index_with_prefix(cmd, message, prefix);
        let mut state = self.command_output_fd_state();
        match failed_index {
            Some(index) => {
                // Only the redirects strictly before the failing input open
                // have taken effect (GNU do_redirections stops at the error).
                let mut prefix_cmd = cmd.clone();
                prefix_cmd.redirects.truncate(index);
                let _ = self.apply_ordered_output_redirects(&prefix_cmd, &mut state)?;
            }
            None => {
                let _ = self.apply_ordered_output_redirects(cmd, &mut state)?;
            }
        }
        state.write_to_fd(self, 2, message)
    }
}

/// Whether the command's redirect lists (plain or heredoc) carry
/// any `{var}` entry — the entries whose descriptor binding exists
/// only once the dynamic-fd applier has run (redir.c:1470
/// redir_varassign). Stage auxiliary walks bracket themselves with
/// that applier when this holds (rubash#2613); lists without `{var}`
/// entries take the exact pre-#2613 path.
pub(in crate::executor) fn command_has_dynamic_fd_var_redirects(cmd: &CommandNode) -> bool {
    cmd.redirects
        .iter()
        .any(|redirect| redirect.fd_var.is_some())
        || cmd
            .heredoc_redirects
            .iter()
            .any(|redirect| redirect.fd_var.is_some())
}

fn redirect_fd_or_default(redirect: &Redirect, default_fd: u32) -> u32 {
    redirect.fd.unwrap_or_else(|| {
        redirect
            .operator
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect::<String>()
            .parse()
            .unwrap_or(default_fd)
    })
}

/// rubash#4000: the walk-level form of `FdEntry::dup_file_endpoints`
/// (rubash#2613/#3706). A `>&N`/`<&N` dup binds the target an
/// INDEPENDENT kernel duplicate of the source's open file
/// description — GNU's dup2 gives the redirector its own descriptor
/// on the same description (redir.c:1193 do_redirection_internal),
/// so the move arm's `close (redir_fd)` (redir.c:1231, r_move_*)
/// retires only the source's descriptor and an earlier `1>&9` in the
/// same list keeps writing. An Rc-cloned SharedFile instead aliases
/// the FileFd the move's persist close retires
/// (close_persistent_output_fd, rubash#1235), and the flush writes a
/// closed descriptor (`echo: write error: Bad file descriptor`).
/// FileFd::duplicate is the same F_DUPFD_CLOEXEC / DuplicateHandle
/// save dup: same open file description, shared offset, independent
/// handle. A dup failure (descriptor exhaustion) falls back to the
/// shared clone — the walk must not fail a redirect GNU's
/// descriptor-table dup2 performs without allocating a fresh number.
fn dup_walk_file_endpoint(file: &Rc<FileFd>) -> Rc<FileFd> {
    file.duplicate().unwrap_or_else(|_| Rc::clone(file))
}

/// rubash#4000: apply dup_walk_file_endpoint to a resolved dup
/// target — only SharedFile carries a retirable kernel handle.
fn dup_walk_bound_target(target: OutputTarget) -> OutputTarget {
    match target {
        OutputTarget::SharedFile(file) => OutputTarget::SharedFile(dup_walk_file_endpoint(&file)),
        other => other,
    }
}

/// Whether fd `fd` is dup2-able in the state the scan has reached: the
/// overlay decides first (fds this command's earlier redirects opened or
/// closed), then the fd table; an absent entry for fds 0-2 is the
/// process's implicit stdio — always open, exactly the fallback
/// open_compound_output_redirects documents for its own dups.
/// rubash#2316: whether the endpoint fd `fd` is bound to, in the
/// state the gate scan has reached, is a connected socket. The
/// scan's positional overlay (the binding the last earlier entry of
/// the same list recorded for the fd) decides first; with no
/// earlier binding the ambient table judges, through the #2276
/// spelling-open error (Some exactly for socket endpoints).
pub(in crate::executor) fn scan_endpoint_is_socket(
    executor: &Executor,
    fd: u32,
    opened_socket: &HashMap<u32, bool>,
) -> bool {
    match opened_socket.get(&fd) {
        Some(is_socket) => *is_socket,
        None => executor.fd_alias_spelling_open_error(fd).is_some(),
    }
}

pub(in crate::executor) fn dup_source_fd_open(
    table: &FdTable,
    fd: u32,
    opened: &HashMap<u32, bool>,
) -> bool {
    if let Some(is_open) = opened.get(&fd) {
        return *is_open;
    }
    if table.has_entry(fd) {
        !table.is_closed(fd)
    } else {
        fd <= 2
    }
}

/// GNU redir.c:149-176 redirection_error EBADF filename. The naming
/// follows the redirect's INSTRUCTION, and the TRANSLATE_REDIRECT
/// overwrite touches flags/rflags only (redir.c:891-894) — the
/// instruction redirection_error's switch sees is the one the parser
/// built:
/// - NUMBER instructions (`N>&M` / `N>&M-` literal digits —
///   r_duplicating_input/output, r_move_input/output) name the SOURCE
///   fd: `itos(redirectee.dest)` (redir.c:157-162). `fallback` carries
///   that dest (the parsed source; -1 cases pass the redirector).
/// - r_move_*_word hits `default` → `itos(redirector.dest)` for EVERY
///   redirector, 0/1 included (a word move never reaches the
///   r_duplicating_*_word arms).
/// - r_duplicating_*_word names the operand word at redirectors 0/1
///   and `itos(redirector.dest)` otherwise (redir.c:163-176).
///   `raw_word` is the unexpanded target with any `&` marker and no
///   dash stripping: a trailing `-` is what make_cmd.c:704-716 turned
///   into the move family, so it selects the word-move naming arm.
pub(in crate::executor) fn dup_bad_fd_name(
    raw_word: &str,
    redirector: u32,
    fallback: u32,
) -> String {
    let base = raw_word.strip_suffix('-').unwrap_or(raw_word);
    let move_word = base.len() != raw_word.len();
    if !base.is_empty() && base.chars().all(|ch| ch.is_ascii_digit()) {
        return fallback.to_string();
    }
    if move_word || redirector > 1 {
        redirector.to_string()
    } else {
        base.to_string()
    }
}

#[cfg(test)]
mod redirect_prescan_tests {
    use super::*;
    use crate::parser::RedirectKind;

    fn entry(kind: RedirectKind, fd: Option<u32>) -> Redirect {
        Redirect {
            kind,
            fd,
            fd_var: None,
            operator: String::new(),
            operator_metadata: Box::new(WordMetadata::literal(0, String::new(), String::new())),
            target: String::new(),
            target_metadata: Box::new(WordMetadata::literal(0, String::new(), String::new())),
            target_start_position: None,
            append: false,
            clobber: false,
            memo_source: None,
        }
    }

    #[test]
    fn only_mirror_projections_are_deduplicated() {
        let mut cmd = CommandNode::new();
        let mut r = entry(RedirectKind::Output, Some(1));
        r.operator = ">".into();
        r.target = "a\x1fb".into();
        cmd.redirects = vec![r.clone(), r.clone()];
        r.target_start_position = Some((9, 12));
        r.fd_var = Some("v".into());
        cmd.redirect_out = Some(Box::new(r.clone()));
        r.fd = Some(2);
        cmd.redirect_err = Some(Box::new(r.clone()));
        cmd.redirect_err_append = Some(Box::new(r));
        let rows = Executor::redirect_gate_candidates(&cmd);
        assert_eq!(rows.len(), 3);
        assert!(std::ptr::eq(rows[0], &cmd.redirects[0]));
        assert!(std::ptr::eq(rows[1], &cmd.redirects[1]));
        assert!(std::ptr::eq(rows[2], cmd.redirect_err.as_deref().unwrap()));
    }

    #[test]
    fn synthetic_operator_preserves_legacy_key_collision() {
        let mut a = entry(RedirectKind::Output, Some(1));
        a.operator = ">".into();
        a.target = "x\x1fSome(2)\x1fy".into();
        let mut b = entry(RedirectKind::Output, Some(2));
        b.operator = ">\x1fSome(1)\x1fx".into();
        b.target = "y".into();
        assert!(Executor::same_redirect_gate_key(&a, &b));
        b.target.push('z');
        assert!(!Executor::same_redirect_gate_key(&a, &b));
    }

    #[test]
    fn last_position_matches_each_ordered_suffix() {
        use RedirectKind::*;
        let mut dynamic = entry(Output, Some(1));
        dynamic.fd_var = Some("v".into());
        let entries = [
            entry(Input, None),
            entry(CombinedOutput, None),
            entry(Append, Some(0)),
            entry(DuplicateOutput, None),
            dynamic,
            entry(HereString, Some(42)),
            entry(CloseInput, Some(42)),
            entry(ClobberOutput, Some(2)), // trailing mirror
        ];
        let candidates: Vec<_> = entries.iter().collect();
        let last = last_redirect_binds(&candidates, 7);
        assert_eq!(last, HashMap::from([(0, 2), (1, 3), (2, 1), (42, 6)]));
        // With no real list, the final mirror counts as a later binder.
        let mirrors = last_redirect_binds(&candidates, 0);
        assert_eq!(mirrors.get(&2), Some(&7));
        assert_eq!(redirect_bound_fds(&entries[4]), [None, None]);
        assert!(last_redirect_binds(&[], 0).is_empty());
    }
}
