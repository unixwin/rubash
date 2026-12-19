#[allow(unused_imports)]
use super::shell_root_map::*;
use super::windows_argv::*;
use super::*;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::Command;

#[allow(dead_code)]
pub fn external_command_for_program<S: BuildHasher>(
    program: &Path,
    args: &[String],
    env_vars: &HashMap<String, String, S>,
) -> (Command, bool) {
    external_command_for_named_program(program, None, args, env_vars, false)
}

/// Append already-expanded arguments to a child command line.
///
/// GNU shell_execve (execute_cmd.c:6139+) hands execve the word list that
/// expand_word_internal produced, so a quoted wildcard reaches the child
/// literally and nothing ever expands it again. Two Windows child families
/// instead re-expand *unquoted* command-line arguments at their runtime
/// boundary:
///
/// - CRT wildcard expansion (any child compiled with setargv): `ls "*.txt"`
///   reached the child as a bare `*.txt` token and was globbed a second time
///   (niubash#119, rubash-side of #83) — wildcard-bearing args are quoted for
///   every child.
/// - MSYS2/cygwin-hosted children (Git-for-Windows `usr/bin` tools et al.)
///   rebuild argv from the command line and run shell-like expansion on
///   unquoted tokens: probe 2026-10-02 against Git GNU sed 4.9 spawned
///   natively — `s/n/${S}/` reached sed as `s/n/$S/`, `s/n/{S}/` as
///   `s/n/S/`, `s/n/\n/` as `s/n/<newline>/`, `s/n/\t/` as `s/n/<tab>/`.
///   A single-quoted sed program inside `$( )` therefore lost its
///   backslashes and `${...}` braces before exec (rubash#417 — hawaii50's
///   `sed -e :a -e '$!N;s/\n/${SEP}/;ta'` joined lines with `$SEP`), so for
///   those children any argument carrying a byte of the MSYS expansion
///   grammar (`\` escape, `$`, braces, `~`, backtick, quote) is quoted too.
///
/// A double-quoted argument decodes to the same string under
/// CommandLineToArgvW, and the quoting is gated on the child actually being
/// MSYS-hosted (its program directory ships the POSIX runtime DLL), so
/// native children keep the exact unquoted command line the argv-dialect
/// contracts pin (niubash#124(b): path parameters never arrive quoted).
pub(super) fn push_external_args(command: &mut Command, args: &[String]) {
    #[cfg(windows)]
    let posix_runtime_hosted = windows_program_is_posix_runtime_hosted(command);
    for arg in args {
        #[cfg(windows)]
        {
            if arg.contains(['*', '?', '[']) {
                command.raw_arg(windows_quoted_wildcard_arg(arg));
                continue;
            }
            if posix_runtime_hosted && arg.contains(['\\', '$', '{', '}', '~', '`', '\'']) {
                command.raw_arg(windows_quoted_wildcard_arg(arg));
                continue;
            }
        }
        command.arg(arg);
    }
}

/// Whether the child program is hosted by an MSYS2/cygwin POSIX runtime —
/// i.e. it will rebuild its argv from the Windows command line and re-expand
/// unquoted tokens. Detected by the runtime DLL shipping beside the program
/// (msys-2.0.dll for MSYS2/Git-for-Windows `usr/bin`, cygwin1.dll for
/// Cygwin); a failed lookup classifies the child as native, which keeps the
/// historical unquoted command line.
#[cfg(windows)]
pub(super) fn windows_program_is_posix_runtime_hosted(command: &Command) -> bool {
    let program = command.get_program();
    program_dir_hosts_posix_runtime(std::path::Path::new(program))
}

/// Whether a program at `program` is hosted by an MSYS2/Cygwin POSIX
/// runtime, detected by the runtime DLL shipping beside it — the
/// path-shaped form of [`windows_program_is_posix_runtime_hosted`] for
/// consumers that classify a child before a `Command` exists (the
/// rubash#1905 operand policy in `proc_operands`). A failed lookup
/// classifies the program as native.
#[cfg(windows)]
pub(in crate::executor) fn program_dir_hosts_posix_runtime(program: &Path) -> bool {
    let Some(directory) = program.parent() else {
        return false;
    };
    ["msys-2.0.dll", "cygwin1.dll"].iter().any(|dll| {
        directory
            .join(dll)
            .metadata()
            .map(|meta| meta.is_file())
            .unwrap_or(false)
    })
}

#[cfg(not(windows))]
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor) fn program_dir_hosts_posix_runtime(_program: &Path) -> bool {
    false
}

/// rubash#1905: whether a child spawned for `program` resolves
/// synthetic /proc spellings through a layer of its own, so the spawn
/// boundary must hand such operands over VERBATIM instead of
/// materializing them (see `executor::proc_operands`). Three classes
/// own a namespace the shell must not rewrite into:
///
/// - namespace bridges (wsl/ssh/scp/sftp): the argv is interpreted in
///   another filesystem namespace entirely (final ruling 2026-10-27
///   item (a), the same axis the translation funnel honors);
/// - MSYS2/Cygwin-runtime-hosted tools: their runtime serves a live
///   /proc of its own (and answers `self` as the reader) — a shell
///   snapshot would replace its format face and strip its self
///   semantics;
/// - scripts a POSIX-layer shell will interpret (`should_run_with_shell`
///   minus the cmd/PowerShell-hosted forms): the interpreter owns the
///   namespace (a rubash respawn carries the simulation itself; a
///   shebang to an MSYS bash carries that runtime's /proc). Batch and
///   PowerShell scripts are excluded from this arm: their hosts are
///   native programs with no /proc layer, so their operands take the
///   materialization like any native child's.
///
/// Everything else — native programs and the WinuxCmd family
/// (`posix_aware_child` means it speaks shell-namespace PATH SPELLINGS;
/// its native_path layer has /dev faces but no /proc) — has no /proc
/// layer and receives materialized operands. Off Windows the question
/// is empty (real procfs serves every child), so the stub answers
/// false and the materialization pass stays inert there.
#[cfg(windows)]
pub(in crate::executor) fn child_resolves_synthetic_proc(program: &Path) -> bool {
    is_namespace_bridge_program(program)
        || program_dir_hosts_posix_runtime(program)
        || (should_run_with_shell(program)
            && !is_windows_batch_file(program)
            && !is_windows_powershell_script(program))
}

#[cfg(not(windows))]
pub(in crate::executor) fn child_resolves_synthetic_proc(_program: &Path) -> bool {
    false
}

/// rubash#1905: the argument positions the operand materialization
/// must leave alone for a given child — the data-primary positions
/// (grep/sed/awk pattern words and kin) when the child is of the
/// WinuxCmd class, exactly the protection the translation funnel
/// applies to that class in `external_command_for_named_program`.
/// Data is not an operand even when it is shaped like a path. For
/// every other child class the dialect already translates
/// path-shaped words wholesale (Option B), so the set is empty.
pub(in crate::executor) fn synthetic_proc_skip_positions<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
    command_name: Option<&str>,
    args: &[String],
) -> std::collections::HashSet<usize> {
    #[cfg(windows)]
    {
        if posix_aware_child(program, env_vars) {
            return argv_data_primary_positions(command_name, args);
        }
    }
    #[cfg(not(windows))]
    let _ = (program, env_vars, command_name, args);
    std::collections::HashSet::new()
}

/// Quote one argument for a Windows command line so the child's argv sees
/// the text literally (no CRT wildcard expansion). Follows the
/// CommandLineToArgvW rules: wrap in double quotes, emit `2n + 1` backslashes
/// before an embedded `"`, and double trailing backslashes before the closing
/// quote. Backslash runs not followed by a quote stay literal.
#[cfg(windows)]
pub(super) fn windows_quoted_wildcard_arg(arg: &str) -> String {
    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
            continue;
        }
        let backslashes_to_emit = if ch == '"' {
            backslashes * 2 + 1
        } else {
            backslashes
        };
        for _ in 0..backslashes_to_emit {
            quoted.push('\\');
        }
        backslashes = 0;
        quoted.push(ch);
    }
    for _ in 0..backslashes {
        quoted.push_str("\\\\");
    }
    quoted.push('"');
    quoted
}

pub fn external_command_for_named_program<S: BuildHasher>(
    program: &Path,
    command_name: Option<&str>,
    args: &[String],
    env_vars: &HashMap<String, String, S>,
    bash_argv0_supplied: bool,
) -> (Command, bool) {
    external_command_for_named_program_with_exec_name(
        program,
        command_name,
        args,
        env_vars,
        bash_argv0_supplied,
        None,
    )
}

/// `exec_name` variant: on unix, when `exec_name` is `Some`, it — not
/// the anchored `program` — is handed to execve as the filename. GNU's
/// find walk builds ONE string (findcmd.c find_in_path_element's
/// sh_makepath join, verbatim PATH element + name) and that string is
/// both what gets executed and what a script child sees as its name
/// (the kernel hands it to the interpreter as the script pathname);
/// rubash anchors a copy for its own probes and parent-side reads,
/// which stay on `program`. Callers derive the name from the single
/// funnel, [`spawn_exec_name`] (rubash#2442): every spawn route that
/// resolves its program from a typed word passes one — plain
/// foreground, pipeline stages, command substitution, the `env`
/// wrapper. The exec builtin passes the funnel's name rebound by
/// full_pathname (see [`spawn_exec_name`]).
pub fn external_command_for_named_program_with_exec_name<S: BuildHasher>(
    program: &Path,
    command_name: Option<&str>,
    args: &[String],
    env_vars: &HashMap<String, String, S>,
    bash_argv0_supplied: bool,
    exec_name: Option<&str>,
) -> (Command, bool) {
    // Native command processors own slash-prefixed switches such as `/C`.
    // Do not reinterpret those switches as paths under Winuxsh's logical
    // shell root; doing so starts cmd.exe without its command string.
    let preserve_native_args = is_windows_command_processor(program);
    // Child-argv byte contract (rubash#141): GNU hands execve the raw word
    // bytes (execute_cmd.c:6139 shell_execve); Windows argv is UTF-16, so an
    // invalid-UTF-8 byte travels as its own code point (WTF-8 style, byte
    // value == code point) instead of the internal PUA marker pair, which
    // ANSI children re-encoded as GBK mojibake.
    let decode_bytes = |arg: String| {
        crate::executor::substitution_metadata::decode_raw_byte_markers_to_byte_chars(&arg)
    };
    // A shell-wrapped child (a `#!/...` script run through another bash)
    // lives in the SAME shell path domain as the caller: GNU's ENOEXEC
    // re-entry (execute_cmd.c:6252) hands the child shell the argv words
    // verbatim, and the child understands `/d/...` shell paths natively.
    // Converting slash-paths to `D:\...` there mixes domains and breaks
    // path arithmetic in the child (`${BATS_TEST_FILENAME##*/}` keeps the
    // whole backslash path, rubash#259 bats-gather-tests). Native .exe
    // children keep the existing Windows-form conversion — they need real
    // Windows operands (sed.exe et al).
    let shell_wrapped = cfg!(windows)
        && !is_windows_powershell_script(program)
        && !is_windows_batch_file(program)
        && should_run_with_shell(program);
    // Option B (niubash#124(b)): a POSIX-aware child (WinuxCmd dispatcher
    // route or a program under a WinuxCmd installation root) resolves the
    // shell's POSIX namespace itself, so it joins the verbatim-argv set:
    // GNU hands execve the raw word bytes (execute_cmd.c:6119-6127
    // shell_execve) and never rewrites arguments, and the child's own
    // POSIX layer owns `/d/...` resolution — exactly the MSYS model, where
    // the runtime inside the child converts paths at its Win32 boundary.
    // Translating for such a child both loses dialect purity and splits
    // one argv into mixed forms when some operands exist and others do not
    // (the pre-Option-B existence-gated half-translation). The
    // `__RUBASH_ARGV_DIALECT=legacy` escape hatch restores the old
    // behavior for field rollback.
    #[cfg(windows)]
    let posix_aware = !argv_dialect_legacy(env_vars) && posix_aware_child(program, env_vars);
    #[cfg(not(windows))]
    let posix_aware = false;
    // Namespace bridges (pathmatrix section 7 item 1; final ruling
    // 2026-10-27 item (a)): a bridge program's argv is by design
    // interpreted inside ANOTHER filesystem namespace — a WSL guest's
    // Linux tree, an SSH remote's tree — so every word crosses verbatim:
    // no virtual-root funnel, no drive-form translation, no /dev/null
    // rewrite. Membership is a semantic class of platform fixtures (see
    // is_namespace_bridge_program), closed by the platform rather than by
    // symptom reports, so this is a child-class axis of the funnel like
    // posix_aware, not a per-tool exception list. The legacy dialect hatch
    // gates the class with the rest of the Option B dialect, so the field
    // rollback restores the pre-exclusion funnel wholesale.
    #[cfg(windows)]
    let namespace_bridge = !argv_dialect_legacy(env_vars) && is_namespace_bridge_program(program);
    // unixwin/rubash#592: drive-form operands (`/d/x`, `/c/...`) translate
    // for the POSIX-aware class too, so the pre-translation is complete
    // across execution context, argument position and target existence. The
    // shape alone cannot tell a path from pattern/script DATA (niubash#62:
    // `ls /d/` and `grep -F "/h/"` are textually identical), and the data
    // primaries are a property of the tool's grammar — the grammar twins of
    // the niubash host mask (winuxcmd_path_translation_mask): grep/sed/awk
    // first positional pattern/script/program text and find's
    // pattern-primary values, plus the filesystem-blind string transforms
    // basename/dirname (GNU dirname.c/basename.c never stat their operand;
    // issue71 pins `dirname /a/b/c.txt` -> `/a/b`). Those indices stay
    // verbatim; every other argv word of a POSIX-aware child takes the
    // native funnel (external_argument_path), exactly like a native
    // child's argv.
    #[cfg(windows)]
    let data_primary_positions = if argv_dialect_legacy(env_vars) {
        std::collections::HashSet::new()
    } else {
        // rubash#2063 (dsh-bash-native patch 0001, SpookyWaste): the set
        // is a property of the tool's grammar, not of the child's path
        // layer, so EVERY child class gets it — until now only the
        // POSIX-aware class computed it, and a native child's
        // pattern/script/program text was rewritten by both funnels
        // below while the bundled toolchain's copies stayed protected.
        // The legacy hatch keeps gating the mask with the rest of the
        // Option B bundle, exactly as the posix_aware gate did. The
        // grammar key is the caller's typed word (every production
        // spawn route hands one in); the one route that hands in no
        // word (external_command_for_program) keys the table on the
        // program's own file stem instead — the grammar belongs to
        // the program that runs.
        let grammar_key =
            command_name.or_else(|| program.file_stem().and_then(|stem| stem.to_str()));
        argv_data_primary_positions(grammar_key, args)
    };
    let native_args = args
        .iter()
        .enumerate()
        .map(|(position, arg)| {
            #[cfg(not(windows))]
            let _ = position;
            // unixwin/niubash#164: a virtual-system-root operand (/usr/bin,
            // /etc/..., /tmp, /home/...) exists only in the shell's root
            // map and NO non-shell child resolves it, so it translates
            // through the same map for every non-coreutils child class
            // BEFORE the per-child dialect branches below. Real drive forms
            // (/d/x, /cygdrive/d/x) join the same every-class translation
            // with rubash#592; /mnt/d/x was already there (#444).
            //
            // unixwin/niubash#346 ("coreutils own the shell tree"): the
            // bundled coreutils (WinuxCmd hardlink applets, `posix_aware`)
            // resolve the shell namespace themselves — WinuxCmd's
            // native_path shell-tree layer mirrors shell_path_to_windows —
            // so they receive these spellings verbatim and skip this funnel.
            // Third-party tree members (rg/bat/fd/shim) are NOT posix_aware
            // and take this funnel (D6). Every other child class (native
            // exes, cmd, MSYS/Cygwin tools) is untouched and still gets the
            // native form. A data-primary word (rubash#2063) is not a path
            // in any child class, so it skips this funnel too.
            #[cfg(windows)]
            if namespace_bridge {
                return arg.clone();
            }
            #[cfg(windows)]
            if !posix_aware && !data_primary_positions.contains(&position) {
                if let Some(translated) =
                    translated_virtual_system_root_argument(arg, shell_wrapped, env_vars)
                {
                    return translated;
                }
            }
            if preserve_native_args || shell_wrapped {
                arg.clone()
            } else if posix_aware {
                #[cfg(windows)]
                {
                    if data_primary_positions.contains(&position) {
                        return arg.clone();
                    }
                    // A shell-tree spelling (virtual root, /mnt/X, bare "/")
                    // is resolved by the coreutils' own shell-tree layer, so
                    // hand it over verbatim.
                    if windows_shell_namespace_argument(arg, env_vars) {
                        return if arg.starts_with("///") {
                            normalize_external_posix_path(arg)
                        } else {
                            arg.clone()
                        };
                    }
                }
                external_argument_path(arg, env_vars)
            } else {
                #[cfg(windows)]
                {
                    // rubash#2063: a data-primary word is not a path,
                    // whatever the child class — it reaches a native
                    // child verbatim, exactly like a POSIX-aware one.
                    if data_primary_positions.contains(&position) {
                        return arg.clone();
                    }
                }
                external_argument_path(arg, env_vars)
            }
        })
        .map(decode_bytes)
        .collect::<Vec<_>>();

    if is_windows_powershell_script(program) {
        let program = cmd_compatible_windows_path(program);
        let mut command = Command::new(windows_powershell_processor(env_vars));
        command
            .arg("-NoProfile")
            .arg("-ExecutionPolicy")
            .arg("Bypass")
            .arg("-File")
            .arg(program);
        command.args(&native_args);
        return (command, false);
    }

    if is_windows_batch_file(program) {
        let program = cmd_compatible_windows_path(program);
        let mut command = Command::new(windows_command_processor());
        command.arg("/D").arg("/C").arg(program);
        command.args(&native_args);
        return (command, false);
    }

    if should_run_with_shell(program) {
        // GNU findcmd.c:395-397 (search_for_command) + execute_cmd.c:
        // 5927-5931 (execute_disk_command): the word handed to
        // shell_execve keeps "the same format that the user used to type
        // it in" when it carries a slash, and a PATH-resolved word is the
        // joined path entry. execute_cmd.c:6252 then passes that word to
        // the ENOEXEC re-entry as the new script's name, so it becomes
        // the child shell's $0 (shell.c:1613 dollar_vars[0]). Recover it
        // from the typed word; the resolved Windows PathBuf would leak a
        // backslash path as $0 instead.
        let zero_word = script_zero_word(program, command_name);
        // rubash#3415: a resolvable non-shell `#!` interpreter is
        // spawned directly (the MSYS model) before the shell wrap
        // below can swallow the script as bash.
        if let Some((mut command, used_shell)) =
            shebang_interpreter_command(program, &zero_word, &native_args, env_vars)
        {
            arm_child_signal_reset(&mut command);
            return (command, used_shell);
        }
        if let Some((mut command, used_shell)) =
            shell_wrapped_command(program, &zero_word, &native_args, env_vars)
        {
            arm_child_signal_reset(&mut command);
            return (command, used_shell);
        }
    }

    // The execve filename: the as-written search join when the caller
    // supplied one (unix only — the name is relative to the session
    // cwd the callers set as the child's working directory), else the
    // anchored program path. Binary children are unaffected in their
    // argv[0] (the arg0 below carries the typed word, as GNU's
    // shell_execve does); the filename is what the kernel hands a
    // script's interpreter as the script name.
    let mut command = match exec_name {
        Some(name) if cfg!(unix) && name.contains('/') => Command::new(name),
        _ => Command::new(program),
    };
    if is_winuxcmd_dispatcher(program) {
        if let Some(command_name) = command_name {
            let dispatch_name = dispatcher_command_name(command_name);
            if !matches!(
                dispatch_name.to_ascii_lowercase().as_str(),
                "winuxcmd" | "winuxcmd.exe"
            ) {
                command.arg(dispatch_name);
            }
        }
    }
    // GNU shell_execve (execute_cmd.c) hands execve the command word
    // exactly as typed for argv[0]; std::process::Command would otherwise
    // substitute the resolved program path. That leaks the full path into
    // the child's $0 for `bash -c`/`sh -c` (overriding even an explicit
    // `exec -a name`, rubash#1227) and into hashed commands invoked by a
    // short name (`hash -p /bin/dash mydash; mydash` -> $0=/bin/dash,
    // rubash#1231). Set argv[0] to the typed word on unix.
    #[cfg(unix)]
    if let Some(name) = command_name {
        use std::os::unix::process::CommandExt;
        command.arg0(name);
    }
    push_external_args(&mut command, &native_args);
    // For `sh -c '...'` without an explicit $0, Bash sets $0 to the shell
    // name (e.g. "/bin/sh" for `/bin/sh -c 'echo $0'`). WinuxCmd's sh.exe
    // defaults to "niu" in that case, so inject the logical name as $0
    // (histexp.tests: `!2` expands to `/bin/sh -c 'echo this is $0'` and
    // expects "this is /bin/sh"). On unix the argv[0] set above already
    // carries the name and the child derives $0 from it; appending the
    // name as an extra operand there would shadow an explicit
    // `exec -a` argv[0] (rubash#1227), so the append is Windows-only.
    //
    // The injected word is an explicit $0 operand to the child
    // (shell.c:523-528), and an explicit operand outranks the child's
    // set_argv0 import (variables.c:1547-1555): when a BASH_ARGV0 value
    // actually crosses the boundary — exported, or a prefix assignment
    // (the tempenv apply marks those exported for the command) — GNU
    // children adopt it as $0, so the injection must also stand down
    // where it does happen (Windows) or it clobbers the import with the
    // command word (rubash#1338: `BASH_ARGV0=hi bash -c 'echo $0
    // $BASH_ARGV0'` printed the resolved bash path twice). The caller
    // computes supplied-ness (bash_argv0_env_supplied): the exported
    // marks live in the VarTable flag sets, not in this map.
    if let Some(name) = command_name {
        let lower = name.replace('\\', "/").to_ascii_lowercase();
        let is_sh =
            lower == "sh" || lower == "bash" || lower.ends_with("/sh") || lower.ends_with("/bash");
        if !cfg!(unix)
            && is_sh
            && native_args.len() == 2
            && native_args[0] == "-c"
            && !bash_argv0_supplied
        {
            command.arg(name);
        }
    }
    arm_child_signal_reset(&mut command);
    (command, false)
}

/// rubash#1580: every external child is born with GNU's signal
/// environment — execute_cmd.c:4224 runs trap.c:1489
/// restore_original_signals between fork and exec, which returns each
/// signal's disposition to its shell-entry value AND leaves the signal
/// mask unblocked. The spawn sites that remembered to install
/// `child_pre_exec_reset` themselves (external_inner's spawn, the exec
/// builtin) got both halves; the pipeline spawners, which build their
/// members through this funnel, never installed it, so their children
/// inherited the SIGPIPE block the executor holds around pipeline
/// execution (rubash#1333's guard) — members then survived writes to a
/// closed pipe, exited 1 on EPIPE with their diagnostics leaked, and
/// PIPESTATUS recorded 1 where GNU's kernel-killed member reports 141.
/// Installing the reset here, at the single birth funnel, gives every
/// funnel-born child the same environment; sites that also install it
/// run the same idempotent reset twice (unblock + disposition store
/// from the same entry statics), which is a no-op the second time.
pub(super) fn arm_child_signal_reset(command: &mut Command) {
    #[cfg(unix)]
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(crate::signals::child_pre_exec_reset);
    }
    #[cfg(not(unix))]
    let _ = command;
}

/// niubash#379, grandchild level: a console-less rubash (agent/CI/git-hook
/// spawn — e.g. the `bash.exe` forwarder's DETACHED_PROCESS child) has no
/// console for a console-subsystem child to inherit, so a plain
/// CreateProcess makes Windows allocate a *visible* console window for that
/// child — one flash per external command. CREATE_NO_WINDOW gives the child
/// a hidden console instead: functionally identical to the inherited hidden
/// console the pre-DETACHED layout delivered, and harmless for GUI children
/// (the flag is ignored outside the console subsystem).
///
/// The gate is GetConsoleCP()==0 — "this process is attached to no console".
/// GetConsoleWindow() is NOT a usable gate: it returns NULL under ConPTY,
/// which would tax every Windows Terminal spawn with a needless hidden
/// console and detach the child from the pseudoconsole. stdio is_terminal()
/// is no gate either: `cmd > out` in a real terminal must still let the
/// child inherit the real console.
pub(crate) fn suppress_orphan_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::GetConsoleCP;

        // CREATE_NO_WINDOW = 0x08000000 (WinBase.h)
        if unsafe { GetConsoleCP() } == 0 && !try_alloc_hidden_console() {
            command.creation_flags(0x0800_0000);
        }
    }
    #[cfg(not(windows))]
    let _ = command;
}

#[cfg(windows)]
pub(crate) fn orphan_console_creation_flags() -> u32 {
    use windows_sys::Win32::System::Console::GetConsoleCP;

    if unsafe { GetConsoleCP() } == 0 && !try_alloc_hidden_console() {
        0x0800_0000
    } else {
        0
    }
}

#[cfg(windows)]
pub(super) unsafe fn preserve_std_handles<F: FnOnce() -> bool>(f: F) -> bool {
    type Handle = *mut core::ffi::c_void;
    const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const STD_ERROR_HANDLE: u32 = (-12i32) as u32;
    const INVALID_HANDLE_VALUE: Handle = (-1isize) as Handle;

    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    use windows_sys::Win32::Storage::FileSystem::GetFileType;
    use windows_sys::Win32::System::Console::{GetStdHandle, SetStdHandle};

    unsafe fn live_std_handle(id: u32) -> Option<Handle> {
        let h = GetStdHandle(id);
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            return None;
        }
        SetLastError(0);
        if GetFileType(h) == 0 && GetLastError() != 0 {
            return None;
        }
        Some(h)
    }

    let stdin = live_std_handle(STD_INPUT_HANDLE);
    let stdout = live_std_handle(STD_OUTPUT_HANDLE);
    let stderr = live_std_handle(STD_ERROR_HANDLE);
    let ok = f();
    if ok {
        if let Some(h) = stdin {
            let _ = SetStdHandle(STD_INPUT_HANDLE, h);
        }
        if let Some(h) = stdout {
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, h);
        }
        if let Some(h) = stderr {
            let _ = SetStdHandle(STD_ERROR_HANDLE, h);
        }
    }
    ok
}

/// Fast path on Windows 11 24H2+ / Server 2025: allocate a windowless console
/// in-process via `AllocConsoleWithOptions(ALLOC_CONSOLE_MODE_NO_WINDOW)` so
/// the shell owns the hidden console before the first child even spawns.
#[cfg(windows)]
// b"...\0" byte literals match the `*const u8` form windows_sys declares the
// Win32 ANSI-string parameters with; `c"..."` would need an i8 pointer cast.
#[allow(clippy::manual_c_str_literals)]
pub(super) fn try_alloc_hidden_console() -> bool {
    #[repr(C)]
    struct AllocConsoleOptions {
        mode: i32,
        use_show_window: i32,
        show_window: u16,
    }
    type AllocConsoleWithOptionsFn =
        unsafe extern "system" fn(*const AllocConsoleOptions, *mut i32) -> i32;

    use windows_sys::Win32::System::Console::GetConsoleCP;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};

    const ALLOC_CONSOLE_MODE_NO_WINDOW: i32 = 2;

    unsafe {
        let module = GetModuleHandleA(b"kernelbase.dll\0".as_ptr());
        if module.is_null() {
            return false;
        }
        let Some(proc) = GetProcAddress(module, b"AllocConsoleWithOptions\0".as_ptr()) else {
            return false;
        };
        let func: AllocConsoleWithOptionsFn = core::mem::transmute(proc);
        preserve_std_handles(|| {
            let options = AllocConsoleOptions {
                mode: ALLOC_CONSOLE_MODE_NO_WINDOW,
                use_show_window: 0,
                show_window: 0,
            };
            let mut result = 0i32;
            func(&options, &mut result) >= 0 && GetConsoleCP() != 0
        })
    }
}

/// niubash#462: claim the first child's hidden CREATE_NO_WINDOW console for
/// the shell session on Windows builds without `AllocConsoleWithOptions`, so
/// subsequent external spawns inherit it for free instead of paying ~22 ms
/// per child spawn.
pub(crate) fn adopt_orphan_console(child_pid: u32) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::GetLastError;
        use windows_sys::Win32::System::Console::{AttachConsole, GetConsoleCP};
        use windows_sys::Win32::System::Threading::SwitchToThread;

        if GetConsoleCP() != 0 {
            return;
        }
        // On Windows 8+ (ConDrv), a CREATE_NO_WINDOW child connects its
        // hidden conhost.exe inside kernelbase.dll!DllMain during loader
        // startup (~15-25 ms after CreateProcessW returns). Before that point
        // AttachConsole fails with ERROR_INVALID_HANDLE (6) or
        // ERROR_GEN_FAILURE (31); if the child already exited it fails with
        // ERROR_INVALID_PARAMETER (87). Yield without hitting the 15.6 ms OS
        // timer tick so even a fast-exiting child (`hostname.exe`) is caught
        // the instant its console commits.
        const ERROR_INVALID_HANDLE: u32 = 6;
        const ERROR_GEN_FAILURE: u32 = 31;
        preserve_std_handles(|| {
            let start = std::time::Instant::now();
            let spin_limit = std::time::Duration::from_millis(30);
            let gen_failure_limit = std::time::Duration::from_millis(250);
            let invalid_handle_limit = std::time::Duration::from_millis(500);
            loop {
                if AttachConsole(child_pid) != 0 {
                    return true;
                }
                let err = GetLastError();
                let elapsed = start.elapsed();
                let keep_waiting = (err == ERROR_INVALID_HANDLE && elapsed < invalid_handle_limit)
                    || (err == ERROR_GEN_FAILURE && elapsed < gen_failure_limit);
                if !keep_waiting {
                    return false;
                }
                if elapsed < spin_limit {
                    if SwitchToThread() == 0 {
                        std::thread::yield_now();
                    }
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
        });
    }
    #[cfg(not(windows))]
    let _ = child_pid;
}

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
pub(super) fn is_shell_interpreter_name(name: &str) -> bool {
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
pub(super) fn read_shebang_line(program: &Path) -> Option<String> {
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
pub(super) fn dispatch_prefixed(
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

pub(super) fn is_winuxcmd_dispatcher(path: &Path) -> bool {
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
pub(super) fn argv_dialect_legacy<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> bool {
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
pub(super) fn argv_data_primary_positions(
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
pub(super) fn mask_all_positionals(args: &[String], masked: &mut std::collections::HashSet<usize>) {
    for (index, arg) in args.iter().enumerate() {
        if !(arg.len() > 1 && arg.starts_with('-')) {
            masked.insert(index);
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn short_option_char(opts: &[&str]) -> Option<char> {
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
pub(super) fn mask_first_positional_data(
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
pub(super) fn mask_find_pattern_primaries(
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
pub(super) fn path_starts_with_ignore_case(path: &Path, prefix: &Path) -> bool {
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
pub(super) fn under_winuxcmd_tree(program: &Path) -> bool {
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
pub(super) fn is_namespace_bridge_program(program: &Path) -> bool {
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
pub(super) fn posix_aware_child<S: BuildHasher>(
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
pub(super) fn is_winuxcmd_applet<S: BuildHasher>(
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
pub(super) fn same_windows_file(left: &Path, right: &Path) -> bool {
    match (file_identity(left), file_identity(right)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

#[cfg(windows)]
pub(super) fn find_winuxcmd_dispatcher<S: BuildHasher>(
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
pub(super) fn winuxcmd_has_command<S: BuildHasher>(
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
pub(super) fn winuxcmd_has_command_cached<S: BuildHasher>(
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
pub(super) fn find_winuxcmd_absolute_command<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    let command_name = logical_bin_command_name(name)?;
    let dispatcher = find_winuxcmd_dispatcher(env_vars)?;
    winuxcmd_has_command_cached(&dispatcher, &command_name, env_vars).then_some(dispatcher)
}
