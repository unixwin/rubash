use super::cp_node::{
    cp_apply_preserve_list, cp_apply_preserved, cp_apply_preserved_attributes, cp_copy_file,
    cp_copy_tree, CpNode,
};
use super::options_diag::*;
use super::*;

impl Executor {
    pub(super) fn external_cp(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1636 narrowing (2026-10-27 ruling): option shapes
        // the parse below accepts but does not implement decline
        // before any work happens (cp_declines): link creation,
        // no-dereference policy, --parents, the backup machinery,
        // context, force, --update values other than the implemented
        // `older` semantics, and the --help/--version info requests.
        if cp_declines(&cmd.words[1..]) {
            return Ok(false);
        }
        // GNU cp (coreutils cp.c) parses long and short options before and
        // between operands, and `--` ends option parsing. -r/-R/-a recurse
        // into directories, -n/--no-clobber skips files that already exist
        // (and warns that the short form is non-portable), -i/--interactive
        // prompts before overwriting, -v/--verbose prints `'src' -> 'dst',
        // -u/--update copies only when the source is newer or the destination
        // is absent, --remove-destination unlinks the destination first, and
        // -t/--target-directory routes every operand into one directory.
        // -p/--preserve keeps the source's attributes on the
        // destination (niubash#533: the flags used to parse as no-ops, so
        // the destination always took the copy time); -a/--archive is
        // -dR --preserve=all, so it preserves too. The preserve list is
        // validated through argmatch and every attribute is actionable
        // (rubash#1941): mode/timestamps are stamped, links keeps hard
        // links linked, xattr/context copy through the unix attribute
        // store; ownership alone parses and is skipped, matching what
        // an unprivileged GNU cp can actually honor.
        // Formerly "tolerated but unimplemented" shapes (-f, -l, -s,
        // -d/-P, --parents, --backup, -S/--suffix) are no longer
        // tolerated: cp_declines turns them away above, since the
        // emulation does not implement them; the no-op arms in the
        // parse below remain only as a defensive fallback.
        let mut recursive = false;
        let mut preserve = CpPreserve::default();
        let mut no_clobber = false;
        let mut interactive = false;
        let mut verbose = false;
        let mut update_only = false;
        let mut remove_dest = false;
        let mut target_dir: Option<String> = None;
        let mut no_more_flags = false;
        let mut operands: Vec<String> = Vec::new();

        // coreutils diagnostics are the emulated command's own stderr:
        // bare `cp: ...` lines with no shell diagnostic prefix
        // (rubash#1596; same convention as mkdir, rubash#1372). The
        // sites below previously formatted through a `prefix` variable
        // holding self.diagnostic_prefix().
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();
        let mut words = cmd.words[1..].iter();

        while let Some(word) = words.next() {
            // argv as-is — no second expand_word pass (issue #555, see
            // external_mkdir): option/operand classification runs on the
            // same final text getopt would see in the real cp.exe.
            let expanded = word.as_str();
            if no_more_flags {
                operands.push(expanded.to_owned());
                continue;
            }
            if expanded == "--" {
                no_more_flags = true;
                continue;
            }
            if expanded == "-" || !expanded.starts_with('-') {
                operands.push(expanded.to_owned());
                continue;
            }
            if let Some(rest) = expanded.strip_prefix("--") {
                let (typed, attached) = match rest.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (rest, None),
                };
                let entry = match resolve_long_option(typed, CP_LONG_OPTIONS) {
                    LongResolution::Matched(entry) => entry,
                    // No cp table entry is no_abbrev.
                    LongResolution::Abbreviated(entry) => entry,
                    LongResolution::Unknown => {
                        diag_unrecognized_option(&mut stderr, "cp", expanded);
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                    LongResolution::Ambiguous(candidates) => {
                        diag_ambiguous_option(&mut stderr, "cp", expanded, &candidates);
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                };
                // rubash#1946: a no-argument option given `=value`
                // is a getopt error, reported under the canonical
                // name even when an abbreviation was typed.
                if entry.arg == LongArg::NoArg && attached.is_some() {
                    diag_option_no_argument_allowed(&mut stderr, "cp", entry.name);
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    self.exit_code = 1;
                    return Ok(true);
                }
                match entry.name {
                    "recursive" => recursive = true,
                    "archive" => {
                        // -a is -dR --preserve=all (the -d leg
                        // declines; the preserve leg is all five).
                        recursive = true;
                        preserve.set_all(true);
                    }
                    "no-clobber" => no_clobber = true,
                    "interactive" => interactive = true,
                    "verbose" => verbose = true,
                    // The emulation always follows links, so these
                    // two are honest no-ops.
                    "dereference" | "logical" => {}
                    "preserve" | "no-preserve" => {
                        // --preserve's list is optional and never
                        // consumes the next word; --no-preserve's
                        // list is required (attached or next word).
                        let list = if entry.arg == LongArg::Required {
                            match attached.or_else(|| words.next().map(|next| next.as_str())) {
                                Some(value) => Some(value),
                                None => {
                                    diag_option_requires_argument(&mut stderr, "cp", entry.name);
                                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                    self.exit_code = 1;
                                    return Ok(true);
                                }
                            }
                        } else {
                            attached
                        };
                        // rubash#1941: the list is validated through
                        // argmatch — an unknown or ambiguous element
                        // is the measured diagnostic, never a silent
                        // drop.
                        if let Err(bad) =
                            cp_apply_preserve_list(list, &mut preserve, entry.name == "preserve")
                        {
                            diag_invalid_value(
                                &mut stderr,
                                "cp",
                                entry.name,
                                &bad.text,
                                bad.ambiguous,
                                CP_PRESERVE_VALID_LINES,
                            );
                            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                            self.exit_code = 1;
                            return Ok(true);
                        }
                    }
                    "update" => match attached {
                        None => update_only = true,
                        Some(text) => match argmatch(text, CP_UPDATE_VALUES) {
                            ArgMatch::Matched("older", _) => update_only = true,
                            // all/none are decline-disposition
                            // (cp_declines routed them); defensive.
                            ArgMatch::Matched(_, _) => return Ok(false),
                            ArgMatch::Invalid => {
                                diag_invalid_value(
                                    &mut stderr,
                                    "cp",
                                    "update",
                                    text,
                                    false,
                                    CP_UPDATE_VALID_LINES,
                                );
                                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                self.exit_code = 1;
                                return Ok(true);
                            }
                            ArgMatch::Ambiguous => {
                                diag_invalid_value(
                                    &mut stderr,
                                    "cp",
                                    "update",
                                    text,
                                    true,
                                    CP_UPDATE_VALID_LINES,
                                );
                                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                self.exit_code = 1;
                                return Ok(true);
                            }
                        },
                    },
                    "remove-destination" => remove_dest = true,
                    "target-directory" => {
                        // The -t/--target-directory value is argv too: take
                        // it as-is (issue #555).
                        match attached.or_else(|| words.next().map(|next| next.as_str())) {
                            Some(value) => target_dir = Some(value.to_string()),
                            None => {
                                diag_option_requires_argument(&mut stderr, "cp", entry.name);
                                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                self.exit_code = 1;
                                return Ok(true);
                            }
                        }
                    }
                    // Every remaining table entry is
                    // decline-disposition (cp_long_option_declines):
                    // cp_declines already routed the invocation, and
                    // this fallback keeps the handler from answering
                    // a shape it does not implement.
                    _ => return Ok(false),
                }
                continue;
            }
            // Short option cluster such as -upv; -t and -S take a
            // value: the rest of the cluster when attached, else the
            // next word.
            let chars: Vec<char> = expanded[1..].chars().collect();
            let mut index = 0;
            while index < chars.len() {
                match chars[index] {
                    'r' | 'R' => recursive = true,
                    'a' => {
                        recursive = true;
                        preserve.set_all(true);
                    }
                    'n' => no_clobber = true,
                    'i' => interactive = true,
                    'v' => verbose = true,
                    'p' => {
                        preserve.mode = true;
                        preserve.times = true;
                    }
                    'u' => update_only = true,
                    // The emulation always follows links (-L is its
                    // native behavior, an honest no-op).
                    'L' => {}
                    // Decline-disposition letters (cp_declines
                    // routed the invocation); defensive fallback.
                    'f' | 'l' | 's' | 'd' | 'P' | 'Z' | 'T' => return Ok(false),
                    't' => {
                        // The -t value is argv too: take it as-is (issue #555).
                        if index + 1 < chars.len() {
                            target_dir = Some(chars[index + 1..].iter().collect());
                        } else {
                            match words.next() {
                                Some(next) => target_dir = Some(next.clone()),
                                None => {
                                    diag_short_option_requires_argument(&mut stderr, "cp", 't');
                                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                    self.exit_code = 1;
                                    return Ok(true);
                                }
                            }
                        }
                        break;
                    }
                    'S' => {
                        // Decline-disposition; skip its value
                        // defensively (rest of cluster or next word).
                        if index + 1 == chars.len() {
                            words.next();
                        }
                        break;
                    }
                    other => {
                        diag_invalid_short_option(&mut stderr, "cp", other);
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                }
                index += 1;
            }
        }

        if no_clobber {
            let _ = writeln!(
                stderr,
                "cp: warning: behavior of -n is non-portable and may change in future; use --update=none instead",
            );
        }

        // With -t DIR every operand is a source copied into DIR, so the
        // directory becomes the trailing destination operand.
        let directory_required = target_dir.is_some() || operands.len() > 2;
        let effective: Vec<String> = match target_dir {
            Some(dir) if !operands.is_empty() => {
                let mut all = operands.clone();
                all.push(dir);
                all
            }
            _ => operands,
        };

        // GNU copy.c rejects `cp /dev/null /dev/null` as a same-file copy
        // before any data would move.
        if effective.len() == 2
            && crate::executor::path::is_shell_null_device(&effective[0])
            && crate::executor::path::is_shell_null_device(&effective[1])
        {
            let _ = writeln!(
                stderr,
                "cp: '{}' and '{}' are the same file",
                effective[0], effective[1]
            );
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            self.exit_code = 1;
            return Ok(true);
        }

        if effective.len() < 2 {
            let _ = match effective.last() {
                Some(last) => writeln!(
                    stderr,
                    "cp: missing destination file operand after '{}'\nTry 'cp --help' for more information.",
                    last
                ),
                None => writeln!(
                    stderr,
                    "cp: missing file operand\nTry 'cp --help' for more information.",
                ),
            };
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            self.exit_code = 1;
            return Ok(true);
        }

        let destination_word = &effective[effective.len() - 1];
        // GNU subst.c:6362 process_substitute hands cp the write end of
        // a pipe. The displayed /dev/fd/N need not exist in this process.
        // Append through the binding so earlier writes survive, and leave
        // consumer startup and EOF to the existing procsub cleanup.
        let procsub = matches!(
            crate::executor::dev_fd_operands::dev_operand_fd(destination_word)
                .and_then(|fd| self.fd_table.write_endpoint(fd)),
            Some(FdWriteEndpoint::ProcessSubstitution { .. })
        );
        if procsub && (directory_required || recursive || remove_dest || update_only) {
            return Ok(false);
        }
        let destination_native =
            shell_path_to_windows(destination_word, &self.shell_state.env_vars);
        let destination_joined = self.session_path(destination_native.clone());
        // rubash#3268 (d): every operand resolves its root ONCE,
        // here at the entry — the joined path for a live cwd, the
        // birth anchor for a deleted one — and the whole engine
        // below consumes nodes under those roots, so no consumer
        // re-derives a cwd-relative spelling from the dead inode.
        let destination =
            CpNode::at_root(self.cp_operand_root(&destination_native, &destination_joined));

        // GNU null-device semantics: coreutils copy.c opens the destination
        // and the write goes nowhere, so `cp FILE /dev/null` succeeds without
        // creating anything. Windows has no device CopyFileExW can stat, so
        // model both directions explicitly.
        if effective.len() == 2 && crate::executor::path::is_shell_null_device(destination_word) {
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            self.exit_code = 0;
            return Ok(true);
        }

        if effective.len() > 2 {
            // GNU cp stats the target operand: a missing target is
            // ENOENT, but a target spelled through a regular file is
            // the walk's ENOTDIR — the classified stat keeps the two
            // apart (rubash#3416).
            if let Err(error) = destination.stat_classified() {
                let _ = writeln!(
                    stderr,
                    "cp: target '{}': {}",
                    destination_word,
                    crate::posix_errors::message(&error)
                );
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                self.exit_code = 1;
                return Ok(true);
            }
        }

        // rubash#1941: --preserve=links bookkeeping for this whole
        // invocation — the first destination each source inode was
        // copied to, so a repeat lands as a hard link to it.
        let mut link_map: CpLinkMap = std::collections::HashMap::new();
        let mut status = 0;
        for source_word in &effective[..effective.len() - 1] {
            // /dev/null as a source reads as an empty stream, so the copy
            // creates or truncates the target as an empty file (basename
            // "null" when the destination is a directory).
            if crate::executor::path::is_shell_null_device(source_word) {
                if procsub {
                    continue;
                }
                let name = source_word
                    .replace('\\', "/")
                    .rsplit('/')
                    .next()
                    .unwrap_or("null")
                    .to_string();
                let target_node = if destination.is_dir() {
                    destination.child(std::ffi::OsStr::new(&name))
                } else {
                    destination.clone()
                };
                if let Err(error) = target_node.create_empty() {
                    status = 1;
                    let _ = writeln!(
                        stderr,
                        "cp: cannot create regular file '{}': {}",
                        target_node.display_path().display(),
                        crate::posix_errors::message(&error)
                    );
                }
                continue;
            }
            let source_native = shell_path_to_windows(source_word, &self.shell_state.env_vars);
            let source_joined = self.session_path(source_native.clone());
            let source = CpNode::at_root(self.cp_operand_root(&source_native, &source_joined));

            // GNU coreutils cp.c copy_internal: an operand whose final
            // component is `.` (`src/.`, `./`, `.`) names the directory's
            // CONTENTS — dotfiles included — not the directory itself.
            // With an existing directory destination the children land
            // directly inside it instead of under a `dst/src` subdir.
            let source_names_contents = {
                let trimmed = source_word.replace('\\', "/");
                let trimmed = trimmed.trim_end_matches('/');
                trimmed == "." || trimmed.ends_with("/.")
            };
            let mut copy_units: Vec<(CpNode, String)> = Vec::new();
            if source_names_contents {
                if let Err(error) = super::copy_source::require_directory_contents_source(&source) {
                    status = 1;
                    let _ = writeln!(
                        stderr,
                        "cp: cannot stat '{}': {}",
                        source_word,
                        crate::posix_errors::message(&error)
                    );
                    continue;
                }
                if !recursive {
                    status = 1;
                    let _ = writeln!(
                        stderr,
                        "cp: -r not specified; omitting directory '{}'",
                        source_word
                    );
                    continue;
                }
                if destination.exists() && !destination.is_dir() {
                    status = 1;
                    let _ = writeln!(
                        stderr,
                        "cp: cannot overwrite non-directory '{}' with directory '{}'",
                        destination_word, source_word
                    );
                    continue;
                }
                if destination.is_dir() {
                    let mut entries = match source.read_dir_nodes() {
                        Ok(entries) => entries,
                        Err(error) => {
                            let _ = writeln!(
                                stderr,
                                "cp: cannot access '{}': {}",
                                source_word,
                                crate::posix_errors::message(&error)
                            );
                            status = 1;
                            continue;
                        }
                    };
                    entries.sort_by_key(|(name, _)| name.clone());
                    for (name, child) in entries {
                        let name_text = name.to_string_lossy().to_string();
                        copy_units.push((
                            child,
                            format!("{}/{}", source_word.trim_end_matches('/'), name_text),
                        ));
                    }
                } else {
                    copy_units.push((source.clone(), source_word.clone()));
                }
            } else {
                copy_units.push((source.clone(), source_word.clone()));
            }

            for (source, source_word) in copy_units {
                // `/dev/std*`, `/dev/fd/N` sources name a descriptor, not a
                // filesystem path: GNU copies the fd's content into a
                // regular file (cp.c copy_internal reads through the dup'd
                // descriptor), so serve the endpoint's remaining bytes.
                if let Some(fd) = crate::executor::dev_fd_operands::dev_operand_fd(&source_word) {
                    match self.dev_fd_operand_bytes(fd) {
                        Some(bytes) => {
                            let (target, target_display) = if !procsub && destination.is_dir() {
                                let leaf = source_word
                                    .replace('\\', "/")
                                    .rsplit('/')
                                    .next()
                                    .unwrap_or(&source_word)
                                    .to_string();
                                (
                                    destination.child(std::ffi::OsStr::new(&leaf)),
                                    format!("{}/{}", destination_word.trim_end_matches('/'), leaf),
                                )
                            } else {
                                (destination.clone(), destination_word.clone())
                            };
                            let result = if procsub {
                                self.open_output_fd_append(destination_word)
                                    .and_then(|sink| sink.write_all(&bytes))
                            } else {
                                target.write_bytes(&bytes)
                            };
                            match result {
                                Ok(()) => {
                                    if verbose {
                                        let _ = writeln!(
                                            stdout,
                                            "{} -> {}",
                                            cp_quoted_name(&source_word),
                                            cp_quoted_name(&target_display)
                                        );
                                    }
                                }
                                Err(error) => {
                                    let _ = writeln!(
                                        stderr,
                                        "cp: cannot create regular file '{}': {}",
                                        target.display_path().display(),
                                        crate::posix_errors::message(&error)
                                    );
                                    status = 1;
                                }
                            }
                        }
                        None => {
                            let _ = writeln!(
                                stderr,
                                "cp: cannot stat '{}': No such file or directory",
                                source_word
                            );
                            status = 1;
                        }
                    }
                    continue;
                }
                let (target, target_display) = if !procsub && destination.is_dir() {
                    let Some(name) = source.file_name() else {
                        let _ = writeln!(
                            stderr,
                            "cp: missing destination file operand after '{}'",
                            source_word
                        );
                        status = 1;
                        continue;
                    };
                    let leaf = name.to_string_lossy().to_string();
                    // `cp -rv src/. dst` names children 'dst/./name' — the
                    // `/.` join is part of GNU's verbose target spelling.
                    let separator = if source_names_contents { "/./" } else { "/" };
                    (
                        destination.child(&name),
                        format!(
                            "{}{}{}",
                            destination_word.trim_end_matches('/'),
                            separator,
                            leaf
                        ),
                    )
                } else {
                    (destination.clone(), destination_word.clone())
                };

                if let Err(error) = source.stat_classified() {
                    let _ = writeln!(
                        stderr,
                        "cp: cannot stat '{}': {}",
                        source_word,
                        crate::posix_errors::message(&error)
                    );
                    status = 1;
                    continue;
                }
                if source.is_dir() && !recursive {
                    let _ = writeln!(
                        stderr,
                        "cp: -r not specified; omitting directory '{}'",
                        source_word
                    );
                    status = 1;
                    continue;
                }
                if procsub || target.exists() {
                    if no_clobber {
                        continue;
                    }
                    if interactive {
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        stdout.clear();
                        stderr.clear();
                        if !cp_confirm_overwrite(&target_display) {
                            status = 1;
                            continue;
                        }
                    }
                }
                if remove_dest {
                    let _ = target.remove_file();
                }
                if update_only && target.exists() && cp_source_not_newer(&source, &target) {
                    continue;
                }

                // GNU copy.c copy_dir/copy_internal: each node
                // diagnoses its own failure — `cannot create regular
                // file` / `cannot create directory` naming THAT node —
                // and a failed tree child does not stop its siblings
                // (rubash#3635). The Err is already reported.
                let result = if procsub {
                    let mut input = match source.open_read() {
                        Ok(input) => input,
                        Err(error) => {
                            status = 1;
                            let _ = writeln!(
                                stderr,
                                "cp: cannot open '{}' for reading: {}",
                                source_word,
                                crate::posix_errors::message(&error)
                            );
                            continue;
                        }
                    };
                    self.open_output_fd_append(destination_word)
                        .and_then(|mut sink| io::copy(&mut input, &mut sink).map(|_| ()))
                        .inspect_err(|error| {
                            let _ = writeln!(
                                stderr,
                                "cp: cannot create regular file '{}': {}",
                                destination_word,
                                crate::posix_errors::message(error)
                            );
                        })
                } else if source.is_dir() {
                    cp_copy_tree(&source, &target, 0, preserve, &mut link_map, &mut stderr)
                } else {
                    cp_copy_file(&source, &target, preserve, &mut link_map, &mut stderr)
                };
                match result {
                    Ok(_) => {
                        // Tree copies apply preservation per node inside
                        // cp_copy_tree. A stream has no metadata to stamp.
                        if !procsub && !source.is_dir() {
                            if preserve.mode || preserve.times {
                                cp_apply_preserved(&source, &target, preserve.mode, preserve.times);
                            } else {
                                cp_set_modified_now(&target);
                            }
                            cp_apply_preserved_attributes(&source, &target, preserve);
                        }
                        if verbose {
                            let _ = writeln!(
                                stdout,
                                "{} -> {}",
                                cp_quoted_name(&source_word),
                                cp_quoted_name(&target_display)
                            );
                        }
                    }
                    Err(_) => status = 1,
                }
            }
        }

        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        self.exit_code = status;
        Ok(true)
    }

    pub(super) fn external_rm(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1636 narrowing (2026-10-27 ruling): -i/-I/
        // --interactive and --one-file-system are accepted by the
        // parse below but never implemented — the files are deleted
        // without the prompt GNU gives (a data-safety silent subset)
        // or the filesystem boundary GNU honors. Those shapes
        // decline to the real binary (rm_declines); the emulation
        // keeps the forms it evaluates exactly.
        if rm_declines(&cmd.words[1..]) {
            return Ok(false);
        }
        // GNU rm (coreutils rm.c): -r/-R/--recursive removes directories,
        // -d/--dir removes empty ones, and a directory operand without
        // either is an error — never an implicit recursion. -f ignores
        // failures for NONEXISTENT operands only; every other failure keeps
        // its diagnostic and status 1. Options accept the `--` terminator
        // and may follow operands (argv permutation in getopt_long).
        let mut force = false;
        let mut recursive = false;
        let mut remove_empty_dir = false;
        let mut verbose = false;
        // coreutils rm.c: --preserve-root is the default; the
        // failsafe it arms is applied per operand below (rubash#1847).
        let mut preserve_root = true;
        let mut no_more_options = false;
        let mut operands: Vec<&str> = Vec::new();
        // coreutils diagnostics are the emulated command's own stderr
        // (rubash#1846): they go through the command's redirections
        // via write_buffered_builtin_output, never straight to the
        // terminal with eprintln!. GNU's getopt failure is terminal:
        // the first bad option prints its line plus the Try line and
        // the invocation ends before any operand is touched, so the
        // error arms below flush this buffer and return at once.
        let mut stderr: Vec<u8> = Vec::new();

        for word in cmd.words.iter().skip(1) {
            // argv as-is — no second expand_word pass (issue #555, see
            // external_mkdir): a quoted '$FIX/r' must fail on the literal
            // name, never remove the expanded neighbor.
            let expanded = word.as_str();
            if no_more_options || expanded == "-" || !expanded.starts_with('-') {
                operands.push(expanded);
                continue;
            }
            if expanded == "--" {
                no_more_options = true;
                continue;
            }
            if let Some(long) = expanded.strip_prefix("--") {
                let (typed, attached) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (long, None),
                };
                let entry = match resolve_long_option(typed, RM_LONG_OPTIONS) {
                    LongResolution::Matched(entry) => entry,
                    LongResolution::Abbreviated(entry) => {
                        // `rm: you may not abbreviate the
                        // --no-preserve-root option` — bare, no Try
                        // line (coreutils 9.4, measured).
                        writeln!(
                            stderr,
                            "rm: you may not abbreviate the --{} option",
                            entry.name
                        )?;
                        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                    LongResolution::Unknown => {
                        diag_unrecognized_option(&mut stderr, "rm", expanded);
                        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                    LongResolution::Ambiguous(candidates) => {
                        diag_ambiguous_option(&mut stderr, "rm", expanded, &candidates);
                        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                };
                // rubash#1946: a no-argument option given `=value`
                // (--preserve-root is Optional-arg, exempt here; its
                // value carries its own diagnostic below).
                if entry.arg == LongArg::NoArg && attached.is_some() {
                    diag_option_no_argument_allowed(&mut stderr, "rm", entry.name);
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    self.exit_code = 1;
                    return Ok(true);
                }
                match entry.name {
                    // The real binary owns these two texts.
                    "help" | "version" => return Ok(false),
                    "force" => force = true,
                    "recursive" => recursive = true,
                    "dir" => remove_empty_dir = true,
                    "verbose" => verbose = true,
                    // Decline-disposition (rm_declines routed the
                    // invocation); defensive fallback.
                    "interactive" | "one-file-system" => return Ok(false),
                    // getopt_long declares --preserve-root with an
                    // optional argument whose only accepted value is
                    // `all`; any other attached value is its own
                    // diagnostic with no Try line (coreutils 9.4).
                    "preserve-root" => match attached {
                        None | Some("all") => preserve_root = true,
                        Some(other_value) => {
                            writeln!(
                                stderr,
                                "rm: unrecognized --preserve-root argument: '{other_value}'"
                            )?;
                            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                            self.exit_code = 1;
                            return Ok(true);
                        }
                    },
                    "no-preserve-root" => preserve_root = false,
                    _ => unreachable!("the resolver only returns table names"),
                }
                continue;
            }
            for flag in expanded[1..].chars() {
                match flag {
                    'f' => force = true,
                    'r' | 'R' => recursive = true,
                    'd' => remove_empty_dir = true,
                    'v' => verbose = true,
                    // Prompting needs the interactive input path; the option
                    // is accepted so -i/-I never deletes a literal `-i`.
                    'i' | 'I' => {}
                    other => {
                        writeln!(stderr, "rm: invalid option -- '{other}'")?;
                        writeln!(stderr, "Try 'rm --help' for more information.")?;
                        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                        self.exit_code = 1;
                        return Ok(true);
                    }
                }
            }
        }

        if operands.is_empty() {
            // POSIX / GNU coreutils `rm`: `-f` / `--force` with no operands
            // succeeds silently (exit 0). Required by autoconf's configure
            // sanity check (`rm -f` / `rm -fr` with no arguments; niubash#1291).
            if force {
                self.exit_code = 0;
                return Ok(true);
            }
            writeln!(stderr, "rm: missing operand")?;
            writeln!(stderr, "Try 'rm --help' for more information.")?;
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            self.exit_code = 1;
            return Ok(true);
        }

        let mut status = 0;
        let mut stdout = Vec::new();
        // The root the preserve-root failsafe protects: the shell
        // namespace's own `/` mapping (the payload root on Windows,
        // the filesystem root elsewhere).
        let root_target = self.session_path(shell_path_to_windows("/", &self.shell_state.env_vars));
        // rubash#3276: the preserve-root guard's target root as a
        // node — an anchor-rooted operand's verdict compares
        // (dev, ino) against it, the identity the string
        // canonicalize cannot reach through a dead component.
        let root_native = shell_path_to_windows("/", &self.shell_state.env_vars);
        let root_joined = self.session_path(root_native.clone());
        let root_node = CpNode::at_root(self.cp_operand_root(&root_native, &root_joined));
        for expanded in operands {
            let target =
                self.session_path(shell_path_to_windows(expanded, &self.shell_state.env_vars));
            // rubash#3276: the operand root resolves ONCE here,
            // through the same convergence as emulated cp
            // (cp_operand_root) — under a deleted session cwd the
            // guards and the removal below walk from the cwd
            // anchor's inode, so `../f` unlinks the real parent
            // file while a name inside the dead directory itself
            // keeps the kernel's ENOENT.
            let native = shell_path_to_windows(expanded, &self.shell_state.env_vars);
            let joined = self.session_path(native.clone());
            let node = CpNode::at_root(self.cp_operand_root(&native, &joined));
            // coreutils rm.c (niubash#534 wording residual): a recursive
            // removal whose operand's last component is `.` or `..` is
            // refused outright — `refusing to remove '.' or '..' directory:
            // skipping '<operand>'`, status 1 — instead of attempting the
            // removal and reporting the OS error (rubash answered
            // "No such file or directory"). The refusal fires only when the
            // operand resolves to an existing directory: a missing `foo/.`
            // keeps the plain existence error (or the -f silence) GNU
            // gives it, and without -r the operand still earns the plain
            // `Is a directory` refusal.
            if recursive
                && rm_operand_is_dot_or_dotdot(expanded)
                && node.stat().is_ok_and(|meta| meta.is_dir)
            {
                status = 1;
                writeln!(
                    &mut stderr,
                    "rm: refusing to remove '.' or '..' directory: skipping '{expanded}'"
                )?;
                continue;
            }
            // coreutils remove.c preserve-root failsafe (rubash#1847):
            // a recursive removal whose operand IS the root directory
            // is refused before anything is touched; the remaining
            // operands still run and the status is 1. The dot/dotdot
            // refusal above pre-empts the spellings whose last
            // component is `.`/`..` (GNU's order — `/.`, `/tmp/..`
            // get the refusing line, not this one), so the guard
            // sees the bare-root spellings and root symlink shapes.
            if recursive
                && preserve_root
                && (if node.is_at_root() {
                    rm_node_resolves_to_root(&node, &root_node)
                } else {
                    rm_operand_resolves_to_root(&target, &root_target)
                })
            {
                status = 1;
                let shown = rm_root_display_name(expanded);
                if shown == "/" {
                    writeln!(
                        &mut stderr,
                        "rm: it is dangerous to operate recursively on '/'"
                    )?;
                } else {
                    writeln!(
                        &mut stderr,
                        "rm: it is dangerous to operate recursively on '{shown}' (same as '/')"
                    )?;
                }
                writeln!(
                    &mut stderr,
                    "rm: use --no-preserve-root to override this failsafe"
                )?;
                continue;
            }
            let result = match node.symlink_stat() {
                Ok(metadata) if metadata.is_symlink => {
                    // A symlink operand names the link itself; GNU
                    // unlinks it and never touches the target. Windows
                    // removes a DIRECTORY symlink with RemoveDirectory
                    // (DeleteFile refuses it), hence remove_dir there;
                    // on unix unlink serves every link — remove_dir
                    // on a link path is ENOTDIR, which -f then
                    // swallowed, leaving `rm -rf dirlink` a silent
                    // no-op (rubash#1847 boundary shape).
                    if cfg!(windows) && node.is_dir() {
                        node.remove_dir()
                    } else {
                        node.remove_file()
                    }
                }
                Ok(metadata) if metadata.is_dir => {
                    if recursive {
                        node.remove_dir_all()
                    } else if remove_empty_dir {
                        // gnulib remove.c reports a -d failure by the
                        // directory's contents, not by rmdir's errno:
                        // a non-empty directory is always "Directory
                        // not empty", while a bare rmdir on the root
                        // directory itself reports EBUSY (rubash#1847).
                        node.remove_dir().map_err(|error| {
                            if node
                                .read_dir_nodes()
                                .is_ok_and(|entries| !entries.is_empty())
                            {
                                io::Error::new(
                                    io::ErrorKind::DirectoryNotEmpty,
                                    "Directory not empty",
                                )
                            } else {
                                error
                            }
                        })
                    } else {
                        status = 1;
                        writeln!(
                            &mut stderr,
                            "rm: cannot remove '{expanded}': Is a directory"
                        )?;
                        continue;
                    }
                }
                Ok(_) => node.remove_file(),
                Err(error) => Err(error),
            };
            match result {
                Ok(()) => {
                    if verbose {
                        writeln!(&mut stdout, "removed '{expanded}'")?;
                    }
                }
                // GNU rm -f removes the "did not exist" diagnostic; it is
                // not a license to hide a failed removal. gnulib remove.c
                // counts ENOTDIR with ENOENT there (`rm -rf f/.` on a
                // regular file f is silent, status 0 — niubash#534).
                Err(error)
                    if force
                        && (error.kind() == io::ErrorKind::NotFound
                            || error.kind() == io::ErrorKind::NotADirectory
                            || (cfg!(windows)
                                && contains_windows_forbidden_posix_filename_char(expanded))) => {}
                Err(error) => {
                    status = 1;
                    let message = if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::InvalidInput
                    ) || (cfg!(windows)
                        && contains_windows_forbidden_posix_filename_char(expanded))
                    {
                        "No such file or directory".to_string()
                    } else if cfg!(windows) && error.raw_os_error() == Some(145) {
                        "Directory not empty".to_string()
                    } else {
                        crate::posix_errors::message(&error)
                    };
                    writeln!(&mut stderr, "rm: cannot remove '{expanded}': {message}")?;
                }
            }
        }
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        self.exit_code = status;
        Ok(true)
    }

    pub(super) fn external_rmdir(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1636 narrowing (2026-10-27 ruling): this emulation
        // is a stub, not a subset — it treats every option as an
        // operand, swallows every failure, and always exits 0, so
        // `rmdir missing && ...` takes the success branch GNU never
        // takes and `rmdir -p a/b/c` leaves the ancestors behind.
        // There is no shape it evaluates exactly, so every invocation
        // declines to the real binary (dispatch reaches this handler
        // only when the name resolved in PATH, rubash#1545). The
        // #555 invariant is preserved by construction: the operand
        // text reaches the real rmdir exactly as expanded once by
        // the simple-command executor.
        let _ = cmd;
        Ok(false)
    }
}
