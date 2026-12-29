use super::super::*;
use std::hash::BuildHasher;
use std::path::Path;

/// GNU shell_execve (execute_cmd.c:6126) classification of a failed
/// execve/spawn against the resolved program path, in the C arm order:
/// the status switch (execute_cmd.c:6143 — ENOENT is EX_NOTFOUND, every
/// other errno EX_NOEXEC), the non-executable file_error arm (:6150),
/// the E2BIG/ENOMEM file_error arm (:6156), then the sample check —
/// an executable file with a `#!` line is the bad-interpreter refusal
/// (:6184, EX_NOEXEC) for ANY errno, because the kernel hands the
/// interpreter's own failure back as the execve errno (a missing
/// interpreter is ENOENT, a non-executable one EACCES); an executable
/// non-`#!` file the kernel cannot load at all is the ENOENT-only
/// "cannot execute: required file not found" internal_error (:6193);
/// anything else keeps the plain errno text via file_error (:6198).
/// Returns the diagnostic body (the caller prepends the report prolog
/// and the reported pathname) and the exit status. Shared by the
/// executor's spawn faces and the `exec` builtin face (rubash#3148).
/// The bool is the prolog family: GNU shell_execve reports the
/// bad-interpreter refusal through sys_error (error_prolog(0) — no
/// line segment, rubash#2755) and every sibling classification
/// through internal_error / file_error (error_prolog(1)).
pub(crate) fn spawn_error_diagnostic(
    program: &Path,
    cwd: &std::path::Path,
    error: &io::Error,
) -> (String, i32, bool) {
    const EX_NOTFOUND: i32 = 127;
    const EX_NOEXEC: i32 = 126;
    // ENOENT on unix and ERROR_FILE_NOT_FOUND on Windows share the value 2;
    // no libc dependency is needed for this classification.
    const OS_ERROR_FILE_NOT_FOUND: i32 = 2;
    // E2BIG / ENOMEM (execute_cmd.c:6156): the only errnos the C code
    // routes to file_error before the sample check. The values are the
    // unix ones and MSVC's CRT agrees on both. Windows surfaces the
    // E2BIG condition as ERROR_FILENAME_EXCED_RANGE (206): an oversize
    // lpCommandLine fails CreateProcess with that code, and the
    // generic strerror table renders 206 "File name too long" — right
    // for path opens, wrong here (niubash#993 S4).
    const OS_ERROR_ARG_LIST_TOO_LONG: i32 = 7;
    const OS_ERROR_NOT_ENOUGH_MEMORY: i32 = 12;
    const OS_ERROR_FILENAME_EXCED_RANGE: i32 = 206;
    let enoent = error.raw_os_error() == Some(OS_ERROR_FILE_NOT_FOUND);
    let e2big = matches!(
        error.raw_os_error(),
        Some(OS_ERROR_ARG_LIST_TOO_LONG) | Some(OS_ERROR_FILENAME_EXCED_RANGE)
    );
    let sample_preempted = e2big || error.raw_os_error() == Some(OS_ERROR_NOT_ENOUGH_MEMORY);
    // GNU file_error(command) (execute_cmd.c:6159) prints the E2BIG
    // strerror — "Argument list too long" — where the generic table
    // would render the Win32 surface of it as "File name too long".
    let message = if e2big {
        "Argument list too long".to_string()
    } else {
        crate::posix_errors::message(error).to_string()
    };
    // The probes below must stat the file the CHILD tried to exec:
    // children are born in the session cwd (G-02), so a relative program
    // (a hash-recorded spelling, rubash#2696, or a `hash -p` pathname)
    // anchors there — probing it against the process cwd stats a
    // different file and misclassifies a missing recorded target as
    // a bad interpreter.
    let probe = if program.is_absolute() {
        program.to_path_buf()
    } else {
        cwd.join(program)
    };
    let metadata = std::fs::metadata(&probe).ok();
    let executable = metadata
        .as_ref()
        .is_some_and(|meta| meta.is_file() && file_has_exec_bit(meta));
    if executable {
        if !sample_preempted {
            if let Ok(sample) = std::fs::read(&probe) {
                if sample.len() >= 2 && sample[0] == b'#' && sample[1] == b'!' {
                    let line_end = sample
                        .iter()
                        .position(|&byte| byte == b'\n')
                        .unwrap_or(sample.len());
                    let line = String::from_utf8_lossy(&sample[2..line_end]);
                    // GNU getinterp (execute_cmd.c) terminates the interpreter
                    // name at a blank or tab only — a CR stays part of the
                    // name (and is displayed as ^M below), so do not split on
                    // the full whitespace class here.
                    // execute_cmd.c:5969 getinterp skips blanks immediately after #!.
                    let interp = line
                        .trim_start_matches([' ', '\t'])
                        .split([' ', '\t'])
                        .next()
                        .unwrap_or_default();
                    if !interp.is_empty() {
                        // GNU getinterp + sys_error (execute_cmd.c:6170-6184):
                        // a trailing CR in the interpreter name is displayed
                        // as ^M (`#!/bin/sh\r` -> "/bin/sh^M"). sys_error
                        // appends the ACTUAL errno text, so an EACCES
                        // interpreter reads "bad interpreter: Permission
                        // denied", not the ENOENT wording.
                        let interp = match interp.strip_suffix('\r') {
                            Some(stem) => format!("{stem}^M"),
                            None => interp.to_string(),
                        };
                        return (
                            format!(
                                "{interp}: bad interpreter: {}",
                                crate::posix_errors::message(error)
                            ),
                            EX_NOEXEC,
                            true,
                        );
                    }
                }
            }
        }
        if enoent {
            // An executable file the kernel cannot load at all (missing
            // PT_INTERP loader): execute_cmd.c:6193 internal_error.
            return (
                "cannot execute: required file not found".to_string(),
                EX_NOTFOUND,
                false,
            );
        }
        return (message.clone(), EX_NOEXEC, false);
    }
    (message, if enoent { EX_NOTFOUND } else { EX_NOEXEC }, false)
}

/// GNU executable_file (execute_cmd.c / findcmd.c file_status FS_EXECABLE):
/// any execute permission bit set. Non-unix hosts have no mode bits; an
/// existing regular file counts as executable there.
pub(in crate::executor::external_inner) fn file_has_exec_bit(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

// The binary-file gate itself is `crate::script_driver::check_binary_file`
// (general.c:718-741) — one shared implementation for the script-entry
// and external-command gates (redundancy R9: the two copies were
// byte-identical logic and could only drift apart).

pub(in crate::executor::external_inner) fn is_exec_format_error(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(8)
    }

    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

/// Whether execve(2) would refuse `program` with ENOEXEC: a regular
/// file whose first bytes are neither a `#!` interpreter line nor a
/// structurally valid native ELF image (the only two formats the kernel
/// takes directly on modern Linux). Directories and unreadable files are
/// left to the normal spawn-error classification.
#[cfg(unix)]
pub(in crate::executor) fn is_enoexec_candidate(program: &std::path::Path) -> bool {
    if !std::fs::metadata(program).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    // The ENOEXEC shell-script fallback (execute_cmd.c:6139-6233
    // shell_execve) is only reached when execve actually fails with
    // ENOEXEC. A file without any execute bit fails earlier with
    // EACCES, and GNU reports it as Permission denied / exit 126
    // (findcmd.c:591/695 keep such files out of the runnable set the
    // same way). Without this gate a non-executable text file was run
    // as a script with status 0 (rubash#1459).
    if !crate::executor::path::is_executable_file(program) {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(program) else {
        return false;
    };
    let mut head = [0u8; crate::executor::path::MACHO_SNIFF_BYTES];
    let read = crate::executor::path::read_exec_sniff_head(&mut file, &mut head);
    let head = &head[..read];
    // execute_cmd.c:6126 shell_execve takes whatever the local kernel
    // loads: a binary format is an ENOEXEC candidate exactly on the
    // platforms whose kernel refuses it.
    //   - ELF: native only where execve(2) accepts it. Darwin's kernel
    //     refuses ELF with ENOEXEC like any other non-Mach-O file, so
    //     an ELF operand on macOS MUST stay a candidate — the
    //     classification then refuses it through check_binary_file
    //     ("cannot execute binary file", 126) instead of libc's silent
    //     /bin/sh substitution running its bytes as a script
    //     (`./x: line 1: ELFgarbage: command not found`, rc 127).
    //     On Linux the structural validator must match the kernel's
    //     binfmt_elf header checks: a truncated header, bad
    //     EI_CLASS/EI_DATA/EI_VERSION, or non-executable e_type (ET_REL)
    //     is refused by execve and therefore remains an ENOEXEC candidate
    //     here too (rubash#3605). GNU shell_execve's post-refusal
    //     check_binary_file then rejects the `\x7fELF` prefix with 126
    //     (execute_cmd.c:6228-6232, general.c:745-746); only a valid
    //     ET_EXEC/ET_DYN header is excluded as directly executable.
    //   - Mach-O (rubash#3510 rework): a native binary the Darwin
    //     kernel execs directly, so on macOS it is not an ENOEXEC
    //     candidate. On Linux the kernel refuses it with ENOEXEC, so
    //     it stays a candidate there and GNU's post-ENOEXEC binary
    //     refusal (126) is preserved — an ungated exclusion would have
    //     flipped a Mach-O file on Linux from GNU's 126 to the glibc
    //     /bin/sh fallback's 127.
    //   - (MZ stays a candidate here on every platform: on unix the
    //     kernel refuses a PE image with ENOEXEC.)
    !head.starts_with(b"#!")
        && !(cfg!(not(target_vendor = "apple")) && crate::executor::path::is_elf_binary_magic(head))
        && !(cfg!(target_os = "macos") && crate::executor::path::is_macho_binary_magic(head))
}

/// GNU general.c:843 absolute_program: a name containing `/` (or `\` on a
/// MSYS-like host). Such a name is never PATH-searched (findcmd.c:385-386
/// search_for_command), so its failure text is classified by the execve
/// result, not by the PATH miss: execute_cmd.c:6126-6159 shell_execve —
/// ENOENT ("No such file or directory", 127), ENOTDIR ("Not a
/// directory", 126, when a path component is a regular file), a
/// directory (EISDIR text, 126), an unexecutable file ("Permission
/// denied", 126). Returns None for
/// slash-free names, which keep the "command not found" PATH wording
/// (execute_cmd.c:5910 notfound_str).
pub(crate) fn slash_command_execve_error_message<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<(&'static str, i32)> {
    // Mirror path.rs has_path_separator (general.c:843 absolute_program):
    // the backslash is a separator only on Windows/MSYS hosts; on unix
    // `a\b` is an ordinary name that goes through the PATH search and
    // earns "command not found", not the execve classification
    // (rubash#1482).
    // The classification probes the real file: fold the stored E400
    // pair to the raw char first, or an existing non-executable file
    // stats as missing and earns 127 instead of GNU's 126
    // (rubash#3076).
    let folded_name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let name = folded_name.as_str();
    let has_separator = if cfg!(windows) {
        name.contains('/') || name.contains('\\')
    } else {
        name.contains('/')
    };
    if !has_separator {
        return None;
    }
    let candidate = crate::executor::path::shell_path_to_windows(name, env_vars);
    let (metadata, probe_error) = match std::fs::metadata(&candidate) {
        Ok(metadata) => (Some(metadata), None),
        Err(_) => match std::fs::metadata(name) {
            Ok(metadata) => (Some(metadata), None),
            Err(error) => (None, Some(error)),
        },
    };
    match metadata {
        None => {
            // The metadata probe must not flatten every failure into
            // ENOENT: when a path COMPONENT is a regular file, stat
            // fails ENOTDIR and GNU's classification (the execve errno
            // via file_error, execute_cmd.c:6126-6159) is
            // "Not a directory" with 126, not 127 (`zz/x` with `zz` a
            // plain file, rubash#3182). The kind comparison is the
            // portable form of the errno test: std maps ENOTDIR to
            // NotADirectory on unix, and the shared code must not
            // name the unix-only libc crate (Windows E0433).
            if probe_error.is_some_and(|error| error.kind() == std::io::ErrorKind::NotADirectory) {
                Some(("Not a directory", 126))
            } else {
                Some(("No such file or directory", 127))
            }
        }
        Some(metadata) if metadata.is_dir() => Some(("Is a directory", 126)),
        Some(_) => Some(("Permission denied", 126)),
    }
}
