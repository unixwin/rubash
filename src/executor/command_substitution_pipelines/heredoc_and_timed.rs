use super::*;

impl Executor {
    /// Admission for the `cat` heredoc/here-string comsub shortcut,
    /// shared by the typed (&mut) and readback (&self) entry points
    /// below: tokenize + parse the body ONCE and run the full admission
    /// whitelist (a leading `cat` that does not stand down, rubash#320
    /// no file redirection, rubash#1130 no expansion error in the body).
    /// Both here-document warnings (the header-close warning at the top
    /// of this function and the delimited-by-end-of-file warning at the
    /// bottom) are entry-independent: a comsub in a double-quoted word
    /// is produced entirely by the readback entry, and gating either
    /// warning on the typed entry silenced it completely for that shape
    /// (rubash#1982 for the header-close warning, rubash#4128 for the
    /// delimited one). Once-ness across the two entries is the
    /// `last_heredoc_warning_source` dedup's contract, not an entry
    /// split.
    /// rubash#4190: take the mark a comsub dispatch site set for the
    /// funnel call in flight and resolve it against the current site
    /// frame. A site exists only when both halves are present and the
    /// frame belongs to the current dispatch generation — a frame a
    /// cloned child executor inherited is stale by construction. The
    /// heredoc entries are the only consumers: every route to the plan
    /// passes one of them, and a dispatch whose mark was already taken
    /// by an earlier face of the same funnel episode has either
    /// produced (no second plan follows) or declined into the decline
    /// memo (which skips the readback re-plan), so a taken mark never
    /// strands a later plan of the same occurrence.
    fn take_comsub_site(&self) -> Option<crate::executor::ComsubSite> {
        let mark = self.comsub_site_mark.take()?;
        let frame = self.comsub_site_frame.get()?;
        if frame.generation != self.preopened_generation.get() {
            return None;
        }
        Some(crate::executor::ComsubSite {
            slot: frame.slot,
            ordinal: mark.ordinal,
            header_line: frame.line + mark.line_offset,
        })
    }

    fn heredoc_comsub_plan(
        &self,
        source: &str,
        site: Option<crate::executor::ComsubSite>,
    ) -> Option<HeredocComsubPlan> {
        if !source.contains("<<") {
            return None;
        }
        // rubash#1982: the reader's comsub-heredoc rotation
        // (lexer::relocate_comsub_heredoc_paren) splices an IFS_GLUE
        // marker immediately after the owning `$(`, so a marker
        // inside the source's FIRST line records "the closing paren
        // sat on the heredoc header line" even though the reprinted
        // source no longer contains that `)`. A marker at or after
        // the first newline is the older delimiter-line record
        // (`EOF)`) and keeps its closed_by_paren meaning for the
        // delimited-by-end-of-file warning below.
        let first_line_end = source.find('\n').unwrap_or(source.len());
        let header_close_marked =
            source[..first_line_end].contains(crate::executor::markers::IFS_GLUE);
        // rubash#2025: a SECOND mark on the first line records that the
        // gather ran to end of input (complete_comsub_heredoc_header_close
        // synthesizes the delimiter line it consumed to EOF), so the
        // delimited-by-end-of-file warning must fire from this plan too —
        // GNU emits it at parse time (make_cmd.c:627 via
        // parse.y:4563-4567 gather_here_documents), entry-independently
        // like the header-close warning above.
        let eof_gather_marked = header_close_marked
            && source[..first_line_end]
                .matches(crate::executor::markers::IFS_GLUE)
                .count()
                >= 2;
        let closed_by_paren = source[first_line_end..].contains(crate::executor::markers::IFS_GLUE);
        let source = source.replace(crate::executor::markers::IFS_GLUE, "");
        let (source, comsub_marks, _nested_comsubs) =
            self.comsub_body_alias_splice_extracted_marked(&source);
        if header_close_marked || heredoc_header_closes_command_substitution(&source) {
            // GNU parse.y:4563-4567: when the `)` that closes a command
            // substitution sits on the heredoc header line (`cat << EOF)`),
            // the heredoc has not been gathered yet, so bash warns and then
            // gathers it anyway (heredoc7.sub line 17).
            // rubash#1982: this warning belongs to the substitution's
            // parse, not to one expansion face — GNU emits it whichever
            // way the word is expanded, so it must not ride an entry
            // flag (some shapes are produced entirely by the readback
            // entry, which an entry split used to silence completely).
            // The textual check covers sources that still carry the
            // header-line `)`; reader-produced sources carry the
            // rotation's marker instead (header_close_marked above).
            // Once-ness across faces is already the decline memo's
            // contract (a typed decline is recorded and the readback
            // retry never re-plans the same source), so no second
            // emission site exists for one expansion episode. The
            // delimited-by-end-of-file warning further below is
            // entry-independent for the same reason (rubash#4128).
            let start_line = self
                .shell_state
                .env_vars
                .get("__RUBASH_CMD_START_LINE")
                .or_else(|| self.shell_state.env_vars.get("__RUBASH_CURRENT_LINE"))
                .and_then(|line| line.parse::<usize>().ok())
                .unwrap_or(1);
            eprintln!(
                "{}warning: command substitution: 1 unterminated here-document",
                self.error_prefix_for_line(start_line)
            );
        }
        if eof_gather_marked {
            // GNU make_cmd.c:627 make_here_document, driven by
            // parse.y:4563-4567 parse_comsub's gather_here_documents: the
            // pending heredoc hit end of input before its delimiter line,
            // so the reader warns per heredoc — at the line the gather
            // ended (the command's start line plus the body lines it
            // consumed) — and still runs the command with the gathered
            // body. The synthesized delimiter in the source gives every
            // downstream consumer that body; this arm owns only the
            // warning.
            let header = source.lines().next().unwrap_or("");
            let wanted = heredoc_header_delimiter_word(header).unwrap_or_default();
            let start_line = self
                .shell_state
                .env_vars
                .get("__RUBASH_CMD_START_LINE")
                .or_else(|| self.shell_state.env_vars.get("__RUBASH_CURRENT_LINE"))
                .and_then(|line| line.parse::<usize>().ok())
                .unwrap_or(1);
            let strip_tabs = header.contains("<<-");
            let body_line_count = source
                .lines()
                .skip(1)
                .take_while(|line| {
                    let comparable = if strip_tabs {
                        line.trim_start_matches('\t')
                    } else {
                        *line
                    };
                    comparable != wanted
                })
                .count();
            eprintln!(
                "{}warning: here-document at line {start_line} delimited by end-of-file (wanted `{wanted}')",
                self.error_prefix_for_line(start_line + body_line_count)
            );
        }
        // The cat/heredoc-optimized comsub paths re-derive the here-document
        // warning lines, which GNU reports from the outer script's physical
        // parse (parse_comsub yyparse + gather_here_documents), so seed the
        // body numbering from the command's START line, not the
        // execution-time line_number (rubash#201: comsub-eof0.sub).
        // rubash#4190: with a resolved occurrence site, the seed is the
        // occurrence's own header line instead — every comsub of one
        // command used to inherit the command's first line, so a
        // substitution on a later physical line (a later word, a
        // continuation) reported the first occurrence's lines.
        let comsub_start_line = match site {
            Some(site) => site.header_line,
            None => self
                .shell_state
                .env_vars
                .get("__RUBASH_CMD_START_LINE")
                .or_else(|| self.shell_state.env_vars.get("__RUBASH_CURRENT_LINE"))
                .and_then(|line| line.parse::<usize>().ok())
                .unwrap_or(1),
        } + self.comsub_leading_newlines.get();
        let tokens = crate::lexer::tokenize_comsub_body_marked(
            &source,
            self.posix_mode_enabled(),
            comsub_start_line,
            true,
            &comsub_marks,
        );
        let heredoc_site = last_comsub_heredoc_site(&tokens);
        let mut ast = crate::parser::parse(&tokens);
        super::command_substitution::normalize_comsub_body_statement_lines(&mut ast, &tokens);
        let first = ast.commands.first()?;
        let (first, piped_next) = if let Some(pipeline_command) = &first.pipeline_command {
            (
                pipeline_command.stages.first()?,
                pipeline_command.stages.get(1),
            )
        } else {
            (first, ast.commands.get(1))
        };
        if closed_by_paren || command_has_warned_heredoc(first) {
            // Deduplicate within one command dispatch only: the same
            // comsub occurrence can be planned through multiple expansion
            // paths of the SAME command (expand_assignment_value_inner and
            // expand_embedded_parameters_mut; a typed plan whose produce
            // declines is retried by the readback entry), which would emit
            // the warning twice for one GNU parse. The record is stamped
            // with the dispatch's preopened_generation — the same
            // per-command scoping the parked-handle channel uses, whose
            // walks (prepare probes included) all run inside the
            // generation — so a later command whose comsub source is
            // textually identical still warns: GNU make_cmd.c:627
            // make_here_document warns per heredoc occurrence per parse,
            // with no cross-command dedup (rubash#4140).
            //
            // rubash#4190: with a resolved occurrence site, the dedup
            // keys on the occurrence identity (slot, ordinal) instead of
            // the source text — two DISTINCT occurrences in one dispatch
            // whose sources are textually identical are different sites
            // and both warn, while the same occurrence's two entry faces
            // mint the same identity and warn once. The legacy
            // (source, generation) record is still written on a marked
            // emission, so an unmarked re-plan of the same source inside
            // this dispatch (a face whose dispatch site minted no mark)
            // stays suppressed by the legacy check below.
            let generation = self.preopened_generation.get();
            let should_emit = match site {
                Some(site) => {
                    if self.heredoc_warning_sites_generation.get() != generation {
                        self.heredoc_warning_sites.borrow_mut().clear();
                        self.heredoc_warning_sites_generation.set(generation);
                    }
                    self.heredoc_warning_sites
                        .borrow_mut()
                        .insert((site.slot, site.ordinal))
                }
                None => self
                    .last_heredoc_warning_source
                    .borrow()
                    .as_ref()
                    .map(|(last, last_generation)| {
                        *last_generation != generation || last.as_str() != source.as_str()
                    })
                    .unwrap_or(true),
            };
            if should_emit {
                *self.last_heredoc_warning_source.borrow_mut() =
                    Some((source.to_string(), generation));
                let (delimiter, gather_line, end_line) =
                    heredoc_site.clone().unwrap_or_else(|| {
                        let gather_line = first.heredoc_gather_line.or(first.line).unwrap_or(1);
                        (
                            first.heredoc_delimiter.clone().unwrap_or_default(),
                            gather_line,
                            None,
                        )
                    });
                let warning_line = end_line
                    .unwrap_or_else(|| gather_line + source.lines().count().saturating_sub(1));
                self.report_command_substitution_heredoc_warning(
                    gather_line,
                    warning_line,
                    &delimiter,
                );
            }
        }
        if first
            .words
            .first()
            .and_then(|word| comsub_heredoc_slot(word))
            != Some(ComsubHeredocSlot::Cat)
            || self.emulated_external_stands_down("cat")
        {
            // When cat does not resolve (PATH unset, rubash#1126; or a
            // set PATH without it, rubash#1545), the heredoc shortcut
            // must not produce the content.
            return None;
        }
        // GNU redir.c expands the heredoc / here-string word in the
        // child with the full error machinery: under `set -u` an
        // unbound variable there is fatal to the substitution
        // (rubash#1130: `$(cat <<< $p)` reported the diagnostic and
        // left the assignment status 1). This shortcut expands the
        // body itself and would silently substitute the empty string,
        // so decline any command whose body carries an expansion
        // error and let the real executor raise it.
        let body_has_expansion_error = ast.commands.iter().any(|command| {
            let mut blocked = false;
            if let Some(word) = &command.here_string {
                let trimmed = word.trim_start();
                if !trimmed.starts_with('\'') && !trimmed.starts_with("$'") {
                    blocked |= self
                        .parameter_expansion_error_in_word_isolated(word)
                        .is_some();
                }
            }
            for redirect in &command.heredoc_redirects {
                if let Some(body) = &redirect.body {
                    blocked |= self
                        .parameter_expansion_error_in_heredoc_body(body)
                        .is_some();
                }
            }
            blocked
        });
        if body_has_expansion_error {
            return None;
        }
        // rubash#320: admission whitelist — this fast path models only
        // `cat <<EOF` reading its heredoc and echoing it to the captured
        // stdout. GNU executes `cat <<EOF > /dev/null` with the redirect
        // bound first (redir.c do_redirection_internal before exec), so the
        // capture is EMPTY. A command carrying any file redirection (or an
        // fd duplication) must fall through to the real executor instead of
        // losing the redirect here — a false admission is a silent semantic
        // bug; declining only costs the shortcut.
        if command_has_file_redirect(first) {
            return None;
        }
        if piped_next.is_some_and(command_has_file_redirect) {
            return None;
        }
        // rubash#1981: admission must verify the whole shape the
        // produce step can model. heredoc_comsub_produce concatenates
        // each admitted cat's stdin body and nothing else: it cannot
        // honor file operands (GNU cat interleaves operand files with
        // the heredoc in argument order — `cat file <<EOF` prints the
        // file, `cat - file <<EOF` prints body then file) and it
        // cannot honor option flags. Every cat the plan can fetch
        // (the first command and, in the sequence arm, every top-level
        // command) must therefore carry no operands beyond a sole
        // bare `-`, cat's name for the stdin the heredoc supplies.
        // The pipeline arm models at most [cat, sort -u]; a third
        // stage would be silently dropped, so longer pipelines
        // decline too. Declining only costs the shortcut — the real
        // executor produces GNU's output for every declined shape.
        let cat_operands_admissible = |command: &CommandNode| {
            if command
                .words
                .first()
                .and_then(|word| comsub_heredoc_slot(word))
                != Some(ComsubHeredocSlot::Cat)
            {
                return true;
            }
            let operands = &command.words[1..];
            operands.is_empty() || (operands.len() == 1 && operands[0] == "-")
        };
        if !cat_operands_admissible(first)
            || ast
                .commands
                .iter()
                .any(|command| !cat_operands_admissible(command))
        {
            return None;
        }
        if ast
            .commands
            .first()
            .and_then(|command| command.pipeline_command.as_ref())
            .is_some_and(|pipeline| pipeline.stages.len() > 2)
        {
            return None;
        }
        Some(HeredocComsubPlan { ast })
    }

    pub(in crate::executor) fn command_substitution_heredoc_output_mut_typed(
        &mut self,
        source: &str,
        context: SubstitutionQuoteContext,
    ) -> Option<SubstitutionOutput> {
        let output = self.heredoc_comsub_typed_output(source)?;
        self.last_command_substitution_status.set(Some(0));
        Some(SubstitutionOutput::readback(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output),
            0,
            context,
        ))
    }

    fn heredoc_comsub_typed_output(&mut self, source: &str) -> Option<String> {
        let site = self.take_comsub_site();
        let plan = self.heredoc_comsub_plan(source, site);
        let result = match &plan {
            // rubash#2681: this shortcut produces a command
            // substitution's captured output without running the real
            // executor, but the substitution is still GNU's forked
            // child (subst.c:7143 command_substitute ->
            // execute_in_subshell) and the admitted commands are
            // external `cat`s — the bodies' expansions (which the
            // typed fetch performs with side effects) belong to that
            // child, so they run inside the fork boundary. Real side
            // effects of substitutions inside the bodies (file writes)
            // are process-level and persist, exactly as in the child.
            Some(plan) => self.with_forked_heredoc_expansion(|executor| {
                heredoc_comsub_produce(plan, &mut |command| {
                    executor.stdin_string_for_command_mut(command)
                })
            }),
            None => None,
        };
        // Decline-only memo (see the field doc on
        // heredoc_admission_declined_source): when this typed attempt
        // declines, the readback retry of the same source inside the
        // same expansion episode skips a second admission parse; a
        // success clears any stale record.
        *self.heredoc_admission_declined_source.borrow_mut() = if result.is_none() {
            Some(heredoc_admission_memo_key(source))
        } else {
            None
        };
        result
    }

    pub(in crate::executor) fn command_substitution_heredoc_output(
        &self,
        source: &str,
    ) -> Option<String> {
        // rubash#4190: take the occurrence mark before the memo check —
        // a memo hit returns without planning, and a mark left set
        // would leak into a later plan of the same element expansion.
        let site = self.take_comsub_site();
        {
            let mut memo = self.heredoc_admission_declined_source.borrow_mut();
            if memo.as_deref() == Some(heredoc_admission_memo_key(source).as_str()) {
                // A typed attempt already declined this exact source in
                // this expansion episode: fall through to the real
                // executor without re-running the admission parse.
                return None;
            }
            // An unrelated heredoc attempt ends the recorded episode.
            *memo = None;
        }
        let Some(plan) = self.heredoc_comsub_plan(source, site) else {
            *self.heredoc_admission_declined_source.borrow_mut() =
                Some(heredoc_admission_memo_key(source));
            return None;
        };
        heredoc_comsub_produce(&plan, &mut |command| self.stdin_string_for_command(command))
    }

    /// Shared byte-read ladder for the two `cat` file-operand comsub
    /// arms (the word-level arm in command_substitution.rs and the
    /// `time` arm in this file): registry first, in the quick-read /
    /// external_cat order (rubash#1917) — synthetic /proc content has
    /// no filesystem file behind the mapped path on Windows, and a
    /// SyntheticLink operand (rubash#1900) resolves through the
    /// registry to its native target (the session cwd answers for
    /// self/cwd). Only the byte SOURCE is shared here: what a failed
    /// or non-UTF-8 read means is each arm's own policy (the word-level
    /// arm diagnoses and sets status 1, rubash#772; the timed arm
    /// silently skips and keeps status 0) and stays in the arms.
    pub(in crate::executor) fn comsub_cat_operand_bytes(
        &self,
        path: &str,
    ) -> std::io::Result<Vec<u8>> {
        if let Some(bytes) = crate::special_paths::synthetic_proc_content(path) {
            Ok(bytes)
        } else if let Some(link) = {
            let (cwd_forms, root_forms) = self.proc_link_forms();
            crate::special_paths::synthetic_link_target(path, Some(&cwd_forms), Some(&root_forms))
        } {
            fs::read(&link.native)
        } else {
            // niubash#177: same operand resolution as the argv funnel —
            // a virtual-root file operand may exist only under its `.exe`
            // spelling on disk.
            // rubash#3268(a): the read itself spends the cwd anchor,
            // in the same shape as the emulated cat's operand read —
            // this ladder runs IN the shell process, so a relative
            // operand escaping a deleted session cwd via `..` died on
            // the joined path string, where GNU's comsub child (a
            // fork sitting in the cwd inode, subst.c:7143
            // command_substitute) reads it fine.
            let native = crate::executor::path::windows_operand_file_path(
                shell_path_to_windows(path, &self.shell_state.env_vars),
                &self.shell_state.env_vars,
            );
            let joined = self.session_path(native.clone());
            // rubash#4469: the plain read below would return a WinuxCmd
            // fifo marker's 7 on-disk bytes as the substitution value
            // and strand a writer parked in its own rendezvous open —
            // the issue's `got=$(cat fifo)` face. A marker operand is
            // the read side of the named-pipe rendezvous (the same
            // #1903 bridge the emulated cat's operand serve and the
            // read/mapfile slurps take), blocking until the writer's
            // close like GNU's command substitution reading a fifo.
            #[cfg(windows)]
            if let Some(result) =
                crate::winuxcmd_fifo::slurp_marker_bytes(&joined, &self.shell_state.env_vars)
            {
                return result;
            }
            self.read_session_anchored(&native, &joined)
        }
    }

    /// An fd-0 `cat` operand in a comsub shortcut reads the shared
    /// FUNCTION_STDIN cursor: record the writeback both cat arms owe
    /// (the child drains the stream from the cursor onward) and return
    /// the remaining text.
    pub(in crate::executor) fn comsub_cat_function_stdin_text(&self) -> String {
        let remaining = self.function_stdin_remaining().unwrap_or_default();
        if let Some(text) = self.shell_state.env_vars.get(FUNCTION_STDIN) {
            self.comsub_stdin_writeback
                .set(Some((text.len(), Self::function_stdin_fingerprint(text))));
        }
        remaining
    }

    pub(in crate::executor) fn timed_command_substitution_output(
        &self,
        words: &[String],
    ) -> Option<String> {
        if words.first().map(String::as_str) != Some("time") {
            return None;
        }
        // rubash#1218: posix mode + dash word — not the time keyword;
        // decline the shortcut so the body runs as an ordinary command.
        // The live mode is correct HERE (unlike the node-based sites,
        // rubash#1520): these words were split from the substitution
        // body text at this moment, so this body's parse time is now.
        if posix_time_dash_word(words, self.posix_mode_enabled()) {
            return None;
        }

        // rubash#1548: the operand window follows parse.y
        // special_case_tokens — at most one `-p`, then at most one
        // `--`; a `-p` beyond the window is the timed command's name
        // and must not be skipped (or counted for the report format).
        // Nested `time` words stay transparent, as before. These words
        // were split from the substitution body text, so the reading
        // is value-based. The window's `!` case has no arm here
        // (redundancy R7): this shortcut's only caller sits behind
        // command_substitution_body_is_trivial, whose byte set excludes
        // `!`, so an inverted timed body always takes full execution.
        let mut index = 1;
        let mut posix_format = false;
        let mut seen_opt = false;
        let mut seen_ign = false;
        while let Some(word) = words.get(index).map(String::as_str) {
            match word {
                "time" => index += 1,
                "-p" if !seen_opt && !seen_ign => {
                    seen_opt = true;
                    posix_format = true;
                    index += 1;
                }
                "--" if !seen_ign => {
                    seen_ign = true;
                    posix_format = true;
                    index += 1;
                }
                _ => break,
            }
        }

        let started = time_command_started();
        let output = self.timed_command_substitution_inner(&words[index..])?;
        // &self context: the executor's stderr endpoint needs &mut, so this
        // site keeps the raw stream write. A command substitution binds only
        // stdout — its stderr IS the shell's stderr in practice — so the
        // item-6 posix routing has no observable difference to close here.
        print_time(&self.shell_state.env_vars, posix_format, started);
        let status = self.last_command_substitution_status.get().unwrap_or(0);
        self.last_command_substitution_status.set(Some(status));
        Some(output)
    }

    fn timed_command_substitution_inner(&self, words: &[String]) -> Option<String> {
        // The claim keys are the registry's ComsubTimed projection
        // (rubash#2036 S4), slash forms included; arm bodies and
        // their order are unchanged.
        match words.first().map(|word| comsub_timed_slot(word)) {
            None | Some(Some(ComsubTimedSlot::TrueColon)) => {
                self.last_command_substitution_status.set(Some(0));
                Some(String::new())
            }
            Some(Some(ComsubTimedSlot::False)) => {
                self.last_command_substitution_status.set(Some(1));
                Some(String::new())
            }
            Some(Some(ComsubTimedSlot::Echo)) => {
                let args = words[1..]
                    .iter()
                    .map(|word| self.expand_word(word))
                    .collect::<Vec<_>>();
                self.last_command_substitution_status.set(Some(0));
                Some(echo_command_substitution_output(&args))
            }
            Some(Some(ComsubTimedSlot::Printf)) => {
                let expanded_args = words[1..]
                    .iter()
                    .flat_map(|word| self.expand_command_substitution_arg_values(word))
                    .collect::<Vec<_>>();
                let mut env_vars = self.shell_state.env_vars.clone();
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                let status = crate::builtins::printf::execute_with_io(
                    expanded_args.iter().map(String::as_str),
                    &mut env_vars,
                    &mut stdout,
                    &mut stderr,
                )
                .unwrap_or(1);
                self.last_command_substitution_status.set(Some(status));
                Some(
                    bytes_to_shell_text(&stdout)
                        .trim_capture_terminator()
                        .to_string(),
                )
            }
            Some(Some(ComsubTimedSlot::Tty)) => {
                // Only the BARE form consults the stand-down
                // predicate; the slash forms never did (the Tty
                // slot covers all three registered forms).
                if words.first().map(String::as_str) == Some("tty")
                    && self.emulated_external_stands_down("tty")
                {
                    return None;
                }
                let silent = words
                    .iter()
                    .skip(1)
                    .any(|arg| arg == "-s" || arg == "--silent" || arg == "--quiet");
                self.last_command_substitution_status.set(Some(1));
                Some(if silent {
                    String::new()
                } else {
                    "not a tty".to_string()
                })
            }
            Some(Some(ComsubTimedSlot::Cat)) => {
                // When cat does not resolve (PATH unset, rubash#1126; or
                // a set PATH without it, rubash#1545), decline.
                if self.emulated_external_stands_down("cat") {
                    return None;
                }
                // Bare `cat` (or flag/`-` operands) reads fd 0 — the shared
                // FUNCTION_STDIN cursor — which this shortcut cannot model;
                // fall back to real execution (external_cat owns it).
                if words.len() <= 1 || words[1..].iter().any(|word| word.starts_with('-')) {
                    return None;
                }
                let mut output = String::new();
                for word in &words[1..] {
                    let path = self.expand_word(word);
                    // `/dev/fd/N` (N>0) needs the real descriptor table —
                    // full execution owns it. fd 0 is the FUNCTION_STDIN
                    // cursor when that channel exists; without it fd 0 is
                    // the inherited process stdin, which full execution
                    // drains (subst.c:7143).
                    if let Some(fd) = crate::executor::dev_fd_operands::dev_operand_fd(&path) {
                        if fd != 0 || !self.shell_state.env_vars.contains_key(FUNCTION_STDIN) {
                            return None;
                        }
                        output.push_str(&self.comsub_cat_function_stdin_text());
                        continue;
                    }
                    // Byte source: the ladder shared with the word-level
                    // cat arm (comsub_cat_operand_bytes). This arm's own
                    // semantics are preserved exactly: the bytes must be
                    // valid UTF-8 and a failed read is silently skipped,
                    // status stays 0 — unlike the word-level arm, which
                    // keeps raw bytes as content and diagnoses failures
                    // (that fork is deliberate and stays unfused; see T2
                    // in the redundancy audit).
                    if let Ok(bytes) = self.comsub_cat_operand_bytes(&path) {
                        if let Ok(value) = String::from_utf8(bytes) {
                            output.push_str(&value);
                        }
                    }
                }
                self.last_command_substitution_status.set(Some(0));
                Some(output.trim_capture_terminator().to_string())
            }
            Some(_) => self.run_external_command_substitution(words),
        }
    }
}
