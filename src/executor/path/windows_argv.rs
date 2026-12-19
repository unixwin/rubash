#[allow(unused_imports)]
use super::command_spawn::*;
use super::shell_root_map::*;
use super::*;
use std::process::Command;

/// Return the native directory a Windows child should receive for one shell
/// PATH entry. Logical command directories are real directories below the
/// configured shell root, so no provider directory needs to be appended.
pub(crate) fn shell_path_process_entries<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> Vec<PathBuf> {
    let physical = shell_path_to_windows(path, env_vars);
    vec![physical]
}

/// Normalize an inherited process PATH into the shell's `:`-separated
/// semantic form (rubash#175).
///
/// GNU shell.c/variables.c have no Windows concept: every environ entry is
/// imported verbatim, so a script's `$PATH` is always one `:`-separated
/// string and `${PATH%%:*}`, `PATH=/usr/bin:$PATH`, and ltmain's
/// func_path_progs slicing all work. Rubash's Windows process environment
/// instead carries a `;`-separated drive-letter PATH; importing that
/// verbatim breaks every POSIX colon operation on the first `C:` colon.
/// This is the import-boundary normalization only: entries are split with
/// the same dual semantics the PATH lookup uses (`split_shell_path`, which
/// accepts both `;`-separated drive entries and `:`-separated shell
/// entries), each drive entry is rewritten to its `/c/...` shell spelling
/// (`C:\x` and `C:/x` both become `/c/x`), and the list is joined with
/// `:`. The reverse direction for native children is the pre-existing
/// `shell_path_to_process` below, which turns `/c/x` entries back into
/// `C:\x` drive directories. The function is idempotent: a PATH already in
/// shell form splits and rejoins unchanged, so the in-process
/// `${THIS_SH} ./x.sub` child path that re-imports a normalized PATH keeps
/// it stable.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn process_path_to_shell(path: &str) -> String {
    if !cfg!(windows) {
        return path.to_string();
    }
    super::super::support_names::split_windows_shell_path(path)
        .into_iter()
        .map(|entry| windows_drive_entry_to_shell(&entry))
        .collect::<Vec<_>>()
        .join(":")
}

/// Rewrite one PATH entry from Windows drive spelling to shell spelling:
/// `C:\Windows` / `C:/Windows` -> `/c/Windows`. Non-drive entries (shell
/// paths, UNC paths, relative entries) pass through unchanged.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn windows_drive_entry_to_shell(entry: &str) -> String {
    let bytes = entry.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        // entry[2..] is "/..." or "\...": normalize separators and keep the
        // lowercase-drive /c/ spelling that shell_path_to_windows maps back
        // to `C:\` (path.rs drive branch).
        let rest = entry[2..].replace('\\', "/");
        return format!("/{}{}", (bytes[0] as char).to_ascii_lowercase(), rest);
    }
    entry.to_string()
}

/// Materialize a shell PATH for a native child process.
///
/// Logical shell PATH entries are converted to their real Windows directories
/// before a native child process is started.
pub(crate) fn shell_path_to_process<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    if path.is_empty() {
        return String::new();
    }
    let separator = if cfg!(windows) { ';' } else { ':' };
    shell_path_entries(path)
        .into_iter()
        .flat_map(|entry| shell_path_process_entries(&entry, env_vars))
        // The `/`-to-`\` rewrite is the Windows native-child spelling; a
        // unix child must receive PATH entries verbatim.
        .map(|entry| {
            if cfg!(windows) {
                entry.to_string_lossy().replace('/', "\\")
            } else {
                entry.to_string_lossy().into_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(&separator.to_string())
}

#[cfg(windows)]
pub(super) fn logical_bin_command_name(name: &str) -> Option<String> {
    let normalized = name.replace('\\', "/");
    let rest = normalized
        .strip_prefix("/bin/")
        .or_else(|| normalized.strip_prefix("/usr/bin/"))
        .or_else(|| normalized.strip_prefix("/usr/local/bin/"))?;
    if rest.is_empty() || rest.contains('/') || rest.contains('\\') {
        return None;
    }
    Some(rest.to_string())
}

pub(super) fn repair_windows_drive_slash_argument(arg: &str) -> Option<String> {
    let bytes = arg.as_bytes();
    if bytes.len() < 4
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || bytes[2] != b'/'
        || bytes[3] != b'/'
    {
        return None;
    }

    // Winuxsh's host boundary can turn an unquoted `C:\\...` into
    // `C://...`. Repair only that unambiguous drive-shaped artifact; ordinary
    // slash paths and native arguments remain untouched.
    let mut repaired = String::with_capacity(arg.len());
    repaired.push(bytes[0] as char);
    repaired.push(':');
    let mut previous_was_slash = false;
    for ch in arg[2..].chars() {
        if ch == '/' {
            if !previous_was_slash {
                repaired.push('\\');
            }
            previous_was_slash = true;
        } else {
            repaired.push(ch);
            previous_was_slash = false;
        }
    }
    Some(repaired)
}

/// unixwin/rubash#1506: the native-child spelling of the POSIX null
/// device. Returns the rewritten argument when `arg` carries the exact
/// token `/dev/null` in a value position, or None when the word is not a
/// null-device operand.
///
/// GNU hands argv verbatim to execve (execute_cmd.c:6119-6127
/// shell_execve); the rewrite exists only because a NATIVE Windows child
/// has no POSIX layer: it opens the literal name it is given, and no file
/// named `/dev/null` exists on a Windows volume, so the open fails
/// (`curl -o /dev/null` exits 23, "Failed writing received data").
/// MSYS2/Cygwin runtimes perform the same single-token conversion at
/// their Win32 boundary for native children, and Git Bash's observed
/// output is the reporter's reference: `python -c ... /tmp/x /dev/null`
/// arrives as `['C:/Users/<user>/AppData/Local/Temp/x', 'nul']` — the
/// spelling emitted here is that lowercase `nul` (the Win32 device name
/// is case-insensitive; the shell-internal path funnel
/// `shell_path_to_windows` keeps its own `NUL` PathBuf spelling for the
/// opens the SHELL performs, which is a different boundary).
///
/// This is deliberately the ONLY /dev/* member rewritten, and only at
/// this funnel (native children; the legacy dialect included). The
/// fd-bound devices stay verbatim per rubash#120: /dev/stdin, /dev/stdout,
/// /dev/stderr, /dev/fd/N and /dev/tty name the CHILD's descriptors, and
/// a device-name rewrite would pin the child to the console instead of
/// its actual fd (`echo x | tee /dev/stdout | wc -l`). /dev/null names
/// no descriptor — it is a sink, and `nul` is exactly that sink — so the
/// #120 rationale does not apply to it. A POSIX-aware child never
/// reaches this funnel with the STANDALONE token:
/// `windows_shell_namespace_argument` classifies /dev/* as shell-tree
/// spellings the bundled coreutils resolve in-child (their native_path
/// layer maps /dev/null -> NUL), and shell-wrapped / command-processor
/// children keep verbatim argv by their own branches in
/// external_command_for_named_program. The attached forms below do not
/// start with `/`, so they are not shell-namespace spellings and DO
/// reach this funnel for every non-verbatim class; rewriting them is
/// still safe for a POSIX-aware child, because `nul` is the very Win32
/// device name its own layer would resolve the token to.
///
/// Value positions covered, mirroring the MSYS attached-value forms:
/// the whole word (`/dev/null`), an assignment / long-option value
/// (`FOO=/dev/null`, `--output=/dev/null`), and a short-option attached
/// value (`-o/dev/null`). The general contract exemption for attached
/// `--opt=/x` PATH values (docs/windows-path-contract.md L2: switch
/// tokens are not rewritten) is untouched — it governs path values,
/// whose translation is a root-map heuristic; `/dev/null` is one fixed
/// device token with exactly one native spelling, not a heuristic.
/// Matching is exact, like the existing device table
/// (`shell_path_to_windows`, `is_shell_null_device`): case variants
/// (`/DEV/NULL`), a trailing slash (`/dev/null/`), and longer paths that
/// merely contain the component (`/foo/dev/null`, `/dev/null/x`,
/// `/dev/nullfoo`, relative `dev/null`) are NOT rewritten.
pub(super) fn native_null_device_argument(arg: &str) -> Option<String> {
    if arg == "/dev/null" {
        return Some("nul".to_string());
    }
    // Assignment / long-option attached value: the token after the last
    // '='. The prefix must be a plausible name/switch — non-empty, with
    // no path separator, whitespace or quote — so path-, sentence- or
    // quoted-literal-shaped data that happens to end in `=/dev/null` is
    // not rewritten.
    if let Some(eq) = arg.rfind('=') {
        let prefix = &arg[..eq];
        if &arg[eq + 1..] == "/dev/null"
            && !prefix.is_empty()
            && !prefix.contains('/')
            && !prefix.contains('\\')
            && !prefix.contains('"')
            && !prefix.contains('\'')
            && !prefix.contains(char::is_whitespace)
        {
            return Some(format!("{prefix}=nul"));
        }
        return None;
    }
    // Short-option attached value: `-` + option letters + `/dev/null`
    // (`-o/dev/null`, bundled `-so/dev/null`). Long options (`--...`)
    // only reach the token through the '=' form above.
    if let Some(rest) = arg.strip_prefix('-') {
        if !rest.starts_with('-') {
            if let Some(opts) = rest.strip_suffix("/dev/null") {
                if !opts.is_empty() && opts.bytes().all(|b| b.is_ascii_alphanumeric()) {
                    return Some(format!("-{opts}nul"));
                }
            }
        }
    }
    None
}

pub(super) fn external_argument_path<S: BuildHasher>(
    arg: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    if cfg!(windows) {
        if let Some(repaired) = repair_windows_drive_slash_argument(arg) {
            return repaired;
        }

        // A leading backslash is a valid native argument spelling (and is
        // commonly used by utilities for escape sequences such as `\\n`).
        // Only slash-prefixed shell paths belong to the logical root; treating
        // `\\n` as `/n` changes data arguments into paths under the shell root.
        if arg.starts_with('\\') {
            return arg.to_string();
        }
        // rubash#1506: the null device has no Windows file under its
        // POSIX spelling, so a native child (the only class that reaches
        // this funnel without an in-child POSIX layer for the token)
        // receives `nul`. See native_null_device_argument for the class
        // boundary — /dev/std* and /dev/fd/N still pass through below.
        let normalized = normalize_external_posix_path(arg);
        let null_candidate = if arg.starts_with("///") {
            normalized.as_str()
        } else {
            arg
        };
        if let Some(translated) = native_null_device_argument(null_candidate) {
            return translated;
        }
        if !normalized.starts_with('/') {
            return arg.to_string();
        }

        let drive_path = normalized.len() >= 3
            && normalized.as_bytes()[0] == b'/'
            && normalized.as_bytes()[2] == b'/'
            && normalized.as_bytes()[1].is_ascii_alphabetic();
        if drive_path {
            let drive = normalized.as_bytes()[1].to_ascii_lowercase();
            let translated = shell_path_to_windows(arg, env_vars);
            // `/c/...` WITH path components is Rubash's explicit POSIX
            // display-path spelling and must be translated even before
            // the target is created. The root forms stay verbatim for
            // EVERY drive (niubash#779, owner ruling 2026-11-01): `/X/`
            // returns below, and bare `/X` never reaches this branch (it
            // falls through untranslated). A root-form token is
            // indistinguishable from a switch in the receiving program's
            // grammar — `/c` is both the C-drive root spelling and
            // cmd.exe's run-and-exit flag — and the #779 experiment round
            // killed every discriminating rule (unconditional translation
            // and the existence gate score identically on the killing
            // rows). Drive c's root forms used to fall through and
            // translate, which also corrupted data-shaped operands (a
            // native `tr '/c/' X` received `C:\` as its SET1). The
            // spellings that reach a drive root for a native child are
            // `/X/.`, `/mnt/X/` and the native `X:/` form.
            // Option B (niubash#124(b)): other `/X/...` operands translate
            // UNCONDITIONALLY for native children — existence-gating here
            // was the source of one argv arriving as `D:\a` + `/d/b`
            // mixed dialect (target exists -> translated, target missing
            // -> verbatim). GNU hands argv verbatim to execve
            // (execute_cmd.c:6119-6127 shell_execve); the only reason a
            // native child gets a translated operand at all is that it
            // has no POSIX layer of its own, and such a child needs the
            // Windows spelling for MISSING targets too (an output file
            // being created). The POSIX-aware children that made the
            // exists() gate look safe (regexes, git pathspecs, sed/awk
            // fragments) now receive verbatim argv (posix_aware_child in
            // external_command_for_named_program), so the ambiguity class
            // no longer flows through here. The legacy escape hatch
            // (__RUBASH_ARGV_DIALECT=legacy) restores the gated behavior.
            if normalized.len() <= 3 {
                return arg.to_string();
            }
            if drive != b'c' && argv_dialect_legacy(env_vars) && !translated.exists() {
                return arg.to_string();
            }
            return translated.to_string_lossy().into_owned();
        }
        if windows_external_absolute_argument_needs_translation(&normalized, env_vars) {
            return shell_path_to_windows(arg, env_vars)
                .to_string_lossy()
                .into_owned();
        }

        if arg.starts_with("///") {
            normalized
        } else {
            arg.to_string()
        }
    } else {
        arg.to_string()
    }
}

/// Whether an external child at `program` receives Windows-native environment
/// variable values (unixwin/niubash#1001). Mirrors the child-class split in
/// `external_command_for_named_program`: shell-wrapped scripts, namespace
/// bridges (`wsl`/`ssh`/etc.), and POSIX-aware WinuxCmd applets stay in the
/// POSIX namespace, while native Windows executables receive converted paths.
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor) fn external_child_uses_native_env<S: BuildHasher>(
    program: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    #[cfg(windows)]
    {
        let shell_wrapped = !is_windows_powershell_script(program)
            && !is_windows_batch_file(program)
            && should_run_with_shell(program);
        if shell_wrapped {
            return false;
        }
        if !argv_dialect_legacy(env_vars) && is_namespace_bridge_program(program) {
            return false;
        }
        if !argv_dialect_legacy(env_vars) && posix_aware_child(program, env_vars) {
            return false;
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = (program, env_vars);
        false
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn env_var_excluded_by_rubash_conv_excl<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let Some(excl) = env_vars
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("__RUBASH_ENV_CONV_EXCL"))
        .map(|(_, v)| v.as_str())
    else {
        return false;
    };
    for pattern in excl.split(';').filter(|p| !p.is_empty()) {
        if pattern == "*" {
            return true;
        }
        if let Some(exact) = pattern.strip_suffix('=') {
            if name.eq_ignore_ascii_case(exact) {
                return true;
            }
        } else if name.len() >= pattern.len() && name[..pattern.len()].eq_ignore_ascii_case(pattern)
        {
            return true;
        }
    }
    false
}

/// Convert POSIX-style paths inside an environment variable value to Windows
/// form for a native child process (unixwin/niubash#1001), honoring
/// `__RUBASH_ENV_CONV_EXCL` and keeping contract-verbatim variables (`PWD`,
/// `OLDPWD`, `PATH`, `TMPDIR`, `__RUBASH_*`), URLs, and non-path values
/// untouched.
#[cfg_attr(not(windows), allow(dead_code))]
pub(in crate::executor) fn external_env_value<S: BuildHasher>(
    name: &str,
    value: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    #[cfg(windows)]
    {
        if value.is_empty()
            || name.eq_ignore_ascii_case("PATH")
            || name.eq_ignore_ascii_case("TMPDIR")
            || name.eq_ignore_ascii_case("PWD")
            || name.eq_ignore_ascii_case("OLDPWD")
            || name.eq_ignore_ascii_case("__RUBASH_ENV_CONV_EXCL")
            || name.eq_ignore_ascii_case("MSYS2_ARG_CONV_EXCL")
            || name.eq_ignore_ascii_case("MSYS_NO_PATHCONV")
            || name == "_"
            || name.starts_with("__RUBASH_")
            || env_var_excluded_by_rubash_conv_excl(name, env_vars)
        {
            return value.to_string();
        }
        if value.starts_with('/') && value.contains(':') {
            let segments: Vec<&str> = value.split(':').collect();
            if segments.len() >= 2 && segments.iter().all(|seg| seg.starts_with('/')) {
                return segments
                    .into_iter()
                    .map(|seg| external_argument_path(seg, env_vars))
                    .collect::<Vec<_>>()
                    .join(";");
            }
        }
        external_argument_path(value, env_vars)
    }
    #[cfg(not(windows))]
    {
        let _ = (name, env_vars);
        value.to_string()
    }
}

pub(super) fn windows_external_absolute_argument_needs_translation<S: BuildHasher>(
    normalized: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    // A bare "/" is an operand character under POSIX, not a path only the
    // shell can decide: `expr 10 / 3` uses it as the division operator and
    // `tr / X` as a SET1 member (unixwin/niubash#153). GNU hands argv
    // verbatim to execve (execute_cmd.c:6126 shell_execve) and never
    // rewrites arguments, so the Windows adaptation may only translate
    // unambiguously path-shaped operands. Path-consuming children (`ls /`)
    // resolve "/" through their own POSIX layer, which lands on their
    // installation root — the same tree the shell-root translation targeted.
    if normalized == "/" {
        return false;
    }

    // /dev/* pseudo-device operands pass through literally: POSIX-aware
    // children resolve them against their own descriptor table (winuxcmd's
    // native_path layer maps /dev/std* and /dev/fd/N to the real fds,
    // MSYS2/Cygwin tools via their emulation, and /dev/null -> NUL). Shell-
    // side translation to CONOUT$/CONIN$/NUL either dangles (a shell-root
    // `dev/stdout` path) or pins the child to the console device instead
    // of its actual fd — `echo x | tee /dev/stdout | wc -l` must write the
    // pipe, not CONOUT$ (unixwin/rubash#120). Redirect targets still go
    // through shell_path_to_windows, which owns the fd/console mapping.
    // Sole exception, handled before this predicate is consulted: the
    // exact /dev/null token is rewritten to `nul` for native children in
    // external_argument_path (native_null_device_argument, rubash#1506)
    // — it names no descriptor, so the #120 fd rationale does not apply,
    // and a native child has no layer that could resolve the POSIX
    // spelling. The fd-bound members below stay literal for every class.
    if normalized == "/dev" || normalized.starts_with("/dev/") {
        return false;
    }

    // Virtual system roots (unixwin/niubash#164) resolve through the root
    // map for native children exactly as they already did before the
    // extraction; see windows_virtual_system_root_argument for the class.
    if windows_virtual_system_root_argument(normalized, env_vars) {
        return true;
    }

    // /mnt/X drive paths need translation for all drive letters.
    // Must be exactly /mnt/X or /mnt/X/... to avoid false matches like /mnt/cfoo.
    if windows_mnt_drive_argument(normalized) {
        return true;
    }

    false
}

/// unixwin/niubash#164: whether a POSIX-shaped argument names a VIRTUAL
/// SYSTEM ROOT — /usr, /etc, /tmp, /home, /bin, ... — a location that
/// exists only in the shell's root map (`shell_path_to_windows`, the same
/// funnel the `cd` builtin resolves through: `cd /usr/bin` reaches the
/// install tree, `pwd` echoes /usr/bin), not on the host filesystem. This
/// is a third POSIX argument shape beside the single-character `/` operand
/// (niubash#153) and the `/X/` drive forms (niubash#62): a drive form
/// names a real host location the child's own POSIX layer resolves
/// (WinuxCmd native_path.cppm normalize_api_operand converts /d/repo/file
/// in-child; MSYS2 runtimes do the same), but no non-shell child maps
/// virtual roots — WinuxCmd falls back to the CURRENT DRIVE root (probed
/// 2026-10-02 against build-dev WinuxCmd 1.0.3: `winuxcmd ls /usr/bin` ->
/// "cannot access '/usr/bin'" while `winuxcmd ls /c/Windows` succeeds),
/// and native exes / cmd.exe have no POSIX layer at all. MSYS confirms
/// the split at its own Win32 boundary: for native children the runtime
/// converts /usr/bin -> <install>/usr/bin and /tmp -> the user temp dir
/// (Git Bash 2026-10-02 probe: `cmd //c echo /usr/bin` prints
/// D:/Git/usr/bin, `/tmp` prints the %TEMP% spelling).
///
/// The targets are exactly the existing root map's entries — this
/// function invents nothing: /tmp and /var/tmp resolve to the per-user
/// temp base (niubash#94), /home to the real home's parent
/// (HOME/USERPROFILE), and the install-tree components {bin,etc,lib,
/// lib64,opt,sbin,usr,var} join below the configured shell root
/// (__RUBASH_SHELL_ROOT / RUBASH_ROOT) with the same Option B gating
/// native children already use (niubash#124(b)). `normalized` must
/// already be
/// backslash-folded; only `/`-prefixed spellings name the namespace.
pub(super) fn windows_virtual_system_root_argument<S: BuildHasher>(
    normalized: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    if !normalized.starts_with('/') {
        return false;
    }

    // /tmp is a per-user temporary namespace, not part of the install
    // tree (niubash#94): it maps through the temp base even when no shell
    // root is configured, so it is root-map-shaped for every child class.
    if normalized == "/tmp" || normalized.starts_with("/tmp/") {
        return true;
    }

    if normalized == "/var/tmp" || normalized.starts_with("/var/tmp/") {
        return true;
    }

    if normalized == "/home" || normalized.starts_with("/home/") {
        return windows_real_home_path(env_vars).is_some()
            || configured_shell_root(env_vars).is_some();
    }

    // The /etc system-file quartet (rubash#4721) resolves through
    // shell_path_to_windows to the Windows resolver files in every
    // configuration - the mapping does not depend on a configured
    // shell root - so the four names are root-map-shaped for argv
    // translation unconditionally.
    if matches!(
        normalized,
        "/etc/hosts" | "/etc/networks" | "/etc/services" | "/etc/protocols"
    ) {
        return true;
    }

    if configured_shell_root(env_vars).is_some()
        && matches!(
            normalized.split('/').nth(1),
            Some("bin" | "etc" | "lib" | "lib64" | "opt" | "sbin" | "usr" | "var")
        )
    {
        // Option B (niubash#124(b)): translate shell-root-prefixed operands
        // unconditionally — the previous exists() gate split one argv into
        // mixed dialects (an existing /etc/config became root\etc\config
        // while a missing sibling stayed /etc/...). Only the legacy escape
        // hatch keeps the existence probe.
        return !argv_dialect_legacy(env_vars)
            || shell_path_to_windows(normalized, env_vars).exists();
    }

    false
}

/// WSL drive form `/mnt/X` (and `/mnt/X/...`), for the argv funnel.
///
/// This is the shape `shell_path_to_windows` already maps to `X:\` (see its
/// `/mnt/` branch), so the engine-side translation exists and is tested —
/// what was missing was routing the *external argument* path through it.
/// WinuxCmd cannot resolve the form itself: `normalize_api_operand_w` folds
/// `/cygdrive/d/...` into `/d/...` and then maps a bare `/X/...` drive
/// letter, but its drive-letter test requires the letter to be followed by
/// a separator or end-of-string, which `/mnt/c` (letter `m` followed by
/// `n`) never satisfies. Keeping the operand verbatim for POSIX-aware
/// children therefore handed every applet an unresolvable path
/// (unixwin/WinuxCmd#1145, the `/d/...` sibling).
///
/// Must be exactly `/mnt/X` or `/mnt/X/...`: `/mnt/cfoo` and `/mnt/123` are
/// ordinary POSIX-shaped words, not drive forms.
pub(super) fn windows_mnt_drive_argument(normalized: &str) -> bool {
    if !normalized.starts_with("/mnt/") || normalized.len() < 6 {
        return false;
    }
    let bytes = normalized.as_bytes();
    bytes[5].is_ascii_alphabetic() && (normalized.len() == 6 || bytes[6] == b'/')
}

/// unixwin/niubash#164: the root-map translation itself for one argv word,
/// applied at the single argv funnel (external_command_for_named_program)
/// so that EVERY non-shell child class receives the same resolved form:
/// the winuxcmd dispatcher and applets under the tree (posix_aware), the
/// cmd.exe command processor (whose slash switches must stay verbatim —
/// only the multi-component root names translate), and plain native exes.
/// GNU hands argv verbatim to execve (execute_cmd.c:6119-6127
/// shell_execve); the only Windows-side rewrites are the ones the child
/// cannot perform itself, and resolving the shell's own virtual namespace
/// is one of them (the applet's native layer covers drive forms and
/// /dev/*, not the roots — see windows_virtual_system_root_argument).
///
/// Returns None when the word keeps its per-child dialect: MSYS/Cygwin
/// drive forms the child's own native layer resolves (`/d/x`,
/// `/cygdrive/d/x` — WinuxCmd `native_path.cppm normalize_api_operand_w`
/// owns both), the bare `/` operand (niubash#153), /dev/* (rubash#120),
/// switches and data words, a leading-backslash spelling (escape data,
/// external_argument_path's rule), a legacy-dialect session
/// (__RUBASH_ARGV_DIALECT=legacy reverts to the pre-fix behavior), or a
/// shell-wrapped child — a child SHELL (ENOEXEC re-entry model,
/// execute_cmd.c:6252) resolves /usr/... through its own identical root
/// map and must see the words verbatim.
///
/// `/mnt/X` WSL drive forms do NOT belong to that verbatim set.
///
/// Why the verbatim set exists at all (niubash#62, the design that produced
/// it): `ls /d/` and `grep -F "/h/"` are textually identical, so the shell
/// cannot separate "drive path" from "pattern" by shape alone. niubash#164
/// resolved that by making the split PER-CHILD rather than per-name-list —
/// one argv arrives in exactly one form, and the child that owns a POSIX
/// layer decodes it. Two constraints bound this fix:
///
/// - niubash#62: "WinuxCmd (coreutils) must NOT change — the rule stays in
///   the shell layer." So this is fixed here, not by teaching WinuxCmd
///   `/mnt`.
/// - niubash#164: "要么都翻、要么都不翻，不应按命令名单切分" — the same path
///   must reach every child class in the same form.
///
/// `/mnt/X` satisfies neither half of the verbatim premise. WinuxCmd's
/// `native_path.cppm normalize_api_operand_w` folds `/cygdrive/d/...` into
/// `/d/...` and then maps a bare `/X/...` drive letter, but its letter test
/// requires a separator or end-of-string after the letter — `mnt` does not
/// satisfy it, and a repo-wide code search for `mnt` under unixwin/WinuxCmd
/// returns only docs and scripts, no parsing arm. No native exe has a POSIX
/// layer at all. So unlike `/d/x` and `/cygdrive/d/x`, `/mnt/X` is resolved
/// by NOBODY on the child side and must be translated engine-side for every
/// child class, exactly like the virtual system roots.
///
/// `cd` never exposed the gap: the builtin resolves through
/// `shell_path_to_windows`, which does own a `/mnt` branch, so the split
/// only surfaces once the same path is handed to an external child
/// (`cd /mnt/c` worked while `ls /mnt/c` and every other applet failed).
/// unixwin/WinuxCmd#1145 is the `/d/...` sibling of this gap.
#[cfg(windows)]
pub(super) fn translated_virtual_system_root_argument<S: BuildHasher>(
    arg: &str,
    shell_wrapped: bool,
    env_vars: &HashMap<String, String, S>,
) -> Option<String> {
    if shell_wrapped || argv_dialect_legacy(env_vars) || !arg.starts_with('/') {
        return None;
    }
    let normalized = normalize_external_posix_path(arg);
    (windows_virtual_system_root_argument(&normalized, env_vars)
        || windows_mnt_drive_argument(&normalized))
    .then(|| {
        // niubash#177: the translated spelling goes through the operand
        // resolution so a WinuxCmd-tree file operand (`/usr/bin/seq`, only
        // `seq.exe` on disk) reaches the child in the spelling it can
        // open. Existence-checked: existing files, directories and
        // neither-spelling misses keep the plain translated form.
        windows_operand_file_path(shell_path_to_windows(arg, env_vars), env_vars)
            .to_string_lossy()
            .into_owned()
    })
}

/// unixwin/niubash#346: whether an argument is a shell-tree spelling — the
/// bare `/`, a virtual system root (`/usr`, `/etc`, `/tmp`, `/var/tmp`,
/// `/home`, `/bin`, ...), the `/mnt/X` WSL drive form, or `/dev/*`. The
/// bundled coreutils (WinuxCmd) resolve these through their own shell-tree
/// layer (`native_path.cppm shell_tree_to_native_w`), so they must reach such
/// a child verbatim. Every other child class still gets the native form via
/// `translated_virtual_system_root_argument` plus `external_argument_path`.
///
/// Drive forms (`/d/x`, `/cygdrive/d/x`) are deliberately NOT included: they
/// keep the engine translation from rubash#592, so the coreutils still receive
/// the Windows spelling today's shipped toolchain is guaranteed to open.
#[cfg(windows)]
pub(super) fn windows_shell_namespace_argument<S: BuildHasher>(
    arg: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    if !arg.starts_with('/') {
        return false;
    }
    let normalized = normalize_external_posix_path(arg);
    if normalized == "/" {
        return true;
    }
    if normalized == "/dev" || normalized.starts_with("/dev/") {
        return true;
    }
    windows_virtual_system_root_argument(&normalized, env_vars)
        || windows_mnt_drive_argument(&normalized)
}

pub(super) fn dispatcher_command_name(command_name: &str) -> String {
    if let Some(name) = logical_bin_command_name_any_platform(command_name) {
        return name;
    }
    command_name
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(command_name)
        .to_string()
}

pub(super) fn logical_bin_command_name_any_platform(name: &str) -> Option<String> {
    let normalized = name.replace('\\', "/");
    let rest = normalized
        .strip_prefix("/bin/")
        .or_else(|| normalized.strip_prefix("/usr/bin/"))
        .or_else(|| normalized.strip_prefix("/usr/local/bin/"))?;
    if rest.is_empty() || rest.contains('/') || rest.contains('\\') {
        return None;
    }
    Some(rest.to_string())
}

pub(super) fn current_shell_processor() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

pub(super) fn is_windows_powershell_script(path: &Path) -> bool {
    cfg!(windows)
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ps1"))
}

pub(super) fn is_windows_batch_file(path: &Path) -> bool {
    cfg!(windows)
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "bat" | "cmd"))
}

pub(super) fn windows_powershell_processor<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    find_user_command("pwsh", env_vars)
        .or_else(|| find_user_command("powershell", env_vars))
        .or_else(|| {
            let system_root = env_vars
                .get("SystemRoot")
                .or_else(|| env_vars.get("WINDIR"))
                .cloned()
                .or_else(|| crate::executor::session_env::active_session_env_var("SystemRoot"))
                .or_else(|| crate::executor::session_env::active_session_env_var("WINDIR"))?;
            let path = PathBuf::from(system_root)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe");
            path.is_file().then_some(path)
        })
        .unwrap_or_else(|| PathBuf::from("pwsh"))
}

pub(super) fn windows_command_processor() -> PathBuf {
    crate::executor::session_env::active_session_env_var("ComSpec")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"))
}

pub(super) fn is_windows_command_processor(path: &Path) -> bool {
    cfg!(windows)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("cmd.exe"))
}

pub(super) fn cmd_compatible_windows_path(path: &Path) -> PathBuf {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !cfg!(windows) {
        return path;
    }

    let value = path.to_string_lossy();
    if let Some(rest) = value.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = value.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

#[cfg(windows)]
pub fn apply_required_windows_child_environment<S: BuildHasher>(
    process: &mut Command,
    env_vars: &HashMap<String, String, S>,
) {
    for (name, value) in required_windows_child_environment_pairs(env_vars) {
        process.env(name, value);
    }
}

/// The data form of [`apply_required_windows_child_environment`]:
/// the (name, value) pairs it would set on a child, in its order.
/// The two forms share this one body.
#[cfg(windows)]
pub fn required_windows_child_environment_pairs<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = Vec::new();
    for name in ["SystemRoot", "WINDIR", "ComSpec"] {
        let value = env_vars
            .get(name)
            .cloned()
            .or_else(|| crate::executor::session_env::active_session_env_var(name));
        if let Some(value) = value {
            if !value.contains('\0') {
                pairs.push((name.to_string(), value));
            }
        }
    }

    let home = env_vars
        .get("USERPROFILE")
        .cloned()
        .or_else(|| crate::executor::session_env::active_session_env_var("USERPROFILE"))
        .or_else(|| {
            env_vars.get("HOME").map(|value| {
                shell_path_to_windows(value, env_vars)
                    .to_string_lossy()
                    .into_owned()
            })
        });

    if let Some(home) = home.filter(|value| !value.trim().is_empty() && !value.contains('\0')) {
        let native_home = home.replace('/', "\\");
        // GNU variables.c make_env_array_from_var_list copies the value cell
        // byte-for-byte: an explicitly exported HOME (any form) wins over
        // any derived default. Fill-if-missing mirrors the env-builtin
        // path's materialize_required_windows_env or_insert semantics — the
        // previous unconditional clobber replaced a user's POSIX-form HOME
        // with the USERPROFILE-derived native form on every spawn (the
        // rubash#329 source-(a) family, niubash#149), and the drive colon
        // then broke child scripts splicing $HOME into s:...: patterns.
        if !env_vars.contains_key("USERPROFILE") {
            pairs.push(("USERPROFILE".to_string(), native_home.clone()));
        }
        if !env_vars.contains_key("HOME") {
            pairs.push(("HOME".to_string(), native_home.clone()));
        }
        if let Some((drive, path)) = windows_drive_and_home_path(&native_home) {
            if !env_vars.contains_key("HOMEDRIVE") {
                pairs.push(("HOMEDRIVE".to_string(), drive));
            }
            if !env_vars.contains_key("HOMEPATH") {
                pairs.push(("HOMEPATH".to_string(), path));
            }
        }
        let base = native_home.trim_end_matches('\\');
        if !env_vars.contains_key("APPDATA") {
            pairs.push(("APPDATA".to_string(), format!("{base}\\AppData\\Roaming")));
        }
        if !env_vars.contains_key("LOCALAPPDATA") {
            pairs.push((
                "LOCALAPPDATA".to_string(),
                format!("{base}\\AppData\\Local"),
            ));
        }
    }
    pairs
}

#[cfg(not(windows))]
pub fn apply_required_windows_child_environment<S: BuildHasher>(
    _process: &mut Command,
    _env_vars: &HashMap<String, String, S>,
) {
}

#[cfg(not(windows))]
pub fn required_windows_child_environment_pairs<S: BuildHasher>(
    _env_vars: &HashMap<String, String, S>,
) -> Vec<(String, String)> {
    Vec::new()
}

#[cfg(windows)]
pub(super) fn windows_drive_and_home_path(path: &str) -> Option<(String, String)> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let drive = path[..2].to_string();
    let rest = path[2..].trim_start_matches(['\\', '/']);
    Some((drive, format!("\\{}", rest.replace('/', "\\"))))
}

/// GNU findcmd.c:113 file_status: FS_EXECABLE requires eaccess(name, X_OK)
/// == 0 (the access() fallback branch at findcmd.c:156-157). Real-uid
/// access matches that fallback; the effective-uid variant only differs for
/// setuid shells.
#[cfg(unix)]
pub(super) fn file_is_executable(path: &Path) -> bool {
    let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else {
        return false;
    };
    unsafe { libc::access(cpath.as_ptr(), libc::X_OK) == 0 }
}

/// GNU hashcmd.c phash_search: `hash -t` resolves a stored relative path
/// through its `./`-prefixed form when that form is executable.
/// GNU findcmd.c:214-223 `executable_file` requires FS_EXECABLE **and**
/// not a directory: a bare access(X_OK) admits every directory (search
/// permission), which made `phash_search_spelling` return `"./"` for a
/// stored empty path (rubash#3824) and let `hash`/`type -a` accept
/// non-executable files (rubash#3825). `is_dir` stats through symlinks,
/// matching file_status's stat: a symlink to a directory is out, a
/// symlink to an executable file is in, a dangling symlink fails access.
#[cfg(unix)]
pub(crate) fn is_executable_file(path: &Path) -> bool {
    !path.is_dir() && file_is_executable(path)
}

#[cfg(not(unix))]
pub(crate) fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// The completion-listing face of command executability — GNU
/// bashline.c:2005 command_word_completion_function lists PATH files
/// through findcmd.c file_status, which requires the execute bit
/// (findcmd.c:104-135). This is NOT [`is_executable_file`]:
///
/// - Unix: access X_OK (symlink-following per rubash#1265) MINUS
///   directories: findcmd.c file_status stats first and returns
///   FS_EXISTS|FS_DIRECTORY for a directory — "not 'executable' in the
///   sense of the shell" — while a bare access(X_OK) admits every
///   directory (search permission), which listed PATH directories as
///   command candidates (rubash#2600; the Windows arm below has
///   always excluded them). `is_dir` stats through symlinks, matching
///   file_status's stat: a symlink to a directory is out, a symlink
///   to an executable file is in, a dangling symlink fails access.
/// - Windows: there is no execute bit, and a bare `is_file()` admits
///   every data file in every PATH directory (C:\Windows\System32 alone
///   contributes ~4700 DLL/PNG/MOF "commands" to `compgen -c`, niubash
///   #803). The Windows executability rule is the spawn rule
///   `executable_candidate` applies: an extension in PATHEXT
///   (exe/com/bat/cmd/ps1, `executable_extensions`), or no extension at
///   all (CreateProcess starts extensionless PE images, and the engine's
///   own resolution accepts the bare file after its PATHEXT probes).
///   Data files (.dll/.png/.mof/.json/...) are not commands.
#[cfg(unix)]
pub(crate) fn completion_executable_qualifies<S: BuildHasher>(
    path: &Path,
    _env_vars: &HashMap<String, String, S>,
) -> bool {
    !path.is_dir() && is_executable_file(path)
}

#[cfg(not(unix))]
pub(crate) fn completion_executable_qualifies<S: BuildHasher>(
    path: &Path,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    if path.is_dir() || !path.is_file() {
        return false;
    }
    match path.extension().and_then(|ext| ext.to_str()) {
        None => true,
        Some(ext) => {
            let lower = ext.to_ascii_lowercase();
            executable_extensions(env_vars)
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(&lower))
        }
    }
}

/// Issue #2093: the literal-file existence gate for the registry's
/// `SlashKind::RedirectToBuiltin` spellings (/bin and /usr/bin of
/// echo, printf, pwd). GNU findcmd.c:383-385 treats a slash-bearing
/// word as an absolute program — search_for_command hands it to execve
/// verbatim, so when the path names a real file, that FILE answers
/// (--help/--version banners, no shell-option sensitivity, physical
/// pwd) and the builtin claim must stand down. The probe is exactly
/// the literal resolution `find_user_command_uncached`'s slash branch
/// performs FIRST (anchor_at_session_cwd over shell_path_to_windows,
/// then executable_candidate) — deliberately without that branch's
/// Windows basename-PATH fallbacks, so a PATH-resolvable `echo` with
/// no literal file at the translated spelling keeps the emulated
/// answer (the Windows no-/bin default stays a redirect). An existing
/// but non-executable literal file also keeps the redirect, per the
/// issue's two-clause gate (存在且可执行 -> 真实 exec，缺席 -> 维持改道).
pub(crate) fn literal_executable_file<S: BuildHasher>(
    spelling: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let candidate = anchor_at_session_cwd(shell_path_to_windows(spelling, env_vars), env_vars);
    executable_candidate(&candidate, env_vars).is_some()
}

/// rubash#2717: GNU findcmd.c file_status qualification for a
/// slash-bearing name at the DESCRIBE faces (builtins/type.def
/// describe_command): an absolute_program name is reported only
/// when file_status grants FS_EXECABLE — an existing, executable,
/// non-directory file. file_status never sets FS_EXECABLE for a
/// directory, and a missing or non-executable file earns no report
/// at all — unlike the slash-free PATH walk, whose file_to_lose_on
/// hit IS reported (findcmd.c:591/695); execution keeps that
/// lose-on semantics, only the describe faces qualify here. The
/// probe folds the stored E400 pair (rubash#3076) and anchors at
/// the session cwd, exactly like find_user_command's slash branch.
pub(crate) fn slash_name_is_describable<S: BuildHasher>(
    spelling: &str,
    env_vars: &HashMap<String, String, S>,
) -> bool {
    let folded = crate::executor::substitution_metadata::fold_literal_char_escapes(spelling);
    let candidate = anchor_at_session_cwd(shell_path_to_windows(&folded, env_vars), env_vars);
    #[cfg(unix)]
    {
        std::fs::metadata(&candidate)
            .is_ok_and(|meta| meta.is_file() && file_is_executable(&candidate))
    }
    #[cfg(not(unix))]
    {
        executable_candidate(&candidate, env_vars).is_some()
    }
}

pub(super) fn executable_candidate<S: BuildHasher>(
    path: &Path,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    // Extensionless names probe every PATHEXT candidate before the bare file
    // (native wrappers like `code.cmd` win over an extensionless `code`).
    // The post-is_file pass below must not repeat that same scan on a miss.
    let probed_extensions = cfg!(windows) && path.extension().is_none();
    if probed_extensions {
        if let Some(candidate) = executable_extension_candidate(path, env_vars) {
            return Some(candidate);
        }
    }

    if path.is_file() {
        return Some(path.to_path_buf());
    }

    if cfg!(windows) && !probed_extensions {
        return executable_extension_candidate(path, env_vars);
    }

    None
}

pub(super) fn executable_extension_candidate<S: BuildHasher>(
    path: &Path,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    for ext in executable_extensions(env_vars) {
        let candidate = path.with_extension(ext);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn executable_extensions<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Vec<String> {
    let mut exts = env_vars
        .get("PATHEXT")
        .cloned()
        .or_else(|| crate::executor::session_env::active_session_env_var("PATHEXT"))
        .map(|value| {
            value
                .split(';')
                .filter_map(|ext| ext.trim().trim_start_matches('.').split_whitespace().next())
                .filter(|ext| !ext.is_empty())
                .map(str::to_ascii_lowercase)
                .collect()
        })
        .unwrap_or_else(|| vec!["exe".into(), "com".into(), "bat".into(), "cmd".into()]);

    for ext in ["exe", "com", "bat", "cmd", "ps1"] {
        if !exts
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(ext))
        {
            exts.push(ext.into());
        }
    }
    exts
}

/// unixwin/niubash#177: the DATA-OPERAND form of the Win32 executable
/// extension resolution — the read-side counterpart of
/// `executable_candidate` above, which already covers command NAMES (PATH
/// lookup, `test -x`) and `shell_path_to_windows_for_lookup`.
///
/// GNU opens what it is handed verbatim: execve gets the word bytes
/// (execute_cmd.c:6128 `execve (command, args, env)` inside shell_execve)
/// and redir_open opens the expanded filename without rewriting
/// (redir.c:675, redir.c:702). On POSIX a `/usr/bin/seq` operand IS the
/// file; on Windows the Win32/NTFS namespace stores it as `seq.exe`, and
/// the POSIX layer must bridge that at its Win32 boundary — which is what
/// MSYS does: its runtime resolves an absent as-spelled name to the
/// existing `<name>.exe` (live probe on this machine, 2026-10-02: Git
/// Bash's MSYS head.exe, handed `D:\...\usr\bin\seq` with only
/// `seq.exe` on disk, opens it and reads the exe bytes — the fallback is
/// in the MSYS runtime, not in coreutils). WinuxCmd applets have no such
/// runtime layer, so the translation layer must hand them the resolved
/// spelling itself: `head -1 /usr/bin/seq` under the root map used to
/// open `...\usr\bin\seq` and fail with "cannot open" (niubash#177) while
/// `test -f /usr/bin/seq` answered YES through the lookup form above —
/// one namespace, two contradictory views.
///
/// Order is the MSYS open/exec order, existence-checked both ways:
/// 1. as-spelled exists (file, directory, symlink): hand exactly that
///    spelling. A directory `seq` is the operand — it is never swapped
///    for a coincidental `seq.exe` (directory operands `ls /usr/bin`,
///    `cp x /etc` keep working with NO suffix appended);
/// 2. else the shell's own candidate set (`executable_candidate` — the
///    same resolution `test`/hash/PATH lookup apply, so children see the
///    namespace the shell's internal lookups see) picks the first
///    existing PATHEXT spelling;
/// 3. else the AS-SPELLED form stands — never a blind append: a name
///    missing under both spellings errors in the child exactly as it did
///    before this resolution existed.
pub(crate) fn windows_operand_file_path<S: BuildHasher>(
    path: PathBuf,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    if path.exists() {
        return path;
    }
    executable_candidate(&path, env_vars).unwrap_or(path)
}

pub(super) fn find_standard_unix_shell() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }

    ["/bin/sh", "/usr/bin/sh", "/bin/bash", "/usr/bin/bash"]
        .into_iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

pub(crate) fn has_path_separator(name: &str) -> bool {
    // GNU general.c:843 absolute_program(): only `/` makes a name absolute,
    // except under __MSYS__ where `\\` counts too — exactly the Windows /
    // unix split below. On unix `foo\bar` is an ordinary filename looked up
    // in PATH, not a path-bearing name.
    if cfg!(windows) {
        name.contains('/') || name.contains('\\')
    } else {
        name.contains('/')
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn is_standard_unix_bash_path(name: &str) -> bool {
    matches!(
        name.replace('\\', "/").as_str(),
        "/bin/bash" | "/usr/bin/bash"
    )
}

/// Basename of a single-component `/bin/X` or `/usr/bin/X` absolute path.
/// Deeper paths (`/bin/foo/bar`) return None: they are real filesystem
/// locations, not entries in the system tool namespace.
#[cfg(windows)]
pub(super) fn unix_bin_basename(name: &str) -> Option<&str> {
    let normalized = name.replace('\\', "/");
    let base = normalized
        .strip_prefix("/bin/")
        .or_else(|| normalized.strip_prefix("/usr/bin/"))?;
    if base.is_empty() || base.contains('/') {
        return None;
    }
    // `normalized` is a local String; return the basename taken from
    // `name` itself so the borrowed tail outlives the function.
    name.rsplit(['/', '\\'])
        .next()
        .filter(|base| !base.is_empty())
}
