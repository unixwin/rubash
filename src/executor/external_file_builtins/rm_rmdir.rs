use super::super::options_diag::*;
use super::super::*;

impl Executor {
    pub(in super::super) fn external_rm(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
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

    pub(in super::super) fn external_rmdir(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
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
