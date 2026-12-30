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
        #[cfg(unix)]
        command.arg(crate::executor::substitution_metadata::env_value_to_os_string(arg));
        #[cfg(not(unix))]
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
    // Unix keeps markers until push_external_args can emit native bytes.
    #[cfg(unix)]
    let decode_bytes = std::convert::identity::<String>;
    #[cfg(not(unix))]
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

mod shebang_and_winuxcmd;
#[cfg(windows)]
pub(crate) use shebang_and_winuxcmd::file_identity;
#[cfg(windows)]
pub(in crate::executor) use shebang_and_winuxcmd::winuxcmd_fifo_marker_aware;
#[cfg(windows)]
pub(in crate::executor) use shebang_and_winuxcmd::posix_aware_child;
#[cfg(windows)]
#[allow(unused_imports)]
pub(super) use shebang_and_winuxcmd::{
    argv_data_primary_positions, find_winuxcmd_absolute_command, find_winuxcmd_dispatcher,
    is_namespace_bridge_program, is_winuxcmd_applet, mask_all_positionals,
    mask_find_pattern_primaries, mask_first_positional_data, path_starts_with_ignore_case,
    same_windows_file, under_winuxcmd_tree, winuxcmd_has_command,
    winuxcmd_has_command_cached,
};
#[allow(unused_imports)]
pub(super) use shebang_and_winuxcmd::{
    argv_dialect_legacy, dispatch_prefixed, is_shell_interpreter_name, is_winuxcmd_dispatcher,
    read_shebang_line, short_option_char,
};
pub(crate) use shebang_and_winuxcmd::{foreign_shebang_interpreter, shebang_interpreter_command};
pub use shebang_and_winuxcmd::{script_zero_word, shell_wrapped_command};
