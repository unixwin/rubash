use super::*;

/// Emulated defaults (documented in the module platform-contract note).
/// `n` mirrors the WSL GNU bash 5.3.0 oracle's own RLIMIT_NOFILE
/// (2026-10-19 probe) — the old stub's soft-1024 opinion is what capped
/// the fd table at 1014 `{fd}` allocations with a bogus EINVAL
/// (rubash#773). The pair is sourced from executor/fd_table.rs so the
/// reporting side and the allocator ceiling can never drift apart
/// (rubash#872): DEFAULT_OPEN_FILES_SOFT_LIMIT is what the fd
/// allocator clamps to, UNLIMITED_OPEN_FILES_CEILING is the hard cap.
fn default_for(option: char) -> (u64, u64) {
    match option {
        'c' => (0, UNLIMITED), // Linux-typical: core dumps off by default
        'e' | 'r' => (0, 0),
        'n' => (
            crate::executor::fd_table::FdTable::DEFAULT_OPEN_FILES_SOFT_LIMIT as u64,
            crate::executor::fd_table::FdTable::UNLIMITED_OPEN_FILES_CEILING as u64,
        ),
        'p' => (4096, 4096),
        'q' => (819_200, 819_200),
        's' => (8_388_608, UNLIMITED),
        _ => (UNLIMITED, UNLIMITED),
    }
}

pub(super) fn get<S: BuildHasher>(
    option: char,
    env_vars: &HashMap<String, String, S>,
    _virtualized: bool,
) -> io::Result<(u64, u64)> {
    if let Some(cell) = env_vars.get(&key(option)) {
        return Ok(parse_limit_cell(cell));
    }
    Ok(default_for(option))
}

pub(super) fn set(
    option: char,
    newlim: u64,
    mode: u8,
    env_vars: &mut VarTable,
    _virtualized: bool,
) -> io::Result<()> {
    // The pipe buffer is a kernel constant, not a limit: GNU fails the
    // set with EINVAL on every platform, and so does the emulation.
    // The error is synthesized (a raw os error code would be read as a
    // Win32 code on Windows), carrying the strerror text itself —
    // posix_errors::message passes synthesized payloads through.
    if option == 'p' {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid argument",
        ));
    }
    // rubash#4475: `-n` is the one resource the emulation enforces —
    // open_files_limit feeds the cell's soft side to the fd allocator,
    // so a set is real. Every other resource has no Windows
    // enforcement point: a set would be accepted-and-ignored
    // bookkeeping, and a guard-style `ulimit -f 1 || exit` would
    // sail through where GNU (real setrlimit) and the Git Bash
    // oracle (refuses the set outright) both stop the script.
    // The Git Bash oracle's rejection text is "cannot modify
    // limit: Invalid argument" rc 1, so the emulation refuses with
    // the same errno text. (MSYS itself accepts `-s`/`-c` sets
    // without enforcing or even persisting them — the same lie the
    // issue condemns — so the oracle's SET list is not followed
    // there; the issue's AC governs: refuse what cannot be
    // enforced.)
    if option != 'n' {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid argument",
        ));
    }
    let (cur_soft, cur_hard) = get(option, env_vars, _virtualized)?;
    let soft = if mode & LIMIT_SOFT != 0 {
        newlim
    } else {
        cur_soft
    };
    let hard = if mode & LIMIT_HARD != 0 {
        newlim
    } else {
        cur_hard
    };
    // Linux kernel setrlimit invariant (verified against the WSL GNU
    // 5.3.0 root oracle, kernel sys/resource check): a submitted pair
    // with rlim_cur > rlim_max fails with EINVAL no matter who calls —
    // `ulimit -Sn 4096` over hard 2048, `ulimit -Hn 1024` under soft
    // 2048, and `-Sn unlimited` over a finite hard all fail. UNLIMITED
    // is RLIM_INFINITY (~0), numerically greater than any finite hard.
    if soft > hard {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid argument",
        ));
    }
    // rubash#4475: a hard-limit raise needs privilege the emulation
    // does not model — GNU non-root fails setrlimit with EPERM
    // (ulimit.def:632), and the Git Bash oracle reports "Operation
    // not permitted" rc 1 for `ulimit -n 99999999` (a plain set is
    // soft|hard, so the hard side rides along). Without this the
    // cell recorded a hard above the ceiling the shell itself
    // reports, and the read-back exceeded it.
    if mode & LIMIT_HARD != 0 && newlim > cur_hard {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Operation not permitted",
        ));
    }
    env_vars.insert(key(option), format!("{soft}:{hard}"));
    Ok(())
}
