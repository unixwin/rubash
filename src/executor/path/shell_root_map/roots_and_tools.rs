use super::*;

/// The null-device judgment now lives in the special-path registry
/// (vfs audit §4.5 slice S1); this re-export keeps existing call
/// sites pointed at the one definition.
/// Base directory backing the shell-visible `/tmp` on Windows. Prefers the
/// executor's TMPDIR value; a TMPDIR that is empty or points back into the
/// virtual `/tmp` tree falls back to the process temp dir so resolution can
/// never recurse into itself. Only called under `cfg!(windows)`.
pub(in super::super) fn windows_tmp_base<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> PathBuf {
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

pub(in super::super) fn configured_root_from_names<S: BuildHasher>(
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

pub(in super::super) fn configured_shell_root<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
) -> Option<PathBuf> {
    configured_root_from_names(env_vars, &["__RUBASH_SHELL_ROOT", "RUBASH_ROOT"])
}

/// The read-only machine layer of a dual-layer install (niubash#1144):
/// backs the per-file /etc fallback in shell_path_to_windows. It is
/// never a write target: the fallback fires only for read-intent
/// resolutions (see ShellPathIntent).
pub(in super::super) fn configured_machine_shell_root<S: BuildHasher>(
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
pub(in super::super) fn tools_dir_cache(
) -> &'static std::sync::Mutex<HashMap<String, Option<PathBuf>>> {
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
pub(in super::super) fn memoized_tools_dir(path_value: &str) -> Option<PathBuf> {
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
pub(in super::super) fn shell_drive_entry_to_windows(entry: &str) -> PathBuf {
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

pub(in super::super) fn map_windows_home_path<S: BuildHasher>(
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

pub(in super::super) fn windows_real_home_path<S: BuildHasher>(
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

pub(in super::super) fn windows_real_home_candidate(value: &str) -> Option<PathBuf> {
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

pub(in super::super) fn map_logical_path(normalized: &str, root: &Path) -> Option<PathBuf> {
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
