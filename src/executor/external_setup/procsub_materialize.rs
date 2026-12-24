use super::*;

impl Executor {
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
        let redirect_in_words_drain = mapfile_drain_form(&rewritten.words, |name| {
            self.shell_state.functions.contains_key(name)
        });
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
                let read_finite_in_process = redirect.fd.unwrap_or(0) == 0
                    && original_redirects.len() == 1
                    && rewritten.words.first().map(String::as_str) == Some("read")
                    && spawn_plan.as_ref().is_none_or(|plan| plan.fds().is_empty())
                    && self.procsub_source_is_finite_in_process(source);
                let prefer_collected = (redirect.fd.unwrap_or(0) == 0 && redirect_in_words_drain)
                    || read_finite_in_process;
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
            let carrier = path.clone();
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
            let carrier = path.clone();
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
                    let carrier = path.clone();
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
                    let carrier = path.clone();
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
                    let carrier = path.clone();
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
                    let carrier = path.clone();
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
                line,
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

    pub(super) fn apply_default_external_stdin_file(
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
            memo_source: None,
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
    /// rubash#4924: materialize `raw_bytes` into a temp file and return
    /// `(child_dup, tracker)` sharing one kernel open file description
    /// (`File::try_clone` -> `dup`/`DuplicateHandle`). After the child exits,
    /// `tracker.finish()` reports the exact raw byte count read.
    pub(in crate::executor) fn create_measured_stdin_file(
        &self,
        raw_bytes: &[u8],
    ) -> Option<(std::fs::File, MeasuredStdinFile)> {
        let path = self.process_substitution_temp_path().ok()?;
        if fs::write(&path, raw_bytes).is_err() {
            let _ = fs::remove_file(&path);
            return None;
        }
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(_) => {
                let _ = fs::remove_file(&path);
                return None;
            }
        };
        let dup = match file.try_clone() {
            Ok(dup) => dup,
            Err(_) => {
                drop(file);
                let _ = fs::remove_file(&path);
                return None;
            }
        };
        Some((
            dup,
            MeasuredStdinFile {
                file: Some(file),
                temp_path: path,
            },
        ))
    }

    pub(super) fn inherited_mirror_stdin_dup(&mut self) -> Option<std::fs::File> {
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
    pub(super) fn settle_pending_stdin_fold(&mut self) {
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
            file.stream_position().ok().map(|pos| pos as usize)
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
            let Ok(position) = fold.file.stream_position() else {
                continue;
            };
            let target = fold.base_offset.saturating_add(position as usize);
            self.fd_table.set_input_offset(fold.source_fd, target);
            self.shell_state
                .env_vars
                .insert(fd_stdin_offset_key(fold.source_fd), target.to_string());
        }
    }
}
