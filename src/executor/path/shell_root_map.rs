#[allow(unused_imports)]
use super::command_spawn::*;
use super::windows_argv::*;
use super::*;

/// Whether a funnel resolution names an existing file to open
/// (Read) or the place a file is created/updated (Write). The
/// dual-layer /etc machine fallback is a Read affordance only:
/// a Write resolution always lands on the user layer, so a
/// redirect can never create or truncate a file in the read-only
/// machine layer (niubash#1144).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShellPathIntent {
    Read,
    Write,
}

pub(crate) fn shell_path_to_windows<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    shell_path_to_windows_with_intent(path, env_vars, ShellPathIntent::Read)
}

/// The write-intent form of [`shell_path_to_windows`]: identical
/// mapping, except the /etc machine-layer fallback never applies.
pub(crate) fn shell_path_to_windows_for_write<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    shell_path_to_windows_with_intent(path, env_vars, ShellPathIntent::Write)
}

pub(crate) fn shell_path_to_windows_with_intent<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
    intent: ShellPathIntent,
) -> PathBuf {
    let mapped = shell_path_to_windows_inner(path, env_vars, intent);
    if cfg!(windows) {
        map_ntfs_colon_components(mapped)
    } else {
        mapped
    }
}

/// Build a filesystem path from a name finalized by
/// [`crate::executor::substitution_metadata::fold_literal_char_escapes`].
/// On unix the bytes come from `folded_name_to_path_bytes`, so byte
/// chars emit their raw byte (GNU redir.c:298 / findcmd.c:623 pass the
/// name bytes verbatim); on Windows the folded string is already the
/// WTF-8 path spelling, so the string form is used unchanged.
/// Callers must gate on transport presence (see
/// `folded_name_to_path_bytes`): only a name that went through folding
/// may take this route. (rubash#3104 p23)
pub(crate) fn path_buf_from_folded_name(text: &str) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(
            &crate::executor::substitution_metadata::folded_name_to_path_bytes(text),
        ))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(text)
    }
}

/// rubash#359: on Windows the Win32/NTFS layer reads `:` in a path
/// component as the `name:stream` alternate-data-stream separator. A legal
/// POSIX filename like `2026-09-30 14:48:26 UTC.log` therefore fails open()
/// with EINVAL ("Invalid argument") — a single-colon name "succeeds" but
/// silently targets an ADS on a different host file. GNU bash has no such
/// rule (redir.c:298 redirection_expand expands the target as one word and
/// redir.c:706 redir_open passes it to open(2) verbatim; `:` is an ordinary
/// filename byte), and MSYS2/cygwin — the reference Windows POSIX layer —
/// stores such names by encoding `:` as U+F03A from the Unicode
/// private-use area in EVERY component (verified on this volume: Git
/// Bash's `a:b.log` occupies the on-disk name `61 F03A 62 2E 6C 6F 67`,
/// and its `x:y/z` tree is `x<F03A>y/z`, reachable by lookup under the
/// same spelling). Do the same in this, the single shell-name -> NT-name
/// funnel, so every consumer (redirect open, test/cd/stat, glob directory
/// walks) agrees on one backing file. `shell_path_display_from_windows`
/// reverses the encoding for shell-visible names (a plain replace, so it
/// already decodes at this same per-component granularity).
///
/// rubash#4188: the mapping used to stop at the final component, which
/// left every non-final colon literal — a directory the shell itself had
/// just created per-component (the named-mkdir chain, #4150) was
/// unreachable by lookup (`[ -d x:y/z ]`, `cd`, `ls` all missed). The
/// mapping is now per-component. The one exemption is the path's own
/// drive designator in its absolute form (`D:\`, `D:/`, also behind a
/// verbatim/device prefix `\\?\D:\`): that colon is the drive syntax,
/// not a filename byte. A bare `C:` reaching this funnel is a RELATIVE
/// colon name — the #4150 control shape, where Git Bash creates the
/// encoded name in the cwd — and a drive-relative `C:foo` or a
/// designator-shaped component mid-path is an ordinary colon component;
/// both encode like any other component.
pub(super) fn map_ntfs_colon_components(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if !text.contains(':') {
        return path;
    }
    // Byte offset where the filename components begin: skip a verbatim
    // or device-namespace prefix (`\\?\`, `\\.\`, either slash flavor),
    // then a drive designator — but only in its absolute form, i.e.
    // followed by a separator. All prefix bytes are ASCII, so the
    // offsets are char boundaries.
    let bytes = text.as_bytes();
    let mut start = 0;
    if bytes.len() >= 4
        && matches!(bytes[0], b'\\' | b'/')
        && matches!(bytes[1], b'\\' | b'/')
        && matches!(bytes[2], b'?' | b'.')
        && matches!(bytes[3], b'\\' | b'/')
    {
        start = 4;
    }
    if bytes.len() >= start + 3
        && bytes[start].is_ascii_alphabetic()
        && bytes[start + 1] == b':'
        && matches!(bytes[start + 2], b'\\' | b'/')
    {
        start += 2;
    }
    if !text[start..].contains(':') {
        return path;
    }
    PathBuf::from(format!(
        "{}{}",
        &text[..start],
        text[start..].replace(':', "\u{F03A}")
    ))
}

pub(super) fn shell_path_to_windows_inner<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
    intent: ShellPathIntent,
) -> PathBuf {
    // On Windows, a single leading backslash indicates a UNC path whose
    // prefix was consumed by shell backslash escaping.  For example, the
    // user types `cd \\DFDB-A1`, bash escaping reduces `\\` to `\`, and
    // the cd builtin receives `\DFDB-A1`.  Restore the UNC prefix so the
    // path is not misinterpreted as a logical-shell-relative path under
    // the shell root.  Paths like `\C:\...` (root-relative with drive
    // letter) are left to the normal normalization path.
    if cfg!(windows) && path.starts_with('\\') && !path.starts_with("\\\\") {
        let rest = &path[1..];
        if !(rest.len() >= 2
            && rest.as_bytes()[0].is_ascii_alphabetic()
            && rest.as_bytes()[1] == b':')
        {
            return PathBuf::from(format!("\\\\{}", rest));
        }
    }

    let normalized =
        collapse_posix_leading_slashes(&path.replace('\\', "/"), path.starts_with("\\\\"));
    let shell_root = configured_shell_root(env_vars);

    if cfg!(windows) && (normalized == "/dev/null" || normalized.eq_ignore_ascii_case("NUL")) {
        return PathBuf::from("NUL");
    }

    // Map the standard I/O pseudo-devices to Windows console devices,
    // minted in device-namespace form (`\\.\...`). The namespace form
    // is absolute, so no consumer can anchor it at a cwd: the bare
    // relative products this arm used to return (CON / CONIN$ /
    // CONOUT$) were cwd-joined by session_path and by
    // process-cwd-relative opens, and a directory-qualified
    // `C:\dir\CON` is an ordinary file on Windows, not the console —
    // `echo x > /dev/tty` created a real ./CON file (rubash#4151).
    // The device namespace names the console object itself from any
    // directory (crate::fd::is_dos_device_path already recognizes
    // the `\\.\` form). CON resolves to the input buffer under
    // GENERIC_READ and the screen buffer under GENERIC_WRITE, so a
    // single name covers `< /dev/tty` and `> /dev/tty` alike (GNU
    // open("/dev/tty") binds the controlling terminal). The /dev/std*
    // members name fds, not the console: every redirect face
    // classifies them through special_paths::fd_alias_target before
    // any filesystem open (redir.c:601 `_redir_special_filenames`),
    // so this mapping is the operand faces' landing (the emulated
    // file builtins and friends), never a redirect's.
    if cfg!(windows) {
        match normalized.as_str() {
            "/dev/stdin" => return PathBuf::from(r"\\.\CONIN$"),
            "/dev/stdout" | "/dev/stderr" => return PathBuf::from(r"\\.\CONOUT$"),
            "/dev/tty" => return PathBuf::from(r"\\.\CON"),
            _ => {}
        }
    }

    // /dev/shm is the POSIX shared-memory tmpfs (rubash#1899). It is a
    // real, writable directory namespace — not a capability device —
    // so it must not fall into the /dev sentinel arm below (which made
    // every /dev/shm file an unsupported-device error and sent data
    // to a literal enclave path instead). Like /var/tmp it plays the
    // temporary-files role in the simulation: a lazily materialized
    // directory below the per-user temp base (<temp>/dev/shm), kept
    // distinct from both /tmp and /var/tmp. This arm sits ahead of the
    // /dev arm for that reason.
    if cfg!(windows) && (normalized == "/dev/shm" || normalized.starts_with("/dev/shm/")) {
        if let Some(shm) = windows_shm_dir() {
            // Lazy materialization, same discipline as /var/tmp
            // (rubash#328): create only when a /dev/shm path is
            // actually resolved.
            let _ = std::fs::create_dir_all(&shm);
            return if normalized == "/dev/shm" {
                shm
            } else {
                let rest = normalized
                    .strip_prefix("/dev/shm/")
                    .unwrap_or_default()
                    .trim_start_matches('/');
                if rest.is_empty() {
                    shm
                } else {
                    shm.join(rest)
                }
            };
        }
    }

    // `/dev` is a capability namespace. Only specific /dev paths are mapped
    // on Windows; do not let unsupported fd/tty spellings become ordinary
    // files below the logical root.
    if cfg!(windows) && (normalized == "/dev" || normalized.starts_with("/dev/")) {
        return PathBuf::from(r"\\.\RUBASH_UNSUPPORTED_DEVICE");
    }

    if cfg!(windows) {
        if let Some(index) = windows_drive_absolute_tail_index(&normalized) {
            return PathBuf::from(normalized[index..].replace('/', "\\"));
        }
    }

    // rubash#566: the BARE drive root `/c` (no trailing slash, no further
    // component) is the same drive-form operand as `/c/` — boundary
    // contract B① accepts both spellings (`/c/...`, `/c/`, `/c/.`, `/D`
    // case-insensitive). The old `len() >= 3 && bytes[2] == b'/'` gate let
    // the two-letter spelling slip past this arm into the shell-root
    // mapping, where `map_logical_path` resolved it to <root>/c → ENOENT
    // (`cd /c` failed while `cd /c/` worked; a root that happens to carry
    // a `d/` directory made `cd /d` "work" by accident). Map the bare form
    // to the drive root exactly like its slashed sibling.
    if cfg!(windows)
        && normalized.len() >= 2
        && normalized.as_bytes()[0] == b'/'
        && normalized.as_bytes()[1].is_ascii_alphabetic()
        && (normalized.len() == 2 || normalized.as_bytes()[2] == b'/')
    {
        let drive = normalized.as_bytes()[1] as char;
        if normalized.len() == 2 {
            return PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase()));
        }
        let rest = normalized[3..].trim_start_matches('/');
        return PathBuf::from(
            format!("{}:\\{}", drive.to_ascii_uppercase(), rest).replace('/', "\\"),
        );
    }

    // Map /mnt/X drive paths to Windows drive letters (WSL-style convention).
    // This is a logical mapping, not a real directory - similar to /c/ -> C:\
    // Supports both /mnt/c and /mnt/c/some/path forms for all drive letters.
    // Must be exactly /mnt/X or /mnt/X/... to avoid false matches like /mnt/cfoo.
    if cfg!(windows) && normalized.starts_with("/mnt/") && normalized.len() >= 6 {
        let bytes = normalized.as_bytes();
        if bytes[5].is_ascii_alphabetic() && (normalized.len() == 6 || bytes[6] == b'/') {
            let drive = bytes[5] as char;
            let rest = if normalized.len() > 6 {
                normalized[7..].trim_start_matches('/')
            } else {
                ""
            };
            if rest.is_empty() {
                return PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase()));
            } else {
                return PathBuf::from(
                    format!("{}:\\{}", drive.to_ascii_uppercase(), rest).replace('/', "\\"),
                );
            }
        }
    }

    // Map /cygdrive/X drive paths to Windows drive letters (Cygwin-style
    // convention), exactly parallel to the /mnt/ branch above.
    // rubash#850: rubash's in-shell normalization had a /mnt arm but no
    // /cygdrive arm, so `cd`/`test`/`[[ ]]`/`source`/redirects reported
    // ENOENT for a path the bundled winuxcmd applets (ls/cat/cp, whose
    // normalize_api_operand_w already folds /cygdrive/d/... into /d/...)
    // resolved fine — the same path answered two ways depending on which
    // layer handled it. `/cygdrive/d/repo` folds to `D:\repo`.
    // Must be exactly /cygdrive/X or /cygdrive/X/... to avoid false
    // matches like /cygdrive/cfoo.
    if cfg!(windows) && normalized.starts_with("/cygdrive/") && normalized.len() >= 11 {
        let bytes = normalized.as_bytes();
        if bytes[10].is_ascii_alphabetic() && (normalized.len() == 11 || bytes[11] == b'/') {
            let drive = bytes[10] as char;
            let rest = if normalized.len() > 11 {
                normalized[12..].trim_start_matches('/')
            } else {
                ""
            };
            if rest.is_empty() {
                return PathBuf::from(format!("{}:\\", drive.to_ascii_uppercase()));
            } else {
                return PathBuf::from(
                    format!("{}:\\{}", drive.to_ascii_uppercase(), rest).replace('/', "\\"),
                );
            }
        }
    }

    // /tmp is a per-user temporary namespace, not part of the simulated
    // install tree. Resolve it through TMPDIR (or the process temp dir)
    // even when a shell root is configured: a root below a non-user-writable
    // install dir (e.g. C:\Program Files\Niubash) would otherwise leave
    // /tmp read-only (unixwin/niubash#94).
    if cfg!(windows) && normalized == "/tmp" {
        return windows_tmp_base(env_vars);
    }

    if cfg!(windows) {
        if let Some(rest) = normalized.strip_prefix("/tmp/") {
            let rest = rest.trim_start_matches('/');
            return if rest.is_empty() {
                windows_tmp_base(env_vars)
            } else {
                windows_tmp_base(env_vars).join(rest)
            };
        }
    }

    // /var/tmp plays the same temporary-files role as /tmp in GNU tests
    // (vredir.tests and friends default TMPDIR:=/var/tmp). It lives beside
    // the per-user temp base rather than under the shell root for the same
    // writability reason: /var/tmp/<x> resolves under
    // <safe-temp>/var/tmp/<x>, which keeps it distinct from /tmp
    // (=<safe-temp> itself) and away from the generic file names other
    // Windows processes create directly in %TEMP%.
    if cfg!(windows) && (normalized == "/var/tmp" || normalized.starts_with("/var/tmp/")) {
        if let Some(var_tmp) = windows_var_tmp_dir() {
            // Lazy materialization (rubash#328): the backing directory is
            // created only when a /var/tmp path is actually resolved — GNU
            // creates nothing at startup and an eager create_dir_all below
            // every TMPDIR (including a caller-owned cwd) leaked a visible
            // `var' entry into `ls'/glob output of untouched directories.
            // create_dir_all on the existing directory is a no-op, so
            // repeated /var/tmp resolution costs one metadata check.
            let _ = std::fs::create_dir_all(&var_tmp);
            let rest = normalized
                .strip_prefix("/var/tmp/")
                .unwrap_or_default()
                .trim_start_matches('/');
            return if normalized == "/var/tmp" || rest.is_empty() {
                var_tmp
            } else {
                var_tmp.join(rest)
            };
        }
    }

    if cfg!(windows) {
        if let Some(mapped) = map_windows_home_path(&normalized, env_vars) {
            return mapped;
        }
    }

    // Logical POSIX bin dirs name the system toolset namespace. With no
    // configured shell root, `PATH=/bin:/usr/bin` (invocation.tests) or
    // `/bin/ls` must still reach the host's POSIX utilities — map them to
    // the toolset directory discovered from the real PATH, the same
    // provider standard_path uses for `command -p`.
    if cfg!(windows) && shell_root.is_none() {
        #[cfg(windows)]
        if let Some(dir) = windows_posix_tools_dir(env_vars) {
            const POSIX_BIN_DIRS: &[&str] = &[
                "/bin",
                "/usr/bin",
                "/usr/local/bin",
                "/sbin",
                "/usr/sbin",
                "/usr/local/sbin",
            ];
            for base in POSIX_BIN_DIRS {
                if normalized == *base {
                    return dir;
                }
                if let Some(rest) = normalized
                    .strip_prefix(base)
                    .filter(|rest| rest.starts_with('/'))
                {
                    let candidate = dir.join(rest.trim_start_matches('/').replace('/', "\\"));
                    // The toolset holds `X.exe`; the logical name is bare.
                    // Probe extensions so `/bin/sh` resolves to the real
                    // file — GNU open(2) then reports ENOTDIR for `cd`,
                    // not ENOENT (errors.tests:225).
                    if let Some(found) = executable_candidate(&candidate, env_vars) {
                        return found;
                    }
                    return candidate;
                }
            }
        }
    }

    // The /etc system-file quartet (rubash#4721, from niubash#1314):
    // /etc/hosts, /etc/networks, /etc/services and /etc/protocols do
    // not live in the simulated install tree at all - their POSIX
    // meaning IS the Windows resolver database in
    // %SystemRoot%\System32\drivers\etc, the files the OS resolver
    // itself consults (the completion layer already reads the
    // services database there). The set is closed at exactly these
    // four names: every other /etc path keeps the root map below
    // (user layer, then the niubash#1144 machine-layer read
    // fallback). The mapping is intent-free - a write-intent
    // resolution lands on the real file too, unlike the read-only
    // machine-layer fallback - because the file the shell writes
    // must be the file the OS reads.
    if let Some(mapped) = windows_system_etc_file(&normalized, env_vars) {
        return mapped;
    }

    if let Some(root) = shell_root {
        if let Some(mapped) = map_logical_path(&normalized, &root) {
            // Dual-layer /etc fallback (niubash#1144): when a machine
            // layer is configured, an /etc path that the user layer
            // lacks resolves to the machine layer's file instead.
            // The gate is existence on both sides, so a path missing
            // in both layers keeps the user-layer mapping, and
            // nothing outside /etc is ever redirected. The fallback
            // is READ-ONLY: a write-intent resolution (redirect and
            // creation targets) skips it entirely, so creating or
            // truncating a machine-only /etc path lands on the user
            // layer instead of touching the shared install tree.
            if intent == ShellPathIntent::Read
                && (normalized == "/etc" || normalized.starts_with("/etc/"))
            {
                if let Some(machine_root) = configured_machine_shell_root(env_vars) {
                    if !mapped.exists() {
                        if let Some(machine_mapped) = map_logical_path(&normalized, &machine_root) {
                            if machine_mapped.exists() {
                                return machine_mapped;
                            }
                        }
                    }
                }
            }
            return mapped;
        }
    }

    if cfg!(windows) && path.starts_with("///") {
        PathBuf::from(shell_path_from_shell_name(&normalized))
    } else {
        PathBuf::from(shell_path_from_shell_name(path))
    }
}

/// The Windows resolver file behind one of the four POSIX /etc
/// names whose meaning is the OS database itself (rubash#4721):
/// /etc/hosts, /etc/networks, /etc/services, /etc/protocols.
/// Returns None for every other path (and off Windows). The table
/// is written out in full on purpose: the Windows name for
/// /etc/protocols is the SINGULAR `protocol`, so the basename may
/// never be passed through or spliced from the POSIX spelling.
/// The SystemRoot chain mirrors windows_powershell_processor
/// (shell env, then the session environment), with the completion
/// layer's C:\Windows last resort.
fn windows_system_etc_file<S: BuildHasher>(
    normalized: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let file_name = match normalized {
        "/etc/hosts" => "hosts",
        "/etc/networks" => "networks",
        "/etc/services" => "services",
        "/etc/protocols" => "protocol",
        _ => return None,
    };
    let system_root = env_vars
        .get("SystemRoot")
        .or_else(|| env_vars.get("WINDIR"))
        .cloned()
        .or_else(|| crate::executor::session_env::active_session_env_var("SystemRoot"))
        .or_else(|| crate::executor::session_env::active_session_env_var("WINDIR"))
        .unwrap_or_else(|| r"C:\Windows".to_string());
    Some(
        PathBuf::from(system_root)
            .join("System32")
            .join("drivers")
            .join("etc")
            .join(file_name),
    )
}

/// POSIX 4.13 / GNU bash (rubash#4635): three or more leading forward slashes
/// (`///`, `////dev`, `/////tmp`) collapse to a single `/`, whereas exactly two
/// leading slashes (`//server/share`, `//tmp`) and backslash-led Windows UNC /
/// device prefixes (`\\server\share`, `\\.\CON`) keep their leading slashes
/// intact (preserving the #2919/#4433 UNC contract).
pub(crate) fn collapse_posix_leading_slashes(
    normalized: &str,
    starts_with_unc_backslash: bool,
) -> String {
    if !starts_with_unc_backslash && normalized.starts_with("///") {
        format!("/{}", normalized.trim_start_matches('/'))
    } else {
        normalized.to_string()
    }
}

/// Fold backslashes to `/` and collapse 3+ leading forward slashes to a single
/// `/` (POSIX 4.13, rubash#4743), leaving exactly two leading slashes
/// (`//server/share`, `//test/test.txt`) intact as Windows UNC. Callers must
/// already have excluded backslash-led arguments (`\\...`).
pub(super) fn normalize_external_posix_path(arg: &str) -> String {
    collapse_posix_leading_slashes(&arg.replace('\\', "/"), false)
}

pub(super) const WINDOWS_LITERAL_STAR: &str = "%RUBASH_STAR%";
pub(super) const WINDOWS_LITERAL_QUESTION: &str = "%RUBASH_QMARK%";

pub(super) fn shell_path_from_shell_name(path: &str) -> String {
    if cfg!(windows) {
        // Path conversion must not rewrite wildcard characters in ordinary data.
        // Globbing is handled before this boundary, while native programs need
        // literal * and ? values to survive unchanged.
        path.replace('/', "\\")
    } else {
        path.to_string()
    }
}

pub(crate) fn shell_path_display_from_windows(name: &str) -> String {
    if cfg!(windows) {
        name.replace(WINDOWS_LITERAL_STAR, "*")
            .replace(WINDOWS_LITERAL_QUESTION, "?")
            // rubash#359: reverse map_ntfs_colon_components' U+F03A
            // encoding so shell-visible names (glob results, directory
            // listings) show the POSIX filename byte. The replace is
            // unscoped, so decoding is per-component just like the
            // encoding (rubash#4188).
            .replace('\u{F03A}', ":")
    } else {
        name.to_string()
    }
}

pub(super) fn windows_drive_absolute_tail_index(path: &str) -> Option<usize> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 {
        return None;
    }

    let mut leading_drive = None;
    for index in 0..=bytes.len() - 3 {
        if bytes[index].is_ascii_alphabetic()
            && bytes[index + 1] == b':'
            && bytes[index + 2] == b'/'
            && (index == 0 || bytes[index - 1] == b'/')
        {
            if index > 0 {
                // A drive designator is only valid as a path PREFIX: `X:/…`
                // or `/X:/…` (optional leading slashes). An `X:/` pattern
                // that follows real path components — bashdb's `_Dbg_dir`
                // join produces `D:/repo/wt/D:/repo/wt/target/x.sh` — is an
                // invalid mid-path component, not a drive: Win32 only
                // accepts a colon at position 1. Mapping the tail as a
                // drive silently resolves the joined text to a REAL file,
                // so `[[ -f <cdir>/<absolute-drive-path> ]]` returned true
                // where GNU's stat() fails on the doubled path.
                if bytes[..index].iter().all(|byte| *byte == b'/') {
                    return Some(index);
                }
                continue;
            }
            leading_drive = Some(index);
        }
    }

    leading_drive
}

pub(crate) fn shell_path_to_windows_for_lookup<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    let mapped = shell_path_to_windows(path, env_vars);
    if let Some(found) = executable_candidate(&mapped, env_vars) {
        return found;
    }

    mapped
}

pub(crate) fn resolve_shell_path_from_env<S: BuildHasher>(
    path: &str,
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
    shell_path_to_windows(path, env_vars)
}

/// The null-device judgment now lives in the special-path registry
/// (vfs audit §4.5 slice S1); this re-export keeps existing call
/// sites pointed at the one definition.
/// Base directory backing the shell-visible `/tmp` on Windows. Prefers the
/// executor's TMPDIR value; a TMPDIR that is empty or points back into the
/// virtual `/tmp` tree falls back to the process temp dir so resolution can
/// never recurse into itself. Only called under `cfg!(windows)`.
pub(super) fn windows_tmp_base<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> PathBuf {
    if let Some(tmpdir) = env_vars.get("TMPDIR") {
        let normalized = tmpdir.replace('\\', "/");
        let normalized = normalized.trim_end_matches('/');
        if !normalized.is_empty() && normalized != "/tmp" && !normalized.starts_with("/tmp/") {
            return shell_path_to_windows(tmpdir, env_vars);
        }
    }
    std::env::temp_dir()
}

/// Windows has no real /var tree. Derive the var-tmp base from the same
/// source rubash uses for its TMPDIR default so /var/tmp stays
/// deterministic, and keep it in a var/tmp subdirectory so it cannot
/// collide with /tmp or with unrelated %TEMP% contents.
pub(in crate::executor) fn windows_var_tmp_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let base = crate::executor::local_helpers::safe_temp_dir_string();
    Some(PathBuf::from(base).join("var").join("tmp"))
}

/// The /dev/shm backing directory (rubash#1899): derived from the same
/// temp base as /var/tmp, in a dev/shm subdirectory so the tmpfs
/// namespace cannot collide with /tmp, /var/tmp, or unrelated %TEMP%
/// contents.
pub(in crate::executor) fn windows_shm_dir() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let base = crate::executor::local_helpers::safe_temp_dir_string();
    Some(PathBuf::from(base).join("dev").join("shm"))
}

pub(super) fn configured_root_from_names<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    names: &[&str],
) -> Option<PathBuf> {
    // Walk the chain and take the first NON-EMPTY value: an empty entry must
    // not shadow later names (a host exporting an empty __RUBASH_SHELL_ROOT
    // alongside RUBASH_ROOT used to disable root resolution).
    let value = names
        .iter()
        .find_map(|name| env_vars.get(*name).filter(|value| !value.is_empty()))?;

    let normalized = value.replace('\\', "/");
    if cfg!(windows)
        && normalized.len() >= 3
        && normalized.as_bytes()[0] == b'/'
        && normalized.as_bytes()[2] == b'/'
        && normalized.as_bytes()[1].is_ascii_alphabetic()
    {
        let drive = normalized.as_bytes()[1] as char;
        return Some(PathBuf::from(
            format!("{}:\\{}", drive.to_ascii_uppercase(), &normalized[3..]).replace('/', "\\"),
        ));
    }

    Some(PathBuf::from(value))
}

pub(super) fn configured_shell_root<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    configured_root_from_names(env_vars, &["__RUBASH_SHELL_ROOT", "RUBASH_ROOT"])
}

/// The read-only machine layer of a dual-layer install (niubash#1144):
/// backs the per-file /etc fallback in shell_path_to_windows. It is
/// never a write target: the fallback fires only for read-intent
/// resolutions (see ShellPathIntent).
pub(super) fn configured_machine_shell_root<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    configured_root_from_names(env_vars, &["__RUBASH_MACHINE_SHELL_ROOT"])
}

pub(crate) fn shell_root_configured<S: BuildHasher>(env_vars: &HashMap<String, String, S>) -> bool {
    configured_shell_root(env_vars).is_some()
}

/// The host directory holding the POSIX standard utilities — the first
/// real-PATH entry containing a full toolset (sh/cat/rm). Used for
/// `command -p`'s guaranteed-utility PATH (command.def) and for mapping
/// the logical `/bin`/`/usr/bin` namespace when no shell root is
/// configured.
///
/// startup21 lazy probe: the filesystem probe (up to 3 is_file stats per
/// PATH entry) cost ~0.28ms of every spawn although most shells never run
/// `command -p` or touch `/bin`. Executor::new now records the startup
/// PATH (pin_startup_tools_dir_source) and inserts the pin variable with
/// that PATH string as its value instead of eagerly probing; the first
/// consumer resolves it here, memoized per PATH string. The probe stays a
/// pure function of the startup PATH string, so the result is byte-equal
/// to the eager version's.
#[cfg(windows)]
static STARTUP_TOOLS_DIR_SOURCE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

#[cfg(windows)]
static TOOLS_DIR_PROBE_CACHE: std::sync::OnceLock<
    std::sync::Mutex<HashMap<String, Option<PathBuf>>>,
> = std::sync::OnceLock::new();

#[cfg(windows)]
pub(super) fn tools_dir_cache() -> &'static std::sync::Mutex<HashMap<String, Option<PathBuf>>> {
    TOOLS_DIR_PROBE_CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// startup21: record this process's startup shell-form PATH as the source
/// for the lazy POSIX-tools-dir probe. Called once from Executor::new
/// (the in-process child executors constructed later probe their own env
/// PATH exactly as they did before, because their env_vars map does not
/// carry the pin variable).
#[cfg(windows)]
pub(crate) fn pin_startup_tools_dir_source(startup_path: String) {
    let _ = STARTUP_TOOLS_DIR_SOURCE.set(Some(startup_path));
}

#[cfg(windows)]
pub(super) fn memoized_tools_dir(path_value: &str) -> Option<PathBuf> {
    let mut cache = tools_dir_cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(hit) = cache.get(path_value) {
        return hit.clone();
    }
    // The startup PATH arrives in Windows `;` form while an assigned PATH
    // (and the imported shell-form PATH, rubash#175) is `:`-separated
    // `/c/...` entries. Split with the dual-semantics splitter and map each
    // entry to its Windows directory so both spellings find the toolset.
    let found = split_shell_path(path_value)
        .into_iter()
        .map(|entry| shell_drive_entry_to_windows(&entry))
        .find(|dir| {
            ["sh.exe", "cat.exe", "rm.exe"]
                .iter()
                .all(|name| dir.join(name).is_file())
        });
    cache.insert(path_value.to_string(), found.clone());
    found
}

#[cfg(windows)]
pub(crate) fn windows_posix_tools_dir<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    // The toolset location is a host property: a script that overwrites
    // PATH (`PATH=/bin:/usr/bin`, invocation.tests) must not lose it, so
    // Executor::new pins the startup PATH into __RUBASH_POSIX_TOOLS_DIR
    // (startup21: as the lazy source string; the value equals the recorded
    // startup PATH, which no real directory value can collide with — and
    // the equality check below runs before the is_dir fallback anyway).
    // Probing the live process PATH is useless — env_var writes sync into
    // it before the lookup runs.
    if let Some(pinned) = env_vars.get("__RUBASH_POSIX_TOOLS_DIR") {
        if let Some(Some(startup_path)) = STARTUP_TOOLS_DIR_SOURCE.get() {
            if pinned == startup_path {
                return memoized_tools_dir(startup_path);
            }
        }
        let candidate = PathBuf::from(pinned);
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    env_vars
        .get("PATH")
        .and_then(|path| memoized_tools_dir(path))
}

/// `/c/x` -> `C:\x` for one PATH entry; every other spelling (native
/// `C:\x`, `C:/x`, relative) passes through, since PathBuf accepts those
/// natively. Deliberately NOT routed through `shell_path_to_windows`,
/// whose logical `/bin` mapping consults `windows_posix_tools_dir` and
/// would recurse into this probe.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn shell_drive_entry_to_windows(entry: &str) -> PathBuf {
    let bytes = entry.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b'/' {
        let rest = entry[3..].replace('/', "\\");
        return PathBuf::from(format!(
            "{}:\\{}",
            (bytes[1] as char).to_ascii_uppercase(),
            rest
        ));
    }
    PathBuf::from(entry)
}

pub(super) fn map_windows_home_path<S: BuildHasher>(
    normalized: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    if normalized != "/home" && !normalized.starts_with("/home/") {
        return None;
    }

    let user_home = windows_real_home_path(env_vars)?;
    let mut mapped = user_home.parent()?.to_path_buf();
    let rest = normalized.strip_prefix("/home")?.trim_start_matches('/');
    for component in rest.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                mapped.pop();
            }
            component => mapped.push(component),
        }
    }
    Some(mapped)
}

pub(super) fn windows_real_home_path<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(|name| {
            env_vars
                .get(name)
                .cloned()
                .or_else(|| crate::executor::session_env::active_session_env_var(name))
        })
        .filter(|value| !value.is_empty())
        .find_map(|value| windows_real_home_candidate(&value))
}

pub(super) fn windows_real_home_candidate(value: &str) -> Option<PathBuf> {
    let normalized = value.replace('\\', "/");
    if normalized == "/home" || normalized.starts_with("/home/") {
        return None;
    }

    if normalized.starts_with("//") {
        return Some(PathBuf::from(value));
    }

    if normalized.len() >= 3
        && normalized.as_bytes()[0] == b'/'
        && normalized.as_bytes()[2] == b'/'
        && normalized.as_bytes()[1].is_ascii_alphabetic()
    {
        let drive = normalized.as_bytes()[1] as char;
        return Some(PathBuf::from(
            format!("{}:\\{}", drive.to_ascii_uppercase(), &normalized[3..]).replace('/', "\\"),
        ));
    }

    if normalized.starts_with('/') {
        return None;
    }

    Some(PathBuf::from(value))
}

/// Return the real installation root for a WinuxCmd executable or bin
/// directory. New installations place the executable in `usr/bin`; legacy
/// flat installations continue to use the executable's parent directory.
pub(crate) fn winuxcmd_installation_root_from_path(path: &Path) -> PathBuf {
    let is_executable = path.file_name().is_some_and(|name| {
        let name = name.to_string_lossy();
        name.eq_ignore_ascii_case("winuxcmd.exe") || name.eq_ignore_ascii_case("winuxcmd")
    });
    let mut directory = if is_executable || path.is_file() {
        path.parent().unwrap_or(path).to_path_buf()
    } else {
        path.to_path_buf()
    };

    let is_usr_bin = directory
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("bin"))
        && directory
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("usr"));
    if is_usr_bin {
        if let Some(root) = directory.parent().and_then(Path::parent) {
            directory = root.to_path_buf();
        }
    }

    directory
}

pub(super) fn map_logical_path(normalized: &str, root: &Path) -> Option<PathBuf> {
    if !normalized.starts_with('/') || normalized.starts_with("//") {
        return None;
    }
    // Drive forms (`/c/...`, and the bare `/c` root — rubash#566) name real
    // Windows volumes, never children of the shell root; keep them out of
    // the root-relative mapping.
    if normalized.len() >= 2
        && normalized.as_bytes()[0] == b'/'
        && normalized.as_bytes()[1].is_ascii_alphabetic()
        && (normalized.len() == 2 || normalized.as_bytes()[2] == b'/')
    {
        return None;
    }

    let mut components = Vec::new();
    for component in normalized[1..].split('/') {
        match component {
            "" | "." => {}
            ".." => {
                components.pop();
            }
            component => components.push(component),
        }
    }

    let mut mapped = root.to_path_buf();
    for component in components {
        mapped.push(component);
    }
    Some(mapped)
}
