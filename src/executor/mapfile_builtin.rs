use super::*;

impl Executor {
    pub(in crate::executor) fn execute_mapfile(&mut self, cmd: &CommandNode) -> i32 {
        // TODO(builtins/mapfile.def/subst.c/redir.c): Implement the full option
        // set, callbacks, origin/count handling, and newline-preserving storage.
        let command_name = cmd.words.first().map(String::as_str).unwrap_or("mapfile");
        let mut trim_newline = false;
        let mut count = None;
        let mut delimiter: Option<u8> = None;
        let mut origin = None;
        let mut skip = 0;
        let mut callback = None;
        let mut callback_quantum = 5000usize;
        let mut read_fd = None;
        let mut array_name = None;
        let mut index = 1;
        let mut stderr = Vec::new();
        let mut end_options = false;
        while index < cmd.words.len() {
            if end_options {
                if array_name.is_none() {
                    if is_shell_name(&cmd.words[index]) {
                        array_name = Some(cmd.words[index].clone());
                    } else {
                        return self.mapfile_invalid_identifier(
                            cmd,
                            command_name,
                            &cmd.words[index],
                            &mut stderr,
                        );
                    }
                }
                index += 1;
                continue;
            }

            match cmd.words[index].as_str() {
                "--" => {
                    end_options = true;
                    index += 1;
                }
                "-t" => {
                    trim_newline = true;
                    index += 1;
                }
                "-tn" => {
                    trim_newline = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "n",
                            &mut stderr,
                        );
                    };
                    match self.parse_mapfile_usize(
                        command_name,
                        word,
                        "invalid line count",
                        &mut stderr,
                    ) {
                        Ok(value) => count = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 2;
                }
                word if word.starts_with("-tn") && word.len() > 3 => {
                    trim_newline = true;
                    match self.parse_mapfile_usize(
                        command_name,
                        &word[3..],
                        "invalid line count",
                        &mut stderr,
                    ) {
                        Ok(value) => count = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 1;
                }
                "-td" => {
                    trim_newline = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "d",
                            &mut stderr,
                        );
                    };
                    delimiter = Some(
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(word)
                            .first()
                            .copied()
                            .unwrap_or(0),
                    );
                    index += 2;
                }
                word if word.starts_with("-td") && word.len() > 3 => {
                    trim_newline = true;
                    delimiter = Some(
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(&word[3..])
                            .first()
                            .copied()
                            .unwrap_or(0),
                    );
                    index += 1;
                }
                "-tO" => {
                    trim_newline = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "O",
                            &mut stderr,
                        );
                    };
                    match self.parse_mapfile_usize(
                        command_name,
                        word,
                        "invalid array origin",
                        &mut stderr,
                    ) {
                        Ok(value) => origin = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 2;
                }
                word if word.starts_with("-tO") && word.len() > 3 => {
                    trim_newline = true;
                    match self.parse_mapfile_usize(
                        command_name,
                        &word[3..],
                        "invalid array origin",
                        &mut stderr,
                    ) {
                        Ok(value) => origin = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 1;
                }
                "-ts" => {
                    trim_newline = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "s",
                            &mut stderr,
                        );
                    };
                    match self.parse_mapfile_usize(
                        command_name,
                        word,
                        "invalid line count",
                        &mut stderr,
                    ) {
                        Ok(value) => skip = value,
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 2;
                }
                word if word.starts_with("-ts") && word.len() > 3 => {
                    trim_newline = true;
                    match self.parse_mapfile_usize(
                        command_name,
                        &word[3..],
                        "invalid line count",
                        &mut stderr,
                    ) {
                        Ok(value) => skip = value,
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 1;
                }
                "-tC" => {
                    trim_newline = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "C",
                            &mut stderr,
                        );
                    };
                    callback = Some(word.clone());
                    index += 2;
                }
                word if word.starts_with("-tC") && word.len() > 3 => {
                    trim_newline = true;
                    callback = Some(word[3..].to_string());
                    index += 1;
                }
                "-tu" => {
                    trim_newline = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "u",
                            &mut stderr,
                        );
                    };
                    match self.parse_mapfile_fd(command_name, word, &mut stderr) {
                        Ok(value) => read_fd = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 2;
                }
                word if word.starts_with("-tu") && word.len() > 3 => {
                    trim_newline = true;
                    match self.parse_mapfile_fd(command_name, &word[3..], &mut stderr) {
                        Ok(value) => read_fd = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 1;
                }
                "-tc" => {
                    trim_newline = true;
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "c",
                            &mut stderr,
                        );
                    };
                    match self.parse_mapfile_callback_quantum(command_name, word, &mut stderr) {
                        Ok(value) => callback_quantum = value,
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 2;
                }
                word if word.starts_with("-tc") && word.len() > 3 => {
                    trim_newline = true;
                    match self.parse_mapfile_callback_quantum(command_name, &word[3..], &mut stderr)
                    {
                        Ok(value) => callback_quantum = value,
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 1;
                }
                "-d" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "d",
                            &mut stderr,
                        );
                    };
                    delimiter = Some(
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(word)
                            .first()
                            .copied()
                            .unwrap_or(0),
                    );
                    index += 2;
                }
                "-n" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "n",
                            &mut stderr,
                        );
                    };
                    match self.parse_mapfile_usize(
                        command_name,
                        word,
                        "invalid line count",
                        &mut stderr,
                    ) {
                        Ok(value) => count = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 2;
                }
                "-O" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "O",
                            &mut stderr,
                        );
                    };
                    match self.parse_mapfile_usize(
                        command_name,
                        word,
                        "invalid array origin",
                        &mut stderr,
                    ) {
                        Ok(value) => origin = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 2;
                }
                "-s" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "s",
                            &mut stderr,
                        );
                    };
                    match self.parse_mapfile_usize(
                        command_name,
                        word,
                        "invalid line count",
                        &mut stderr,
                    ) {
                        Ok(value) => skip = value,
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 2;
                }
                "-C" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "C",
                            &mut stderr,
                        );
                    };
                    callback = Some(word.clone());
                    index += 2;
                }
                "-u" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "u",
                            &mut stderr,
                        );
                    };
                    match self.parse_mapfile_fd(command_name, word, &mut stderr) {
                        Ok(value) => read_fd = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 2;
                }
                "-c" => {
                    let Some(word) = cmd.words.get(index + 1) else {
                        return self.mapfile_missing_option_argument(
                            cmd,
                            command_name,
                            "c",
                            &mut stderr,
                        );
                    };
                    match self.parse_mapfile_callback_quantum(command_name, word, &mut stderr) {
                        Ok(value) => callback_quantum = value,
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 2;
                }
                word if word.starts_with("-d") && word.len() > 2 => {
                    delimiter = Some(
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(&word[2..])
                            .first()
                            .copied()
                            .unwrap_or(0),
                    );
                    index += 1;
                }
                word if word.starts_with("-n") && word.len() > 2 => {
                    match self.parse_mapfile_usize(
                        command_name,
                        &word[2..],
                        "invalid line count",
                        &mut stderr,
                    ) {
                        Ok(value) => count = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 1;
                }
                word if word.starts_with("-O") && word.len() > 2 => {
                    match self.parse_mapfile_usize(
                        command_name,
                        &word[2..],
                        "invalid array origin",
                        &mut stderr,
                    ) {
                        Ok(value) => origin = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 1;
                }
                word if word.starts_with("-s") && word.len() > 2 => {
                    match self.parse_mapfile_usize(
                        command_name,
                        &word[2..],
                        "invalid line count",
                        &mut stderr,
                    ) {
                        Ok(value) => skip = value,
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 1;
                }
                word if word.starts_with("-C") && word.len() > 2 => {
                    callback = Some(word[2..].to_string());
                    index += 1;
                }
                word if word.starts_with("-u") && word.len() > 2 => {
                    match self.parse_mapfile_fd(command_name, &word[2..], &mut stderr) {
                        Ok(value) => read_fd = Some(value),
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 1;
                }
                word if word.starts_with("-c") && word.len() > 2 => {
                    match self.parse_mapfile_callback_quantum(command_name, &word[2..], &mut stderr)
                    {
                        Ok(value) => callback_quantum = value,
                        Err(status) => return self.finish_mapfile_error(cmd, &stderr, status),
                    }
                    index += 1;
                }
                word if word.starts_with('-') => {
                    // GNU sh_invalidopt names the first character after
                    // exactly one dash (`--badflag` -> `--`), not the
                    // first letter after all dashes (rubash#1259).
                    let option = word[1..].chars().next().unwrap_or('-');
                    return self.mapfile_invalid_option(cmd, command_name, option, &mut stderr);
                }
                "" => {
                    if array_name.is_none() {
                        // GNU builtins/mapfile.def:330: empty array name
                        // reports "empty array variable name" (EX_USAGE),
                        // distinct from sh_invalidid for non-identifier names.
                        return self.mapfile_empty_array_name(cmd, command_name, &mut stderr);
                    }
                    index += 1;
                }
                word if is_shell_name(word) => {
                    if array_name.is_none() {
                        array_name = Some(word.to_string());
                    }
                    index += 1;
                }
                word => {
                    if array_name.is_none() {
                        return self.mapfile_invalid_identifier(
                            cmd,
                            command_name,
                            word,
                            &mut stderr,
                        );
                    }
                    index += 1;
                }
            }
        }

        let name = array_name.unwrap_or_else(|| "MAPFILE".to_string());
        // GNU mapfile.def -> builtin_find_indexed_array ->
        // find_or_make_array_variable (arrayfunc.c:454-497): the array name
        // is resolved through namerefs. An existing resolved variable is
        // converted in place (`name: readonly variable` on refusal); an
        // unset-target nameref creates the array on the CELL name after
        // valid_nameref_value(cell, 2) — which rejects array references
        // like `XXX[0]' as not-a-valid-identifier; an invisible
        // (empty-cell) nameref drops the attribute with a "removing
        // nameref attribute" warning and binds on the name itself.
        let name = match self.nameref_resolution(&name) {
            NamerefResolution::Target(target) => {
                let base = target.split('[').next().unwrap_or(target.as_str());
                let target_exists = if target.contains('[') {
                    self.array_element_parameter_value(&target).is_some()
                } else {
                    self.shell_state.env_vars.contains_key(base)
                        || self.shell_state.variables.get(base).is_some()
                };
                if target_exists {
                    if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, base) {
                        let _ =
                            writeln!(stderr, "{}{name}: readonly variable", self.error_prefix());
                        return self.finish_mapfile_error(cmd, &stderr, 1);
                    }
                    base.to_string()
                } else if !is_shell_name(&target) {
                    let _ = writeln!(
                        stderr,
                        "{}{command_name}: `{target}': not a valid identifier",
                        self.diagnostic_prefix()
                    );
                    return self.finish_mapfile_error(cmd, &stderr, 1);
                } else {
                    target
                }
            }
            NamerefResolution::Unresolved => {
                let _ = writeln!(
                    stderr,
                    "{}warning: {name}: removing nameref attribute",
                    self.error_prefix()
                );
                unmark_env_name(&mut self.shell_state.env_vars, NAMEREF_VARS, &name);
                if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &name) {
                    let _ = writeln!(stderr, "{}{name}: readonly variable", self.error_prefix());
                    return self.finish_mapfile_error(cmd, &stderr, 1);
                }
                name
            }
            _ => {
                if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &name) {
                    let _ = writeln!(stderr, "{}{name}: readonly variable", self.error_prefix());
                    return self.finish_mapfile_error(cmd, &stderr, 1);
                }
                name
            }
        };
        // GNU mapfile.def -> builtin_find_indexed_array ->
        // find_or_make_array_variable: an att_noassign target is
        // refused at setup, before any input is read and silently
        // (the per-element ASSIGN_DISALLOWED check at mapfile.def:205
        // never gets a first line to bind); the readonly guards above
        // are its diagnosed twin (rubash#2369).
        if is_live_noassign_bash_array(&self.shell_state.env_vars, &name) {
            return self.finish_mapfile_error(cmd, &stderr, 1);
        }
        // GNU builtins/mapfile.def mapfile_builtin -> builtin_find_indexed_
        // array: the target must be an indexed array; an associative array
        // is rejected with `mapfile: NAME: not an indexed array' and
        // status 1 before any input is read (rubash#1297: rubash silently
        // stored a debug-formatted blob under key 0 of the assoc).
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &name) {
            let _ = writeln!(
                stderr,
                "{}{command_name}: {name}: not an indexed array",
                self.diagnostic_prefix()
            );
            return self.finish_mapfile_error(cmd, &stderr, 1);
        }
        if let Some(fd) = read_fd {
            if !self.mapfile_fd_is_available(cmd, fd) {
                return self.mapfile_bad_file_descriptor(cmd, command_name, fd, &mut stderr);
            }
        }

        if let Some(callback) = callback.as_deref() {
            // GNU builtins/mapfile.def read_array: records are pulled
            // one at a time and the callback fires DURING the read,
            // before the current record is bound (rubash#1586). That
            // path owns its own incremental source resolution and
            // live binding; Ok(None) means no input source exists and
            // the clear-and-report tail below applies.
            match self.execute_mapfile_with_callback(
                cmd,
                &name,
                delimiter,
                trim_newline,
                skip,
                count,
                origin,
                callback,
                callback_quantum,
                read_fd,
                &stderr,
            ) {
                Ok(Some(status)) => return status,
                Ok(None) => {}
                Err(_) => return 1,
            }
        }

        // GNU builtins/mapfile.def read_array pulls records one at a
        // time (zgetline) and stops after the -n limit: the unread
        // tail stays in the shared input for the next reader of the
        // same fd. The whole-input slurp below cannot honor that — it
        // drains the fd and truncates in memory, starving a later
        // `cat` on the same stdin/-u fd. When a positive count bounds
        // the read and there is no callback, pull exactly the kept
        // records through the same incremental source the callback
        // path uses; its sync_offset leaves a seekable source at the
        // consumed boundary and byte-wise sources never over-read.
        let bounded_values = if callback.is_none() {
            count.filter(|count| *count > 0).and_then(|limit| {
                let mut source = self.mapfile_record_source(cmd, read_fd, false)?;
                let mut values = Vec::new();
                let mut skipped = 0usize;
                while values.len() < limit {
                    let Some(record) = source.next_record(delimiter.unwrap_or(b'\n'), trim_newline)
                    else {
                        break;
                    };
                    if skipped < skip {
                        skipped += 1;
                        continue;
                    }
                    values.push(record);
                }
                self.mapfile_source_sync(&mut source);
                Some(values)
            })
        } else {
            None
        };

        let slurp_values = if bounded_values.is_none() {
            self.mapfile_input_for_command(cmd, read_fd).map(|input| {
                let mut values = split_mapfile_input(&input, delimiter, trim_newline);
                if skip > 0 {
                    let drop_n = skip.min(values.len());
                    values.drain(..drop_n);
                }
                if let Some(count) = count.filter(|count| *count > 0) {
                    values.truncate(count);
                }
                values
            })
        } else {
            None
        };

        if let Some(mut values) = bounded_values.or(slurp_values) {
            let start = origin.unwrap_or(0);
            let mut needs_convert = self.shell_state.env_vars.attr_of(&name).integer
                || is_marked_var(&self.shell_state.env_vars, UPPERCASE_VARS, &name)
                || is_marked_var(&self.shell_state.env_vars, LOWERCASE_VARS, &name)
                || is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, &name);
            if callback.is_none() && origin.is_none() {
                // GNU mapfile.def:177-209 zgetline loop + bind_array_element:
                // a fresh read replaces the array wholesale, so the split
                // batch pushes straight into the dense bulk store with no
                // intermediate index map (one owner per line, not two).
                // rubash#3659: convert each record through the array's
                // attributes before the wholesale store (no callback here,
                // so no raw-record observer to preserve). Skip the per-record
                // pass entirely when the target has no integer/case attribute.
                if needs_convert {
                    for value in &mut values {
                        *value = self.convert_array_element_value(&name, value);
                    }
                }
                store_indexed_array_state(&mut self.shell_state, &name, values);
                if !stderr.is_empty()
                    || !cmd.redirects.is_empty()
                    || cmd.redirect_out.is_some()
                    || cmd.append.is_some()
                    || cmd.redirect_err.is_some()
                    || cmd.redirect_err_append.is_some()
                {
                    let _ = self.write_buffered_builtin_output(cmd, &[], &stderr);
                }
                return 0;
            }
            let mut entries = if origin.is_some() {
                self.shell_state
                    .env_vars
                    .get(&name)
                    .map(|current| indexed_array_entries(current))
                    .unwrap_or_default()
            } else {
                BTreeMap::new()
            };
            for (offset, value) in values.into_iter().enumerate() {
                let target_index = start + offset;
                if let Some(callback) = callback.as_deref() {
                    if (offset + 1) % callback_quantum == 0 {
                        if self
                            .execute_mapfile_callback(callback, target_index, &value, cmd)
                            .is_err()
                        {
                            return 1;
                        }
                        // A3-F4: same re-lookup as the incremental
                        // driver (mapfile.def:142-218) — a callback
                        // that resets or unsets the target array must
                        // survive the final wholesale render.
                        entries = self
                            .shell_state
                            .env_vars
                            .get(&name)
                            .map(|current| indexed_array_entries(current))
                            .unwrap_or_default();
                        needs_convert = self.shell_state.env_vars.attr_of(&name).integer
                            || is_marked_var(&self.shell_state.env_vars, UPPERCASE_VARS, &name)
                            || is_marked_var(&self.shell_state.env_vars, LOWERCASE_VARS, &name)
                            || is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, &name);
                    }
                }
                // rubash#3659: the callback above received the raw record
                // (GNU mapfile.def:195-203); the attribute conversion
                // applies at the bind, like bind_array_element.
                let value = if needs_convert {
                    self.convert_array_element_value(&name, &value)
                } else {
                    value
                };
                entries.insert(target_index, value);
            }
            // rubash#616 (1a): mirror written — sync the structured cell from
            // the same entries map (origin/-O offsets keep their real keys).
            sync_typed_indexed_array(&mut self.shell_state.variables, &name, &entries);
            self.shell_state
                .env_vars
                .insert(name.clone(), format_indexed_array_storage(entries));
            mark_env_name(&mut self.shell_state.env_vars, "__RUBASH_ARRAY_VARS", &name);
            // Diagnostics already buffered (e.g. the nameref-attribute
            // warning) must still reach stderr on success.
            let _ = self.write_buffered_builtin_output(cmd, &[], &stderr);
            return 0;
        }

        sync_typed_indexed_array(&mut self.shell_state.variables, &name, &BTreeMap::new());
        self.shell_state
            .env_vars
            .insert(name.clone(), format_indexed_array_storage(BTreeMap::new()));
        mark_env_name(&mut self.shell_state.env_vars, "__RUBASH_ARRAY_VARS", &name);
        let _ = self.write_buffered_builtin_output(cmd, &[], &stderr);
        0
    }
}
