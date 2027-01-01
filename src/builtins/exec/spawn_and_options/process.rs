use super::super::*;
use super::{exec_target_word, full_pathname};

/// rubash#3310: whether the exec builtin runs inside a `( )`
/// subshell — GNU builtins/exec.def:200 skips the SHLVL decrement
/// there (SUBSHELL_PAREN). Rubash carries no SUBSHELL_PAREN bit;
/// the latch set at every `( )` region entry (ast_exec flat region,
/// compound_exec scoped subshell, the comsub body's stripped `( )`
/// group) is subshell_login_cleared — a plain `$( )` body leaves it
/// clear, and a respawned child (background `&`, procsub) starts
/// from a fresh executor with it clear, so the latch tracks the
/// paren boundary for the shapes the builtin can observe. Known gap:
/// a pipeline element also sets the latch (pipeline_exec.rs), while
/// GNU decrements there (SUBSHELL_FORK/SUBSHELL_PIPE, no PAREN) —
/// that face is left for a follow-up with a real stage marker, not
/// an fd-shape heuristic.
pub(in crate::builtins::exec) fn in_subshell_paren(
    executor: Option<&crate::executor::Executor>,
) -> bool {
    executor
        .map(|exec| exec.shell_state.subshell_login_cleared.get())
        .unwrap_or(false)
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(in crate::builtins::exec) fn external_exec_process(
    program: &std::path::Path,
    command_name: &str,
    operands: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    clean_env: bool,
    argv0: Option<&str>,
    cwd: &std::path::Path,
    cwd_stamp: crate::executor::ChildCwdStamp,
    in_subshell_paren: bool,
) -> Command {
    // GNU builtins/exec.def (exec_builtin): `com2 = full_pathname (command)`
    // rebinds the exec target to its absolute path before shell_execve, so
    // a script run through `exec` reports the absolute path as its $0 (the
    // ENOEXEC re-entry at execute_cmd.c:6252 passes `command` as the new
    // script name). Non-script targets keep the dispatcher word form.
    // rubash#3415: a resolvable non-shell `#!` interpreter is spawned
    // directly (GNU execute_shell_script, execute_cmd.c:6001-6043) before
    // the shell wrap below can run the script as bash. Both wraps — and
    // the execve filename below — take the same com2 string: the target
    // word rebound by full_pathname (exec.def:172).
    let exec_filename = full_pathname(&exec_target_word(command_name, program, env_vars), cwd);
    let (mut process, used_shell) = if let Some(command) =
        crate::executor::path::shebang_interpreter_command(
            program,
            &exec_filename,
            operands,
            env_vars,
        ) {
        command
    } else if let Some(command) =
        crate::executor::path::shell_wrapped_command(program, &exec_filename, operands, env_vars)
    {
        command
    } else {
        // Non-script targets get the command word as typed for argv[0]
        // (shell_execve via external_command_for_named_program), NOT the
        // resolved program's file stem: `exec /usr/bin/bash -c 'echo $0'`
        // reports /usr/bin/bash in GNU (rubash#1227).
        // rubash#2442/#3316: the execve filename is the funnel's
        // word (exec_target_word) rebound by full_pathname
        // (exec.def:172, handed to shell_execve at exec.def:231) — not
        // the session-anchored program, whose cwd join keeps a `./`
        // the GNU rebinding strips — so a `#!` script run through
        // `exec` sees the full_pathname string as its $0.
        crate::executor::path::external_command_for_named_program_with_exec_name(
            program,
            Some(command_name),
            operands,
            env_vars,
            env_vars
                .get("BASH_ARGV0")
                .is_some_and(|value| !value.is_empty()),
            Some(&exec_filename),
        )
    };

    // GNU shell_execve hands argv0 to execve verbatim (rubash#1132).
    #[cfg(unix)]
    if let Some(argv0) = argv0 {
        use std::os::unix::process::CommandExt;
        process.arg0(argv0);
    }
    let _ = argv0;
    // G-02: the exec'd image starts in the session cwd (for the true
    // replacement path, std's exec applies the chdir before execve).
    // rubash#3286: the stamp is the Executor's stamp_spawn_cwd
    // decision carried on ChildFdSetup — a resolving cwd keeps
    // current_dir; a dead cwd the anchor names becomes the same
    // pre_exec fchdir the Command faces register (the child is born
    // in the session's dead inode, as GNU's inherited cwd is); a
    // dead cwd no anchor names stays unstamped rather than failing
    // the spawn on the dead spelling.
    match cwd_stamp {
        crate::executor::ChildCwdStamp::Path => {
            // rubash#4471: the exec stamp crosses the same
            // CreateProcessW lpCurrentDirectory boundary as the
            // Command faces — a deep session cwd takes the shallow
            // junction alias (a shallow cwd passes through unchanged).
            process.current_dir(crate::executor::spawn_cwd_for_command(cwd));
        }
        crate::executor::ChildCwdStamp::AnchorFd(fd) => {
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                // SAFETY: the closure runs in the forked child (or in
                // process for Command::exec) before execve and only
                // fchdir's onto the anchor handle the session state
                // keeps open — the same contract stamp_spawn_cwd's
                // closure documents; fchdir is async-signal-safe.
                unsafe {
                    process.pre_exec(move || {
                        if libc::fchdir(fd) == 0 {
                            Ok(())
                        } else {
                            Err(std::io::Error::last_os_error())
                        }
                    });
                }
            }
            #[cfg(not(unix))]
            let _ = fd;
        }
        crate::executor::ChildCwdStamp::Unstamped => {}
    }
    process.env_clear();
    #[cfg(not(windows))]
    let _ = used_shell;
    #[cfg(windows)]
    if clean_env
        && crate::executor::path::clean_windows_env::child_needs_windows_system_directories(
            &process, used_shell, env_vars,
        )
    {
        crate::executor::path::clean_windows_env::apply_system_directories(&mut process);
    }
    if !clean_env {
        apply_exported_environment(&mut process, program, env_vars);
        crate::executor::path::apply_required_windows_child_environment(&mut process, env_vars);
        // GNU builtins/exec.def:218 exec_builtin resets handlers while
        // preserving SIG_IGN (trap.c:1480 reset_signal_handlers). Windows
        // needs an explicit transport. Unix inherits it across execve.
        #[cfg(windows)]
        {
            let ignored = crate::builtins::trap::transport_inherited_ignores(env_vars);
            if !ignored.is_empty() {
                process.env(crate::builtins::trap::TRAP_ORIG_IGNORES, ignored);
            }
        }
        // rubash#3310: GNU builtins/exec.def:193-201 — `exec` replaces
        // the shell, so adjust_shell_level(-1) runs before
        // maybe_make_export_env (variables.c:848-890), unless this is
        // `exec -c` (cleanenv, handled by the enclosing `if`) or the
        // builtin runs inside a `( )` subshell (SUBSHELL_PAREN: the
        // exec'd program takes the subshell's place, so the level
        // stands). The stamp is unconditional inside this arm: GNU
        // binds SHLVL even when it was absent, unparseable, or
        // unexported (adjust_shell_level binds + auto-exports), so
        // the child env gains the adjusted value rather than
        // inheriting the shell's live level. The shell's own SHLVL
        // is never touched — on a failed execve GNU restores it with
        // adjust_shell_level(1), which here is a no-op by
        // construction. Same arithmetic as the exec-replace tail's
        // exec_replace_adjusted_shlvl (external_inner.rs), but read
        // from env_vars directly: prefix temp assignments are
        // visible to the builtin (GNU: `SHLVL=9 exec ...` yields 8),
        // while the tail path must use its frozen dispatch snapshot.
        // Known gap: a pipeline element also carries the paren
        // latch (see the call sites), so it is skipped here while
        // GNU decrements it — see REPORT.md.
        if !in_subshell_paren {
            process.env("SHLVL", exec_decremented_shlvl(env_vars));
        }
    }
    // rubash#3219: an exec simulation born inside an in-process fork
    // region hands the child the region's recorded ulimit pairs —
    // GNU's exec'd image inherits the forked subshell's own rlimit
    // pair (see builtins/ulimit.rs emulated_limit_pairs). No-op when
    // no emulated-limit cells exist (every top-level exec).
    crate::builtins::ulimit::arm_emulated_limits(&mut process, env_vars);
    crate::executor::path::suppress_orphan_console(&mut process);
    process
}

/// GNU variables.c:848-890 `adjust_shell_level(-1)` for the exec
/// builtin's child environment: an absent, empty, or unparseable
/// SHLVL counts as 0, the level drops by 1, and clamps at 0. The
/// >= 1000 warning-and-reset-to-1 arm is not reproduced here — it
/// > is likewise absent from the sibling ports (initialize_shell_level,
/// > exec_replace_adjusted_shlvl), so a one-face warning would split
/// > the spelling; see REPORT.md.
fn exec_decremented_shlvl(env_vars: &crate::shell::var_table::VarTable) -> String {
    let current = env_vars
        .get("SHLVL")
        .and_then(|value| value.trim().parse::<i64>().ok())
        .unwrap_or(0);
    current.saturating_sub(1).max(0).to_string()
}

fn apply_exported_environment(
    process: &mut Command,
    program: &std::path::Path,
    env_vars: &crate::shell::var_table::VarTable,
) {
    // GNU variables.c make_env_array_from_var_list: array and associative
    // variables never cross the child env boundary (rubash#534) — `exec
    // printenv A` must not see a storage-encoded array either. Rendered
    // from the structured flags, not the (write-behind) serialized string.
    let arrays = env_vars.marked_names(crate::executor::types::ARRAY_VARS);
    let assocs = env_vars.marked_names(crate::executor::types::ASSOC_VARS);
    let mut names = env_vars.marked_names(crate::executor::types::EXPORTED_VARS);
    names.sort();
    #[cfg(windows)]
    let convert_native = crate::executor::path::external_child_uses_native_env(program, env_vars);
    #[cfg(not(windows))]
    let _ = program;
    for name in names {
        if arrays.iter().any(|n| n == &name) || assocs.iter().any(|n| n == &name) {
            continue;
        }
        if let Some(value) = env_vars.get(&name) {
            // rubash#5182: match the normal external spawn boundary
            // (`compose_external_environment` / `child_env_value` /
            // `external_env_value`) on Windows so `exec prog` hands native
            // children Windows-form PATH/TMPDIR and converted exported path
            // variables instead of raw `/c/...` shell spellings.
            // rubash#3965: decode stored raw-byte marker pairs at the child
            // environment boundary so U+E000/U+E100 never leak into foreign
            // children.
            let env_value: std::ffi::OsString = if cfg!(windows)
                && name.eq_ignore_ascii_case("PATH")
            {
                crate::executor::path::shell_path_to_process(value, env_vars).into()
            } else if cfg!(windows) && name == "TMPDIR" {
                crate::executor::path::shell_path_to_windows(value, env_vars)
                    .to_string_lossy()
                    .replace('\\', "/")
                    .into()
            } else {
                #[cfg(windows)]
                {
                    let decoded =
                            crate::executor::substitution_metadata::decode_raw_byte_markers_to_byte_chars(
                                value,
                            );
                    if convert_native {
                        crate::executor::path::external_env_value(&name, &decoded, env_vars).into()
                    } else {
                        decoded.into()
                    }
                }
                #[cfg(not(windows))]
                crate::executor::substitution_metadata::env_value_to_os_string(value)
            };
            process.env(&name, env_value);
        }
    }
}

pub(in crate::builtins::exec) fn run_printenv_fallback<W>(
    names: &[String],
    env_vars: &crate::shell::var_table::VarTable,
    clean_env: bool,
    in_subshell_paren: bool,
    stdout: &mut W,
) -> io::Result<i32>
where
    W: Write,
{
    if clean_env {
        return Ok(if names.is_empty() {
            EXECUTION_SUCCESS
        } else {
            1
        });
    }

    // rubash#3310: the emulation stands in for the exec'd printenv
    // image, so it reports the same adjusted SHLVL the spawn path
    // stamps (exec.def:200, variables.c:848-890) — including when
    // SHLVL was absent or unexported, which adjust_shell_level binds
    // and auto-exports into the child env.
    let adjusted_shlvl = (!in_subshell_paren).then(|| exec_decremented_shlvl(env_vars));

    let exported = env_vars.marked_names(EXPORTED_VARS);
    // GNU variables.c make_env_array_from_var_list: array and associative
    // variables never cross the child env boundary (rubash#534) — the
    // internal printenv emulation must mirror the real spawn path.
    let arrays = env_vars.marked_names(crate::executor::types::ARRAY_VARS);
    let assocs = env_vars.marked_names(crate::executor::types::ASSOC_VARS);
    let mut exported: Vec<String> = exported
        .into_iter()
        .filter(|name| !arrays.iter().any(|n| n == name) && !assocs.iter().any(|n| n == name))
        .collect();
    if adjusted_shlvl.is_some()
        && !exported.iter().any(|name| name == "SHLVL")
        && !arrays.iter().any(|name| name == "SHLVL")
        && !assocs.iter().any(|name| name == "SHLVL")
    {
        exported.push("SHLVL".to_string());
    }
    if names.is_empty() {
        let mut exported = exported;
        exported.sort();
        for name in exported {
            if name == "SHLVL" {
                if let Some(adjusted) = &adjusted_shlvl {
                    writeln!(stdout, "SHLVL={adjusted}")?;
                    continue;
                }
            }
            if let Some(value) = env_vars.get(&name) {
                writeln!(stdout, "{name}={value}")?;
            }
        }
        return Ok(EXECUTION_SUCCESS);
    }

    let mut found_all = true;
    for name in names {
        if name == "SHLVL" {
            if let Some(adjusted) = &adjusted_shlvl {
                writeln!(stdout, "{adjusted}")?;
                continue;
            }
        }
        if exported.iter().any(|exported_name| exported_name == name) {
            if let Some(value) = env_vars.get(name) {
                writeln!(stdout, "{value}")?;
                continue;
            }
        }
        found_all = false;
    }

    Ok(if found_all { EXECUTION_SUCCESS } else { 1 })
}

pub(super) fn write_usage<W>(stderr: &mut W) -> io::Result<()>
where
    W: Write,
{
    writeln!(
        stderr,
        "exec: usage: exec [-cl] [-a name] [command [argument ...]] [redirection ...]"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsStr;
    use std::path::Path;

    fn collected_envs(cmd: &Command) -> HashMap<String, String> {
        cmd.get_envs()
            .filter_map(|(k, v)| {
                let v = v?;
                Some((
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                ))
            })
            .collect()
    }

    #[test]
    fn external_exec_process_omits_arrays_and_respects_clean_env() {
        let mut env_vars = crate::shell::var_table::VarTable::default();
        env_vars.insert("FOO".to_string(), "bar".to_string());
        env_vars.mark_name(crate::executor::types::EXPORTED_VARS, "FOO");
        env_vars.insert("ARR".to_string(), "(a b)".to_string());
        env_vars.mark_name(crate::executor::types::EXPORTED_VARS, "ARR");
        env_vars.mark_name(crate::executor::types::ARRAY_VARS, "ARR");

        let cmd = external_exec_process(
            Path::new("/bin/echo"),
            "echo",
            &[],
            &env_vars,
            false,
            None,
            Path::new("."),
            crate::executor::ChildCwdStamp::Unstamped,
            false,
        );
        let envs = collected_envs(&cmd);
        assert_eq!(envs.get("FOO").map(String::as_str), Some("bar"));
        assert!(!envs.contains_key("ARR"));

        let clean = external_exec_process(
            Path::new("/bin/echo"),
            "echo",
            &[],
            &env_vars,
            true,
            None,
            Path::new("."),
            crate::executor::ChildCwdStamp::Unstamped,
            false,
        );
        assert!(!collected_envs(&clean).contains_key("FOO"));
    }

    #[cfg(windows)]
    #[test]
    fn issue5189_clean_bridges_and_native_shebang_get_only_system_directories() {
        let mut vars = crate::shell::var_table::VarTable::default();
        for name in ["APPDATA", "USERPROFILE", "HOME", "ComSpec", "BASH_ENV"] {
            vars.insert(name.into(), "must-not-leak".into());
            vars.mark_name(crate::executor::types::EXPORTED_VARS, name);
        }
        let clean = |program: &Path| {
            external_exec_process(
                program,
                program.to_str().unwrap(),
                &[],
                &vars,
                true,
                None,
                Path::new("."),
                crate::executor::ChildCwdStamp::Unstamped,
                false,
            )
        };
        let check_roots = |cmd: &Command| {
            let env = collected_envs(cmd);
            assert_eq!(env.len(), 2, "{cmd:?}");
            for key in ["SystemRoot", "WINDIR"] {
                assert!(
                    env.get(key).is_some_and(|value| !value.is_empty()),
                    "{cmd:?}"
                );
            }
        };
        for bridge in ["ssh.exe", "scp.exe", "sftp.exe", "wsl.exe"] {
            check_roots(&clean(Path::new(bridge)));
        }
        assert!(collected_envs(&clean(Path::new("winuxcmd.exe"))).is_empty());

        // Exercise the actual rewrite without requiring Python on the host.
        let root = std::env::var("SystemRoot").unwrap().replace('\\', "/");
        let script = std::env::temp_dir().join(format!("rubash-5189-{}.test", std::process::id()));
        std::fs::write(&script, format!("#!{root}/System32/cmd.exe\n")).unwrap();
        let cmd = clean(&script);
        std::fs::remove_file(script).unwrap();
        assert!(Path::new(cmd.get_program()).ends_with("cmd.exe"), "{cmd:?}");
        check_roots(&cmd);
    }

    #[cfg(windows)]
    #[test]
    fn issue5182_external_exec_process_converts_native_windows_env() {
        let mut env_vars = crate::shell::var_table::VarTable::default();
        for (name, value) in [
            ("PATH", "/c/Windows/System32:/c/Users"),
            ("TMPDIR", "/c/Windows/Temp"),
            ("MYDIR", "/c/Windows"),
            ("MYLIST", "/c/Windows:/c/Users"),
            ("PWD", "/c/Users"),
        ] {
            env_vars.insert(name.to_string(), value.to_string());
            env_vars.mark_name(crate::executor::types::EXPORTED_VARS, name);
        }

        let cmd = external_exec_process(
            Path::new(r"C:\Windows\System32\cmd.exe"),
            "cmd.exe",
            &[],
            &env_vars,
            false,
            None,
            Path::new("."),
            crate::executor::ChildCwdStamp::Unstamped,
            false,
        );
        let envs = collected_envs(&cmd);
        assert_eq!(
            envs.get("PATH").map(String::as_str),
            Some(r"C:\Windows\System32;C:\Users")
        );
        assert_eq!(
            envs.get("TMPDIR").map(String::as_str),
            Some("C:/Windows/Temp")
        );
        assert_eq!(envs.get("MYDIR").map(String::as_str), Some(r"C:\Windows"));
        assert_eq!(
            envs.get("MYLIST").map(String::as_str),
            Some(r"C:\Windows;C:\Users")
        );
        assert_eq!(envs.get("PWD").map(String::as_str), Some("/c/Users"));
    }

    fn exec_env_value(
        env_vars: &crate::shell::var_table::VarTable,
        clean_env: bool,
        key: &str,
    ) -> Option<String> {
        let cmd = external_exec_process(
            Path::new("/bin/true"),
            "true",
            &[],
            env_vars,
            clean_env,
            None,
            Path::new("."),
            crate::executor::ChildCwdStamp::Unstamped,
            false,
        );
        cmd.get_envs().find_map(|(k, v)| {
            if k == OsStr::new(key) {
                v.map(|val| val.to_string_lossy().into_owned())
            } else {
                None
            }
        })
    }

    #[test]
    fn issue5188_external_exec_transports_ignores_only_on_windows() {
        let mut env_vars = crate::shell::var_table::VarTable::default();
        crate::builtins::trap::set_trap(&mut env_vars, "SIGTERM", "");
        crate::builtins::trap::set_trap(&mut env_vars, "SIGHUP", "");
        crate::builtins::trap::set_trap(&mut env_vars, "EXIT", "");
        assert_eq!(
            exec_env_value(&env_vars, false, crate::builtins::trap::TRAP_ORIG_IGNORES).as_deref(),
            cfg!(windows).then_some("SIGHUP:SIGTERM")
        );
    }

    #[test]
    fn issue5188_external_exec_skips_action_traps_and_clean_env() {
        let mut action_env = crate::shell::var_table::VarTable::default();
        crate::builtins::trap::set_trap(&mut action_env, "SIGTERM", "echo x");
        assert_eq!(
            exec_env_value(&action_env, false, crate::builtins::trap::TRAP_ORIG_IGNORES),
            None
        );

        let mut ignored_env = crate::shell::var_table::VarTable::default();
        crate::builtins::trap::set_trap(&mut ignored_env, "SIGTERM", "");
        assert_eq!(
            exec_env_value(&ignored_env, true, crate::builtins::trap::TRAP_ORIG_IGNORES),
            None
        );
    }
}
