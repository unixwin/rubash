use super::*;

/// The script argument a shell-wrapped child reports as `$0`.
///
/// GNU search_for_command (findcmd.c:395-397) returns a slash-bearing word
/// verbatim (`savestring (pathname)`), and execute_disk_command
/// (execute_cmd.c:5927-5931) leaves args[0] "in the same format that the
/// user used to type it in"; a PATH-resolved word is the joined path entry
/// (findcmd.c find_user_file_in_path). The ENOEXEC re-entry passes that
/// word as the new script name (execute_cmd.c:6252 `args[1] = command`).
pub fn script_zero_word(program: &Path, command_name: Option<&str>) -> String {
    match command_name {
        Some(word) if word.contains('/') || word.contains('\\') => word.to_string(),
        // PATH join: GNU concatenates path entry + "/" + word; the resolved
        // PathBuf carries the same join in Windows form, so display it with
        // forward slashes to keep the $0 shape GNU-identical.
        _ => program.to_string_lossy().replace('\\', "/"),
    }
}

/// Build the shell-wrapper invocation for a file the OS cannot exec
/// natively (`should_run_with_shell`). ZERO_WORD is the argument the child
/// shell takes as its script name ($0). Returns `None` when no shell
/// processor is available and the caller must fall through to a direct
/// spawn.
pub fn shell_wrapped_command<S: BuildHasher>(
    program: &Path,
    zero_word: &str,
    args: &[String],
    env_vars: &HashMap<String, String, S>,
) -> Option<(Command, bool)> {
    if !should_run_with_shell(program) {
        return None;
    }
    if let Some(shell) = find_shell(env_vars) {
        let mut command = Command::new(shell);
        command.arg(zero_word);
        push_external_args(&mut command, args);
        return Some((command, true));
    }
    if let Some(shell) = current_shell_processor() {
        let mut command = Command::new(shell);
        command.arg(zero_word);
        push_external_args(&mut command, args);
        return Some((command, true));
    }
    None
}

/// Whether a shebang interpreter word names a shell: the same name set
/// `exec_format_refusal` treats as the shell-script fallback
/// (sh/bash/dash/rubash, by basename or a `/sh` or `/bash` suffix).
pub(in crate::executor::path) fn is_shell_interpreter_name(name: &str) -> bool {
    let base = Path::new(name)
        .file_name()
        .and_then(|base| base.to_str())
        .unwrap_or(name);
    matches!(base, "sh" | "bash" | "dash" | "rubash")
        || name.ends_with("/sh")
        || name.ends_with("/bash")
}

/// The first line of `program` (up to the first LF, capped at 512 bytes —
/// a `#!` line is 128 bytes at most on the hosts GNU supports) as text.
/// None when the file cannot be read or has no `#!` line.
pub(in crate::executor::path) fn read_shebang_line(program: &Path) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(program).ok()?;
    let mut head = [0u8; 512];
    let read = file.read(&mut head).unwrap_or(0);
    let line_end = head[..read]
        .iter()
        .position(|&byte| byte == b'\n')
        .unwrap_or(read);
    let line = &head[..line_end];
    if !line.starts_with(b"#!") {
        return None;
    }
    Some(String::from_utf8_lossy(&line[2..]).into_owned())
}

/// Mirror of the funnel's dispatcher insertion
/// (`external_command_for_named_program_with_exec_name`): a
/// WinuxCmd-dispatcher program takes the applet name as its first
/// argument, so a dispatcher-resolved interpreter is spawned with
/// `word`'s applet name ahead of `leading`.
pub(in crate::executor::path) fn dispatch_prefixed(
    program: &Path,
    word: &str,
    mut leading: Vec<String>,
) -> Vec<String> {
    if is_winuxcmd_dispatcher(program) {
        let name = dispatcher_command_name(word);
        if !matches!(
            name.to_ascii_lowercase().as_str(),
            "winuxcmd" | "winuxcmd.exe"
        ) {
            leading.insert(0, name);
        }
    }
    leading
}

/// rubash#3415: the interpreter a directly-executed script's `#!` line
/// names when that interpreter is NOT a shell, as
/// `(resolved interpreter program, leading argv words)`.
///
/// GNU anchor: on a host with hash-bang exec the kernel execs the named
/// interpreter (execute_cmd.c:6126 shell_execve execs first and only
/// falls back to shell execution for a shebangless text file, :6225-6260);
/// where the OS has no hash-bang exec, GNU re-execs through the NAMED
/// interpreter (execute_shell_script, execute_cmd.c:6001-6043: the word
/// after `#!` is the interpreter, one optional argument word follows,
/// and the script name becomes its operand). Windows has no kernel `#!`,
/// so this is the stand-in for both: resolve the named interpreter and
/// spawn it with the script as its operand, exactly as the MSYS/Git Bash
/// runtime does. A shell interpreter (sh/bash/dash/rubash, incl. the
/// `/usr/bin/env sh` launcher shape) answers None — those keep the
/// shell-script path — as does an unresolvable interpreter, whose
/// refusal (`exec_format_refusal`: bad interpreter 126, env 127) runs
/// upstream of every caller. The `should_run_with_shell` gate makes the
/// helper Windows-only in effect: unix never enters it, so the kernel
/// keeps owning `#!` there.
pub(crate) fn foreign_shebang_interpreter<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> Option<(PathBuf, Vec<String>)> {
    if !should_run_with_shell(program) {
        return None;
    }
    let line = read_shebang_line(program)?;
    // getinterp (execute_cmd.c:5969): skip blanks after `#!`, take one
    // whitespace-delimited word; execute_shell_script takes exactly one
    // optional argument word the same way. split_whitespace matches both
    // and the refusal classifier's parse (which also folds a trailing CR,
    // the MSDOS-branch STRINGCHAR behavior, execute_cmd.c:5957-5964).
    let mut words = line.split_whitespace();
    let interp = words.next()?;
    let arg = words.next();
    // An `env` launcher resolves through the FOLLOWING word — the program
    // env would exec — and that target decides the shell/foreign split,
    // the same mailbox exec_format_refusal uses.
    if Path::new(interp)
        .file_name()
        .is_some_and(|base| base == "env")
    {
        return match arg {
            Some(target) if is_shell_interpreter_name(target) => None,
            Some(target) => {
                if let Some(env_program) = find_user_command(interp, env_vars) {
                    let leading = dispatch_prefixed(&env_program, interp, vec![target.to_string()]);
                    Some((env_program, leading))
                } else {
                    // No env binary on this host (native Windows without
                    // an MSYS layer): env's only job here is the PATH
                    // lookup of the target, so spawn the resolved target
                    // directly instead of failing the script.
                    let target_program = find_user_command(target, env_vars)?;
                    let leading = dispatch_prefixed(&target_program, target, vec![]);
                    Some((target_program, leading))
                }
            }
            // A bare `#!/usr/bin/env` hands env the script as its operand.
            None => {
                let env_program = find_user_command(interp, env_vars)?;
                let leading = dispatch_prefixed(&env_program, interp, vec![]);
                Some((env_program, leading))
            }
        };
    }
    if is_shell_interpreter_name(interp) {
        return None;
    }
    let resolved = find_user_command(interp, env_vars)?;
    let leading: Vec<String> = arg.into_iter().map(|word| word.to_string()).collect();
    let leading = dispatch_prefixed(&resolved, interp, leading);
    Some((resolved, leading))
}

/// rubash#3415: build the spawn of a foreign `#!` interpreter for
/// `program`: `[interpreter] [leading args] [script-as-invoked] [args...]`,
/// the argv execute_shell_script (execute_cmd.c:6001-6043) composes —
/// interpreter, one optional argument, then the script name. The second
/// tuple member is false: this is a native child spawn, not a shell
/// wrap, so the caller's spawn machinery must not treat the script as a
/// shell child. None when no foreign interpreter applies; the caller
/// then keeps today's shell path. The signal reset is the caller's, as
/// with shell_wrapped_command.
pub(crate) fn shebang_interpreter_command<S: BuildHasher>(
    program: &Path,
    zero_word: &str,
    args: &[String],
    env_vars: &HashMap<String, String, S>,
) -> Option<(Command, bool)> {
    let (interpreter, leading) = foreign_shebang_interpreter(program, env_vars)?;
    let mut command = Command::new(interpreter);
    command.args(&leading);
    command.arg(zero_word);
    push_external_args(&mut command, args);
    Some((command, false))
}

pub(in crate::executor::path) fn is_winuxcmd_dispatcher(path: &Path) -> bool {
    cfg!(windows)
        && path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.eq_ignore_ascii_case("winuxcmd"))
}

/// Option B argv-dialect escape hatch (niubash#124(b), MSYS per-child
/// dialect model). Unset or any value other than `legacy` runs the Option B
/// contract; `legacy` restores the pre-Option-B behavior (POSIX-aware
/// children translated like natives + existence-gated half-translation) so
/// a field regression can be reverted from the environment without a
/// rebuild. Read from the shell env so `export` toggles it mid-session.
pub(in crate::executor::path) fn argv_dialect_legacy<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> bool {
    env_vars
        .get("__RUBASH_ARGV_DIALECT")
        .is_some_and(|value| value.eq_ignore_ascii_case("legacy"))
}

/// unixwin/rubash#592: the argv indices of a child's arguments
/// that are DATA by the tool's own grammar — pattern/script/program text
/// whose bytes must cross the boundary verbatim (invariant C, niubash#62:
/// the shell cannot separate `ls /d/` from `grep -F "/h/"` by shape). Two
/// data classes:
///
/// - grammar data primaries (the engine-side twin of the niubash host's
///   `winuxcmd_path_translation_mask`, same tool set): grep/sed/awk put
///   their pattern/script/program in the first positional operand and find
///   consumes pattern-primary values (`-name`, `-path`, `-regex`, ...);
/// - filesystem-blind string transforms: basename/dirname never touch the
///   path they take (GNU dirname.c/basename.c are pure string surgery, no
///   stat), so their operands are display text — translating them would
///   corrupt the GNU string contract (`dirname /a/b/c.txt` must print
///   `/a/b`, issue71) while buying nothing: there is no FS boundary for
///   the translation to serve.
///
/// Everything else in the argv is a candidate operand and translates
/// through the native funnel like any native child's argv.
///
/// Only these: the mask is a grammar exemption, not a path heuristic —
/// widening it by command name would reintroduce the per-name-list argv
/// split niubash#164 retired (niubash#164: "要么都翻、要么都不翻").
#[cfg(windows)]
pub(in crate::executor::path) fn argv_data_primary_positions(
    command_name: Option<&str>,
    args: &[String],
) -> std::collections::HashSet<usize> {
    let Some(command_name) = command_name else {
        return std::collections::HashSet::new();
    };
    let normalized = command_name.replace('\\', "/");
    let base = normalized.rsplit('/').next().unwrap_or(&normalized);
    let base = base
        .strip_suffix(".exe")
        .unwrap_or(base)
        .to_ascii_lowercase();
    let mut masked = std::collections::HashSet::new();
    match base.as_str() {
        "grep" => mask_first_positional_data(
            args,
            &mut masked,
            &["-e", "--regexp"],
            &["-f", "--file"],
            &[
                "-m",
                "--max-count",
                "-A",
                "--after-context",
                "-B",
                "--before-context",
                "-C",
                "--context",
                "-d",
                "--devices",
                "-D",
                "--directories",
            ],
        ),
        "sed" => mask_first_positional_data(
            args,
            &mut masked,
            &["-e", "--expression"],
            &["-f", "--file"],
            &[],
        ),
        "awk" => mask_first_positional_data(args, &mut masked, &[], &["-f", "--file"], &[]),
        "find" => mask_find_pattern_primaries(args, &mut masked),
        // basename NAME [SUFFIX]: both positionals are display text.
        "basename" | "dirname" => mask_all_positionals(args, &mut masked),
        _ => {}
    }
    masked
}

/// Masks every non-switch word: for filesystem-blind string tools
/// (basename/dirname) each positional — name and SUFFIX alike — is data.
#[cfg(windows)]
pub(in crate::executor::path) fn mask_all_positionals(
    args: &[String],
    masked: &mut std::collections::HashSet<usize>,
) {
    for (index, arg) in args.iter().enumerate() {
        if !(arg.len() > 1 && arg.starts_with('-')) {
            masked.insert(index);
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor::path) fn short_option_char(opts: &[&str]) -> Option<char> {
    opts.iter().find_map(|opt| {
        let bytes = opt.as_bytes();
        if bytes.len() == 2 && bytes[0] == b'-' && bytes[1].is_ascii_alphabetic() {
            Some(bytes[1] as char)
        } else {
            None
        }
    })
}

/// Marks the first positional operand of a pattern/script command as
/// non-translatable. `pattern_opts` consume a separate pattern value (and
/// that value is masked too — `grep -e PAT`), `file_opts` consume a
/// separate file operand (a real path — its value translates, and the
/// first positional becomes a file), and `value_opts` consume a numeric or
/// action value; attached `--opt=value` and `-oVALUE` clusters carry the
/// value in the same token and only gate the positional operand. Word
/// indices are argv positions (the shell words after the command name —
/// the funnel's `args` slice).
#[cfg(windows)]
pub(in crate::executor::path) fn mask_first_positional_data(
    args: &[String],
    masked: &mut std::collections::HashSet<usize>,
    pattern_opts: &[&str],
    file_opts: &[&str],
    value_opts: &[&str],
) {
    let pattern_short = short_option_char(pattern_opts);
    let file_short = short_option_char(file_opts);

    let mut pattern_via_option = false;
    let mut after_dashdash = false;
    let mut first_positional: Option<usize> = None;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if !after_dashdash && arg == "--" {
            after_dashdash = true;
            i += 1;
            continue;
        }
        let is_option = !after_dashdash && arg.starts_with('-') && arg.len() > 1;

        if is_option {
            if pattern_opts.contains(&arg) {
                pattern_via_option = true;
                // The pattern value itself is data (grep -e PAT, sed -e EX).
                if i + 1 < args.len() {
                    masked.insert(i + 1);
                }
                i += 2;
                continue;
            }
            if file_opts.contains(&arg) {
                // -f script means the pattern/script came via an option, so
                // the first positional is a real file operand (translates).
                pattern_via_option = true;
                i += 2;
                continue;
            }
            if value_opts.contains(&arg) {
                i += 2;
                continue;
            }
            if let Some(name) = arg
                .strip_prefix("--")
                .and_then(|rest| rest.split('=').next())
            {
                let long = format!("--{name}");
                if pattern_opts.contains(&long.as_str()) || file_opts.contains(&long.as_str()) {
                    pattern_via_option = true;
                }
            } else if let Some(cluster) = arg.strip_prefix('-') {
                if let Some(first) = cluster.chars().next() {
                    if Some(first) == pattern_short || Some(first) == file_short {
                        pattern_via_option = true;
                    }
                }
            }
        } else if first_positional.is_none() {
            first_positional = Some(i);
        }
        i += 1;
    }

    if !pattern_via_option {
        if let Some(index) = first_positional {
            masked.insert(index);
        }
    }
}

/// Marks find pattern-primary values (`-name`, `-path`, `-regex`, ...) as
/// non-translatable. Leading non-option operands are starting paths and
/// stay translatable (unixwin/WinuxCmd#1170: the start operand is the path
/// position `find` itself cannot resolve in POSIX form).
#[cfg(windows)]
pub(in crate::executor::path) fn mask_find_pattern_primaries(
    args: &[String],
    masked: &mut std::collections::HashSet<usize>,
) {
    const PATTERN_PRIMARIES: &[&str] = &[
        "-name",
        "-path",
        "-regex",
        "-iregex",
        "-ipath",
        "-lname",
        "-wholename",
        "-ilname",
        "-iwholename",
    ];
    let mut in_expression = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if !in_expression && (arg.starts_with('-') || matches!(arg, "!" | "(" | ")")) {
            in_expression = true;
        }
        if in_expression && PATTERN_PRIMARIES.contains(&arg) {
            if i + 1 < args.len() {
                masked.insert(i + 1);
            }
            i += 2;
            continue;
        }
        i += 1;
    }
}

/// Case-insensitive component prefix test for Windows paths. `starts_with`
/// on PathBuf is byte-sensitive, and WINUXCMD_HOME / dispatcher roots are
/// host-provided strings whose case need not match the resolved program
/// path (e.g. `c:\tools\...` vs `C:\Tools\...`).
#[cfg(windows)]
pub(in crate::executor::path) fn path_starts_with_ignore_case(path: &Path, prefix: &Path) -> bool {
    let path_parts: Vec<String> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    let prefix_parts: Vec<String> = prefix
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    if prefix_parts.is_empty() {
        return false;
    }
    path_parts.len() >= prefix_parts.len() && path_parts[..prefix_parts.len()] == prefix_parts[..]
}

/// Memoized WinuxCmd-tree marker probe. For an already-resolved program
/// path, derive the candidate installation root
/// (`winuxcmd_installation_root_from_path`: `usr/bin` and flat layouts) and
/// confirm it with the `winuxcmd.exe` marker. This classifies a program's
/// dialect from its OWN tree, so a WinuxCmd installation reached through
/// PATH without env configuration (multi-install hosts) is still detected.
/// It does not select a dispatcher — that stays env-configured only (see
/// `find_winuxcmd_dispatcher`).
#[cfg(windows)]
pub(in crate::executor::path) fn under_winuxcmd_tree(program: &Path) -> bool {
    use std::sync::Mutex;
    static CACHE: std::sync::OnceLock<Mutex<std::collections::HashMap<String, bool>>> =
        std::sync::OnceLock::new();
    // Normalize separators and case into a flat cache key; the probe result
    // depends only on the path (the marker files are installation layout,
    // not configuration).
    let key = program.to_string_lossy().replace('/', "\\").to_lowercase();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(cached) = guard.get(&key) {
            return *cached;
        }
    }
    let root = winuxcmd_installation_root_from_path(program);
    let hit = root.join("usr").join("bin").join("winuxcmd.exe").is_file()
        || root.join("winuxcmd.exe").is_file();
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, hit);
    }
    hit
}

/// Namespace bridges: programs whose argv is by design interpreted inside
/// another filesystem namespace — `wsl` hands its words to a Linux guest,
/// the OpenSSH client family (`ssh`/`scp`/`sftp`) hands its words to a
/// remote host, and `mosh` belongs with `ssh`: its trailing command
/// words are words for the remote host too (rubash#4747). A path
/// spelling in such an argv names a file in THAT
/// namespace, so the spawn-boundary translation funnel must not touch any
/// word of it (pathmatrix section 7 item 1; final ruling 2026-10-27 item
/// (a)). The pre-exclusion funnel classified bridges as native and rewrote
/// them: `ssh host cat /var/log/x` left with an enclave-prefixed local
/// path and `wsl ... /home/user/...` went through the home map (section 3
/// bridge cells, in-loop evidence). Membership is the platform's fixed
/// bridge set, judged on the resolved program's stem — the same kind of
/// child-class axis as `posix_aware_child` below, not a word-level guard
/// and not an open-ended per-tool list: a program joins this class by the
/// platform property of being a namespace bridge, never by a bug report
/// about an individual tool.
#[cfg(windows)]
pub(in crate::executor::path) fn is_namespace_bridge_program(program: &Path) -> bool {
    let stem = program
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(stem.as_str(), "wsl" | "ssh" | "scp" | "sftp" | "mosh")
}

/// Option B (niubash#124(b), the MSYS per-child dialect model): whether a
/// resolved program is POSIX-aware — its own runtime resolves verbatim
/// POSIX argv (`/d/...`, `/tmp/...`, `/dev/...`). GNU never rewrites argv
/// (execute_cmd.c:6119-6127 shell_execve: `execve (command, args, env)`),
/// so such children must receive the shell word bytes verbatim and own
/// path resolution themselves.
///
/// Two routes:
/// 1. the winuxcmd dispatcher itself (`winuxcmd.exe`);
/// 2. an applet hardlink of that same file under a known WinuxCmd root
///    (WINUXCMD_HOME / the dispatcher's tree / the per-tree marker probe).
///
/// The second route used to be "any executable under the tree". That was
/// true while the tree only held coreutils hardlinks of winuxcmd.exe
/// (niubash#346: they own the shell-tree layer). Since 1.4.0 the same
/// directory also ships third-party flat packages (rg / bat / fd / git /
/// ...) and winuxcmd-shim forwarders: they have no POSIX path layer, so
/// handing them a verbatim `/tmp/f` or `/mnt/c/...` is a silent ENOENT
/// (or fd's silent empty result). Those members now classify as native
/// and take the engine translation funnel.
#[cfg(windows)]
pub(in crate::executor::path) fn posix_aware_child<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    if is_winuxcmd_dispatcher(program) {
        return true;
    }
    is_winuxcmd_applet(program, env_vars)
}

/// rubash#2225: whether a resolved external program bridges #1903
/// fifo-marker files when it opens an argv operand path — i.e. its file
/// layer calls `open_fifo_read_handle` on a `!<fifo>` marker and reads
/// the live named pipe behind it instead of the 7 marker bytes. That
/// code lives in the WinuxCmd multicall runtime (file_io.cppm), so the
/// aware class is exactly the programs whose binary IS that runtime:
/// the dispatcher itself, or an applet hardlink of it under a WinuxCmd
/// root — the same identity class `posix_aware_child` routes by, kept
/// as a separate predicate because the two contracts can drift apart
/// (argv dialect vs file-open bridging) and each must be tunable on its
/// own evidence.
///
/// Membership under a WinuxCmd tree is NOT sufficient: since 1.4.0 the
/// tree also ships third-party flat packages (rg / bat / fd / git ...)
/// and shim forwarders, which contain no WinuxCmd runtime and read a
/// marker path as plain bytes (the niubash#346 D6 refinement, recorded
/// on `is_winuxcmd_applet`). Anything outside this class — an unknown
/// program, a plain copy of an applet, a System32 tool — must be
/// treated as not aware: the caller falls back to byte-correct
/// delivery, so every miss costs streaming, never bytes.
#[cfg(windows)]
pub(in crate::executor) fn winuxcmd_fifo_marker_aware<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    if is_winuxcmd_dispatcher(program) {
        return true;
    }
    is_winuxcmd_applet(program, env_vars)
}

/// niubash#346 refined (D6): whether `program` is a hardlink of the tree's
/// `winuxcmd.exe` — the only class that owns the shell-tree layer. Path
/// membership under a WinuxCmd root is necessary but not sufficient: a
/// separate file in the same directory (rg, bat, fd, shim) is native.
#[cfg(windows)]
pub(in crate::executor::path) fn is_winuxcmd_applet<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let under_tree = if let Some(home) = env_vars
        .get("WINUXCMD_HOME")
        .filter(|value| !value.is_empty())
    {
        path_starts_with_ignore_case(program, Path::new(home))
    } else if let Some(dispatcher) = find_winuxcmd_dispatcher(env_vars) {
        let root = winuxcmd_installation_root_from_path(&dispatcher);
        path_starts_with_ignore_case(program, &root)
    } else {
        under_winuxcmd_tree(program)
    };
    if !under_tree {
        return false;
    }
    let root = winuxcmd_installation_root_from_path(program);
    let dispatcher = {
        let nested = root.join("usr").join("bin").join("winuxcmd.exe");
        if nested.is_file() {
            nested
        } else {
            root.join("winuxcmd.exe")
        }
    };
    if !dispatcher.is_file() || !program.is_file() {
        return false;
    }
    same_windows_file(program, &dispatcher)
}

/// Windows file identity for hardlink detection: (volume serial, file
/// index). Same pair as `builtins/test.rs` `file_identity` for `[ f -ef g ]`.
#[cfg(windows)]
pub(crate) fn file_identity(path: &Path) -> Option<(u32, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // DesiredAccess 0 queries metadata without requiring data access;
    // FILE_FLAG_BACKUP_SEMANTICS lets directories resolve an identity too.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(handle, &mut info) };
    unsafe {
        CloseHandle(handle);
    }
    (ok != 0).then(|| {
        (
            info.dwVolumeSerialNumber,
            ((info.nFileIndexHigh as u64) << 32) | u64::from(info.nFileIndexLow),
        )
    })
}

#[cfg(windows)]
pub(in crate::executor::path) fn same_windows_file(left: &Path, right: &Path) -> bool {
    match (file_identity(left), file_identity(right)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

#[cfg(windows)]
pub(in crate::executor::path) fn find_winuxcmd_dispatcher<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    // Neutral names first; WINUXCMD/WINUXCMD_PATH are pre-rename
    // compatibility fallbacks (remove once hosts stop exporting them).
    for name in [
        "COREUTILS_PATH",
        "SHELL_COREUTILS_DIR",
        "WINUXCMD",
        "WINUXCMD_PATH",
    ] {
        if let Some(value) = env_vars.get(name) {
            let candidate = shell_path_to_windows(value, env_vars);
            if let Some(found) = executable_candidate(&candidate, env_vars) {
                return Some(found);
            }
        }
    }

    // Winuxsh owns WinuxCmd selection. Rubash must not guess a dispatcher from
    // PATH because a process can contain command links from a different
    // WinuxCmd installation. Embedders may still provide an explicit path via
    // WINUXCMD_PATH/WINUXCMD or `Executor::set_winuxcmd_path`.
    None
}

#[cfg(windows)]
pub(in crate::executor::path) fn winuxcmd_has_command<S: BuildHasher>(
    dispatcher: &Path,
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let mut command = Command::new(dispatcher);
    command.arg("help").arg(name);
    for key in ["SystemRoot", "WINDIR", "ComSpec"] {
        if let Some(value) = env_vars.get(key) {
            command.env(key, value);
        }
    }
    suppress_orphan_console(&mut command);
    crate::fault_injection::spawn_command(
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped()),
    )
    .inspect(|child| adopt_orphan_console(child.id()))
    .and_then(|child| child.wait_with_output())
    .is_ok_and(|output| output.status.success())
}

/// rubash#159: `winuxcmd help NAME` probe memo. Each uncached probe is a
/// child process (tens of milliseconds) and every PATH miss reaches it
/// once per unique name. GNU has no analogue (findcmd.c:623
/// find_user_command_in_path is a pure stat walk), so this is purely a
/// Windows dispatcher concern: outcomes are remembered per dispatch name
/// for the life of the env fingerprint, which covers the WINUXCMD*/
/// COREUTILS_PATH variables that select the dispatcher itself.
#[cfg(windows)]
pub(in crate::executor::path) fn winuxcmd_has_command_cached<S: BuildHasher>(
    dispatcher: &Path,
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let scope = session_scope(env_vars);
    let fingerprint = command_lookup_fingerprint(env_vars);
    {
        let mut stores = command_lookup_stores();
        let cache = session_lookup_slice(&mut stores, &scope);
        if cache.fingerprint != fingerprint {
            cache.reset(fingerprint.clone());
        } else if let Some(cached) = cache.probes.get(name) {
            return *cached;
        }
    }
    let probed = winuxcmd_has_command(dispatcher, name, env_vars);
    let mut stores = command_lookup_stores();
    let cache = session_lookup_slice(&mut stores, &scope);
    if cache.fingerprint != fingerprint {
        cache.reset(fingerprint);
    }
    if cache.probes.len() >= 4096 {
        cache.probes.clear();
    }
    cache.probes.insert(name.to_string(), probed);
    probed
}

#[cfg(windows)]
pub(in crate::executor::path) fn find_winuxcmd_absolute_command<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    let command_name = logical_bin_command_name(name)?;
    let dispatcher = find_winuxcmd_dispatcher(env_vars)?;
    winuxcmd_has_command_cached(&dispatcher, &command_name, env_vars).then_some(dispatcher)
}
