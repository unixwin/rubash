/// Write byte slices to fd 2, ignoring errors (GNU ignores the failed
/// fprintf). Async-signal-safe: raw `write(2)` in a loop, no
/// allocation — the only output path a post-fork child may use.
#[cfg(unix)]
unsafe fn write_stderr_parts(parts: &[&[u8]]) {
    for part in parts {
        let mut offset = 0;
        while offset < part.len() {
            let written = unsafe {
                libc::write(
                    libc::STDERR_FILENO,
                    part[offset..].as_ptr() as *const libc::c_void,
                    part.len() - offset,
                )
            };
            if written < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return;
            }
            if written == 0 {
                return;
            }
            offset += written as usize;
        }
    }
}

/// The forked half of [`Executor::spawn_async_direct`] (rubash#2925).
/// Runs in the child between fork and execve: async-signal-safe calls
/// only, no allocation, no locks, no Rust heap access beyond reading
/// the pre-built parent values passed in. Every path ends in `_exit`
/// — the child must never fall through to parent code. The stdio
/// setup precedes the signal reset on purpose: the parent's kill has
/// the whole pre-exec window (fork, chdir, stdio, fd close, the
/// ~65-signal restore loop) to land before the ignore installs, which
/// is what makes `kill -INT $!` report 130 instead of 0.
#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
pub(in crate::executor::external_inner) unsafe fn raw_fork_async_child(
    exec_c: &std::ffi::CString,
    argv_p: *const *const libc::c_char,
    env_p: *const *const libc::c_char,
    cwd_c: &std::ffi::CString,
    anchor_fd: Option<libc::c_int>,
    stdio_fd: [Option<libc::c_int>; 3],
    stdio_null: [bool; 3],
    max_fd: libc::c_int,
    signal_window: &crate::fd::AsyncSignalWindow,
    monitor: bool,
    fail_prefix_c: &std::ffi::CString,
    fail_enoent_c: &std::ffi::CString,
    enoent_status: i32,
    limit_pairs: &[(char, u64, u64)],
) -> ! {
    // rubash#3420: seat the child in the session cwd. GNU's child
    // inherits the process cwd across fork (execute_cmd.c:5771
    // execute_disk_command forks via make_child with no chdir in the
    // child), so the session cwd's INODE is the seat — the anchor fd
    // names it. fchdir the anchor first: it wins over a ghost path
    // recreated at the same spelling, exactly as stamp_spawn_cwd's
    // two-state rule. The path spelling is the fallback for the
    // no-anchor case and for a failed fchdir. Only when both fail is
    // the diagnostic printed and the job exited 1 — the failure mode
    // stays rubash-specific, it just no longer fires for a deleted
    // cwd whose inode the session still holds.
    let seated = match anchor_fd {
        Some(fd) => (unsafe { libc::fchdir(fd) }) == 0,
        None => false,
    };
    if !seated && unsafe { libc::chdir(cwd_c.as_ptr()) } != 0 {
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        unsafe {
            write_stderr_parts(&[
                fail_prefix_c.as_bytes(),
                b"chdir: ",
                cwd_c.as_bytes(),
                b": ",
                crate::posix_errors::os_error_message(code).as_bytes(),
                b"\n",
            ]);
            libc::_exit(1);
        }
    }
    for target in 0..3 {
        if stdio_null[target] {
            let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDWR) };
            if fd >= 0 {
                unsafe {
                    libc::dup2(fd, target as libc::c_int);
                    if fd > 2 {
                        libc::close(fd);
                    }
                }
            }
        } else if let Some(source) = stdio_fd[target] {
            unsafe { libc::dup2(source, target as libc::c_int) };
        }
    }
    // GNU close_fd_bitmap: nothing above fd 2 survives into the exec.
    for fd in 3..=max_fd {
        unsafe { libc::close(fd) };
    }
    // rubash#2925: keep the pre-ignore grace until the parent waits
    // for us, or until the original 5 ms bound expires.
    signal_window.wait();
    let pre_exec: std::io::Result<()> = if monitor {
        crate::signals::child_pre_exec_reset_grouped()
    } else {
        crate::signals::child_pre_exec_reset_async()
    };
    if let Err(error) = pre_exec {
        let code = error.raw_os_error().unwrap_or(0);
        unsafe {
            write_stderr_parts(&[
                fail_prefix_c.as_bytes(),
                b"cannot set signal dispositions: ",
                crate::posix_errors::os_error_message(code).as_bytes(),
                b"\n",
            ]);
            libc::_exit(126);
        }
    }
    // rubash#3219: take the spawning region's recorded ulimit pairs
    // (computed parent-side from the emulated-limit cells; the
    // virtualized set moved only the parent process's soft side, so
    // the hard side must land here). Empty slice — the common
    // no-region spawn — is a no-op.
    crate::builtins::ulimit::apply_emulated_limits_in_child(limit_pairs);
    unsafe { libc::execve(exec_c.as_ptr(), argv_p, env_p) };
    // execve failed (TOCTOU — the gate resolved the program moments
    // earlier): diagnose per the spawn classifier and exit.
    let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    if errno == libc::ENOENT {
        unsafe {
            write_stderr_parts(&[fail_enoent_c.as_bytes()]);
            libc::_exit(enoent_status);
        }
    }
    unsafe {
        write_stderr_parts(&[
            fail_prefix_c.as_bytes(),
            crate::posix_errors::os_error_message(errno).as_bytes(),
            b"\n",
        ]);
        libc::_exit(126);
    }
}
