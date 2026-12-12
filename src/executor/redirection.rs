//! redirection module.
//!
//! GNU Bash source ownership:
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
    path_handle_cache: std::cell::RefCell<HashMap<u32, std::rc::Rc<crate::fd::RedirectFile>>>,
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

    pub(in crate::executor) fn reject_invalid_redirects(
        &mut self,
        cmd: &CommandNode,
        settle_superseded_net_outputs: bool,
        undoable_walk: bool,
    ) -> Result<Option<RedirectRejection>, ExecuteError> {
        // rubash#3828: this gate is an early redirect walk of the
        // command — retire pending preopened handles an earlier
        // command left behind, so a leftover can never bind this
        // command's list. Consumers verify the recorded target, so
        // an early retire can only cost a re-open, never a wrong
        // bind.
        // rubash#3875: the retirement is scoped by the channel's
        // generation (Executor::preopened_generation), not a blanket
        // clear: this command's own preparatory walks — a compound
        // prepare phase, a pipeline admission probe, a procsub
        // materialization — park their opens BEFORE this gate runs
        // and the bind walks after it must adopt those handles (a
        // re-open by path fails EACCES on a target the first open
        // created without owner-write, umask masking 0200). Those
        // walks all run inside the current generation, so only
        // handles stamped by an OLDER generation retire here; a
        // pipeline stage subshell's transferred entries (re-keyed,
        // stamped by the transfer) are additionally exempted once
        // via the one-shot flag, consumed here.
        if !self.preopened_pending_preserved_once.replace(false) {
            let generation = self.preopened_generation.get();
            self.pending_preopened_redirects
                .borrow_mut()
                .retain(|_, (_, _, parked_generation)| *parked_generation == generation);
        }
        let candidates = Self::redirect_gate_candidates(cmd);

        // GNU applies the list left to right (redir.c:246 do_redirections
        // for-loop); a dup only sees fds opened by redirects BEFORE it
        // (`cmd <&7 7<f` still fails — GNU opens in order). fd_table
        // carries the ambient state; `opened` overlays the fds this
        // command's earlier redirects opened/closed/duped for the scan.
        let mut opened: HashMap<u32, bool> = HashMap::new();
        // rubash#2316: the endpoint class each fd is bound to by the
        // entries BEFORE the current one in this list — true when that
        // binding is a connected socket. It overlays `opened` the same
        // way `opened` overlays the ambient table: every entry that
        // binds an fd records the class of what it bound (a net open
        // records socket; a file/text/heredoc bind records non-socket;
        // a dup records its source's class as resolved at the dup's
        // own position). The /dev/fd spelling judgment below reads
        // the endpoint the ordered walk would open AT the spelling's
        // position — GNU's single walk (redir.c:237) opens the
        // at-position binding, so a source rebound earlier in the
        // list is judged by its list binding, not the ambient table.
        let mut opened_socket: HashMap<u32, bool> = HashMap::new();
        // rubash#2281: how many of fd_var_pending_closes the scan has
        // folded into `opened` so far (the records are stored in walk
        // order; see the fold at the top of the candidate loop).
        let mut folded_closes = 0usize;

        // rubash#2098: for each candidate, whether a LATER candidate
        // also supplies fd 0 (the fd0_stdin_redirect_winner predicate:
        // fd 0 with an input-supplying kind). GNU's ordered walk opens
        // EVERY fd-0 redirect — a superseded entry's descriptor is
        // replaced by the winner's dup2, but its open already ran. The
        // #1950 winner-probe design validates net targets without
        // connecting and lets only the winner's bind connect, so a
        // losing net entry's open must be settled in this gate — the
        // one walk every funnel passes exactly once — while the winner
        // stays probe-pure (its bind performs the single connect).
        //
        // rubash#2121 generalizes the scan behind both settlements:
        // every candidate's BOUND fds (the redirector side its apply
        // binds — combined forms bind 1+2, every other file/dup/close
        // form its single redirector, a {var} form a fresh descriptor
        // that supersedes nothing) accumulate over the later
        // candidates into one map, and "fully superseded" is judged
        // against it. The fd-0 supplier set is the fd-0 slice of that
        // map; it also counts an output form spelled onto fd 0
        // (`0> file` binds fd 0 exactly like an input form does in
        // do_redirections), which the #2098 kind list missed.
        //
        // Only REAL list entries count as later binders. The mirror
        // fields appended after `cmd.redirects` are projections OF
        // those entries, not list members: a combined entry projects
        // to an fd-1 mirror and an fd-2 mirror with distinct semantic
        // keys, so counting mirrors would judge the entry superseded
        // by its own projection and settle a WINNER (an extra connect
        // the flush then repeats). When the list itself is empty the
        // mirrors are the only representation and do form the list.
        let real_redirect_count = cmd.redirects.len();
        // Only a network target needs a suffix query. Build one index on
        // its first query, after expansion. Ordinary redirects never scan
        // ahead or allocate any suffix sets (GNU redir.c:237-261).
        let mut last_binds = None;
        let mut bound_later = |index: usize, fd: u32| {
            last_binds
                .get_or_insert_with(|| last_redirect_binds(&candidates, real_redirect_count))
                .get(&fd)
                .is_some_and(|&last| last > index)
        };

        // rubash#3991: a shadow of the descriptor space the ordered
        // walk evolves (see FdWalkSpace in trap_exec.rs), advanced
        // one entry behind the scan. GNU's undo saves are real
        // descriptors in the walk's one space (add_undo_redirect,
        // redir.c:1296), so a dup whose source is an earlier entry's
        // save slot is open at its position even though neither the
        // ambient table nor this scan's `opened` overlay has the
        // slot — without the shadow the scan rejected
        // `echo W10 9>o1.txt 1>&10` (after `exec 9>seed.txt`) with
        // EBADF for a descriptor GNU's walk holds open. The previous
        // fixed entry's saves are registered at the top of the next
        // candidate (fd_walk_register_saves), after that candidate's
        // pending-close fold and before any of its checks — the
        // deferral mirrors this gate's own discipline (an entry's
        // effects are recorded only after its checks pass) and the
        // applier's position (a save is visible to every later
        // entry, never to its own entry's checks). Only real list
        // entries advance the shadow; the mirror fields appended
        // after cmd.redirects are projections of entries the shadow
        // already passed (when the list itself is empty, the
        // mirrors ARE the list and do advance it).
        let mut gate_walk = super::trap_exec::FdWalkSpace::new();
        let mut gate_occupied: std::collections::HashSet<u32> = std::collections::HashSet::new();
        let mut prev_fixed: Option<(usize, &Redirect)> = None;

        for (index, redirect) in candidates.iter().enumerate() {
            // rubash#2281: fold this command's recorded {var} closes
            // into the scan at their walk positions. The applier only
            // RECORDED a `{v}<&-` close (rubash#2272); without the
            // fold the entry is invisible here (the fd_var non-dup arm
            // below skips it), so a later dup of the closed descriptor
            // validated against the still-open ambient table entry —
            // `cmd {v}<&- {w}<&9` (v=9) delivered a dup GNU rejects
            // with EBADF (redir.c:237: the walk's close at position p
            // poisons every source check after p). Each record folds
            // exactly once, at the first candidate past its position,
            // so a same-list rebind of the descriptor after the close
            // still wins for later entries. The generation stamp
            // confines the fold to the records of THIS command's
            // applier run.
            if self.fd_var_pending_close_generation == self.fd_var_close_generation {
                while folded_closes < self.fd_var_pending_closes.len()
                    && self.fd_var_pending_closes[folded_closes].0 < index
                {
                    let closed_fd = self.fd_var_pending_closes[folded_closes].1;
                    opened.insert(closed_fd, false);
                    opened_socket.insert(closed_fd, false);
                    gate_walk.insert(closed_fd, super::trap_exec::FdWalkBinding::Closed);
                    folded_closes += 1;
                }
            }
            // rubash#3991: register the previous fixed entry's undo
            // saves into the scan (see the shadow's declaration
            // above): each save slot joins the open set, carrying
            // the endpoint class of the descriptor the save copies.
            if let Some((prev_index, prev)) = prev_fixed.take() {
                let saves = if undoable_walk {
                    let Some(saves) =
                        self.try_fd_walk_register_saves(&mut gate_walk, prev, &gate_occupied)
                    else {
                        let prev_target = self.expand_redirect_target(prev);
                        let err_name = self.undo_save_error_target_name(prev, &prev_target);
                        let mut stderr = Vec::new();
                        writeln!(
                            &mut stderr,
                            "{}redirection error: cannot duplicate fd: Too many open files",
                            self.script_name_prefix()
                        )?;
                        writeln!(
                            &mut stderr,
                            "{}{err_name}: Too many open files",
                            self.compound_redirect_error_prefix(cmd)
                        )?;
                        self.write_redirect_diagnostic_at(cmd, prev_index, &stderr)?;
                        self.exit_code = 1;
                        return Ok(Some(RedirectRejection::Command));
                    };
                    saves
                } else {
                    self.fd_walk_register_saves(&mut gate_walk, prev, &gate_occupied)
                };
                for (slot, source) in saves {
                    gate_occupied.insert(slot);
                    opened.insert(slot, true);
                    let socket = scan_endpoint_is_socket(self, source, &opened_socket);
                    opened_socket.insert(slot, socket);
                }
                self.fd_walk_record_fixed_entry(&mut gate_walk, prev);
            }
            if (index < real_redirect_count || real_redirect_count == 0)
                && redirect.fd_var.is_none()
            {
                if let Some(fd) = redirect.fd {
                    gate_occupied.insert(fd);
                }
                prev_fixed = Some((index, redirect));
            }
            if matches!(redirect.kind, crate::parser::RedirectKind::HereString) {
                // rubash#2292: a here-string DOES bind its redirector
                // for the ordered-effects scan — GNU stages the body
                // on a real descriptor at this list position
                // (here_document_to_fd, redir.c:423, reached for
                // r_reading_string at redir.c:1072), so a later
                // `<&N` dup in the same list copies it. The entry
                // otherwise needs no gate checks and keeps its skip.
                opened.insert(redirect.fd.unwrap_or(0), true);
                opened_socket.insert(redirect.fd.unwrap_or(0), false);
                continue;
            }
            // GNU redir.c:298 redirection_expand -> expand_words_no_vars:
            // the redirect word's expansion carries the nounset check, and
            // it fires when THAT redirect applies — before its own open and
            // before any later redirect (so the diagnostic routes through
            // the fd 2 bindings applied so far, like issue #250). The
            // report names the BARE variable (`nope: unbound variable`,
            // err_unboundvar without the sigil). The error is a fatal word
            // expansion error whose containment follows where
            // do_redirections runs — the main shell for builtin/function
            // targets, a forked child for external ones — so the walker
            // reports here and hands the fatal class back to the caller
            // (rubash#535).
            if let Some(name) = self.redirect_word_nounset_hit(redirect) {
                let mut stderr = Vec::new();
                // rubash#3406: a redirection_expand failure inside
                // the walk is the same do_redirections moment as
                // reject_redirect_at — same class prefix.
                writeln!(
                    &mut stderr,
                    "{}{name}: unbound variable",
                    self.compound_redirect_error_prefix(cmd)
                )?;
                self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
                self.exit_code = 1;
                return Ok(Some(RedirectRejection::FatalNounset));
            }
            // GNU redir.c:298 redirection_expand -> expand_words_no_vars:
            // `:?`, bad substitution, and `:=` in a redirect word run at
            // the same ordered do_redirections expansion point as nounset
            // (routing diagnostics through earlier fd-2 redirects and
            // containing external-command fatals in the forked child).
            if redirect.kind != crate::parser::RedirectKind::HereDoc {
                let target_word = redirect.target.as_str();
                if !((target_word.starts_with(">(") || target_word.starts_with("<("))
                    && target_word.ends_with(')'))
                {
                    let raw_target = (!redirect.target_metadata.raw.is_empty())
                        .then_some(redirect.target_metadata.raw.as_str());
                    if let Some((name, message, status)) = self
                        .parameter_expansion_error_in_redirect_word_with_raw(
                            target_word,
                            raw_target,
                        )
                    {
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
                        if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                            return Ok(Some(RedirectRejection::FatalNounset));
                        }
                        return Ok(Some(RedirectRejection::Command));
                    }
                    self.apply_parameter_assignment_expansions_in_word(target_word);
                }
            }
            let was_evalerror_pending = self.evalerror_pending.get();
            let (target, captured_subscript_diags) =
                crate::executor::arithmetic::with_operand_subscript_diag_capture(|| {
                    self.expand_redirect_target(redirect)
                });
            if !captured_subscript_diags.is_empty() {
                let mut stderr = Vec::new();
                for line in &captured_subscript_diags {
                    let _ = writeln!(&mut stderr, "{line}");
                }
                self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
                let nounset = self.shell_state.arithmetic_nounset_error.replace(false);
                self.shell_state.arithmetic_expansion_error.set(false);
                self.shell_state.arithmetic_fatal_error.set(false);
                if nounset {
                    if self.expansion_error_is_interactive_discard() {
                        self.note_unit_expansion_error_discard();
                        self.exit_code = 1;
                        self.command_expansion_failed.set(true);
                        return Err(ExecuteError::ExpansionFailure(1));
                    }
                    self.exit_code = 1;
                    return Ok(Some(RedirectRejection::FatalNounset));
                }
                self.exit_code = 1;
                if self.heredoc_error_command_runs_in_main_shell(cmd) {
                    self.persist_discard_output_redirect_prefix(cmd, index)?;
                    self.command_expansion_failed.set(true);
                    self.evalerror_arith_pending.set(true);
                    if self.posix_mode_enabled() && !self.invocation_interactive() {
                        return Ok(Some(RedirectRejection::ArithFatal));
                    }
                    return Err(ExecuteError::ExpansionFailure(1));
                }
                self.evalerror_pending.set(was_evalerror_pending);
                return Ok(Some(RedirectRejection::Command));
            }
            // GNU subst.c:12663-12668: failglob inside redirection_expand
            // prints `no match: WORD' (done, at the expansion) and DISCARDs
            // the command list with status 1 — the command never runs and
            // nothing opens. This gate is the FIRST expansion site of a
            // simple command's redirect list, so it owns the abort.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            // rubash#4300: an arithmetic error inside this redirect
            // word was already reported at expansion time (see
            // redirect_target_arithmetic_error); GNU redir.c stops
            // there — the failed word never reaches the ambiguity
            // classification below, and the failure is the current
            // command's only (rc=1, the script continues).
            if let Some(verdict) = self.redirect_target_arithmetic_error(redirect) {
                self.exit_code = 1;
                return Ok(Some(verdict));
            }
            let raw_word = redirect
                .target_metadata
                .raw
                .strip_prefix('&')
                .unwrap_or(&redirect.target_metadata.raw);
            let expanded_word = target.strip_prefix('&').unwrap_or(&target);
            let file_open_kind = matches!(
                redirect.kind,
                crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::ReadWrite
                    | crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
                    | crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::CombinedAppend
            );
            let is_dup_kind = matches!(
                redirect.kind,
                crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::DuplicateOutput
            );
            // fd_var ({var}<>) redirects allocate dynamically at apply time
            // (redir.c redir_varassign); only their DUP forms carry
            // gate-visible errors — `{v}>&word` (non-digit word) is
            // AMBIGUOUS_REDIRECT reported under the VARIABLE name
            // (redir.c:137-138: the REDIR_VARASSIGN && error<0 branch uses
            // the redirector word), and `{v}>&N` with N closed is the
            // plain EBADF shape. File-open {var} forms need no gate check —
            // except the RESTRICTED_SHELL one: `{v}> f` is still
            // r_output_direction for WRITE_REDIRECT (command.h:57 takes the
            // direction, not the redirector spelling), so it is refused
            // before the allocation like any other write form.
            if redirect.fd_var.is_some() && !is_dup_kind {
                if is_restricted_write_redirect(&redirect.kind)
                    && crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "restricted",
                    )
                {
                    // One per-entry order for every refusal site: ambiguity
                    // (under the variable name, redir.c:137-138) resolves
                    // before the restricted refusal (redir.c:911-919).
                    let stderr = self.restricted_write_entry_diagnostic(redirect)?;
                    self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
                    self.exit_code = 1;
                    return Ok(Some(RedirectRejection::Command));
                }
                continue;
            }
            let default_redirector = if redirect.kind == crate::parser::RedirectKind::DuplicateInput
            {
                0
            } else {
                1
            };
            let redirector = redirect.fd.unwrap_or(default_redirector);

            // ---- validation FIRST: a redirect never invalidates itself
            // (GNU applies the redirector's own dup2 before the move's
            // close, redir.c:1153-1166), so the ordered fd effects of THIS
            // entry are recorded only after its checks pass. ----
            // rubash#1396: `>&-` / `<&-` (CloseOutput/CloseInput) close the
            // fd. Mark it closed in `opened` so a later `2>&1` sees the
            // closed fd and fails with EBADF (GNU redir.c:798-803).
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::CloseOutput | crate::parser::RedirectKind::CloseInput
            ) {
                opened.insert(redirector, false);
                opened_socket.insert(redirector, false);
                continue;
            }
            if !(file_open_kind || is_dup_kind) {
                // rubash#2292: a heredoc entry DOES bind its
                // redirector for the scan — GNU's here_document_to_fd
                // (redir.c:423) places the body on a real descriptor
                // at this list position and do_redirections dup2's it
                // onto the redirector (redir.c:1065-1072), so a later
                // `<&N` dup in the same list copies that body
                // (`cat 3<<EOF <<EOF2 <&3` was rejected with EBADF
                // because the entry recorded no effect). Other
                // non-file, non-dup kinds carry no fd effects for
                // the scan.
                if matches!(redirect.kind, crate::parser::RedirectKind::HereDoc) {
                    opened.insert(redirect.fd.unwrap_or(0), true);
                    opened_socket.insert(redirect.fd.unwrap_or(0), false);
                }
                continue;
            }

            // ---- dup redirections: [N]<&WORD / [N]>&WORD ----------------
            if is_dup_kind {
                if is_closed_redirect_target(&target) {
                    opened.insert(redirector, false);
                    opened_socket.insert(redirector, false);
                    continue;
                }
                // {var}>&word: the varassign word rules (redir.c:784-843
                // with REDIR_VARASSIGN). A digit target still dups fd N
                // (the allocate-and-dup runs at redir_varassign); a
                // non-digit word never reaches the r_err_and_out arm
                // (redirector is a word, not dest 1) — AMBIGUOUS_REDIRECT
                // under the variable name.
                if let Some(name) = redirect.fd_var.as_deref() {
                    if let Some((fd, _move_fd)) = redirect_target_fd_and_move(&target) {
                        if !dup_source_fd_open(&self.fd_table, fd, &opened) {
                            // move_fd=true shape: the REDIR_VARASSIGN pre-dup
                            // (redir.c:1122-1127 fcntl F_DUPFD) sys_errors
                            // the same two-line diagnostic as the move undo.
                            return self
                                .reject_with_dup_bad_fd(cmd, index, fd, true, raw_word, redirector)
                                .map(|_| Some(RedirectRejection::Command));
                        }
                        continue;
                    }
                    if !expanded_word.chars().all(|ch| ch.is_ascii_digit())
                        || expanded_word
                            .parse::<i64>()
                            .ok()
                            .and_then(|value| u32::try_from(value).ok())
                            .is_none()
                    {
                        return self
                            .reject_redirect_at(cmd, index, &format!("{name}: ambiguous redirect"))
                            .map(|_| Some(RedirectRejection::Command));
                    }
                    continue;
                }
                // GNU redir.c:784-843 (do_redirection_internal,
                // TRANSLATE_REDIRECT): the dup-word operand of [N]<&WORD /
                // [N]>&WORD expands through redirection_expand
                // (redir.c:298) — a process-substitution word expands to
                // its substitution filename, which is a non-digit word, and
                // the final `else` returns AMBIGUOUS_REDIRECT; redirection_
                // error (redir.c:186-190) re-expands the word with
                // W_NOCOMSUB|W_NOPROCSUB for the message, so the diagnostic
                // carries the LITERAL `<(echo x)` text (rubash#340:
                // `cat <& <(echo x)` -> `<(echo x): ambiguous redirect`,
                // rc=1). The one exception is `>&WORD` with redirector 1
                // (r_err_and_out, redir.c:832-838): the expanded filename
                // opens for stdout+stderr and the command runs (GNU probe:
                // `cat >& <(echo x)` is rc=0, silent).
                if crate::parser::raw_word_has_unquoted_process_substitution(raw_word)
                    && !(redirect.kind == crate::parser::RedirectKind::DuplicateOutput
                        && redirector == 1
                        && !raw_word.ends_with('-'))
                {
                    return self
                        .reject_redirect_at(cmd, index, &format!("{raw_word}: ambiguous redirect"))
                        .map(|_| Some(RedirectRejection::Command));
                }
                // A dup-kind target WITHOUT the `&` marker is rubash's own
                // materialized form — command_with_process_substitution_
                // files rewrites an external command's `<&N` operand to the
                // temp file holding fd N's remaining bytes (the rewrite only
                // runs when fd N was open, so validation already happened).
                // GNU never sees such an operand; skip the word rules.
                if !target.starts_with('&') {
                    opened.insert(redirector, true);
                    opened_socket.insert(redirector, false);
                    continue;
                }
                // Digit forms `&N` / `&N-` (possibly via expansion).
                let dup_target = redirect_target_fd_and_move(&target);
                // Move-ness is a parse-time property of the RAW word
                // (make_cmd.c:704-716 strips a trailing '-' before the
                // word ever expands): a dash the expansion alone
                // produced (`8>&$x` with x=10-) leaves
                // r_duplicating_output_word, whose expanded `10-` fails
                // all_digits and is AMBIGUOUS_REDIRECT — it is not a
                // move and must fall through to the word-form rules.
                let raw_move = raw_word.ends_with('-');
                let expanded_move_only =
                    dup_target.is_some_and(|(_, expanded_move)| expanded_move) && !raw_move;
                if !expanded_move_only {
                    if let Some((fd, _expanded_move)) = dup_target {
                        let move_fd = raw_move;
                        // GNU redir.c do_redirection_internal guards the
                        // whole dup/move apply with `redir_fd != redirector`:
                        // a self-dup/self-move never reaches the dup2, so it
                        // succeeds even when the fd is closed, and a self-move
                        // does not close anything (rubash#1236). It also
                        // changes nothing, so the opened bookkeeping is left
                        // exactly as it was (a closed fd stays closed for a
                        // later dup in the same list).
                        if fd == redirector {
                            continue;
                        }
                        if !dup_source_fd_open(&self.fd_table, fd, &opened) {
                            // redir.c:1171-1175: the move's source-close
                            // undo save — whose failed fcntl prints the
                            // `cannot duplicate fd` line — runs only on an
                            // RX_UNDOABLE walk whose redirector is open at
                            // this position.
                            let cannot_duplicate = move_fd
                                && self.output_walk_is_undoable(cmd)
                                && dup_source_fd_open(&self.fd_table, redirector, &opened);
                            return self
                                .reject_with_dup_bad_fd(
                                    cmd,
                                    index,
                                    fd,
                                    cannot_duplicate,
                                    raw_word,
                                    redirector,
                                )
                                .map(|_| Some(RedirectRejection::Command));
                        }
                        // The dup itself succeeds (GNU dup2 at redir.c:1153);
                        // the command-scoped application sites own the binding
                        // and the move's close.
                        opened.insert(redirector, true);
                        opened_socket.insert(
                            redirector,
                            scan_endpoint_is_socket(self, fd, &opened_socket),
                        );
                        if move_fd {
                            opened.insert(fd, false);
                            opened_socket.insert(fd, false);
                        }
                        continue;
                    }
                }
                // Word forms (redir.c:784-843 TRANSLATE_REDIRECT).
                // Zero-field expansion → redirection_expand NULL →
                // AMBIGUOUS_REDIRECT reporting the RAW word.
                if expanded_word.is_empty() && !raw_word_has_quoted_span(raw_word) {
                    return self
                        .reject_redirect_at(cmd, index, &format!("{raw_word}: ambiguous redirect"))
                        .map(|_| Some(RedirectRejection::Command));
                }
                if expanded_word == "-" {
                    continue; // `>&$x` with x=- → close (redir.c:798-803)
                }
                if expanded_word.chars().all(|ch| ch.is_ascii_digit()) {
                    // all_digits("") is vacuously true (general.c:233) but
                    // valid_number("") fails (general.c:243) → dest -1 →
                    // dup2(-1) EBADF. A digit word that parses dups that fd.
                    match expanded_word
                        .parse::<i64>()
                        .ok()
                        .and_then(|value| u32::try_from(value).ok())
                    {
                        Some(fd) => {
                            // Self-dup/self-move: never rejected and the
                            // opened state is unchanged (see the digit-form
                            // branch above; redir.c's
                            // `redir_fd != redirector` guard).
                            if fd == redirector {
                                continue;
                            }
                            if !dup_source_fd_open(&self.fd_table, fd, &opened) {
                                return self
                                    .reject_with_dup_bad_fd(
                                        cmd, index, fd, false, raw_word, redirector,
                                    )
                                    .map(|_| Some(RedirectRejection::Command));
                            }
                            opened.insert(redirector, true);
                            opened_socket.insert(
                                redirector,
                                scan_endpoint_is_socket(self, fd, &opened_socket),
                            );
                        }
                        None => {
                            // dest -1: EBADF text per redir.c:149-176 — the
                            // raw word for redirector 0/1 dup-WORD
                            // instructions, the redirector number otherwise.
                            let name = dup_bad_fd_name(raw_word, redirector, redirector);
                            return self
                                .reject_redirect_at(
                                    cmd,
                                    index,
                                    &format!("{name}: Bad file descriptor"),
                                )
                                .map(|_| Some(RedirectRejection::Command));
                        }
                    }
                    continue;
                }
                // A source word ending in `-` never reaches the
                // r_err_and_out translation (that arm requires
                // r_duplicating_output_word, redir.c:832; the dash already
                // made make_redirection build r_move_output_word,
                // make_cmd.c:716) — a non-digit expansion is
                // AMBIGUOUS_REDIRECT reporting the expanded word with the
                // dash stripped (make_cmd.c:709-710 mutated the word).
                let move_word = raw_word.ends_with('-');
                // Non-digit, non-empty word: `>&word` with redirector 1 and
                // no varassign is r_err_and_out (redir.c:832-838) — a file
                // open, not a dup. Everything else is AMBIGUOUS_REDIRECT
                // reporting the EXPANDED word (redir.c:839-843 + :186-190).
                let dup_output_err_and_out = !move_word
                    && redirect.kind == crate::parser::RedirectKind::DuplicateOutput
                    && redirector == 1;
                if !dup_output_err_and_out {
                    let diagnostic_word = expanded_word
                        .strip_suffix('-')
                        .filter(|_| move_word)
                        .unwrap_or(expanded_word);
                    return self
                        .reject_redirect_at(
                            cmd,
                            index,
                            &format!("{diagnostic_word}: ambiguous redirect"),
                        )
                        .map(|_| Some(RedirectRejection::Command));
                }
                // RESTRICTED_SHELL (redir.c:919-924): the translated
                // r_err_and_out IS a WRITE_REDIRECT direction, so a
                // restricted shell refuses it here with the expanded
                // filename (redir.c:210) — `echo hi >& out.txt` used to slip
                // through because the raw kind is still DuplicateOutput.
                if crate::builtins::set::shell_option_enabled(
                    &self.shell_state.env_vars,
                    "restricted",
                ) {
                    return self
                        .reject_redirect_at(
                            cmd,
                            index,
                            &format!("{expanded_word}: restricted: cannot redirect output"),
                        )
                        .map(|_| Some(RedirectRejection::Command));
                }
                // r_err_and_out falls through to the file-open class with
                // the stripped word as filename.
            }

            // ---- file-open redirections --------------------------------
            if expanded_word.is_empty() {
                // Multi-field split or zero-field expansion: both are the
                // redirection_expand NULL condition (redir.c:325-333); an
                // anchored quoted-null single empty field is NOT.
                if self.redirect_operand_ambiguous(redirect, &redirect.target_metadata.raw, &target)
                    || !raw_word_has_quoted_span(raw_word)
                {
                    return self
                        .reject_redirect_at(cmd, index, &format!("{raw_word}: ambiguous redirect"))
                        .map(|_| Some(RedirectRejection::Command));
                }
                // One anchored empty field: the open itself fails —
                // open("") → ENOENT on every flag combination, so the
                // diagnostic is deterministic without touching the disk.
                return self
                    .reject_redirect_at(cmd, index, ": No such file or directory")
                    .map(|_| Some(RedirectRejection::Command));
            }
            if self.redirect_operand_ambiguous(redirect, &redirect.target_metadata.raw, &target) {
                return self
                    .reject_redirect_at(cmd, index, &format!("{raw_word}: ambiguous redirect"))
                    .map(|_| Some(RedirectRejection::Command));
            }
            // RESTRICTED_SHELL (vendored redir.c:919-924): after the
            // redirectee expands and passes the ambiguity checks, a
            // restricted shell refuses every WRITE_REDIRECT direction
            // (command.h:57 — `>` `>>` `<>` `&>` `&>>` `>|`, on ANY target,
            // slash-free ones and /dev/null included) with
            // "<filename>: restricted: cannot redirect output"
            // (redir.c:210) and skips the open — `<>` never creates, `>`
            // never truncates. Read-only input is NOT in WRITE_REDIRECT and
            // stays allowed (#804 gap 11/12: the old slash-in-target scan
            // inverted both cells).
            if is_restricted_write_redirect(&redirect.kind)
                && crate::builtins::set::shell_option_enabled(
                    &self.shell_state.env_vars,
                    "restricted",
                )
            {
                // redirection_error (redir.c:186-190) re-expands the word
                // with W_NOCOMSUB|W_NOPROCSUB for the message: a
                // command/process-substitution target reports the LITERAL
                // `$(echo f)` text (GNU probe), a plain `$v` target reports
                // the expansion.
                let message_word = if raw_word.contains("$(")
                    || raw_word.contains("<(")
                    || raw_word.contains(">(")
                {
                    raw_word
                } else {
                    &*target
                };
                return self
                    .reject_redirect_at(
                        cmd,
                        index,
                        &format!("{message_word}: restricted: cannot redirect output"),
                    )
                    .map(|_| Some(RedirectRejection::Command));
            }
            // rubash#1963: an fd-alias target under any file-open
            // kind whose fd is closed — GNU's redir_open over the
            // /dev/fd layer fails ENOENT, reported once through
            // redirection_error (redir.c:149-176). The judgment is a
            // pure fd-table lookup against the ordered effects
            // recorded so far in this list, so the gate delivers it
            // here, before any serving face can report it a second
            // time (the no-output mirror paired with the routing
            // walk) or not at all (a builtin that never reads stdin
            // silently ignored its failed input open). Open aliases
            // pass: their serving faces own the dup semantics.
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::ClobberOutput
                    | crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::CombinedAppend
                    | crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::ReadWrite
            ) {
                if let Some(fd) = crate::special_paths::fd_alias_target(&target) {
                    if !dup_source_fd_open(&self.fd_table, fd, &opened) {
                        return self
                            .reject_redirect_at(
                                cmd,
                                index,
                                &format!("{target}: No such file or directory"),
                            )
                            .map(|_| Some(RedirectRejection::Command));
                    }
                    // rubash#2276: the alias is OPEN (the judgment
                    // above), but the spelling is an open() of the
                    // magic link (redir.c's r_input/r_output arms via
                    // redir_open), and a socket's magic link refuses
                    // the open with ENXIO — the dup faces the #1963
                    // judgment models are not this face, and the
                    // serve ladders that resolve the spelling per
                    // face (the text stdin channel, the stdio plan)
                    // cannot be relied on to refuse it.
                    // rubash#2316: the endpoint judged is the one
                    // the ordered walk would open AT THIS ENTRY —
                    // the binding the source fd carries at this list
                    // position. `opened_socket` records that binding
                    // (the last earlier entry to bind the fd wins: a
                    // net open or a dup of a socket records socket,
                    // a file/text/heredoc bind or a dup of one
                    // records non-socket, and a dup resolves its
                    // source's class at its own position, so chains
                    // compose). Only with no earlier binding does
                    // the ambient table entry judge.
                    let socket = scan_endpoint_is_socket(self, fd, &opened_socket);
                    if socket {
                        let message = crate::posix_errors::path_error(
                            &target,
                            super::shell_options::enxio_error(),
                        );
                        let text = crate::posix_errors::message(&message);
                        return self
                            .reject_redirect_at(cmd, index, &text)
                            .map(|_| Some(RedirectRejection::Command));
                    }
                }
            }
            // rubash#2098: a non-winning fd-0 NET redirect's open is
            // settled here — connect once and drop the descriptor,
            // mirroring GNU's open-then-superseded dup2 (redir.c
            // do_redirections applies the whole list in order; only
            // the last fd-0 binding survives). A connect failure is
            // the command's redirection failure, reported at this
            // entry through the fd-2 binding applied so far, exactly
            // like the file probes below (connect_net_stream already
            // printed its `connect:` pre-line). The winning entry is
            // NOT opened here: its bind performs the one connect.
            if redirect.fd.unwrap_or(0) == 0
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
                )
                && crate::special_paths::is_net_redirect_target(&target)
                && bound_later(index, 0)
                // rubash#2121: an injected group redirect is the
                // compound apply's already-performed binding, not an
                // entry of this command's list — never settle it.
                && !crate::executor::support_names::is_injected_group_redirect(redirect)
            {
                if let Err(error) = self
                    .connect_net_stream(&target)
                    .map_err(|e| crate::posix_errors::path_error(&target, e))
                {
                    let text = crate::posix_errors::message(&error);
                    return self
                        .reject_redirect_at(cmd, index, &text)
                        .map(|_| Some(RedirectRejection::Command));
                }
            }
            // rubash#2121: the output-side twin of the #2098 settlement
            // above. The output walk is validate-only for net targets
            // (#1967) and its flush opens only the FINAL binding, so a
            // net output entry whose every bound fd is superseded by a
            // later entry never connects — GNU's do_redirections opens
            // it in order and the later dup2 merely replaces it. Settle
            // it here under the same rule (connect once, drop the
            // descriptor; a refusal fails the command at this entry,
            // routed through the bindings applied so far, so a failing
            // winner is never opened). Only PARTIALLY superseded
            // entries stay unsettled: a combined entry that loses fd 1
            // but keeps fd 2 is still a winner — its flush performs the
            // one connect. ReadWrite entries are not settled here:
            // their apply opens every entry already (their fd-0 face
            // is the block above). Whether this settlement runs at all
            // is the caller's funnel classification
            // (superseded_net_output_settlement_applies): funnels with
            // a real apply open these entries themselves.
            if settle_superseded_net_outputs
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Output
                        | crate::parser::RedirectKind::Append
                        | crate::parser::RedirectKind::ClobberOutput
                        | crate::parser::RedirectKind::CombinedOutput
                        | crate::parser::RedirectKind::CombinedAppend
                )
                && crate::special_paths::is_net_redirect_target(&target)
                && {
                    // A {var} entry binds a fresh descriptor: its
                    // bound set is empty, the vacuous `all` must not
                    // read as "fully superseded".
                    let [first, second] = redirect_bound_fds(redirect);
                    first.is_some_and(|fd| bound_later(index, fd))
                        && second.is_none_or(|fd| bound_later(index, fd))
                }
                // rubash#2121: same injected-binding exclusion as the
                // fd-0 block above — a group's materialized stdio
                // bindings (`{ echo e >&2; } > net 2>&1` injects the
                // fd-1 binding as a plain Output entry the inner dup
                // then "supersedes") were already opened by the
                // compound apply; settling one connects a second time.
                && !crate::executor::support_names::is_injected_group_redirect(redirect)
            {
                if let Err(error) = self
                    .connect_net_stream(&target)
                    .map_err(|e| crate::posix_errors::path_error(&target, e))
                {
                    let text = crate::posix_errors::message(&error);
                    return self
                        .reject_redirect_at(cmd, index, &text)
                        .map(|_| Some(RedirectRejection::Command));
                }
            }
            // `<> word` opens O_RDWR|O_CREAT (make_cmd.c:682) — creating
            // the missing file is part of the redirection, not a consumer
            // side effect (rubash#264). Other open failures (bad
            // directory, permission) abort like GNU's redir_open.
            if redirect.kind == crate::parser::RedirectKind::ReadWrite
                && dev_stdio_redirect_fd(&target).is_none()
                && !crate::special_paths::is_net_redirect_target(&target)
                // rubash#1931: only a parser-recorded (unquoted) span
                // target is exempt from the open probe — a quoted
                // "<(...)" target is a literal filename whose failed
                // open must report here like any other.
                && !super::external_setup::redirect_target_span_is_recorded(redirect)
                // Registry classes (rubash#1917/#1900): a synthetic
                // /proc spelling's mapped path is not the file — the
                // class's own open face owns its outcome, so this
                // raw-path probe must not judge it (same skip class as
                // the Input probe below). The zero/full devices
                // (rubash#1898) are the same shape: their mapped name
                // is the /dev capability sentinel, and their own
                // classified probe owns the outcome.
                && crate::special_paths::synthetic_proc_content(&target).is_none()
                && !crate::special_paths::is_synthetic_link_path(&target)
                && !crate::special_paths::is_zero_device(&target)
                && !crate::special_paths::is_full_device(&target)
                && !crate::special_paths::is_random_device(&target)
            {
                // rubash#2240: anchor like the Input probe below —
                // this probe's open CREATES the file (the `<>` open
                // is part of the redirection, rubash#264), so the
                // bare mapped path planted a stray empty file in the
                // STARTUP directory after any cd (and passed its
                // verdict against that wrong file), while the real
                // bind opens at the session cwd. The empty word stays
                // un-joined (the #2211 empty-operand rule).
                let path = if target.is_empty() {
                    shell_path_to_windows(&target, &self.shell_state.env_vars)
                } else {
                    self.session_path(crate::executor::path::windows_operand_file_path(
                        shell_path_to_windows(&target, &self.shell_state.env_vars),
                        &self.shell_state.env_vars,
                    ))
                };
                // rubash#3875: an earlier walk of THIS command already
                // performed the entry's one open and parked the handle
                // (a pipeline stage's transfer keeps it across the
                // stage subshell's first gate — see the clear above);
                // re-probing would open the path a second time. The
                // parked entry stays for the bind walk to adopt.
                let already_parked = self
                    .pending_preopened_redirects
                    .borrow()
                    .get(&index)
                    .is_some_and(|(recorded, _, _)| recorded == &target);
                // rubash#3268: from a deleted cwd the joined spelling is
                // dead by construction — when the cwd anchor applies,
                // its O_RDWR|O_CREAT verdict replaces the joined-path
                // pair open's (see Executor::anchored_redirect_probe);
                // every other state keeps the pair open below.
                let probe_verdict = if already_parked {
                    Ok(())
                } else {
                    match self.anchored_redirect_probe(&target, true) {
                        Some(verdict) => verdict,
                        None => match FileFd::open_readwrite_pair(path) {
                            Ok((read_fd, _write_fd)) => {
                                // rubash#3828: this gate's O_RDWR|O_CREAT
                                // open IS the entry's one open (GNU
                                // redir.c r_input_output) — park the
                                // handle so the setup walk's probe and
                                // any later bind adopt it instead of
                                // re-opening a file created without
                                // owner-write (umask masking 0200), which
                                // fails EACCES.
                                if matches!(
                                    crate::special_paths::classify_special_path(&target),
                                    crate::special_paths::SpecialPathClass::Filesystem
                                ) {
                                    self.store_pending_preopened(index, &target, read_fd);
                                }
                                Ok(())
                            }
                            Err(error) => Err(error),
                        },
                    }
                };
                if let Err(error) = probe_verdict {
                    // posix_errors::path_error already renders the
                    // `{target}: {errno text}` shape — pass it through
                    // like the Input probe below instead of prefixing the
                    // target a second time (rubash#1237).
                    let message = crate::posix_errors::path_error(&target, error);
                    let text = crate::posix_errors::message(&message);
                    return self
                        .reject_redirect_at(cmd, index, &text)
                        .map(|_| Some(RedirectRejection::Command));
                }
            }
            // GNU applies `< word`'s open BEFORE the command runs
            // (redir.c do_redirections from execute_simple_command): a
            // failed open reports `{target}: {errno text}` through the
            // already-applied fd 2 and the command never executes —
            // in-process stdin resolution must not fall back to another
            // source on the unopenable target (rubash#525: a pipeline
            // member's `{ cat < /nonexistent; }` used to read the upstream
            // pipe and exit 0 silently). Plain Input opens have no side
            // effects, so the probe is validation-pure.
            if redirect.kind == crate::parser::RedirectKind::Input
                && dev_stdio_redirect_fd(&target).is_none()
                && !crate::special_paths::is_net_redirect_target(&target)
                // rubash#1931: recorded-span exemption only, as in the
                // ReadWrite probe above.
                && !super::external_setup::redirect_target_span_is_recorded(redirect)
                && redirect_target_fd(&target).is_none()
                // Registry classes (rubash#1917/#1900): synthetic /proc
                // content and links are validated by the open ladder
                // that serves them (probe_input_redirect on the shell
                // spelling). Their mapped Windows path never exists,
                // so this raw-path probe condemned every live /proc
                // target with a spurious ENOENT before the command
                // ran — the reject-gate face of the ladder-skip family
                // (cf. rubash#1904's comsub face).
                && crate::special_paths::synthetic_proc_content(&target).is_none()
                && !crate::special_paths::is_synthetic_link_path(&target)
                // The zero/full devices (rubash#1898): same skip —
                // the classified input ladder owns their outcome;
                // their mapped name is the /dev capability sentinel.
                // The entropy devices (niubash#758) are the same
                // shape and skip the same way.
                && !crate::special_paths::is_zero_device(&target)
                && !crate::special_paths::is_full_device(&target)
                && !crate::special_paths::is_random_device(&target)
            {
                let path = self.session_path(crate::executor::path::windows_operand_file_path(
                    shell_path_to_windows(&target, &self.shell_state.env_vars),
                    &self.shell_state.env_vars,
                ));
                // rubash#1820: an O_RDONLY probe open is NOT side-effect
                // free on a FIFO — it blocks until a writer appears and
                // consumes the rendezvous pairing, after which the real
                // open blocks forever (GNU opens the target exactly once,
                // redir.c do_redirections). An existing FIFO validates
                // through access(2) instead: ENOENT / EACCES surface with
                // the same errno the open would have produced.
                // rubash#3268: from a deleted cwd the joined spelling is
                // dead by construction — when the cwd anchor applies,
                // its verdict replaces the joined-path gate's (see
                // Executor::anchored_redirect_probe); every other state
                // keeps the gate below.
                let probe_verdict = match self.anchored_redirect_probe(&target, false) {
                    Some(verdict) => verdict,
                    None => super::shell_options::probe_input_redirect_gate(&path),
                };
                if let Err(error) = probe_verdict {
                    // posix_errors::path_error already renders the
                    // `{target}: {errno text}` shape (same convention the
                    // ReadWrite probe above consumes).
                    let message = crate::posix_errors::path_error(&target, error);
                    let text = crate::posix_errors::message(&message);
                    return self
                        .reject_redirect_at(cmd, index, &text)
                        .map(|_| Some(RedirectRejection::Command));
                }
            }
            // Checks passed — record this entry's ordered fd effect for
            // later dups in the same list: a plain file open binds its
            // redirector, an fd-alias name (redir.c /dev/fd resolution)
            // dups the aliased fd's state. The endpoint class follows
            // the same record (rubash#2316): a net open binds a
            // socket, an alias target binds its source's class at
            // this position, any other open binds a non-socket.
            if is_closed_redirect_target(&target) {
                opened.insert(redirector, false);
                opened_socket.insert(redirector, false);
            } else if let Some(source) = dev_stdio_redirect_fd(&target) {
                let open = dup_source_fd_open(&self.fd_table, source, &opened);
                opened.insert(redirector, open);
                opened_socket.insert(
                    redirector,
                    scan_endpoint_is_socket(self, source, &opened_socket),
                );
            } else {
                opened.insert(redirector, true);
                opened_socket.insert(
                    redirector,
                    crate::special_paths::is_net_redirect_target(&target),
                );
            }
        }

        if undoable_walk {
            if let Some((prev_index, prev)) = prev_fixed.take() {
                if self
                    .try_fd_walk_register_saves(&mut gate_walk, prev, &gate_occupied)
                    .is_none()
                {
                    let prev_target = self.expand_redirect_target(prev);
                    let err_name = self.undo_save_error_target_name(prev, &prev_target);
                    let mut stderr = Vec::new();
                    writeln!(
                        &mut stderr,
                        "{}redirection error: cannot duplicate fd: Too many open files",
                        self.script_name_prefix()
                    )?;
                    writeln!(
                        &mut stderr,
                        "{}{err_name}: Too many open files",
                        self.compound_redirect_error_prefix(cmd)
                    )?;
                    self.write_redirect_diagnostic_at(cmd, prev_index, &stderr)?;
                    self.exit_code = 1;
                    return Ok(Some(RedirectRejection::Command));
                }
            }
        }

        Ok(None)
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
    /// True for the ordinary in-shell walks: face 0 (the main shell),
    /// face 2 (inside a respawned `( ... ) &` body) and face 3 (inside
    /// a respawned `<(...)` / `>(...)` body), whose commands run
    /// do_redirections with RX_ACTIVE|RX_UNDOABLE exactly like the
    /// parent shell would (execute_cmd.c:854/4268/5606) — the fork
    /// already happened, so nothing inside the child replays the
    /// RX_ACTIVE head pass. Face 4 is the one-shot async-compound
    /// root: it reads false here and is consumed before the root's
    /// body executes (with_command_input_redirects_inner), so nested
    /// commands inside `{ ...; } &` are ordinary undoable walks.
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
    /// Everything else — builtins, functions, `exec`, null commands,
    /// arithmetic/conditional commands — runs do_redirections with
    /// RX_UNDOABLE in the current shell (execute_cmd.c:854/4268/5606).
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

    /// Routes one command's buffered stream pair through the command's
    /// ordered redirect state. Owner: BUILTIN buffered output (echo/printf
    /// style — rubash buffers a builtin's writes and flushes them at
    /// completion) and the closed-output external shapes (see
    /// write_external_captured_streams). GNU model: a builtin's
    /// do_redirections run in the main shell (execute_cmd.c:5606
    /// execute_builtin_or_function) and its writes go straight through the
    /// redirected descriptors, with builtins/common.c:320-334 (sh_chkwrite)
    /// folding a failed flush into `write error: ...` and the builtin's
    /// status; routing the buffered bytes through the same ordered walk
    /// reproduces the observable targets, the per-write order (each builtin
    /// command's flush happens at its own completion, in execution order),
    /// and the failure statuses.
    pub(in crate::executor) fn route_builtin_buffered_output(
        &mut self,
        cmd: &CommandNode,
        stdout: &[u8],
        stderr: &[u8],
    ) -> Result<bool, ExecuteError> {
        self.route_builtin_buffered_output_ordered(cmd, stdout, stderr, false)
    }

    /// Post-external variant of the buffered route: the child already
    /// executed with every numbered binding realized by its own spawn
    /// delivery (apply_external_fd_delivery handed it real descriptors),
    /// so this walk only routes the drained fd-1/fd-2 bytes — numbered
    /// entries resolve to their target records with NO filesystem open.
    /// Re-opening one here (the plain arm's create/truncate validation
    /// open) truncates the file the child just wrote through the
    /// descriptor and silently drops its bytes: the rubash#2368 face of
    /// the disease route_pipeline_stage_streams guards with the same
    /// flag (rubash#2255). Fds 1/2 keep full apply semantics — this
    /// walk IS their realization for the drained streams.
    pub(in crate::executor) fn route_builtin_buffered_output_resolve_only_numbered(
        &mut self,
        cmd: &CommandNode,
        stdout: &[u8],
        stderr: &[u8],
    ) -> Result<bool, ExecuteError> {
        self.route_builtin_buffered_output_ordered(cmd, stdout, stderr, true)
    }

    /// The final ordered walk writes stdout, then stderr (rubash#3324:
    /// the old stderr-first swap encoded the #1134 model — diagnostics
    /// unbuffered while output flushes at builtin exit — but GNU
    /// line-buffers stdout, shell.c:1921-1922, so diagnostics
    /// interleave with output in production order; builtins with a
    /// cross-stream order route their ordered log through
    /// route_builtin_buffered_output_chunks instead).
    pub(in crate::executor) fn route_builtin_buffered_output_ordered(
        &mut self,
        cmd: &CommandNode,
        stdout: &[u8],
        stderr: &[u8],
        resolve_only_numbered: bool,
    ) -> Result<bool, ExecuteError> {
        self.last_builtin_write_failed.set(false);
        let mut state = self.command_output_fd_state();
        // This route serves builtins executing in the current shell, so a
        // move-close whose target was closed persists past the command
        // (GNU redir.c add_undo_redirect; rubash#1235).
        state.persist_move_closes = true;
        // Post-external routing only (see
        // route_builtin_buffered_output_resolve_only_numbered): the
        // numbered bindings were the child's real descriptors, so the
        // walk resolves them without re-opening (rubash#2368). The
        // same routes drain a FOREIGN child's bytes, so a closed
        // target discards instead of reporting the builtin sh_chkwrite
        // verdict (rubash#2378; see the field's doc).
        state.resolve_only_numbered = resolve_only_numbered;
        state.foreign_drain = resolve_only_numbered;
        // rubash#3991: the post-external drain stands in for the
        // foreign child's RX_ACTIVE walk — no undo saves exist in
        // it; the in-shell builtin route keeps the undoable walk.
        state.undoable_walk = !resolve_only_numbered;
        // A failed open in THIS route keeps its historical channel:
        // the error returns as ExecuteError::IoError and the top-level
        // handler renders/routes it (rubash#1844 keeps the walk's
        // per-element report for the pipeline consumers only).
        state.open_failure_via_error = true;
        if !self.apply_ordered_output_redirects(cmd, &mut state)? {
            // A persistent `exec >&N-` closes the shell fd without adding a
            // redirect to the current command. Buffered builtins still need
            // Bash's write diagnostic instead of silently dropping output.
            if !stdout.is_empty()
                && state
                    .fd_target(1)
                    .is_some_and(|target| *target == OutputTarget::Closed)
            {
                if state.foreign_drain {
                    // rubash#2378: the foreign child's write to the
                    // closed fd already failed inside the child; drop
                    // the drained bytes, route stderr on its own
                    // binding, and leave the child's status alone.
                    self.write_state_output_or_diagnostic(cmd, &state, 1, stdout)?;
                    self.write_state_output_or_diagnostic(cmd, &state, 2, stderr)?;
                    return Ok(true);
                }
                if builtin_output_write_is_unchecked(cmd) {
                    return Ok(true);
                }
                self.write_bad_output_fd_diagnostic(cmd, &state)?;
                self.exit_code = 1;
                self.last_builtin_write_failed.set(true);
                return Ok(true);
            }
            if !stderr.is_empty()
                && state
                    .fd_target(2)
                    .is_some_and(|target| *target == OutputTarget::Closed)
            {
                // A closed fd 2 drops diagnostics silently and leaves the
                // command's status alone (GNU builtin_error writes to fd 2;
                // with fd 2 closed the write is lost and sh_chkwrite folds
                // only stdout's ferror — rubash#699 R1.3). Route stdout
                // through the state first so it is not lost with stderr.
                self.write_state_output_or_diagnostic(cmd, &state, 1, stdout)?;
                let _ = self.write_state_output_or_diagnostic(cmd, &state, 2, stderr)?;
                return Ok(true);
            }
            if !stdout.is_empty()
                && matches!(state.fd_target(1), Some(OutputTarget::CoprocStdin(_)))
            {
                self.write_state_output_or_diagnostic(cmd, &state, 1, stdout)?;
                return Ok(true);
            }
            if !stderr.is_empty()
                && matches!(state.fd_target(2), Some(OutputTarget::CoprocStdin(_)))
            {
                self.write_state_output_or_diagnostic(cmd, &state, 2, stderr)?;
                return Ok(true);
            }
            return Ok(false);
        }
        if let Some((kind, message)) = state.first_open_error.borrow_mut().take() {
            return Err(ExecuteError::IoError(std::io::Error::new(kind, message)));
        }
        if state.redirect_failed {
            // rubash#1871: a failed redirection fails the command in
            // GNU (redir.c do_redirections error → the builtin never
            // runs, status 1). The walk already printed the diagnostic
            // and set exit_code, but wrappers whose dispatch assigns
            // the builtin's own return value afterwards (printf, pwd)
            // would overwrite it with the nominal status — fold the
            // failure into the same merge flag the sh_chkwrite flush
            // failure uses (take_builtin_write_failed) so those
            // wrappers return 1 too.
            self.last_builtin_write_failed.set(true);
            return Ok(true);
        }

        if !stdout.is_empty()
            && state
                .fd_target(1)
                .is_some_and(|target| *target == OutputTarget::Closed)
        {
            if builtin_output_write_is_unchecked(cmd) {
                return Ok(true);
            }
            if !state.foreign_drain {
                self.write_bad_output_fd_diagnostic(cmd, &state)?;
                self.exit_code = 1;
                self.last_builtin_write_failed.set(true);
                return Ok(true);
            }
            // rubash#2378 (foreign drain): fall through to the ordered
            // writes below — write_state_output_or_diagnostic drops the
            // closed stream silently and still routes the other one.
        }
        // A closed fd 2 (rubash#699 R1.3) is not special-cased here: the
        // ordered walk below writes stdout, then re-visits fd 2 where the
        // Closed target drops the bytes silently and leaves the status
        // untouched. GNU builtins/common.c:320 sh_chkwrite folds only
        // stdout's ferror into the builtin status; builtin_error's failed
        // fd-2 write is lost.
        self.write_state_output_or_diagnostic(cmd, &state, 1, stdout)?;
        self.write_state_output_or_diagnostic(cmd, &state, 2, stderr)?;
        Ok(true)
    }

    /// Chunk-ordered variant of the buffered route (rubash#2699):
    /// the chunks carry their production order across fds 1/2, so
    /// the walk writes them in log order instead of the whole
    /// stdout block before the whole stderr block. The preamble
    /// mirrors `route_builtin_buffered_output_ordered` exactly
    /// (state build, `apply_ordered_output_redirects`,
    /// `first_open_error`, `redirect_failed`, closed-fd branches —
    /// emptiness judged on the per-fd concatenated buffers).
    /// `resolve_only_numbered` / `foreign_drain` stay false at the
    /// only call site: type/command are not a post-external face.
    pub(in crate::executor) fn route_builtin_buffered_output_chunks(
        &mut self,
        cmd: &CommandNode,
        chunks: &[(u8, Vec<u8>)],
        resolve_only_numbered: bool,
    ) -> Result<bool, ExecuteError> {
        self.last_builtin_write_failed.set(false);
        let mut state = self.command_output_fd_state();
        state.persist_move_closes = true;
        state.resolve_only_numbered = resolve_only_numbered;
        state.foreign_drain = resolve_only_numbered;
        state.open_failure_via_error = true;
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // rubash#3453: fd u8::MAX chunks are printf's pass-boundary
        // markers (printf.def:819's ferror abort is pass-granular);
        // they carry no stream payload.
        let has_pass_marks = chunks.iter().any(|(fd, _)| *fd == u8::MAX);
        for (fd, bytes) in chunks {
            match *fd {
                1 => stdout.extend_from_slice(bytes),
                u8::MAX => {}
                _ => stderr.extend_from_slice(bytes),
            }
        }
        if !self.apply_ordered_output_redirects(cmd, &mut state)? {
            if !stdout.is_empty()
                && !has_pass_marks
                && state
                    .fd_target(1)
                    .is_some_and(|target| *target == OutputTarget::Closed)
            {
                if state.foreign_drain {
                    // rubash#2378: the foreign child's write to the
                    // closed fd already failed inside the child; drop
                    // the drained bytes, route stderr on its own
                    // binding, and leave the child's status alone.
                    self.write_state_output_or_diagnostic(cmd, &state, 1, &stdout)?;
                    self.write_state_output_or_diagnostic(cmd, &state, 2, &stderr)?;
                    return Ok(true);
                }
                if builtin_output_write_is_unchecked(cmd) {
                    return Ok(true);
                }
                self.write_bad_output_fd_diagnostic(cmd, &state)?;
                self.exit_code = 1;
                self.last_builtin_write_failed.set(true);
                return Ok(true);
            }
            if !stderr.is_empty()
                && state
                    .fd_target(2)
                    .is_some_and(|target| *target == OutputTarget::Closed)
            {
                // A closed fd 2 drops diagnostics silently and leaves the
                // command's status alone (GNU builtin_error writes to fd 2;
                // with fd 2 closed the write is lost and sh_chkwrite folds
                // only stdout's ferror — rubash#699 R1.3). Route stdout
                // through the state first so it is not lost with stderr.
                self.write_state_output_or_diagnostic(cmd, &state, 1, &stdout)?;
                let _ = self.write_state_output_or_diagnostic(cmd, &state, 2, &stderr)?;
                return Ok(true);
            }
            if !stdout.is_empty()
                && matches!(state.fd_target(1), Some(OutputTarget::CoprocStdin(_)))
            {
                self.write_state_output_or_diagnostic(cmd, &state, 1, &stdout)?;
                return Ok(true);
            }
            if !stderr.is_empty()
                && matches!(state.fd_target(2), Some(OutputTarget::CoprocStdin(_)))
            {
                self.write_state_output_or_diagnostic(cmd, &state, 2, &stderr)?;
                return Ok(true);
            }
            // rubash#3324: a decline here used to mean "no output
            // redirects on this command", and the caller degraded to
            // the pair-block write (whole stdout, then whole stderr).
            // That is still right when the walk failed (redirect_failed
            // / first_open_error keep the old fallback), but a pipeline
            // stage's clone has its output redirects STRIPPED — the
            // driver applies them once to the captured streams
            // (execute_builtin_pipeline_stage, #2106) — so the walk
            // legitimately sees nothing to apply while the fd table
            // already carries the merged bindings (the #2689 pre-wire
            // bound fd 2 onto fd 1's capture for `2>&1`). Falling back
            // to the pair block there reordered the stage's merged
            // stream (stdout block before the stderr block). Fall
            // through to the chunk walk instead: the seeded state IS
            // the resolved state, and the chunks route in log order
            // through it — exactly like the direct path, where the
            // command's own redirects make the walk succeed.
            if state.redirect_failed || state.first_open_error.borrow().is_some() {
                return Ok(false);
            }
        }
        if let Some((kind, message)) = state.first_open_error.borrow_mut().take() {
            return Err(ExecuteError::IoError(std::io::Error::new(kind, message)));
        }
        if state.redirect_failed {
            // rubash#1871: see the ordered route — the walk already
            // printed the diagnostic and set exit_code; fold the
            // failure into the write-failure flag so wrappers that
            // assign the builtin's own return value afterwards
            // return 1 too.
            self.last_builtin_write_failed.set(true);
            return Ok(true);
        }

        if !stdout.is_empty()
            && !has_pass_marks
            && state
                .fd_target(1)
                .is_some_and(|target| *target == OutputTarget::Closed)
        {
            if builtin_output_write_is_unchecked(cmd) {
                return Ok(true);
            }
            if !state.foreign_drain {
                self.write_bad_output_fd_diagnostic(cmd, &state)?;
                self.exit_code = 1;
                self.last_builtin_write_failed.set(true);
                return Ok(true);
            }
            // rubash#2378 (foreign drain): fall through to the
            // ordered writes below — write_state_output_or_diagnostic
            // drops the closed stream silently and still routes the
            // other one.
        }
        // A closed fd 2 (rubash#699 R1.3) is not special-cased here:
        // the chunk walk below writes in log order, and the Closed
        // target drops the fd-2 bytes silently and leaves the status
        // untouched.
        //
        // rubash#3453 (pass-marked chunks): GNU printf.def:819 checks
        // `ferror (stdout)` once per rendering pass — an fd-1 write
        // failure aborts the builtin at the END of the failing pass,
        // so that pass's diagnostics still reach fd 2 while later
        // passes' renderings die. `fail` records the failing pass and
        // the write-error text; the diagnostic lands where GNU emits
        // it, after the failing pass's last chunk.
        let mut pass = 0u32;
        let mut fail: Option<(u32, Vec<u8>)> = None;
        let mut fail_emitted = false;
        // rubash#4445: whether the recorded failure was a broken
        // pipe — a trapped SIGPIPE dispatches once the diagnostic
        // is emitted (see the pass-boundary fold below).
        let mut fail_was_broken_pipe = false;
        // rubash#3851: the stream fds a write call actually reached.
        // This route only invokes write_to_fd for fds a chunk carried,
        // so a builtin whose log holds no fd-1/fd-2 payload (`printf ""`
        // leaves only pass-boundary marks) would never perform the
        // rubash#1868 empty-stream pairing open and a FIFO reader
        // hangs; the unwritten-fd pass below restores it.
        let mut written_fds = std::collections::HashSet::new();
        // write_to_fd swallows a Closed target with Ok — the verdict
        // must come from the resolved target itself.
        let fd1_closed = state
            .fd_target(1)
            .is_some_and(|target| *target == OutputTarget::Closed);
        for (fd, bytes) in chunks {
            if *fd == u8::MAX {
                pass += 1;
                if let Some((fail_pass, text)) = &fail {
                    if pass > *fail_pass && !fail_emitted {
                        let _ = state.write_to_fd(self, 2, text);
                        written_fds.insert(2);
                        fail_emitted = true;
                    }
                }
                continue;
            }
            if let Some((fail_pass, _)) = &fail {
                if pass > *fail_pass {
                    continue;
                }
                if *fd == 1 {
                    // Same-pass fd-1 writes after the failure: GNU's
                    // PF macro keeps feeding the dead stream while
                    // ferror stays set — nothing more is observable.
                    continue;
                }
            }
            if *fd == 1 && has_pass_marks {
                if fd1_closed {
                    // GNU's PF macro: every fd-1 write in the render
                    // loop hits EBADF — the first one arms the abort.
                    if !state.foreign_drain
                        && !builtin_output_write_is_unchecked(cmd)
                        && fail.is_none()
                    {
                        let command = cmd.words.first().map(String::as_str).unwrap_or("command");
                        let text = format!(
                            "{}{command}: write error: Bad file descriptor\n",
                            self.diagnostic_prefix()
                        )
                        .into_bytes();
                        fail = Some((pass, text));
                        self.exit_code = 1;
                        self.last_builtin_write_failed.set(true);
                    }
                    continue;
                }
                written_fds.insert(1);
                match state.write_to_fd(self, 1, bytes) {
                    Ok(()) => {}
                    Err(error)
                        if !state.foreign_drain
                            && (self.respawned_child_broken_pipe_dies()
                                || self.fork_child_broken_pipe_dies())
                            && is_broken_pipe_output_error(&error) =>
                    {
                        return Err(ExecuteError::BrokenPipe);
                    }
                    Err(error) if state.foreign_drain && is_broken_pipe_output_error(&error) => {}
                    Err(error) if is_closed_output_error(&error) => {
                        if !state.foreign_drain
                            && !builtin_output_write_is_unchecked(cmd)
                            && fail.is_none()
                        {
                            let command =
                                cmd.words.first().map(String::as_str).unwrap_or("command");
                            let text = format!(
                                "{}{command}: write error: Bad file descriptor\n",
                                self.diagnostic_prefix()
                            )
                            .into_bytes();
                            fail = Some((pass, text));
                            self.exit_code = 1;
                            self.last_builtin_write_failed.set(true);
                        }
                    }
                    Err(error) => {
                        if matches!(error, ExecuteError::BrokenPipe) {
                            // rubash#4445: a streamed broken pipe
                            // with SIGPIPE ignored — the same
                            // sh_chkwrite fold as the io-error case
                            // below, deferred to the pass boundary.
                            if !builtin_output_write_is_unchecked(cmd) && fail.is_none() {
                                let command =
                                    cmd.words.first().map(String::as_str).unwrap_or("command");
                                let text = format!(
                                    "{}{command}: write error: Broken pipe\n",
                                    self.diagnostic_prefix()
                                )
                                .into_bytes();
                                fail = Some((pass, text));
                                fail_was_broken_pipe = true;
                                self.exit_code = 1;
                                self.last_builtin_write_failed.set(true);
                            }
                            continue;
                        }
                        if let ExecuteError::IoError(io_error) = &error {
                            // rubash#1496: the non-closed sh_chkwrite
                            // arm — reported in the builtin's name at
                            // the pass boundary, never escaping as a
                            // bare io error.
                            if !builtin_output_write_is_unchecked(cmd) && fail.is_none() {
                                let command =
                                    cmd.words.first().map(String::as_str).unwrap_or("command");
                                let text = format!(
                                    "{}{command}: write error: {}\n",
                                    self.diagnostic_prefix(),
                                    crate::posix_errors::message(io_error)
                                )
                                .into_bytes();
                                fail = Some((pass, text));
                                fail_was_broken_pipe =
                                    super::shell_options::is_broken_pipe_error(io_error);
                                self.exit_code = 1;
                                self.last_builtin_write_failed.set(true);
                            }
                            continue;
                        }
                        return Err(error);
                    }
                }
                continue;
            }
            written_fds.insert(u32::from(*fd));
            self.write_state_output_or_diagnostic(cmd, &state, u32::from(*fd), bytes)?;
        }
        if let Some((_, text)) = &fail {
            if !fail_emitted {
                let _ = state.write_to_fd(self, 2, text);
                written_fds.insert(2);
            }
        }
        if fail_was_broken_pipe {
            self.run_broken_pipe_trap()?;
        }
        // rubash#3851: GNU redir.c do_redirections (redir.c:237) opens
        // every redirect entry before the builtin runs — output or not
        // (the r_output_direction / r_appending_to arm,
        // do_redirection_internal redir.c:918-919 -> redir_open
        // redir.c:725). The ordered walk access-probes FIFO and net
        // targets instead, leaving the single pairing open to the
        // flush (rubash#1868 / rubash#1967); the pair route reaches it
        // through write_state_output_or_diagnostic's unconditional
        // per-fd call, but this route only writes the fds a chunk
        // carried. A stream fd no chunk wrote still owes its pairing
        // open — `printf "" > fifo` blocks for a reader like GNU — so
        // run the empty-stream arm for each unwritten stream fd; for
        // every non-FIFO/non-net target that arm is a no-op.
        for fd in [1u32, 2] {
            if !written_fds.contains(&fd) {
                self.write_state_output_or_diagnostic(cmd, &state, fd, &[])?;
            }
        }
        Ok(true)
    }

    /// Builtin wrappers that return their status (`Ok(status)` after a
    /// buffered write) must merge the write-failure flag the way GNU's
    /// `sh_chkwrite` folds a flush error into the builtin's return value
    /// (builtins/common.c:320-334). Returns and clears the flag.
    pub(in crate::executor) fn take_builtin_write_failed(&mut self) -> bool {
        self.last_builtin_write_failed.replace(false)
    }

    /// GNU execute_cmd.c execute_simple_command runs `expand_words`
    /// (execute_cmd.c:4617) BEFORE the command's own `do_redirections`
    /// (execute_builtin_or_function at execute_cmd.c:5606, or the forked-child
    /// path at execute_cmd.c:5522). A word-expansion diagnostic
    /// (`${x?word}`, bad substitution) therefore writes to fd 2 as bound by
    /// the *enclosing* context only — a `{ }`/`( )` compound redirect or the
    /// pipeline dup — never to the failing command's own `2>file`/`2>&1`.
    /// The fd state is seeded from the ambient fd table, which already
    /// carries those enclosing bindings.
    pub(in crate::executor) fn write_redirected_command_stderr(
        &mut self,
        cmd: &CommandNode,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        let _ = cmd;
        let state = self.command_output_fd_state();
        state.write_to_fd(self, 2, output)
    }

    fn write_state_output_or_diagnostic(
        &mut self,
        cmd: &CommandNode,
        state: &OutputFdState,
        fd: u32,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        match state.write_to_fd(self, fd, output) {
            Ok(()) => Ok(()),
            Err(error)
                if !state.foreign_drain
                    && (self.respawned_child_broken_pipe_dies()
                        || self.fork_child_broken_pipe_dies())
                    && is_broken_pipe_output_error(&error) =>
            {
                Err(ExecuteError::BrokenPipe)
            }
            Err(error) if state.foreign_drain && is_broken_pipe_output_error(&error) => {
                // The foreign child already wrote (or failed) inside its
                // own process; this drain is only replaying captured bytes.
                // Keep the pre-#4255 loss silent rather than manufacturing
                // a write verdict in the parent.
                Ok(())
            }
            Err(ExecuteError::BrokenPipe) if !state.foreign_drain => {
                // rubash#4445: the write met a broken pipe but this
                // is not the element's SIGPIPE death (the disposition
                // is ignored or trapped, per the arm above): GNU
                // folds the failure into the builtin's status like
                // any other write error (sh_chkwrite) — diagnostic
                // plus exit 1, and a trapped disposition dispatches
                // its action. A broken diagnostic channel stays
                // silent, and unchecked writers keep their exemption.
                if fd == 2 || builtin_output_write_is_unchecked(cmd) {
                    return Ok(());
                }
                let command = cmd.words.first().map(String::as_str).unwrap_or("command");
                let text = format!(
                    "{}{command}: write error: Broken pipe\n",
                    self.diagnostic_prefix()
                );
                let _ = state.write_to_fd(self, 2, text.as_bytes());
                self.exit_code = 1;
                self.last_builtin_write_failed.set(true);
                self.run_broken_pipe_trap()?;
                Ok(())
            }
            Err(error) if is_closed_output_error(&error) => {
                if fd == 2 {
                    // A failed fd-2 write (closed descriptor / broken stderr
                    // pipe) is lost like GNU's builtin_error: no diagnostic,
                    // no status change (rubash#699 R1.3).
                    return Ok(());
                }
                if state.foreign_drain {
                    // rubash#2378: a foreign child's drained stream —
                    // its write to the closed fd already failed inside
                    // the child; discard with no diagnostic and no
                    // status change.
                    return Ok(());
                }
                if builtin_output_write_is_unchecked(cmd) {
                    return Ok(());
                }
                self.write_bad_output_fd_diagnostic(cmd, state)?;
                self.exit_code = 1;
                self.last_builtin_write_failed.set(true);
                Ok(())
            }
            Err(error) => {
                // rubash#1496: a NON-closed write failure on the stdout
                // stream (ENOSPC from a /dev/full redirect target is the
                // canonical case) is GNU's sh_chkwrite arm
                // (builtins/common.c:320-334): the command reports
                // `<name>: write error: <strerror>` through builtin_error
                // and fails with status 1 — the io error must not escape
                // to the command boundary, which renders it bare as
                // `<script>: line N: <strerror>` under the shell's name.
                if fd == 1 {
                    if let ExecuteError::IoError(io_error) = &error {
                        if !builtin_output_write_is_unchecked(cmd) {
                            let command =
                                cmd.words.first().map(String::as_str).unwrap_or("command");
                            let text = format!(
                                "{}{command}: write error: {}\n",
                                self.diagnostic_prefix(),
                                crate::posix_errors::message(io_error)
                            );
                            // The diagnostic rides fd 2 as THIS command's
                            // redirects bound it; a failed delivery (fd 2
                            // is the same full device) is lost like GNU's.
                            let _ = state.write_to_fd(self, 2, text.as_bytes());
                            self.exit_code = 1;
                            self.last_builtin_write_failed.set(true);
                        }
                        return Ok(());
                    }
                }
                Err(error)
            }
        }
    }

    fn command_output_fd_state(&self) -> OutputFdState {
        let mut state = OutputFdState {
            fds: HashMap::new(),
            list_binds: HashMap::new(),
            saw_output_redirect: false,
            redirect_failed: false,
            defer_stdout_writes: false,
            deferred_stdout: std::cell::RefCell::new(Vec::new()),
            persist_move_closes: false,
            undoable_walk: true,
            diagnostics_muted: false,
            open_failure_via_error: false,
            resolve_only_numbered: false,
            foreign_drain: false,
            preflight_stage_stdio: false,
            first_open_error: std::cell::RefCell::new(None),
            shared_with: HashMap::new(),
            path_handle_cache: std::cell::RefCell::new(HashMap::new()),
            preopened: HashMap::new(),
        };
        state.fds.insert(1, OutputTarget::Stdout);
        state.fds.insert(2, OutputTarget::Stderr);

        // FdTable is the semantic source of truth for every output endpoint.
        for (fd, entry) in &self.fd_table.entries {
            let target = if entry.closed || entry.write.is_none() {
                OutputTarget::Closed
            } else {
                match entry.write.as_ref().expect("checked above") {
                    FdWriteEndpoint::Stdout => {
                        // fd 1's live alias stays live (an `exec > f` inside
                        // the body must retarget plain stdout writes); every
                        // OTHER fd's Stdout endpoint is a dup2 snapshot of
                        // the original stdout object (rubash#170) — carrying
                        // the binding recorded at dup time when one exists
                        // (rubash#223).
                        if *fd == 1 {
                            OutputTarget::Stdout
                        } else if let Some(record) = self.fd_table.stdout_alias_generation.get(fd) {
                            OutputTarget::ProcessStdoutAt(*record)
                        } else {
                            OutputTarget::ProcessStdout
                        }
                    }
                    FdWriteEndpoint::Stderr => {
                        // fd 2's live alias stays live (an `exec 2> f` inside
                        // the body must retarget plain stderr writes); every
                        // OTHER fd's Stderr endpoint is a dup2 snapshot of
                        // the original stderr object (rubash#279), mirroring
                        // the Stdout/ProcessStdout split above.
                        if *fd == 2 {
                            OutputTarget::Stderr
                        } else {
                            OutputTarget::ProcessStderr
                        }
                    }
                    FdWriteEndpoint::File(file_fd) => {
                        let path = shell_display_path(&file_fd.path.to_string_lossy());
                        if is_null_device(&path) {
                            OutputTarget::Null
                        } else {
                            OutputTarget::SharedFile(file_fd.clone())
                        }
                    }
                    FdWriteEndpoint::CoprocStdin { pid, .. } => OutputTarget::CoprocStdin(*pid),
                    // rubash#1898: a /dev/full binding seeds the
                    // FullDevice target, so `echo x >&7` on an
                    // exec-bound fd fails exactly like the direct
                    // redirect face.
                    FdWriteEndpoint::FullDevice => OutputTarget::FullDevice,
                    // rubash#2042: a 0644-class synthetic /proc
                    // binding seeds the ProcContentWrite target, so
                    // `echo x >&3` on an exec-bound fd fails EINVAL
                    // exactly like the direct redirect face.
                    FdWriteEndpoint::ProcContentWrite => OutputTarget::ProcContentWrite,
                    FdWriteEndpoint::ProcessSubstitution { path, .. } => {
                        OutputTarget::Path(path.to_string_lossy().into_owned())
                    }
                    // rubash#2385: an installed complementary channel
                    // end seeds its walk-level twin, so a dup onto it
                    // (`echo x >&4` after `exec 4> /dev/fd/3`) appends
                    // through the walk like any other write.
                    FdWriteEndpoint::PipeChannel(input) => OutputTarget::PipeChannel(input.clone()),
                }
            };
            state.fds.insert(*fd, target);
        }

        state
    }

    fn apply_ordered_output_redirects(
        &mut self,
        cmd: &CommandNode,
        state: &mut OutputFdState,
    ) -> Result<bool, ExecuteError> {
        // rubash#3991: the descriptor space this walk evolves, in
        // the shared walk currency (see FdWalkSpace in
        // trap_exec.rs). This walk resolves dup sources against its
        // own OutputFdState model, but the undo-save slots a fixed
        // entry earns are a fact of the walk itself
        // (fd_walk_undo_save_slots), so a shadow space tracks the
        // walk: each fixed entry's saves are registered — and
        // snapshotted into the routing state in this walk's
        // currency — before the entry is performed, and the shadow
        // records the entry as the walk passes it.
        let mut route_walk = super::trap_exec::FdWalkSpace::new();
        let mut route_occupied: std::collections::HashSet<u32> = std::collections::HashSet::new();
        // rubash#4027: the fds an earlier entry's undo save will
        // restore after this walk — the `source` of every
        // add_undo_redirect the registration below records. GNU
        // replays the whole undo chain at command end
        // (cleanup_redirects, execute_cmd.c:507 → do_redirections on
        // redirection_undo_list), so a move's unpersistable close —
        // no save of its own when the target was closed
        // (redir.c:1169-1177) — still leaves fd N open when an
        // EARLIER entry saved it: `echo a 9>other.txt 8>&9-` with fd
        // 9 ambient ends with fd 9 restored to its pre-list binding,
        // not closed. Populated only on undoable_walks; an RX_ACTIVE
        // walk earns no saves at all.
        let mut walk_restored_fds: std::collections::HashSet<u32> =
            std::collections::HashSet::new();
        for (index, redirect) in cmd.redirects.iter().enumerate() {
            if let Some(fd) = redirect.fd {
                route_occupied.insert(fd);
            }
            if redirect.fd_var.is_none() {
                // rubash#3991: on an undoable walk, register this
                // entry's undo saves before it is performed
                // (fd_walk_register_saves): the save is a real
                // descriptor in GNU's walk, so a later entry of this
                // list can dup from the save slot. The snapshot
                // freezes the save's at-position model — a dup2
                // snapshot of the source's binding, so the live std
                // aliases freeze to the process objects exactly as
                // the dup arms below freeze them (rubash#170/#279).
                // An active walk (pipeline stage, external child)
                // has no saves at all.
                if state.undoable_walk {
                    for (slot, source) in
                        self.fd_walk_register_saves(&mut route_walk, redirect, &route_occupied)
                    {
                        route_occupied.insert(slot);
                        walk_restored_fds.insert(source);
                        if let Some(target) = self.walk_dup_source_target(state, source) {
                            let target = match (source, target) {
                                (1, OutputTarget::Stdout) => OutputTarget::ProcessStdout,
                                (2, OutputTarget::Stderr) => OutputTarget::ProcessStderr,
                                (_, target) => target,
                            };
                            state.fds.insert(slot, target);
                        }
                        let bound = self.list_dup_model(state, source);
                        state.list_binds.insert(slot, bound);
                    }
                }
                self.fd_walk_record_fixed_entry(&mut route_walk, redirect);
            }
            // rubash#1359: a `{var}` redirection is a redir_varassign
            // (GNU redir.c:1133-1166) — it allocates a fresh descriptor
            // >= 10 and is applied exactly once by
            // apply_dynamic_fd_var_redirects; it NEVER binds the
            // command's own fd 0/1/2. Walking it here defaulted its fd
            // to 1 and rerouted the command's stdout into the var-fd
            // target (a literal file named `>(cat)` for a procsub
            // target; a delayed flush for a plain file target). The
            // async-stdio walk in compound_exec.rs skips fd_var entries
            // for the same reason.
            if redirect.fd_var.is_some() {
                // rubash#2552: a `{var}` CLOSE
                // is the one fd_var effect the seeded state cannot
                // reflect — the applier only RECORDS it
                // (fd_var_pending_closes) for the spawn delivery
                // instead of closing the descriptor in this shell's
                // table, and that delivery consumes the records
                // before the post-wait routing caller runs this
                // walk. Fold the close into the walk state at its
                // list position, resolving the variable exactly as
                // the applier did (dynamic_fd_variable_value — the
                // same resolution varfd_close_hits_stdio falls back
                // to for the routing caller): a `{v}>&-` with v=1
                // closes fd 1 for this command (GNU redir.c:1219-1248
                // r_close_this under REDIR_VARASSIGN), so the drained
                // fd-2 bytes must route past a Closed fd 1 instead of
                // the walk reporting "no output redirect" and the
                // caller discarding the whole drained pair. A
                // `{var}` dup's move form (`{v}>&N-`) likewise closes
                // its source at this position (the other recorded
                // output close, redir.c:1137-1166). Binds and plain
                // dups stay skipped: the applier installed those in
                // the fd table, so the seeded state already carries
                // them at the variable's descriptor.
                match redirect.kind {
                    crate::parser::RedirectKind::CloseOutput => {
                        if let Some(fd) = redirect
                            .fd_var
                            .as_deref()
                            .and_then(|name| self.dynamic_fd_variable_value(name))
                        {
                            state.fds.insert(fd, OutputTarget::Closed);
                            state.list_binds.insert(fd, ListBound::Closed);
                            state.shared_with.remove(&fd);
                            state.saw_output_redirect = true;
                            route_walk.insert(fd, super::trap_exec::FdWalkBinding::Closed);
                        }
                    }
                    crate::parser::RedirectKind::DuplicateOutput => {
                        let target = self.expand_redirect_target(redirect);
                        if let Some((source_fd, true)) = redirect_target_fd_and_move(&target) {
                            state.fds.insert(source_fd, OutputTarget::Closed);
                            state.list_binds.insert(source_fd, ListBound::Closed);
                            state.shared_with.remove(&source_fd);
                            state.saw_output_redirect = true;
                            route_walk.insert(source_fd, super::trap_exec::FdWalkBinding::Closed);
                        }
                    }
                    _ => {}
                }
                continue;
            }
            // rubash#2562: record this list's input-side bindings at
            // their positions (see ListBound) — the output graph
            // seeded from the ambient table cannot see them, and the
            // dup arms below resolve their source against this
            // record. A numbered binding also shadows any ambient
            // model in `fds`: the newest binding of the fd is the
            // input-side one, so a later dup must not clone the
            // ambient description the list replaced.
            match redirect.kind {
                crate::parser::RedirectKind::Input
                | crate::parser::RedirectKind::HereDoc
                | crate::parser::RedirectKind::HereString => {
                    let fd = redirect_fd_or_default(redirect, 0);
                    // rubash#3195: GNU materializes the heredoc body
                    // first (here_document_to_fd, redir.c:1072) and
                    // the dup2 onto a redirector at/above the
                    // RLIMIT_NOFILE soft limit then fails EBADF
                    // (redir.c:1120) — the same limit gate the
                    // DuplicateInput arm below runs, through this
                    // walk's failure protocol, naming the redirector
                    // itself. (The diagnostic-routing passes over
                    // this walk cannot re-fire it: the fd-number
                    // matcher in failing_open_redirect_index locates
                    // a heredoc limit failure's entry, so the routing
                    // walk resolves only the entries before it.)
                    if matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::HereDoc
                            | crate::parser::RedirectKind::HereString
                    ) && self.redirect_fd_over_limit(fd)
                    {
                        self.limit_gate_fail(state, fd)?;
                        return Ok(true);
                    }
                    state.list_binds.insert(fd, ListBound::ReadOnly);
                    if fd >= 3 {
                        state.fds.remove(&fd);
                        state.shared_with.remove(&fd);
                    }
                }
                crate::parser::RedirectKind::ReadWrite => {
                    let fd = redirect_fd_or_default(redirect, 0);
                    let bound = self.readwrite_list_bound(redirect);
                    state.list_binds.insert(fd, bound);
                    if fd >= 3 {
                        state.fds.remove(&fd);
                        state.shared_with.remove(&fd);
                    }
                }
                crate::parser::RedirectKind::DuplicateInput => {
                    let target = self.expand_redirect_target(redirect);
                    let fd = redirect_fd_or_default(redirect, 0);
                    if is_closed_redirect_target(&target) {
                        state.list_binds.insert(fd, ListBound::Closed);
                        if fd >= 3 {
                            state.fds.remove(&fd);
                            state.shared_with.remove(&fd);
                        }
                    } else if let Some((source_fd, move_source)) =
                        redirect_target_fd_and_move(&target)
                    {
                        if source_fd != fd {
                            // rubash#2635: the input-side twin of the
                            // DuplicateOutput limit gate — dup2 onto a
                            // redirector at/above the soft limit fails
                            // EBADF naming the source (redir.c:1215).
                            if self.redirect_fd_over_limit(fd) {
                                self.limit_gate_fail(state, source_fd)?;
                                return Ok(true);
                            }
                            let bound = self.list_dup_model(state, source_fd);
                            state.list_binds.insert(fd, bound);
                            if fd >= 3 {
                                state.fds.remove(&fd);
                                state.shared_with.remove(&fd);
                            }
                            if move_source {
                                state.list_binds.insert(source_fd, ListBound::Closed);
                                if source_fd >= 3 {
                                    state.fds.remove(&source_fd);
                                    state.shared_with.remove(&source_fd);
                                }
                            }
                        }
                    }
                }
                crate::parser::RedirectKind::CloseInput => {
                    let fd = redirect_fd_or_default(redirect, 0);
                    state.list_binds.insert(fd, ListBound::Closed);
                    if fd >= 3 {
                        state.fds.remove(&fd);
                        state.shared_with.remove(&fd);
                    }
                }
                _ => {}
            }
            match redirect.kind {
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput => {
                    // RESTRICTED_SHELL (#804 round 3): this routing walk can
                    // run BEFORE the ordered gate on pipeline stdio-wiring
                    // probes; it must never speak for (or open) an entry the
                    // restricted shell refuses — skip it silently and let
                    // the ordered gate / materialization pre-check refuse
                    // exactly once, with the entry's own ambiguity resolved
                    // first (redir.c:911-919).
                    if crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "restricted",
                    ) && is_restricted_write_redirect(&redirect.kind)
                    {
                        continue;
                    }
                    let fd = redirect_fd_or_default(redirect, 1);
                    let target = self.expand_redirect_target(redirect);
                    // redir.c:298-333 redirection_expand: a zero-field
                    // unquoted expansion (unset `>$v`) or a multi-field one
                    // is AMBIGUOUS_REDIRECT reporting the RAW word; an
                    // anchored quoted null (`> ""`) is one empty field and
                    // fails the open itself. This arm owns the check for the
                    // apply-time paths (pipeline stage stream routing runs
                    // the ordered walk after the preflight; issue #514 —
                    // without it the empty target fell through to
                    // open("") ENOENT and the stage failure also unwound
                    // the whole pipeline instead of dying alone).
                    if target.is_empty() && !raw_word_has_quoted_span(&redirect.target_metadata.raw)
                    {
                        self.write_ambiguous_redirect_diagnostic(
                            state,
                            &redirect.target_metadata.raw,
                        )?;
                        self.exit_code = 1;
                        state.redirect_failed = true;
                        return Ok(true);
                    }
                    if (redirect_target_is_ambiguous(
                        &redirect.target_metadata.raw,
                        &target,
                        crate::builtins::shopt::option_enabled(
                            &self.shell_state.env_vars,
                            "extglob",
                        ),
                    ) || self.redirect_target_resolved_multi_field(redirect))
                        && !self.redirect_target_resolved_single_glob_match(redirect)
                        && !self.redirect_target_resolved_single_field(redirect)
                    {
                        self.write_ambiguous_redirect_diagnostic(
                            state,
                            &redirect.target_metadata.raw,
                        )?;
                        self.exit_code = 1;
                        state.redirect_failed = true;
                        return Ok(true);
                    }
                    // subst.c:12663-12668 failglob: the diagnostic already
                    // printed at the expansion; this routing pass must not
                    // open the failed target either — follow the established
                    // redirect_failed protocol (no write, status 1).
                    if self.redirect_failglob_aborted() {
                        self.exit_code = 1;
                        state.redirect_failed = true;
                        return Ok(true);
                    }
                    // See injected_redirect_fd_is_bound: an injected group
                    // redirect is already realized by the enclosing compound's
                    // fd-table entry (or superseded by a body `exec` close /
                    // rebinding such as `exec 1>&-`), and pipeline routing
                    // walks re-seed fd 1 as OutputTarget::Stdout with
                    // defer_stdout_writes. In all cases, skip re-opening the
                    // outer target so the live fd-table binding (or stage
                    // pipe) stays authoritative (niubash#532, rubash#4307).
                    if self.injected_redirect_fd_is_bound(redirect, fd) {
                        state.saw_output_redirect = true;
                        continue;
                    }
                    // The dup shortcut below is for the `>&N` SPELLING
                    // and for virtual source bindings (pipes, captures,
                    // pipeline staging). A /dev/fd/N (or /dev/std*,
                    // /proc/self/fd/N) target naming a DISK FILE source
                    // is a FILENAME open in GNU (r_output_direction),
                    // never a dup — it must reach
                    // open_command_output_target, which owns the reopen
                    // semantics (rubash#1373).
                    // rubash#1871: a path-spelled target whose fd has
                    // NO binding at all (the walk state is seeded from
                    // the whole fd table, so absence means the fd is
                    // dead — e.g. a procsub fd closed with its owning
                    // command) is likewise a filename open: GNU fails
                    // it ENOENT at open(). The dup shortcut would
                    // report it with the raw word and the dup2 EBADF
                    // reason instead.
                    let dead_path_spelled_fd =
                        crate::executor::execution_misc::dev_stdio_redirect_fd(&target).is_some()
                            && redirect_target_fd(&target)
                                .is_some_and(|source_fd| state.fd_target(source_fd).is_none());
                    // rubash#2385: a path-spelled target naming a pipe
                    // READ end is likewise an open, never a dup — the
                    // seeded state maps the read-only source to
                    // OutputTarget::Closed (it has no write endpoint),
                    // so the dup shortcut would clone Closed and the
                    // flush would fail EBADF where GNU's open attaches
                    // to the pipe's other end. Decline the shortcut
                    // when the complementary resolver can mint the
                    // write end; open_command_output_target owns the
                    // shape from there.
                    let complementary_path_spelled_fd =
                        crate::executor::execution_misc::dev_stdio_redirect_fd(&target).is_some()
                            && redirect_target_fd(&target).is_some_and(|source_fd| {
                                self.fd_table.output_endpoint(source_fd).is_none()
                                    && self.fd_alias_complementary_write_available(source_fd)
                            });
                    if let Some(source_fd) = redirect_target_fd(&target).filter(|_| {
                        !self.dev_stdio_target_reopens_disk(cmd, index, &target, state)
                            && !dead_path_spelled_fd
                            && !complementary_path_spelled_fd
                    }) {
                        // rubash#2562: resolve the source AT THIS
                        // POSITION — this list's own bindings count,
                        // not just the ambient-seeded output graph.
                        let Some(source_target) = self.walk_dup_source_target(state, source_fd)
                        else {
                            self.write_bad_fd_redirect_diagnostic(
                                state,
                                &redirect.target_metadata.raw,
                            )?;
                            self.exit_code = 1;
                            state.redirect_failed = true;
                            return Ok(true);
                        };
                        // A dup of the LIVE stderr alias must freeze the
                        // original stderr object (rubash#279): `3>&2
                        // 2>/dev/null` keeps fd 3 on the original stderr.
                        // fd 2 itself keeps the live marker so a plain
                        // `2>&2` stays a no-op alias.
                        let source_target = if fd != 2 && source_target == OutputTarget::Stderr {
                            OutputTarget::ProcessStderr
                        } else {
                            source_target
                        };
                        // rubash#2562: same chain rule as the
                        // DuplicateOutput arm — a Closed model from
                        // an open read description records ReadOnly
                        // for the target; any other model leaves
                        // the fd to the output graph.
                        let source_is_read_description = source_target == OutputTarget::Closed;
                        // rubash#4000: on a persist_move_closes walk a
                        // later move's source close retires the fd
                        // table's FileFd — the dup must bind an
                        // independent duplicate, not an Rc alias of
                        // it (dup_walk_bound_target). Other walks keep
                        // the shared clone: no in-walk close can
                        // retire the source there, and SharedFile
                        // Rc::ptr_eq identity feeds the pipeline
                        // stage merge (pipeline_stages.rs).
                        let bound = if state.persist_move_closes {
                            dup_walk_bound_target(source_target)
                        } else {
                            source_target
                        };
                        state.fds.insert(fd, bound);
                        if source_is_read_description {
                            state.list_binds.insert(fd, ListBound::ReadOnly);
                        } else {
                            state.list_binds.remove(&fd);
                        }
                        // rubash#2121: record the clone so the flush
                        // shares one open across the alias pair.
                        state.shared_with.insert(fd, source_fd);
                        state.saw_output_redirect = true;
                        continue;
                    }
                    self.open_command_output_target(cmd, index, state, fd, &target, redirect)?;
                    // GNU do_redirections stops at the first failing
                    // redirect (redir.c:246): later targets must not
                    // open once one failed (rubash#1844).
                    if state.redirect_failed {
                        return Ok(true);
                    }
                    // rubash#2635: the open above is GNU's redir_open
                    // (the target file now exists); the step that
                    // fails for a redirector at/above the RLIMIT_NOFILE
                    // soft limit is the dup2 onto it (redir.c
                    // r_output_direction: "dup2 failed? must be fd
                    // limit issue"), and redirection_error
                    // (redir.c:149-176) renders the redirector with
                    // that EBADF through the fd-2 binding established
                    // so far.
                    if self.redirect_fd_over_limit(fd) {
                        self.limit_gate_fail(state, fd)?;
                        return Ok(true);
                    }
                }
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => {
                    let target = self.expand_redirect_target(redirect);
                    // subst.c:12663-12668 failglob — see the file arm above.
                    if self.redirect_failglob_aborted() {
                        self.exit_code = 1;
                        state.redirect_failed = true;
                        return Ok(true);
                    }
                    self.open_command_output_target(cmd, index, state, 1, &target, redirect)?;
                    if state.redirect_failed {
                        return Ok(true);
                    }
                    let stdout_target = state.fd_target(1).cloned().unwrap_or(OutputTarget::Stdout);
                    state.fds.insert(2, stdout_target);
                    state.list_binds.remove(&2);
                    // rubash#2121: fd 2 clones fd 1's binding (&> / &>>
                    // is ONE open file description in GNU).
                    state.shared_with.insert(2, 1);
                }
                crate::parser::RedirectKind::DuplicateOutput => {
                    let target_fd = redirect_fd_or_default(redirect, 1);
                    let target = self.expand_redirect_target(redirect);
                    if is_closed_redirect_target(&target) {
                        state.fds.insert(target_fd, OutputTarget::Closed);
                        state.list_binds.insert(target_fd, ListBound::Closed);
                        state.shared_with.remove(&target_fd);
                        state.saw_output_redirect = true;
                        continue;
                    }
                    // `>&N` and the move form `>&N-` (make_cmd.c:704-718 →
                    // redir.c r_move_output) both resolve fd N's write
                    // target into the redirector.
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        // GNU redir.c do_redirection_internal: the whole
                        // r_duplicating/r_move apply is guarded by
                        // `redir_fd != redirector`, so a self-dup or
                        // self-move is a total no-op — it succeeds even
                        // when the fd is closed (`echo hi 99>&99`), and a
                        // self-move leaves the fd open (rubash#1236).
                        if source_fd == target_fd {
                            state.saw_output_redirect = true;
                            continue;
                        }
                        // rubash#2635: dup2 (redir_fd, redirector)
                        // (redir.c:1215) fails EBADF when the
                        // redirector is at/above the RLIMIT_NOFILE soft
                        // limit; the diagnostic names the SOURCE word
                        // either way (the same text a closed source
                        // produces), so the limit verdict is
                        // indistinguishable from — and replaces — the
                        // source resolution below.
                        if self.redirect_fd_over_limit(target_fd) {
                            self.limit_gate_fail(state, source_fd)?;
                            return Ok(true);
                        }
                        // rubash#2562: resolve the source AT THIS
                        // POSITION — this list's own bindings count,
                        // not just the ambient-seeded output graph.
                        let Some(source_target) = self.walk_dup_source_target(state, source_fd)
                        else {
                            self.write_bad_fd_redirect_diagnostic(
                                state,
                                &redirect.target_metadata.raw,
                            )?;
                            self.exit_code = 1;
                            state.redirect_failed = true;
                            return Ok(true);
                        };
                        // Same live-alias freeze as the file arm above
                        // (rubash#279): `>&2 2>/dev/null` in one command
                        // list keeps the first dup on the original stderr.
                        let source_target =
                            if target_fd != 2 && source_target == OutputTarget::Stderr {
                                OutputTarget::ProcessStderr
                            } else {
                                source_target
                            };
                        // GNU add_undo_redirect (redir.c) for r_move: the
                        // source fd is saved for undo ONLY when the target
                        // was open at apply time (fcntl(redirector) != -1);
                        // a closed target means the move's close survives
                        // the command. Judge openness from the state as it
                        // stands BEFORE this redirect binds the target.
                        let target_was_open = state
                            .fd_target(target_fd)
                            .is_some_and(|target| *target != OutputTarget::Closed);
                        // rubash#2562: a dup whose source is an open
                        // READ description resolves to the write-less
                        // Closed model — the target fd now holds that
                        // same read description, so record it as
                        // ReadOnly: a further dup in the chain
                        // (`11>&10` after `10>&9` on a `<` binding)
                        // must not read the Closed model in `fds` as
                        // a closed descriptor. Any other model means
                        // the output graph owns the fd outright.
                        let source_is_read_description = source_target == OutputTarget::Closed;
                        // rubash#4000: same independent-endpoint rule
                        // as the file arm above — a later move's
                        // persist close of the source must not retire
                        // this dup's handle.
                        let bound = if state.persist_move_closes {
                            dup_walk_bound_target(source_target)
                        } else {
                            source_target
                        };
                        state.fds.insert(target_fd, bound);
                        if source_is_read_description {
                            state.list_binds.insert(target_fd, ListBound::ReadOnly);
                        } else {
                            state.list_binds.remove(&target_fd);
                        }
                        // rubash#2121: record the clone (see the file
                        // arm above).
                        state.shared_with.insert(target_fd, source_fd);
                        state.saw_output_redirect = true;
                        if move_source {
                            state.fds.insert(source_fd, OutputTarget::Closed);
                            state.list_binds.insert(source_fd, ListBound::Closed);
                            state.shared_with.remove(&source_fd);
                            // rubash#4027: the rubash#1235 persist
                            // close applies only when NO undo record
                            // will restore the source — i.e. the
                            // target was closed at apply time (so the
                            // move itself registers no save,
                            // redir.c:1169-1177) AND no earlier entry
                            // of this list saved the source
                            // (add_undo_redirect, redir.c:1296; e.g.
                            // `9>other.txt` before `8>&9-`). With a
                            // save pending, GNU's undo replay puts
                            // the pre-list binding back; persisting
                            // the close here left later `>&N` writes
                            // failing EBADF.
                            if state.persist_move_closes
                                && !target_was_open
                                && !walk_restored_fds.contains(&source_fd)
                            {
                                self.close_persistent_output_fd(source_fd)?;
                                self.shell_state
                                    .env_vars
                                    .insert(fd_closed_key(source_fd), "1".to_string());
                            }
                        }
                        continue;
                    }

                    if target_fd == 1 {
                        let path = target.strip_prefix('&').unwrap_or(&target);
                        // Empty `>&word`/`1>&word` expansion is an ambiguous
                        // redirect (redirection_expand returned NULL); the
                        // precheck normally catches it, keep the invariant
                        // here for paths that bypass it.
                        if path.is_empty() {
                            self.write_ambiguous_redirect_diagnostic(
                                state,
                                &redirect.target_metadata.raw,
                            )?;
                            self.exit_code = 1;
                            state.redirect_failed = true;
                            return Ok(true);
                        }
                        self.open_command_output_target(
                            cmd, index, state, target_fd, path, redirect,
                        )?;
                        if state.redirect_failed {
                            return Ok(true);
                        }
                        // GNU redir.c:832-838: `>&word` and `1>&word` alike
                        // (redirector == 1, no varassign) become
                        // r_err_and_out — stderr follows stdout to word.
                        if redirect.fd_var.is_none() {
                            let stdout_target =
                                state.fd_target(1).cloned().unwrap_or(OutputTarget::Stdout);
                            state.fds.insert(2, stdout_target);
                            state.list_binds.remove(&2);
                            // rubash#2121: r_err_and_out — fd 2 clones
                            // fd 1's binding (redir.c:832-838).
                            state.shared_with.insert(2, 1);
                        }
                    } else {
                        // report_ambiguous_redirect (redir.c:846-870): dup
                        // redirections report the expanded fd word when
                        // non-empty and the raw word when expansion is
                        // empty (see the precheck note above).
                        if target.strip_prefix('&').unwrap_or(&target).is_empty() {
                            self.write_ambiguous_redirect_diagnostic(
                                state,
                                &redirect.target_metadata.raw,
                            )?;
                        } else {
                            self.write_ambiguous_redirect_diagnostic(state, &target)?;
                        }
                        self.exit_code = 1;
                        state.redirect_failed = true;
                        return Ok(true);
                    }
                }
                crate::parser::RedirectKind::CloseOutput => {
                    let closed_fd = redirect_fd_or_default(redirect, 1);
                    state.fds.insert(closed_fd, OutputTarget::Closed);
                    state.list_binds.insert(closed_fd, ListBound::Closed);
                    state.shared_with.remove(&closed_fd);
                    state.saw_output_redirect = true;
                }
                _ => {}
            }
        }

        Ok(state.saw_output_redirect)
    }

    /// rubash#1373 gate for the ordered output walk: a dev-stdio target
    /// (`/dev/fd/N`, `/dev/stdout`, `/proc/self/fd/N`) reopens only when
    /// its source fd is bound to a regular disk file in the fd table.
    /// Pipeline staging (deferred writes) and virtual bindings (pipes,
    /// captures) keep the dup semantics GNU gets from opening a pipe's
    /// /proc/self/fd entry.
    fn dev_stdio_target_reopens_disk(
        &self,
        cmd: &CommandNode,
        index: usize,
        target: &str,
        state: &OutputFdState,
    ) -> bool {
        let Some(source_fd) = crate::executor::execution_misc::dev_stdio_redirect_fd(target) else {
            return false;
        };
        // rubash#2359: a pipeline-stage preflight judges a stdio
        // spelling (source fd 0/1/2) against the stage's bindings —
        // the element's fd 1 is its pipe — never against the ambient
        // process stdio the fd table describes; the dup shortcut
        // below is the stage's service for those spellings. A
        // NUMBERED source fd names an ambient binding the stage
        // inherits unchanged, so the preflight judges it by the
        // same ambient rule as every other face (the resolver).
        // The defer_stdout_writes blanket below exists to keep the
        // ROUTING walks off the reopen judgment; it must not reach
        // the preflight's numbered-fd judgment — with it in front,
        // `echo x > /dev/fd/3 | cat` (fd 3 a regular file, set -C)
        // wrote through the shared handle where GNU's stage child
        // refuses the fresh open (redir.c:676 noclobber_open over
        // redir_open's plain open, redir.c:725).
        if state.preflight_stage_stdio {
            if source_fd <= 2 {
                return false;
            }
            return self.fd_alias_reopen_path(source_fd).is_some();
        }
        if state.defer_stdout_writes {
            return false;
        }
        // rubash#2329: an in-list binding of the source fd at this
        // position decides before the ambient table (redir.c:237
        // do_redirections): a plain file bound earlier in THIS list
        // reopens fresh; a materialized or closed in-list binding
        // keeps the dup/failure faces below from speaking for the
        // ambient binding instead.
        use crate::executor::external_setup::InListBinding;
        match self.in_list_binding(cmd, index, source_fd) {
            InListBinding::File(_) => return true,
            InListBinding::AmbientOf(ambient_fd) => {
                return self.fd_alias_reopen_path(ambient_fd).is_some();
            }
            InListBinding::Other | InListBinding::Closed => return false,
            InListBinding::NotBound => {}
        }
        // rubash#2256 (wave 2): the alias-layer resolver is the
        // authority — it also sees a source bound READ-ONLY to a
        // regular file, which has no write endpoint at all: the
        // write-endpoint-only test this replaces declined the reopen
        // for exactly that binding, the walk fell into its dup
        // shortcut, and the builtin's flush wrote through the read
        // handle (EBADF) where GNU's open() truncates the file fresh.
        if self.fd_alias_reopen_path(source_fd).is_some() {
            return true;
        }
        match self.fd_table.output_endpoint(source_fd) {
            Some(FdWriteEndpoint::Stdout) => {
                crate::fd::disk_file_path(crate::fd::process_std_handle(1)).is_some()
            }
            Some(FdWriteEndpoint::Stderr) => {
                crate::fd::disk_file_path(crate::fd::process_std_handle(2)).is_some()
            }
            _ => false,
        }
    }

    fn open_command_output_target(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        state: &mut OutputFdState,
        fd: u32,
        target: &str,
        redirect: &Redirect,
    ) -> Result<(), ExecuteError> {
        // rubash#2121: a fresh open supersedes any clone aliasing this
        // fd held — the fd is no longer a dup of its former source.
        state.shared_with.remove(&fd);
        // rubash#2562: the output graph now owns this fd's newest
        // model — drop any positional input-side record for it.
        state.list_binds.remove(&fd);
        if is_closed_redirect_target(target) {
            state.fds.insert(fd, OutputTarget::Closed);
        } else if is_null_device(target) {
            let open_result = if redirect.append {
                self.open_append_target_for(Some(redirect), target)
                    .map_err(|e| crate::posix_errors::path_error(target, e))
            } else {
                self.create_redirect_output_for(Some(redirect), target, redirect.clobber)
            };
            if let Err(error) = open_result {
                if state.open_failure_via_error {
                    let mut slot = state.first_open_error.borrow_mut();
                    if slot.is_none() {
                        *slot = Some((error.kind(), error.to_string()));
                    }
                } else {
                    let mut stderr = Vec::new();
                    writeln!(&mut stderr, "{}{error}", self.error_prefix())?;
                    state.write_to_fd(self, 2, &stderr)?;
                }
                self.exit_code = 1;
                state.redirect_failed = true;
                return Ok(());
            }
            state.fds.insert(fd, OutputTarget::Null);
        } else if crate::special_paths::is_full_device(target) {
            // rubash#1898: /dev/full accepts the open (no validation
            // open to perform — the mapped name is a capability
            // sentinel on Windows); every write fails ENOSPC through
            // OutputTarget::FullDevice.
            state.fds.insert(fd, OutputTarget::FullDevice);
        } else if crate::special_paths::is_zero_device(target)
            || crate::special_paths::is_random_device(target)
        {
            // rubash#1898: /dev/zero discards writes exactly like the
            // null device. The entropy devices discard writes the
            // same way (niubash#758).
            state.fds.insert(fd, OutputTarget::Null);
        } else if let Some(source_fd) =
            crate::executor::execution_misc::dev_stdio_redirect_fd(target)
        {
            // rubash#355: a `/dev/fd/N` (or /dev/std*) output target is the
            // OS fd-alias device in GNU — open() dups fd N's open file
            // description. Windows has no /dev/fd filesystem; resolve
            // through the virtual fd table exactly like the input side
            // (execution_misc::dev_stdio_redirect_fd ->
            // open_fd_read_endpoint). A ProcessSubstitution write endpoint
            // names its temp carrier (writes land there for the
            // substitution's finish path); a File endpoint shares the real
            // handle. An fd with no write side is GNU's ENOENT
            // ("No such file or directory", see
            // write_bad_fd_redirect_diagnostic).
            // rubash#1373: when the source fd's write endpoint is a regular
            // disk file, GNU's open("/dev/fd/N") is a FRESH open of the
            // underlying file — a new open-file description with its own
            // offset (truncated at open unless the redirect appends) —
            // not a dup of the source descriptor. Model it as a newly
            // opened FileFd, whose writes go through its own OS handle,
            // instead of the source's shared handle. Pipe/capture/procsub
            // endpoints keep the shared-description match below (the
            // cases that already agreed with GNU).
            // rubash#2256 (wave 2): the fresh-open path comes from the
            // alias-layer resolver, which also sees a source bound
            // READ-ONLY (or read-write) to the file — the write-endpoint
            // match this replaces had no File arm for a read-bound
            // source, so `> /dev/fd/6` with `6<file` fell into the
            // shared clone / ENOENT arms below instead of opening the
            // file fresh. The noclobber refusal rides the same resolved
            // path (GNU's open carries O_EXCL under `set -C`), reported
            // through this walk's open-failure protocol like the plain
            // arm's create_redirect_output refusal.
            // rubash#2276: a socket endpoint's spelling-open fails
            // ENXIO before any of the serves below (the shared clone
            // is the pipe rule, not the socket rule), reported
            // through the same open-failure protocol.
            // rubash#2329: the binding the spelling opens is the
            // one installed AT THIS LIST POSITION (redir.c:237) —
            // an in-list file binding supplies the path and skips
            // the ambient ENXIO judgment (which judges a different
            // binding); the ambient arms serve only unbound or
            // ambient-chained sources.
            use crate::executor::external_setup::InListBinding;
            let in_list_verdict = self.in_list_binding(cmd, index, source_fd);
            let spelling_open_error = match &in_list_verdict {
                InListBinding::File(_) | InListBinding::Other | InListBinding::Closed => None,
                InListBinding::AmbientOf(ambient_fd) => {
                    self.fd_alias_spelling_open_error(*ambient_fd)
                }
                InListBinding::NotBound => self.fd_alias_spelling_open_error(source_fd),
            };
            if let Some(error) = spelling_open_error {
                let error = crate::posix_errors::path_error(target, error);
                if state.open_failure_via_error {
                    let mut slot = state.first_open_error.borrow_mut();
                    if slot.is_none() {
                        *slot = Some((error.kind(), error.to_string()));
                    }
                } else {
                    let mut stderr = Vec::new();
                    writeln!(&mut stderr, "{}{error}", self.error_prefix())?;
                    state.write_to_fd(self, 2, &stderr)?;
                }
                self.exit_code = 1;
                state.redirect_failed = true;
                return Ok(());
            }
            let in_list_path = match in_list_verdict {
                InListBinding::File(path) => Some(path),
                InListBinding::AmbientOf(ambient_fd) => self.fd_alias_reopen_path(ambient_fd),
                InListBinding::NotBound => self.fd_alias_reopen_path(source_fd),
                InListBinding::Other | InListBinding::Closed => None,
            };
            if let Some(path) = in_list_path {
                // Routing resolution (OutputFdState::resolve_only_
                // numbered): the element's setup already performed
                // this fresh open for its descriptor; a second one
                // here would truncate the file the element wrote.
                // Record the path target so a later dup of this fd
                // in the same list resolves onto it and its captured
                // stream flushes by append, like a plain Path.
                if state.resolve_only_numbered && fd > 2 {
                    state.fds.insert(
                        fd,
                        OutputTarget::Path(shell_display_path(&path.to_string_lossy())),
                    );
                    state.saw_output_redirect = true;
                    return Ok(());
                }
                if !redirect.append
                    && !redirect.clobber
                    && crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "noclobber",
                    )
                    && !Self::noclobber_target_is_device_like(&path)
                {
                    let error = std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        format!("{target}: cannot overwrite existing file"),
                    );
                    if state.open_failure_via_error {
                        let mut slot = state.first_open_error.borrow_mut();
                        if slot.is_none() {
                            *slot = Some((error.kind(), error.to_string()));
                        }
                    } else {
                        let mut stderr = Vec::new();
                        writeln!(&mut stderr, "{}{error}", self.error_prefix())?;
                        state.write_to_fd(self, 2, &stderr)?;
                    }
                    self.exit_code = 1;
                    state.redirect_failed = true;
                    return Ok(());
                }
                if let Ok(file_fd) =
                    crate::executor::fd_table::FileFd::open_write(path, redirect.append, false)
                {
                    state.fds.insert(fd, OutputTarget::SharedFile(file_fd));
                    state.saw_output_redirect = true;
                    return Ok(());
                }
            }
            let reopened = match self.fd_table.output_endpoint(source_fd) {
                Some(FdWriteEndpoint::Stdout) => {
                    crate::fd::disk_file_path(crate::fd::process_std_handle(1))
                }
                Some(FdWriteEndpoint::Stderr) => {
                    crate::fd::disk_file_path(crate::fd::process_std_handle(2))
                }
                _ => None,
            }
            .and_then(|path| {
                crate::executor::fd_table::FileFd::open_write(path, redirect.append, false).ok()
            });
            if let Some(file_fd) = reopened {
                state.fds.insert(fd, OutputTarget::SharedFile(file_fd));
                state.saw_output_redirect = true;
                return Ok(());
            }
            // rubash#2385: the source has no write endpoint of its
            // own — if its stream is a pipe, GNU's spelling open
            // attaches to the pipe's other end (the complementary
            // resolver). No noclobber gate rides this arm: the
            // refusal gates regular files only, and a pipe link
            // under `set -C` opens fine (probe y01). The append and
            // truncate forms are the same write — a pipe has no
            // offset for either to act on (probe x02).
            if let Some(endpoint) = self.fd_alias_complementary_write_endpoint(source_fd) {
                match endpoint {
                    FdWriteEndpoint::File(file_fd) => {
                        state.fds.insert(fd, OutputTarget::SharedFile(file_fd));
                    }
                    FdWriteEndpoint::PipeChannel(input) => {
                        state.fds.insert(fd, OutputTarget::PipeChannel(input));
                    }
                    _ => {}
                }
                state.saw_output_redirect = true;
                return Ok(());
            }
            match self.fd_table.output_endpoint(source_fd) {
                Some(FdWriteEndpoint::ProcessSubstitution { path, .. }) => {
                    state.fds.insert(
                        fd,
                        OutputTarget::Path(shell_display_path(&path.to_string_lossy())),
                    );
                }
                Some(FdWriteEndpoint::File(file_fd)) => {
                    // rubash#4000: the spelling open's shared serve
                    // gets the same independent-endpoint rule as the
                    // dup arms on persist_move_closes walks — a later
                    // move's source close must not retire it.
                    let endpoint = if state.persist_move_closes {
                        dup_walk_file_endpoint(&file_fd)
                    } else {
                        file_fd.clone()
                    };
                    state.fds.insert(fd, OutputTarget::SharedFile(endpoint));
                }
                // rubash#2691: the source descriptor HAS a write
                // endpoint, just not one the arms above re-open — a
                // pipe, the process stdio channels, a coproc feed, the
                // symbolic devices. GNU's spelling open is the plain
                // open() of the magic link (redir.c:725 redir_open);
                // for a non-regular-file description the fresh open
                // lands on the same endpoint a dup would share (a
                // pipe's write end, the terminal, the capture), so
                // the open SUCCEEDS and binds the endpoint's walk-level
                // twin — the same mapping command_output_fd_state
                // seeds for dup sources. Only a descriptor with NO
                // write side at all reaches the ENOENT arm below
                // (`>&/dev/fd/1` with fd 1 a capture pipe failed
                // ENOENT here while GNU wrote through the pipe).
                Some(FdWriteEndpoint::Stdout) => {
                    let bound = if fd == 1 {
                        OutputTarget::Stdout
                    } else if let Some(record) =
                        self.fd_table.stdout_alias_generation.get(&source_fd)
                    {
                        OutputTarget::ProcessStdoutAt(*record)
                    } else {
                        OutputTarget::ProcessStdout
                    };
                    state.fds.insert(fd, bound);
                }
                Some(FdWriteEndpoint::Stderr) => {
                    let bound = if fd == 2 {
                        OutputTarget::Stderr
                    } else {
                        OutputTarget::ProcessStderr
                    };
                    state.fds.insert(fd, bound);
                }
                Some(FdWriteEndpoint::CoprocStdin { pid, .. }) => {
                    state.fds.insert(fd, OutputTarget::CoprocStdin(pid));
                }
                Some(FdWriteEndpoint::FullDevice) => {
                    state.fds.insert(fd, OutputTarget::FullDevice);
                }
                Some(FdWriteEndpoint::ProcContentWrite) => {
                    state.fds.insert(fd, OutputTarget::ProcContentWrite);
                }
                Some(FdWriteEndpoint::PipeChannel(input)) => {
                    state.fds.insert(fd, OutputTarget::PipeChannel(input));
                }
                _ => {
                    // rubash#1871: the diagnostic names the EXPANDED
                    // target — this arm is an open() failure on the
                    // /dev/fd/N filename (GNU redirection_error prints
                    // the expanded word with the open errno, ENOENT;
                    // niubash#118), not a dup2 failure on the raw
                    // spelling. Passing target_metadata.raw printed
                    // the unexpanded `"$p"` and picked the EBADF
                    // reason for a /dev/fd target.
                    self.write_bad_fd_redirect_diagnostic(state, target)?;
                    self.exit_code = 1;
                    state.redirect_failed = true;
                    return Ok(());
                }
            }
        } else {
            // rubash#3828: an earlier walk of this command (the
            // external setup side-effects probe, a compound's
            // prepare phase) may already own this entry's ONE open —
            // GNU do_redirections opens each redirect entry exactly
            // once (redir.c do_redirection_internal / redir_open).
            // Adopt its FileFd as both the walk state and the
            // spawn-delivery record instead of opening the path a
            // second time: a target created without owner-write
            // (umask masking 0200) fails that second open EACCES
            // although the single open succeeds. Pending entries are
            // recorded only for plain filesystem targets, so the
            // FIFO / net / special carve-outs below are unaffected.
            if let Some(pending_fd) = self.take_pending_preopened(index, target) {
                state
                    .preopened
                    .insert(index, std::rc::Rc::clone(&pending_fd));
                state.fds.insert(fd, OutputTarget::SharedFile(pending_fd));
                state.saw_output_redirect = true;
                return Ok(());
            }
            let target = self.redirect_output_path_target(target);
            // rubash#1868: this walk's open is a create/truncate
            // VALIDATION whose File is dropped on the floor — buffered
            // builtin output lands later through a SECOND open (the
            // open_redirect_append flush in write_stage_stream_to_target
            // / route_builtin_buffered_output). On a FIFO the dropped
            // validation open consumes the rendezvous pairing and
            // closes without writing: a reader whose first read starts
            // in the zero-writer gap before the flush open takes a
            // spurious EOF (its shell exits 0 with an empty line), and
            // the flush open then blocks forever with no reader left —
            // the intermittent #1820-pin hang under load. GNU redir.c
            // do_redirections performs ONE open per redirection.
            // Mirror the #1820 probe carve-out (probe_output_redirect):
            // a FIFO target is validated by access only, so the flush
            // open is the single pairing open. rubash#1903: the same
            // carve-out covers WinuxCmd markers on Windows, with the
            // marker probe standing in for access(2).
            #[cfg(any(unix, windows))]
            let fifo_validation: Option<Result<(), std::io::Error>> = {
                let path =
                    self.session_path(self.redirect_target_filesystem_path_for(redirect, &target));
                if crate::executor::shell_options::redirect_path_is_fifo(&path) {
                    Some(
                        match crate::executor::shell_options::redirect_fifo_access_error(
                            &path, true,
                        ) {
                            Some(error) => Err(crate::posix_errors::path_error(&target, error)),
                            None => Ok(()),
                        },
                    )
                } else {
                    // rubash#3286: the joined-path check above misses
                    // from a deleted cwd — the anchor faccessat is the
                    // same access-only validation there (a validation
                    // open would consume the flush open's rendezvous
                    // pairing, rubash#1820).
                    crate::executor::shell_options::output_fifo_validation_via_anchor(
                        self,
                        Some(redirect),
                        &target,
                    )
                }
            };
            #[cfg(not(any(unix, windows)))]
            let fifo_validation: Option<Result<(), std::io::Error>> = None;
            // rubash#3828: GNU opens each output redirect target
            // exactly once per redirect entry (redir.c
            // do_redirections / do_redirection_internal /
            // redir_open). This walk's create/append open IS the
            // entry's open — keep the File as a SharedFile instead
            // of dropping it and re-opening by path at flush time:
            // a target created with a mode lacking owner-write
            // (umask masking 0200) fails the second open with
            // EACCES although the kernel-level single open
            // succeeds. FIFO / net / resolve-only entries keep no
            // File here (access-only / resolution-only validation
            // as before); their single open still happens at the
            // flush pairing site.
            let open_result: Result<Option<crate::fd::RedirectFile>, std::io::Error> =
                match fifo_validation {
                    Some(result) => result.map(|_| None),
                    // Routing resolution (OutputFdState::resolve_only_
                    // numbered): the element's setup already opened this
                    // target for its descriptor — a validation re-open
                    // here (truncate / append / net-connect alike) can
                    // only destroy what the element wrote through it.
                    // Fall through to the target record below, unchanged.
                    None if state.resolve_only_numbered && fd > 2 => Ok(None),
                    None if crate::special_paths::is_net_redirect_target(&target) => {
                        // rubash#1967: net twin of the #1868 FIFO
                        // validation above — this walk's create would
                        // CONNECT and drop the File (only the Path is
                        // kept in the state), and the flush's open
                        // connects again: two connections where GNU's
                        // do_redirections opens once. Validate by
                        // resolution; the flush open is the single
                        // connect, and a refusal surfaces there with
                        // the same diagnostic.
                        self.validate_net_redirect_target(&target)
                            .map(|_| None)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))
                    }
                    None if redirect.append => {
                        // GNU redir.c redirection_error (redir.c:149-176) carries the
                        // failed open's target word (`$FIX/b: No such file or
                        // directory`, issue #518); a bare OS error renders
                        // message-only and drops the word. The open itself
                        // classifies through the registry (rubash#1964):
                        // this validation is an append open, so it must
                        // succeed and fail for exactly the shapes the
                        // real append does.
                        self.open_append_target_for(Some(redirect), &target)
                            .map(Some)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))
                    }
                    None => self
                        .create_redirect_output_for(Some(redirect), &target, redirect.clobber)
                        .map(Some),
                };
            let open_file = match open_result {
                Ok(file) => file,
                Err(error) => {
                    // GNU redir.c:149-176 redirection_error, reached from
                    // do_redirections (redir.c:246): a failed open reports
                    // through the fd 2 binding in force and fails only THIS
                    // command — the walk's redirect_failed protocol the
                    // sibling arms (ambiguous, failglob, bad-fd) already
                    // follow. Propagating the io error as an executor error
                    // instead unwound the WHOLE pipeline around the element:
                    // later stages never ran, earlier stages' captured
                    // output was dropped, the pipeline status collapsed to
                    // the error's 1 and PIPESTATUS was never written
                    // (rubash#1844). The io error's Display already carries
                    // `{target}: {reason}` (path_error / the noclobber
                    // wording inside create_redirect_output).
                    if state.open_failure_via_error {
                        let mut slot = state.first_open_error.borrow_mut();
                        if slot.is_none() {
                            *slot = Some((error.kind(), error.to_string()));
                        }
                    } else {
                        let mut stderr = Vec::new();
                        writeln!(&mut stderr, "{}{error}", self.error_prefix())?;
                        state.write_to_fd(self, 2, &stderr)?;
                    }
                    self.exit_code = 1;
                    state.redirect_failed = true;
                    return Ok(());
                }
            };
            if crate::special_paths::synthetic_proc_write_allowed(&target) == Some(true) {
                // rubash#2042: a 0644-class synthetic /proc content
                // target's writes fail EINVAL through the symbolic
                // target (GNU procfs: the 0644 open succeeds, the
                // write fails) — never a Path flush open into the
                // absorbed sink, which would silently succeed.
                state.fds.insert(fd, OutputTarget::ProcContentWrite);
            } else if let Some(file) = open_file {
                // rubash#3828: the flush writes through the walk's
                // own open — never re-opens by path (see the
                // open_result match above). A plain filesystem
                // target's description is also recorded by list
                // position for a consumer that must bind it again
                // (the external spawn, whose preflight IS this walk);
                // every other class keeps its own open (the spawn
                // re-opens it as today).
                let file_fd = crate::executor::fd_table::FileFd::from_redirect_file(
                    file,
                    target.clone().into(),
                );
                if matches!(
                    crate::special_paths::classify_special_path(&target),
                    crate::special_paths::SpecialPathClass::Filesystem
                ) {
                    state.preopened.insert(index, std::rc::Rc::clone(&file_fd));
                    // rubash#3875: park the open in the pending
                    // channel too — this walk is not always the last
                    // one to visit the entry (setup probes and
                    // materialization walks run it before the spawn
                    // gate, discarding their state), and a later
                    // walk must adopt this ONE open instead of
                    // opening the path again (probe-then-bind,
                    // rubash#3828). Adoption is target-verified and
                    // the reject gate drops entries that do not
                    // match the incoming command's list, so a parked
                    // handle can never bind a later command's
                    // different target.
                    self.store_pending_preopened(index, &target, std::rc::Rc::clone(&file_fd));
                }
                state.fds.insert(fd, OutputTarget::SharedFile(file_fd));
            } else {
                state.fds.insert(fd, OutputTarget::Path(target));
            }
        }
        state.saw_output_redirect = true;
        Ok(())
    }

    /// rubash#2635: record a redirector-limit failure (an explicit
    /// redirector at/above the RLIMIT_NOFILE soft limit — GNU's dup2
    /// onto it fails EBADF after redir_open created the target,
    /// redir.c r_output_direction / redir.c:1215) through this walk's
    /// own failure protocol, exactly like a failed open: a via-error
    /// state records first_open_error so the walk exits through the
    /// ExecuteError::IoError channel and the top-level handler
    /// renders the diagnostic ONCE (an eager write here let the
    /// compound bind report the same failure a second time on the
    /// function route, the rubash#1844 shape); a muted speculative
    /// state records silently; any other state writes the diagnostic
    /// through the fd-2 binding established so far. `name_fd` is the
    /// redirector for file arms and the SOURCE fd for dup arms
    /// (redirection_error names the dup's source word either way).
    fn limit_gate_fail(
        &mut self,
        state: &mut OutputFdState,
        name_fd: u32,
    ) -> Result<(), ExecuteError> {
        if state.open_failure_via_error {
            let mut slot = state.first_open_error.borrow_mut();
            if slot.is_none() {
                let error = std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("{name_fd}: Bad file descriptor"),
                );
                *slot = Some((error.kind(), error.to_string()));
            }
        } else if !state.diagnostics_muted {
            self.write_bad_fd_redirect_diagnostic(state, &name_fd.to_string())?;
        }
        self.exit_code = 1;
        state.redirect_failed = true;
        Ok(())
    }

    fn write_bad_fd_redirect_diagnostic(
        &mut self,
        state: &OutputFdState,
        source_target: &str,
    ) -> Result<(), ExecuteError> {
        let mut stderr = Vec::new();
        let display_target = source_target.strip_prefix('&').unwrap_or(source_target);
        // GNU reports a failed dup2 of `>&N` as EBADF ("Bad file
        // descriptor"), but an unopened `/dev/fd/N` (or /dev/std*) path
        // fails at open() with ENOENT ("No such file or directory") —
        // redir.c redirection_error uses the syscall errno (niubash#118).
        let reason =
            if crate::executor::execution_misc::dev_stdio_redirect_fd(display_target).is_some() {
                "No such file or directory"
            } else {
                "Bad file descriptor"
            };
        writeln!(
            &mut stderr,
            "{}{display_target}: {reason}",
            self.error_prefix()
        )?;
        state.write_to_fd(self, 2, &stderr)
    }

    fn write_ambiguous_redirect_diagnostic(
        &mut self,
        state: &OutputFdState,
        target: &str,
    ) -> Result<(), ExecuteError> {
        let target = target.strip_prefix('&').unwrap_or(target);
        let mut stderr = Vec::new();
        writeln!(
            &mut stderr,
            "{}{target}: ambiguous redirect",
            self.error_prefix()
        )?;
        state.write_to_fd(self, 2, &stderr)
    }

    /// GNU execute_cmd.c execute_pipeline + redir.c do_redirection_internal:
    /// inside each pipeline element's subshell the pipe is bound to fd 1
    /// first and the element's own redirections run after it — `cmd >f |
    /// next` sends the element's bytes to f and hands next an empty pipe,
    /// `cmd 1>&2 | next` sends them to stderr, `cmd 2>&1 | next` merges
    /// stderr into the pipe. Sequential stages capture their raw fd-1/fd-2
    /// streams; this resolves the element's output redirects (fd 1 seeded
    /// as the pipe) and routes the captures to the same targets. Compound
    /// stages applied their redirections internally and skip this.
    /// Returns true when the stage carried output redirects to resolve.
    pub(in crate::executor) fn route_pipeline_stage_streams(
        &mut self,
        cmd: &CommandNode,
        stdout: &mut String,
        stderr: &mut String,
        status: &mut i32,
    ) -> Result<bool, ExecuteError> {
        // rubash#3875: routing opens the element's pending-channel
        // generation — the admission probes below park under it, and
        // the previous element's leftovers retire at this element's
        // reject gate.
        self.advance_preopened_generation();
        // rubash#2613: GNU runs ONE do_redirections walk per pipeline
        // element (execute_cmd.c:2620 execute_pipeline -> redir.c:237
        // do_redirections) and the `{var}` entries allocate their
        // descriptor inside that same walk (redir.c:1470
        // redir_varassign), so a later entry may reference the
        // allocated descriptor by number (`{v}>&9 1>&10`). This
        // routing walk replays the list AFTER the stage executor
        // undid its own applier run, so without re-binding, the
        // allocated slot is absent from the seeded state, the
        // reference resolves as a bad fd, and the stage's payload is
        // dropped with its status forced to 1. Re-run the SAME
        // applier the plain-command funnel runs ahead of its walks,
        // judge the walk in the bound descriptor space, then undo:
        // one applier, one descriptor space, no stage dialect. The
        // plain faces need no bracket — their routing-equivalent
        // walks run while the funnel's applier bindings still stand.
        // A failed re-apply falls back to the unbound walk (the stage
        // was already adjudicated during execution; routing must not
        // newly fail the pipeline).
        if !command_has_dynamic_fd_var_redirects(cmd) {
            return self.route_pipeline_stage_streams_inner(cmd, stdout, stderr, status);
        }
        // rubash#2629: when an earlier applier run for this same
        // list already produced the binds (the stage executor's own
        // apply, or a gate bracket's), rebind from that record
        // instead of running the applier again — a second run
        // re-expands the `{var}` target words, and the stage body's
        // intervening execute_command entries have cleared the
        // target memo by now, so a side-effect target (`$((i+=1))`
        // in the filename) would evaluate twice for one element,
        // where GNU's single do_redirections pass evaluates it
        // once. The replay falls back to the real applier when no
        // matching record exists.
        let fd_var_walk_undoable = self.fd_var_walk_undoable(cmd);
        let applied = self.replay_dynamic_fd_var_snapshot(cmd, true)
            || matches!(
                self.apply_dynamic_fd_var_redirects(cmd, true, fd_var_walk_undoable),
                Ok(false)
            );
        let result = self.route_pipeline_stage_streams_inner(cmd, stdout, stderr, status);
        if applied {
            self.undo_child_fd_var_redirects();
        }
        result
    }

    fn route_pipeline_stage_streams_inner(
        &mut self,
        cmd: &CommandNode,
        stdout: &mut String,
        stderr: &mut String,
        status: &mut i32,
    ) -> Result<bool, ExecuteError> {
        // rubash#2293: take the stage spawner's dup-carrier stash
        // up front — the first routing pass after a stage owns its
        // payloads, and a pass that declines or fails must not leak
        // them into a later stage's routing.
        let dup_payloads = std::mem::take(&mut *self.stage_dup_channel_payloads.borrow_mut());
        // rubash#3324: same take-up-front rule for the stage's
        // ordered output chunks — a pass that declines or fails must
        // not leak them into a later stage's routing.
        let ordered_chunks = std::mem::take(&mut *self.pipeline_stage_ordered_chunks.borrow_mut());
        if cmd.redirect_out.is_none()
            && cmd.append.is_none()
            && cmd.redirect_err.is_none()
            && cmd.redirect_err_append.is_none()
            && !cmd
                .redirects
                .iter()
                .any(|redirect| redirect.is_output_side())
        {
            return Ok(false);
        }
        let mut state = self.command_output_fd_state();
        // The element's fd 1 starts bound to the pipe/output channel
        // regardless of the ambient fd 1 binding; fd 2 stays ambient.
        state.fds.insert(1, OutputTarget::Stdout);
        state.defer_stdout_writes = true;
        // rubash#3991: a pipeline element's walk is the fork child's
        // RX_ACTIVE walk — no undo saves exist in it.
        state.undoable_walk = false;
        // The stage already ran with its numbered bindings realized
        // by its own setup; this walk resolves them, never re-opens
        // them (see OutputFdState::resolve_only_numbered, rubash#2255).
        state.resolve_only_numbered = true;
        if !self.apply_ordered_output_redirects(cmd, &mut state)? {
            return Ok(false);
        }
        let deferred_stdout = std::mem::take(&mut *state.deferred_stdout.borrow_mut());
        if state.redirect_failed {
            stdout.clear();
            stderr.clear();
            stdout.push_str(&String::from_utf8_lossy(&deferred_stdout));
            *status = 1;
            return Ok(true);
        }
        // `cmd 2>&1 >f` resolves fd 2 to the pipe while `cmd >f 2>&1`
        // resolves it to the file, so fd 1's stream routes first and an
        // fd2-to-Stdout merge lands in the post-redirect pipe content.
        let stdout_target = state.fds.get(&1).cloned().unwrap_or(OutputTarget::Stdout);
        let stderr_target = state.fds.get(&2).cloned().unwrap_or(OutputTarget::Stderr);
        // rubash#3453: GNU printf.def:819 aborts at the end of the
        // pass whose fd-1 write failed — same-pass diagnostics still
        // print, later passes' renderings die. The stage's captured
        // streams only learn the verdict here, at delivery: when
        // fd 1's resolved target is a write that fails outright,
        // rebuild the stderr leg from the pass-tagged ordered log so
        // only chunks at-or-before the first fd-1 pass survive.
        // Path targets can still fail at write time; those rides are
        // left to write_stage_stream_to_target.
        if !stdout.is_empty()
            && matches!(
                stdout_target,
                OutputTarget::Closed | OutputTarget::FullDevice | OutputTarget::ProcContentWrite
            )
            && !builtin_output_write_is_unchecked(cmd)
        {
            if let Some(chunks) = &ordered_chunks {
                if let Some(fail_pass) = chunks
                    .iter()
                    .find(|(fd, _, _)| *fd == 1)
                    .map(|(_, _, pass)| *pass)
                {
                    *stderr = chunks
                        .iter()
                        .filter(|(fd, _, pass)| *fd == 2 && *pass <= fail_pass)
                        .map(|(_, text, _)| text.clone())
                        .collect();
                }
            }
        }
        // rubash#3324: when both streams resolve to the SAME sink
        // (`2>&1`, `1>&2`, `>f 2>&1`), the split pair cannot express
        // the production order — GNU forks the element
        // (execute_cmd.c:2620) and the element's own do_redirections
        // binds the descriptors, so the merged stream IS the
        // element's write order. Rebuild it from the stage's ordered
        // log and route it once through the shared sink; the other
        // leg is empty, so its arm below is a no-op. When the
        // targets differ, or the stage recorded no log, the pair
        // routes exactly as before.
        //
        // The same sink wears two variants: `1>&2` dups fd 1 onto
        // the ambient fd 2, which the walk records as the
        // ProcessStderr snapshot (#279), while fd 2 itself stays
        // the Stderr default — both are the shell's stderr, so
        // they merge (the symmetric case is the same sink reached
        // from the other side). The merged text rides the Stderr
        // leg when fd 2 IS Stderr, so it stays in the driver's
        // string channel instead of the raw channel; otherwise it
        // rides the stdout leg.
        let same_sink = stdout_target == stderr_target
            || (stdout_target == OutputTarget::ProcessStderr
                && stderr_target == OutputTarget::Stderr)
            || (stdout_target == OutputTarget::Stderr
                && stderr_target == OutputTarget::ProcessStderr);
        if same_sink {
            if let Some(chunks) = ordered_chunks {
                let mut merged = String::new();
                for (_, text, _) in &chunks {
                    merged.push_str(text);
                }
                if stderr_target == OutputTarget::Stderr {
                    *stderr = merged;
                    stdout.clear();
                } else {
                    *stdout = merged;
                    stderr.clear();
                }
            }
        }
        match &stdout_target {
            OutputTarget::Stdout => {}
            OutputTarget::Stderr => {
                let taken = std::mem::take(stdout);
                stderr.push_str(&taken);
            }
            OutputTarget::ProcessStderr => {
                // dup2 snapshot of the original stderr (rubash#279): route
                // straight to the raw channel, not the (possibly rebound)
                // fd 2 staging.
                let taken = std::mem::take(stdout);
                let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&taken);
                super::shell_options::write_stderr_bytes(&bytes)?;
            }
            target => {
                let target = target.clone();
                let taken = std::mem::take(stdout);
                self.write_stage_stream_to_target(cmd, &state, 1, &target, &taken, stderr, status)?;
            }
        }
        match &stderr_target {
            OutputTarget::Stderr => {}
            OutputTarget::Stdout => {
                let taken = std::mem::take(stderr);
                stdout.push_str(&taken);
            }
            OutputTarget::ProcessStderr => {
                let taken = std::mem::take(stderr);
                let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&taken);
                super::shell_options::write_stderr_bytes(&bytes)?;
            }
            target => {
                let target = target.clone();
                let taken = std::mem::take(stderr);
                self.write_stage_stream_to_target(cmd, &state, 2, &target, &taken, stdout, status)?;
            }
        }
        // rubash#2293: the stage's numbered output dups that copied
        // a stdio slot before a later entry rebound it (`3>&1
        // 1>f.txt`) wrote into their own carrier pipes — the walk
        // above resolved each dup's fd at its own list position
        // (fd 3 holds fd 1's at-position binding, the stage pipe,
        // not the file fd 1 ends on), so place each drained payload
        // at that resolved target exactly like a captured stream.
        for (fd, payload) in dup_payloads {
            if payload.is_empty() {
                continue;
            }
            let target = state.fds.get(&fd).cloned().unwrap_or(OutputTarget::Stdout);
            match &target {
                OutputTarget::Stdout => stdout.push_str(&payload),
                OutputTarget::Stderr => stderr.push_str(&payload),
                target => {
                    let target = target.clone();
                    self.write_stage_stream_to_target(
                        cmd, &state, fd, &target, &payload, stderr, status,
                    )?;
                }
            }
        }
        Ok(true)
    }

    /// Writes one captured stage stream to a non-stdio resolved target.
    /// Stdout/Stderr are handled by the caller (pipe merge vs ambient
    /// channel); a Closed target reports the write error the way GNU's
    /// flushed-write check does (builtins/common.c:320 sh_chkwrite), into
    /// `diag` — the opposite stream, which the caller still routes through
    /// the resolved state afterwards.
    fn write_stage_stream_to_target(
        &mut self,
        cmd: &CommandNode,
        state: &OutputFdState,
        fd: u32,
        target: &OutputTarget,
        output: &str,
        diag: &mut String,
        status: &mut i32,
    ) -> Result<(), ExecuteError> {
        let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(output);
        match target {
            OutputTarget::Stdout | OutputTarget::Stderr => {}
            OutputTarget::ProcessStderr => {
                // dup2 snapshot of the original stderr object (rubash#279).
                super::shell_options::write_stderr_bytes(&bytes)?;
            }
            OutputTarget::ProcessStdout => {
                // Snapshot of the original stdout object (rubash#170): the
                // stream goes to the default stdout resolution — active
                // capture or raw process stdout — never a rebound fd 1.
                if crate::executor::shell_options::stdout_capture_active() {
                    crate::executor::shell_options::stdout_capture_write_mapped(&bytes)?;
                } else if let Some(capture) = self.stdout_capture.as_mut() {
                    use std::io::Write;
                    capture.write_all(&bytes)?;
                } else {
                    write_stdout_bytes(&bytes)?;
                }
            }
            OutputTarget::ProcessStdoutAt(record) => {
                // dup2 snapshot with the recorded binding (rubash#223,
                // rubash#4536): route to that capture generation's buffer, or
                // the REAL process stdout when bound outside any capture
                // (matching the rubash#368 rule in OutputFdState::write_bytes:
                // write_stdout_bytes would re-enter the enclosing pipeline or
                // command-substitution capture).
                match record {
                    Some(generation) => {
                        let _ = crate::executor::shell_options::write_stdout_capture_at_generation(
                            &bytes,
                            *generation,
                        );
                    }
                    None => {
                        crate::executor::shell_options::write_real_stdout_uncaptured(&bytes)?;
                    }
                }
            }
            OutputTarget::Null => {}
            OutputTarget::FullDevice | OutputTarget::ProcContentWrite => {
                // rubash#1898: GNU builtins/common.c:320-334
                // sh_chkwrite — the write to /dev/full fails ENOSPC
                // and the builtin reports it in its own name, exactly
                // the Closed arm's protocol with the device's
                // strerror. rubash#2042: the 0644-class synthetic
                // /proc content binds ride the same channel with the
                // entry's own write strerror (procfs content files
                // without a write handler answer EINVAL; measured on
                // real procfs, bash 5.3.20).
                let write_error_reason = match target {
                    OutputTarget::FullDevice => "No space left on device",
                    _ => "Invalid argument",
                };
                // rubash#3453: only fd 1's failed flush earns the
                // sh_chkwrite diagnostic — a failed fd-2 delivery is
                // lost silently, like GNU's builtin_error writing to
                // the descriptor that just failed (rubash#699 R1.3).
                if fd == 1 && !output.is_empty() && !builtin_output_write_is_unchecked(cmd) {
                    let command = cmd.words.first().map(String::as_str).unwrap_or("command");
                    diag.push_str(&format!(
                        "{}{command}: write error: {write_error_reason}\n",
                        self.diagnostic_prefix()
                    ));
                    self.exit_code = 1;
                    self.last_builtin_write_failed.set(true);
                    *status = 1;
                }
            }
            OutputTarget::Closed => {
                // rubash#3453: same fd-1-only rule — a closed fd-2
                // target drops the stream AND the diagnostic
                // silently (Shape B: `printf ... 1>&- 2>&-` must
                // stay quiet end to end).
                if fd == 1 && !output.is_empty() && !builtin_output_write_is_unchecked(cmd) {
                    let command = cmd.words.first().map(String::as_str).unwrap_or("command");
                    diag.push_str(&format!(
                        "{}{command}: write error: Bad file descriptor\n",
                        self.diagnostic_prefix()
                    ));
                    self.exit_code = 1;
                    self.last_builtin_write_failed.set(true);
                    *status = 1;
                }
            }
            OutputTarget::CoprocStdin(coproc_fd) => {
                if let Some(pipe) = self.coproc_write_file(*coproc_fd) {
                    crate::fd::write_all(pipe.handle, &bytes)?;
                }
            }
            OutputTarget::Path(path) => {
                // The flush open classifies through the registry like
                // every other append-shaped open (rubash#1964) — for a
                // plain path it is the same mapped append open as
                // before; a net target connects, a synthetic /proc
                // entry lands in its sink.
                // rubash#2121: the open goes through the walk state's
                // flush cache, so a dup-aliased pair (`> net 2>&1` as a
                // pipeline stage) shares ONE open even when this stream
                // is empty — previously this arm opened unconditionally
                // and the empty second stream connected a second time.
                let file = state.open_flush_file(self, fd, path)?;
                // GNU builtins/common.c:320-334 sh_chkwrite: a builtin's
                // failed flush is reported by the BUILTIN as
                // `<name>: write error: <strerror>` (builtin_error via
                // sh_wrerror) and fails the builtin — it must not escape
                // as a bare io error, which the command boundary renders
                // as `<script>: line N: <strerror>` with no command name
                // (rubash#1496: `echo hi > /dev/full`, `printf .. >
                // /dev/full`, and the internally-emulated /bin/echo all
                // took that bare channel). Mirror the Closed arm: diag
                // into the opposite stream, status + write-failed flag.
                if let Err(error) = crate::fd::write_redirect_file_all(&file, &bytes) {
                    if fd == 1 && !bytes.is_empty() {
                        let command = cmd.words.first().map(String::as_str).unwrap_or("command");
                        diag.push_str(&format!(
                            "{}{command}: write error: {}\n",
                            self.diagnostic_prefix(),
                            crate::posix_errors::message(&error)
                        ));
                        self.exit_code = 1;
                        self.last_builtin_write_failed.set(true);
                        *status = 1;
                    }
                }
            }
            OutputTarget::SharedFile(file) => {
                crate::fd::write_all(file.handle, &bytes)?;
            }
            OutputTarget::PipeChannel(channel) => {
                // rubash#2385: a stage's drained bytes append to the
                // shared queue — this is also how an external stage's
                // complementary write lands (probe x04): the child
                // wrote into a capture pipe, the parent's routing
                // appends here.
                channel.append(&bytes);
            }
        }
        Ok(())
    }

    /// Whether the virtual fd table still holds an OPEN entry for `fd`,
    /// even one with no write endpoint. GNU's dup2 (redir.c:1153) succeeds
    /// for any open descriptor — `exec 3< f; echo x >&3` dups fine and the
    /// write fails later at sh_chkwrite (`echo: write error: Bad file
    /// descriptor`, #551 C8) — while a closed/unopened fd fails the dup at
    /// setup (`3: Bad file descriptor`).
    /// rubash#2562: the walk-level model of the description a `<>`
    /// entry of this walk's own list binds, for the positional
    /// record (ListBound). Mirrors the reject gate's ReadWrite
    /// classification: a plain file is opened O_RDWR exactly as
    /// the gate probes it (make_cmd.c:682 O_RDWR|O_CREAT — the
    /// open is part of the redirection), so a later dup clones the
    /// shared description; the null device clones as Null; every
    /// other class (fd-alias spellings, net targets,
    /// process-substitution spans, synthetic paths, devices) keeps
    /// the write-less model — the dup still succeeds, only its
    /// write arm is unmodeled.
    fn readwrite_list_bound(&self, redirect: &Redirect) -> ListBound {
        let target = self.expand_redirect_target(redirect);
        if is_closed_redirect_target(&target) {
            return ListBound::Closed;
        }
        if is_null_device(&target)
            || crate::special_paths::is_zero_device(&target)
            || crate::special_paths::is_random_device(&target)
        {
            return ListBound::Target(OutputTarget::Null);
        }
        if crate::special_paths::is_full_device(&target) {
            return ListBound::Target(OutputTarget::FullDevice);
        }
        if crate::executor::execution_misc::dev_stdio_redirect_fd(&target).is_none()
            && !crate::special_paths::is_net_redirect_target(&target)
            && !super::external_setup::redirect_target_span_is_recorded(redirect)
            && crate::special_paths::synthetic_proc_content(&target).is_none()
            && !crate::special_paths::is_synthetic_link_path(&target)
            && !crate::special_paths::is_zero_device(&target)
            && !crate::special_paths::is_full_device(&target)
            && !crate::special_paths::is_random_device(&target)
        {
            // Anchor like the gate's probe (rubash#2240): the
            // session cwd, never the process cwd.
            let path = if target.is_empty() {
                shell_path_to_windows(&target, &self.shell_state.env_vars)
            } else {
                self.session_path(crate::executor::path::windows_operand_file_path(
                    shell_path_to_windows(&target, &self.shell_state.env_vars),
                    &self.shell_state.env_vars,
                ))
            };
            if let Ok((_, write)) = FileFd::open_readwrite_pair(path) {
                return ListBound::Target(OutputTarget::SharedFile(write));
            }
            return ListBound::Closed;
        }
        ListBound::ReadOnly
    }

    /// rubash#2562: the positional model of a dup's source at the
    /// current walk position — this list's own record first, then
    /// the output graph, then the ambient table's still-open fact
    /// (a read-only ambient binding models as the write-less
    /// target, exactly as the seeding models it). None = the
    /// source is not an open descriptor here, and the dup fails
    /// EBADF (redir.c:1139-1275).
    fn walk_dup_source_target(
        &self,
        state: &OutputFdState,
        source_fd: u32,
    ) -> Option<OutputTarget> {
        match state.list_binds.get(&source_fd) {
            Some(ListBound::Closed) => None,
            Some(ListBound::ReadOnly) => Some(OutputTarget::Closed),
            Some(ListBound::Target(target)) => Some(target.clone()),
            None => {
                let target = state.fd_target(source_fd)?;
                if *target == OutputTarget::Closed && !self.dup_source_fd_still_open(source_fd) {
                    None
                } else {
                    Some(target.clone())
                }
            }
        }
    }

    /// rubash#2562: the ListBound a DuplicateInput entry clones
    /// from its source, resolved at the entry's position.
    fn list_dup_model(&self, state: &OutputFdState, source_fd: u32) -> ListBound {
        if let Some(bound) = state.list_binds.get(&source_fd) {
            return bound.clone();
        }
        match state.fd_target(source_fd) {
            Some(OutputTarget::Closed) | None => {
                if self.dup_source_fd_still_open(source_fd) {
                    ListBound::ReadOnly
                } else {
                    ListBound::Closed
                }
            }
            Some(target) => ListBound::Target(target.clone()),
        }
    }

    fn dup_source_fd_still_open(&self, fd: u32) -> bool {
        self.fd_table
            .entries
            .get(&fd)
            .is_some_and(|entry| !entry.closed)
    }

    fn write_bad_output_fd_diagnostic(
        &mut self,
        cmd: &CommandNode,
        state: &OutputFdState,
    ) -> Result<(), ExecuteError> {
        let command = cmd.words.first().map(String::as_str).unwrap_or("command");
        let mut stderr = Vec::new();
        writeln!(
            &mut stderr,
            "{}{command}: write error: Bad file descriptor",
            self.diagnostic_prefix()
        )?;
        // GNU builtins/common.c:320-334 sh_chkwrite -> builtin_error: the
        // write failure is reported to fd 2 *as this command's own redirects
        // bound it* (redir.c do_redirections runs before the builtin), so
        // `echo X >&4 2>err` puts the diagnostic in err (rubash#699 R1.2).
        // A closed fd-2 target drops it silently — the other half of the
        // same rule that makes `ls /no+ 2>&-` quiet (rubash#699 R1.3).
        let _ = state.write_to_fd(self, 2, &stderr);
        Ok(())
    }
}

/// GNU builtins route their exit status through `sh_chkwrite`
/// (builtins/common.c:320), which reports `write error` and fails the
/// builtin when stdout is closed — but only on code paths that call it.
/// `help` with no topic operands returns `EXECUTION_SUCCESS` directly
/// (builtins/help.def:114-118: `if (list == 0) { ...; return
/// (EXECUTION_SUCCESS); }`), so `help >&-` is silent with status 0 while
/// `help topic >&-` reports the write error. Mirror that per-path split.
fn builtin_output_write_is_unchecked(cmd: &CommandNode) -> bool {
    if cmd.words.first().map(String::as_str) != Some("help") {
        return false;
    }
    // After internal_getopt consumes `-dms` options, `list == 0' means no
    // topic operands remain (options themselves still count as args here,
    // so reject any word that is not a recognized option cluster).
    // internal_getopt stops at `--' or the first non-option word; only
    // `-dms' clusters optionally closed by a trailing `--' leave `list == 0'.
    let mut args = cmd.words[1..].iter();
    loop {
        match args.next() {
            None => return true,
            Some(word) if word == "--" => return args.next().is_none(),
            Some(word)
                if word.starts_with('-')
                    && word.len() > 1
                    && word[1..].chars().all(|ch| matches!(ch, 'd' | 'm' | 's')) =>
            {
                continue
            }
            _ => return false,
        }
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

impl OutputFdState {
    fn fd_target(&self, fd: u32) -> Option<&OutputTarget> {
        self.fds.get(&fd).or_else(|| match fd {
            1 => self.fds.get(&1),
            2 => self.fds.get(&2),
            _ => None,
        })
    }

    /// rubash#2121: resolve an fd's clone-alias chain to its root fd
    /// (the fd whose binding every alias in the chain cloned).
    fn shared_owner(&self, fd: u32) -> u32 {
        let mut owner = fd;
        for _ in 0..=self.shared_with.len() {
            match self.shared_with.get(&owner) {
                Some(&source) => owner = source,
                None => break,
            }
        }
        owner
    }

    /// rubash#2121: when `fd`'s current binding is the Path `path` and
    /// the binding is shared — `fd` aliases another fd, or another fd
    /// aliases `fd` — return the root fd that owns the one flush open.
    /// The walk clones the target VALUE into the alias, so an identical
    /// Path string at the root is the binding identity; a root since
    /// rebound to a different target ends the sharing.
    fn path_sharing_owner(&self, fd: u32, path: &str) -> Option<u32> {
        let owner = self.shared_owner(fd);
        let participates = owner != fd || self.shared_with.values().any(|&source| source == fd);
        if !participates {
            return None;
        }
        match self.fd_target(owner) {
            Some(OutputTarget::Path(owner_path)) if owner_path == path => Some(owner),
            _ => None,
        }
    }

    fn cached_shared_handle(&self, owner: u32) -> Option<std::rc::Rc<crate::fd::RedirectFile>> {
        self.path_handle_cache.borrow().get(&owner).cloned()
    }

    /// rubash#2121: the flush open for a Path target. A shared binding
    /// opens ONCE — GNU's dup2 aliases share one open file description,
    /// so `> /dev/tcp/... 2>&1` connects a single time no matter which
    /// alias flushes first — and the handle is cached under the root
    /// fd for every other alias. An unshared binding opens fresh, the
    /// long-standing behavior.
    fn open_flush_file(
        &self,
        executor: &mut Executor,
        fd: u32,
        path: &str,
    ) -> Result<std::rc::Rc<crate::fd::RedirectFile>, ExecuteError> {
        if let Some(owner) = self.path_sharing_owner(fd, path) {
            if let Some(handle) = self.cached_shared_handle(owner) {
                return Ok(handle);
            }
            let file = std::rc::Rc::new(executor.open_append_target(path)?);
            self.path_handle_cache
                .borrow_mut()
                .insert(owner, file.clone());
            return Ok(file);
        }
        Ok(std::rc::Rc::new(executor.open_append_target(path)?))
    }

    fn write_to_fd(
        &self,
        executor: &mut Executor,
        fd: u32,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        if self.diagnostics_muted {
            return Ok(());
        }
        if output.is_empty() {
            // rubash#1868: an empty stream still owes a FIFO target its
            // pairing open. GNU redir.c opens at redirection time,
            // before the builtin runs, so `printf "" > fifo` blocks
            // for a reader and hands it EOF — the open is not skipped
            // for writing nothing. The ordered walk access-probes FIFO
            // targets instead of opening them (the dropped validation
            // open would consume the rendezvous and race the reader to
            // a spurious EOF), so for an empty stream the single
            // pairing open lives here, at the flush site; a non-empty
            // stream reaches it through the Path arm below.
            if let Some(OutputTarget::Path(path)) = self.fd_target(fd).cloned() {
                // rubash#1967: net twin of the FIFO pairing below —
                // GNU's open happens even when nothing is written
                // (`: > /dev/tcp/...` is exactly this shape through
                // the no-output pass; an empty buffered stream owes
                // the peer its one connection the same way).
                // rubash#2121: a dup-aliased binding still owes only
                // ONE connection across the alias pair — if any
                // alias's flush already opened the shared handle this
                // empty stream connects nothing; otherwise this
                // pairing open IS the shared open and is cached under
                // the root fd for the other alias.
                if crate::special_paths::is_net_redirect_target(&path) {
                    if let Some(owner) = self.path_sharing_owner(fd, &path) {
                        if self.cached_shared_handle(owner).is_none() {
                            let pairing = executor.open_net_redirect(&path)?;
                            self.path_handle_cache
                                .borrow_mut()
                                .insert(owner, std::rc::Rc::new(pairing));
                        }
                        return Ok(());
                    }
                    let _pairing = executor
                        .connect_net_stream(&path)
                        .map_err(|e| crate::posix_errors::path_error(&path, e))?;
                    return Ok(());
                }
                let resolved = executor
                    .session_path(shell_path_to_windows(&path, &executor.shell_state.env_vars));
                #[cfg_attr(not(unix), allow(unused_mut))]
                let mut is_fifo = crate::executor::shell_options::redirect_path_is_fifo(&resolved);
                // rubash#3286: the joined-path check above misses from
                // a deleted cwd — the anchor's fstatat classifies
                // there, and the pairing open goes through the
                // anchor-aware append opener (a joined-path open would
                // die at the dead component).
                #[cfg(unix)]
                {
                    if !is_fifo {
                        let fs_operand = executor.redirect_target_filesystem_path(&path);
                        is_fifo = fs_operand.is_relative()
                            && executor.anchor_operand_is_fifo(&fs_operand) == Some(true);
                    }
                }
                if is_fifo {
                    // rubash#2121: the FIFO pairing obeys the same
                    // single-open rule for a dup-aliased binding.
                    if let Some(owner) = self.path_sharing_owner(fd, &path) {
                        if self.cached_shared_handle(owner).is_none() {
                            let pairing = executor.open_append_target(&path)?;
                            self.path_handle_cache
                                .borrow_mut()
                                .insert(owner, std::rc::Rc::new(pairing));
                        }
                    } else {
                        let _pairing = executor.open_append_target(&path)?;
                    }
                }
            }
            return Ok(());
        }

        match self.fd_target(fd).cloned().unwrap_or(match fd {
            2 => OutputTarget::Stderr,
            _ => OutputTarget::Stdout,
        }) {
            OutputTarget::Stdout => {
                if self.defer_stdout_writes {
                    self.deferred_stdout.borrow_mut().extend_from_slice(output);
                    Ok(())
                } else {
                    executor.write_default_stdout(output)
                }
            }
            OutputTarget::ProcessStdout => {
                // Snapshot of the original stdout object (see the variant):
                // resolve exactly like write_fd_endpoint's Stdout arm —
                // active thread capture first, then the executor's field
                // capture, then the raw process stdout — but NEVER through
                // the live fd_table[1], which `exec > f` may have rebound.
                if self.defer_stdout_writes {
                    self.deferred_stdout.borrow_mut().extend_from_slice(output);
                    Ok(())
                } else if crate::executor::shell_options::stdout_capture_active() {
                    crate::executor::shell_options::stdout_capture_write_mapped(output)?;
                    Ok(())
                } else if let Some(capture) = executor.stdout_capture.as_mut() {
                    use std::io::Write;
                    capture.write_all(output)?;
                    Ok(())
                } else {
                    write_stdout_bytes(output)?;
                    Ok(())
                }
            }
            OutputTarget::ProcessStdoutAt(record) => {
                // dup2 snapshot with the recorded binding (rubash#223):
                // route to that capture generation's buffer, or the real
                // process stdout when bound outside any capture. The `None`
                // record names the REAL stdout object the dup snapshotted
                // (redir.c:1170) — writing it through write_stdout_bytes
                // would re-resolve the active command-substitution capture
                // and capture bytes GNU sends outside the substitution
                // (rubash#368).
                match record {
                    Some(generation) => {
                        let _ = crate::executor::shell_options::write_stdout_capture_at_generation(
                            output, generation,
                        );
                    }
                    None => {
                        crate::executor::shell_options::write_real_stdout_uncaptured(output)?;
                    }
                }
                Ok(())
            }
            OutputTarget::Stderr => executor.write_default_stderr(output),
            OutputTarget::ProcessStderr => {
                // dup2 snapshot of the original stderr object (rubash#279):
                // the raw stderr channel, never the live fd_table[2]. The
                // snapshot names the stderr channel AS BOUND at dup time;
                // while an executor stderr capture is active (a pipeline
                // stage's transport for that very channel), the snapshot's
                // bytes belong to the capture — writing them raw flushes
                // them in real time while the stage's live fd-2 writes
                // wait in the capture until stage end, splitting one
                // logical stream across two flush times (rubash#1237
                // item 4: `( ... ) 1>&2 | cat` printed the fd-2 write
                // before both fd-1 writes). The capture field does not
                // follow later fd-2 rebindings, so the snapshot still
                // never tracks the live fd_table[2]; with no capture
                // active the raw channel is used exactly as before.
                if let Some(capture) = executor.stderr_capture.as_mut() {
                    use std::io::Write;
                    capture.write_all(output)?;
                } else {
                    super::shell_options::write_stderr_bytes(output)?;
                }
                Ok(())
            }
            OutputTarget::Null | OutputTarget::Closed => Ok(()),
            reason @ (OutputTarget::FullDevice | OutputTarget::ProcContentWrite) => {
                // rubash#1898: a write routed here fails ENOSPC; the
                // caller's sh_chkwrite handling (#1496 arm in
                // write_state_output_or_diagnostic) renders it in the
                // builtin's name. The error carries its strerror as
                // the payload so the rendering is exact on every
                // platform (no OS raw code means the same text on
                // Windows, whose error table has no ENOSPC entry).
                // rubash#2042: the 0644-class synthetic /proc content
                // binds ride the same channel with the entry's own
                // write strerror (procfs content without a write
                // handler answers EINVAL).
                let reason_text = match reason {
                    OutputTarget::FullDevice => "No space left on device",
                    _ => "Invalid argument",
                };
                Err(std::io::Error::new(std::io::ErrorKind::Other, reason_text).into())
            }
            OutputTarget::CoprocStdin(fd) => {
                if let Some(pipe) = executor.coproc_write_file(fd) {
                    crate::fd::write_all(pipe.handle, output)?;
                } else {
                    return Err(bad_file_descriptor_io_error().into());
                }
                Ok(())
            }
            OutputTarget::Path(path) => {
                // G-02: the recorded target is the raw redirect word —
                // anchor it at the session cwd, never the process cwd
                // (this append-open is where buffered builtin output
                // actually lands; the setup open in
                // open_command_output_target only creates/truncates).
                // The open classifies through the registry
                // (rubash#1964), whose filesystem arm performs exactly
                // that session-anchored mapped append.
                // rubash#2121: a dup-aliased binding routes through
                // open_flush_file so the alias pair shares one open.
                let file = self.open_flush_file(executor, fd, &path)?;
                crate::fd::write_redirect_file_all(&file, output)?;
                Ok(())
            }
            OutputTarget::SharedFile(file) => {
                crate::fd::write_all(file.handle, output)?;
                Ok(())
            }
            OutputTarget::PipeChannel(channel) => {
                // rubash#2385: append at the shared queue's tail.
                channel.append(output);
                Ok(())
            }
        }
    }
}

fn is_broken_pipe_output_error(error: &ExecuteError) -> bool {
    // The streaming write path reports a broken pipe as the
    // dedicated variant rather than an io error
    // (write_pipeline_stream).
    if matches!(error, ExecuteError::BrokenPipe) {
        return true;
    }
    matches!(
        error,
        ExecuteError::IoError(error)
            if error.kind() == std::io::ErrorKind::BrokenPipe
                || error.raw_os_error() == Some(232)
                || error.raw_os_error() == Some(109)
    )
}

fn bad_file_descriptor_io_error() -> std::io::Error {
    #[cfg(windows)]
    const BAD_FD: i32 = 6; // ERROR_INVALID_HANDLE
    #[cfg(not(windows))]
    const BAD_FD: i32 = libc::EBADF;
    std::io::Error::from_raw_os_error(BAD_FD)
}

/// Genuine descriptor closure/invalid-handle errors. A pipe with no readers
/// is deliberately NOT here: on POSIX it is EPIPE/SIGPIPE, never EBADF, and
/// Windows ERROR_NO_DATA (232) is its closest analogue.
fn is_closed_output_error(error: &ExecuteError) -> bool {
    let ExecuteError::IoError(error) = error else {
        return false;
    };
    #[cfg(windows)]
    {
        error.raw_os_error() == Some(6) // ERROR_INVALID_HANDLE
    }
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(libc::EBADF)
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
/// `raw_word` is the unexpanded target with any `&` marker and no
/// dash stripping: a trailing `-` is what make_cmd.c:704-716 turned
/// into the move family, so it selects the word-move naming arm.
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
