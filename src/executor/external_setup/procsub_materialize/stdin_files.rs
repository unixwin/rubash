use super::super::*;

impl Executor {
    pub(in super::super) fn apply_default_external_stdin_file(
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

    pub(in super::super) fn inherited_mirror_stdin_dup(&mut self) -> Option<std::fs::File> {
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
    pub(in super::super) fn settle_pending_stdin_fold(&mut self) {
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
