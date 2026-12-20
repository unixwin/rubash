//! Shell startup profile and `BASH_ENV`/`ENV` file resolution.

use crate::executor::Executor;

/// GNU shell.c:722 run_startup_files -> run_login_profile_files
/// (shell.c:1836-1880): a login shell sources /etc/profile and then the
/// FIRST EXISTING of ~/.bash_profile, ~/.bash_login, ~/.profile. A missing
/// candidate is skipped silently (open_startup_file's failed fopen is not
/// an error). `exists` is injected so the fallback order is unit-testable
/// on every host.
pub fn login_profile_files(home: &str, exists: impl Fn(&str) -> bool) -> Vec<String> {
    let mut files = Vec::new();
    let system_profile = "/etc/profile";
    if exists(system_profile) {
        files.push(system_profile.to_string());
    }
    for name in [".bash_profile", ".bash_login", ".profile"] {
        let candidate = format!("{home}/{name}");
        if exists(&candidate) {
            files.push(candidate);
            break;
        }
    }
    files
}

/// GNU shell.c:1235-1236 (the non-login interactive branch of
/// run_startup_files) calls execute_bashrc_file (shell.c:1130-1141),
/// which sources the personal rc only: the system rc (SYS_BASHRC,
/// /etc/bash.bashrc) is read solely under `#ifdef SYS_BASHRC`, and the
/// baseline build leaves it undefined (vendored config-top.h:95 has
/// the define commented out), so no system rc ever runs. rubash used
/// to prepend /etc/bash.bashrc unconditionally (Debian's patched-bash
/// shape); on a Debian/Ubuntu host that file assigns PS1
/// unconditionally, clobbering the environment-imported PS1 GNU
/// honors for interactive shells (variables.c initialize_shell_
/// variables + shell.c:660-672: imported, unbound only when
/// non-interactive) — rubash#2536. The chain is therefore the
/// personal rc — or `rc_override` (--rcfile/--init-file) in its
/// place. `exists` is injected for host-independent tests. Login
/// shells never take this branch: the profile chain replaces
/// it entirely (shell.c:1833 `if (login_shell) ... else if (interactive)`).
///
/// rubash#1158 (owner decision, FALLBACK-ONLY): the personal-rc slot is
/// ~/.niubashrc when it exists, else the migration-path ~/.bashrc — never
/// both. One config file per session keeps a single blast radius, a single
/// startup cost, and zero implicit stacking: a user who wants the bash
/// layer under niu writes `source ~/.bashrc` in ~/.niubashrc — explicit,
/// visible, theirs (the same shape as bash's own .bash_profile → .bashrc
/// chain, which is also a hand-written line in a user-owned file). GNU
/// sources no .niubashrc, so a bash-only home stays byte-identical to GNU
/// through the fallback. `--rcfile` keeps GNU's replacement semantics for
/// the WHOLE personal-rc slot (shell.c bashrc_file): it suppresses both
/// candidates.
pub fn nonlogin_interactive_files(
    home: &str,
    rc_override: Option<&str>,
    exists: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut files = Vec::new();
    // No system-rc slot: SYS_BASHRC is undefined in the baseline
    // build (see the doc comment above), so /etc/bash.bashrc is
    // never sourced, however present it is on the host.
    match rc_override {
        Some(rc) => files.push(rc.to_string()),
        None => {
            let niubashrc = format!("{home}/.niubashrc");
            if exists(&niubashrc) {
                files.push(niubashrc);
            } else {
                let bashrc = format!("{home}/.bashrc");
                if exists(&bashrc) {
                    files.push(bashrc);
                }
            }
        }
    }
    files
}

/// GNU shell.c run_startup_files / maybe_execute_env_file: a
/// NON-interactive shell (login or not) sources the file named by
/// $BASH_ENV, after expanding the value (tilde + parameter + command +
/// arithmetic expansion, expand_string_unsplit). A value that does not
/// resolve to an existing regular file is silently skipped (the
/// directory case is diagnosed separately by the caller's
/// diagnose_bash_env_directory, rubash#1146). Returns the expanded file
/// name to source, or None (rubash#1479: the standalone binary never
/// sourced it at all; only the niubash host compensated).
pub fn bash_env_file(executor: &Executor) -> Option<String> {
    expanded_env_file(executor, "BASH_ENV")
}

/// GNU shell.c:1238-1239 / 1244-1245 (run_startup_files): an
/// interactive shell invoked as `sh`, or any interactive posix-mode
/// shell, sources the file named by $ENV — the interactive twin of
/// [`bash_env_file`], through the same execute_env_file expansion
/// (shell.c:1103).
pub fn env_file(executor: &Executor) -> Option<String> {
    expanded_env_file(executor, "ENV")
}

/// GNU shell.c:1103 execute_env_file: expand the env variable's value
/// (expand_string_unsplit_to_string) and maybe_execute_file the
/// result; an unset/empty value, an empty expansion, or a name that
/// does not resolve to an existing regular file sources nothing.
fn expanded_env_file(executor: &Executor, name: &str) -> Option<String> {
    let value = executor.get_env(name)?;
    if value.is_empty() {
        return None;
    }
    let expanded = executor.expand_word(value);
    if expanded.is_empty() {
        return None;
    }
    let path = executor.resolve_shell_path(&expanded);
    std::fs::metadata(&path)
        .is_ok_and(|meta| meta.is_file())
        .then_some(expanded)
}

/// GNU shell.c run_startup_files (shell.c:1214-1245): the env-file
/// step of startup, selected by the shell's OWN invocation mode —
/// the one decision every fresh-shell entry (the standalone binary's
/// drivers, an in-process fresh child) must agree on:
///
/// - a NON-interactive shell sources $BASH_ENV, but only when it is
///   neither in posix mode nor invoked as `sh` (shell.c:1216-1218:
///   `posixly_correct == 0 && act_like_sh == 0`); no other
///   non-interactive shell reads any env file;
/// - an interactive shell invoked as `sh` (shell.c:1238-1239) or in
///   posix mode (shell.c:1244-1245) sources $ENV instead of the rc
///   chain; a plain interactive bash sources neither env file.
///
/// `act_like_sh` is GNU's act_like_sh (shell.c set_shell_name: the
/// invocation name is exactly `sh`); `posix` is the shell's posix
/// mode at startup (POSIXLY_CORRECT import / --posix / the sh
/// binding). Returns the file to source, or None.
pub fn startup_env_file(
    executor: &Executor,
    interactive: bool,
    act_like_sh: bool,
    posix: bool,
) -> Option<String> {
    if interactive {
        if act_like_sh || posix {
            env_file(executor)
        } else {
            None
        }
    } else if act_like_sh || posix {
        None
    } else {
        bash_env_file(executor)
    }
}
