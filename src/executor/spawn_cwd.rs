//! The Windows spawn-cwd boundary (rubash#4471). Every external spawn
//! stamps the session cwd onto the child with `Command::current_dir`,
//! which std hands to `CreateProcessW` as `lpCurrentDirectory`. That
//! parameter keeps the classic MAX_PATH limit for ordinary Win32
//! spellings AND rejects the extended-length `\\?\` form outright
//! (ERROR_DIRECTORY 267, "directory name is invalid" — both verified
//! against raw `CreateProcessW` on Windows 10 19044 with
//! LongPathsEnabled=0: a 259-char cwd spawns, a 262-char cwd fails,
//! and the `\\?\` spelling fails at the same depth). When the session
//! sits in a deep directory (~488 chars in the #4471 repro), EVERY
//! external command died with exactly that 267 → "Not a directory" →
//! 126 classification while in-process builtins kept working (std::fs
//! opens deep paths through its own `\\?\` normalization) — the "bad
//! point only in the deep-cwd spawn path" of the issue.
//!
//! The Win32 shape that works is the one MSYS lands on for its own
//! children: never hand `CreateProcessW` the long string. This module
//! gives the spawn stamps a SHORT alias — a directory junction under
//! the per-user temp dir (junction creation needs no privilege, unlike
//! real symlinks) that points at the deep session directory. The child
//! is born in the very directory the session sits in:
//! `lpCurrentDirectory` names the junction and the kernel resolves the
//! reparse point to the deep target at `CreateProcessW` time, so `ls`,
//! `stat`, absolute operands and `env -C` all behave as they do in a
//! shallow cwd, and a later alias removal never orphans an in-flight
//! child (the child already holds the real directory handle). The
//! exported `$PWD` stays the true logical path; only the child's own
//! Win32 cwd spelling (visible through its `getcwd`/`cmd cd`) shows
//! the alias — the same accommodation a deep Win32 cwd imposes on
//! native children everywhere, Git Bash's msys layer included.
//!
//! Below the MAX_PATH threshold the input is returned unchanged: the
//! gate is exactly the boundary where `CreateProcessW` starts failing,
//! so shallow-cwd sessions (every existing session) take none of this
//! machinery. Alias creation failure degrades to the input spelling —
//! the spawn then fails as it did before the fix — rather than
//! inventing a new error class. Aliases are named per pid + target
//! hash, reused while they resolve to the target, recreated when
//! stale, and left in TEMP for the OS janitor when the shell exits
//! without cleanup (the deterministic name self-heals on pid reuse).

#[cfg(windows)]
use std::collections::hash_map::DefaultHasher;
#[cfg(windows)]
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::path::PathBuf;

/// The cwd stamp every external spawn face applies. On Windows a deep
/// session cwd is swapped for the shallow junction alias above it (see
/// the module header); everywhere else — and whenever the Windows
/// alias cannot be established — the input spelling is returned.
pub(crate) fn spawn_cwd_for_command(cwd: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        windows_spawn_cwd(cwd)
    }
    #[cfg(not(windows))]
    {
        cwd.to_path_buf()
    }
}

/// `CreateProcessW`'s `lpCurrentDirectory` MAX_PATH (260), the limit
/// the alias gate engages at.
#[cfg(windows)]
const CREATEPROCESS_CWD_MAX: usize = 260;

#[cfg(windows)]
fn windows_spawn_cwd(cwd: &Path) -> PathBuf {
    use std::os::windows::ffi::OsStrExt;
    // `CreateProcessW` measures `lpCurrentDirectory` in UTF-16 units
    // against MAX_PATH; measure the same thing it does. The session
    // stamps are absolute already, but absolute() is a cheap pure
    // spelling pass (GetFullPathNameW, no filesystem access) and makes
    // the alias target canonical for hashing.
    let abs = match std::path::absolute(cwd) {
        Ok(abs) => abs,
        Err(_) => return cwd.to_path_buf(),
    };
    let encoded_len = abs.as_os_str().encode_wide().count();
    // Empirical boundary (see module header): 259 UTF-16 units spawn,
    // 262 fail — MAX_PATH. Strictly-below keeps every pre-fix behavior
    // byte-identical for every existing session.
    if encoded_len < CREATEPROCESS_CWD_MAX {
        return cwd.to_path_buf();
    }
    match deep_cwd_alias(&abs) {
        Some(alias) => alias,
        // Degraded mode: hand back the original spelling and let the
        // spawn fail exactly as it did before the fix.
        None => cwd.to_path_buf(),
    }
}

/// The shallow junction alias for a deep session directory: reused
/// while it resolves to the target, recreated when stale. Serialized
/// by a process-wide lock so concurrent spawn faces cannot interleave
/// the remove/create window against each other.
#[cfg(windows)]
fn deep_cwd_alias(target: &Path) -> Option<PathBuf> {
    use std::sync::Mutex;
    static ALIAS_LOCK: Mutex<()> = Mutex::new(());
    let _guard = ALIAS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let alias = alias_path_for(target);
    if alias_resolves_to(&alias, target) {
        return Some(alias);
    }
    // Stale (or foreign) junction at the alias spelling: remove the
    // link itself — `remove_dir` on a reparse point never descends
    // into the target.
    let _ = std::fs::remove_dir(&alias);
    std::fs::create_dir(&alias).ok()?;
    if !create_junction(&alias, target) {
        let _ = std::fs::remove_dir(&alias);
        return None;
    }
    if !alias_resolves_to(&alias, target) {
        let _ = std::fs::remove_dir(&alias);
        return None;
    }
    Some(alias)
}

/// Deterministic alias spelling for a target: per-pid, so two shells
/// never fight over one link, and per-target-hash, so a pid reuse that
/// finds a foreign junction at the alias spelling is detected by the
/// resolves-to check and retargeted.
#[cfg(windows)]
fn alias_path_for(target: &Path) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    target.as_os_str().hash(&mut hasher);
    std::env::temp_dir().join(format!(
        "rubash-deepcwd-{}-{:016x}",
        std::process::id(),
        hasher.finish()
    ))
}

/// True when `alias` exists and the kernel resolves it to `target`
/// (both canonicalized — a junction-target comparison, not a string
/// comparison of the link spelling).
#[cfg(windows)]
fn alias_resolves_to(alias: &Path, target: &Path) -> bool {
    match (std::fs::canonicalize(alias), std::fs::canonicalize(target)) {
        (Ok(alias_target), Ok(target_real)) => alias_target == target_real,
        _ => false,
    }
}

/// Turn the empty directory at `link` into a junction pointing at
/// `target` (absolute drive or UNC spelling). Junctions carry a
/// MOUNT_POINT reparse point: REPARSE_DATA_BUFFER (mount point
/// flavor) — tag + data length + reserved header, then
/// SubstituteNameOffset/Length and PrintNameOffset/Length (offsets
/// relative to the mount point buffer start, lengths in bytes
/// excluding the null terminators, string data in UTF-16 with the
/// terminators). The substitute name uses the `\??\` namespace (drive
/// form) or `\??\UNC\` (UNC form); the print name keeps the plain
/// spelling so a child that prints its cwd sees a normal path.
#[cfg(windows)]
fn create_junction(link: &Path, target: &Path) -> bool {
    use std::ffi::c_void;
    use std::iter::once;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateDirectoryW, CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    // Stable ABI constants outside the enabled windows-sys feature
    // gates (the codebase defines ABI numbers locally elsewhere, e.g.
    // winuxcmd_fifo's GENERIC_WRITE): MOUNT_POINT reparse tag and
    // FSCTL_SET_REPARSE_POINT (589988, CTL_CODE(9, 41, BUFFERED, ANY)).
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const FSCTL_SET_REPARSE_POINT: u32 = 589_988;

    let wide_z = |value: &str| -> Vec<u16> { value.encode_utf16().chain(once(0)).collect() };

    let target_str = target.as_os_str().to_string_lossy();
    let substitute = if let Some(unc_path) = target_str.strip_prefix(r"\\") {
        format!(r"\??\UNC\{unc_path}")
    } else {
        format!(r"\??\{target_str}")
    };
    let substitute_w = wide_z(&substitute);
    let print_w = wide_z(&target_str);
    // Field words of MountPointReparseBuffer (4 USHORTs) in bytes.
    const NAMES_HEADER: usize = 8;
    // String bytes INCLUDING the null terminators, as the buffer
    // carries them.
    let substitute_bytes = substitute_w.len() * 2;
    let print_bytes = print_w.len() * 2;
    let reparse_data_len = NAMES_HEADER + substitute_bytes + print_bytes;
    let total_len = 8 + reparse_data_len; // tag(4) + length(2) + reserved(2)
    let mut buffer = vec![0u8; total_len];
    buffer[0..4].copy_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    buffer[4..6].copy_from_slice(&(reparse_data_len as u16).to_le_bytes());
    // buffer[6..8] Reserved stays zero.
    // MountPointReparseBuffer fields, offsets from its own start (8):
    buffer[8..10].copy_from_slice(&0u16.to_le_bytes()); // SubstituteNameOffset
    let substitute_name_len = (substitute_w.len() - 1) * 2; // excluding null
    buffer[10..12].copy_from_slice(&(substitute_name_len as u16).to_le_bytes());
    buffer[12..14].copy_from_slice(&(substitute_bytes as u16).to_le_bytes()); // PrintNameOffset
    let print_name_len = (print_w.len() - 1) * 2; // excluding null
    buffer[14..16].copy_from_slice(&(print_name_len as u16).to_le_bytes());
    for (index, unit) in substitute_w.iter().enumerate() {
        let at = 16 + index * 2;
        buffer[at..at + 2].copy_from_slice(&unit.to_le_bytes());
    }
    let print_at = 16 + substitute_bytes;
    for (index, unit) in print_w.iter().enumerate() {
        let at = print_at + index * 2;
        buffer[at..at + 2].copy_from_slice(&unit.to_le_bytes());
    }

    let link_wide = wide_z(&link.as_os_str().to_string_lossy());
    // The empty link directory must exist before it can be opened as a
    // reparse point; already-exists is fine (a removed stale link, or a
    // same-target creator race under the alias lock).
    if unsafe { CreateDirectoryW(link_wide.as_ptr(), std::ptr::null()) } == 0 {
        let error = unsafe { GetLastError() };
        if error != ERROR_ALREADY_EXISTS {
            return false;
        }
    }
    let handle = unsafe {
        CreateFileW(
            link_wide.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut returned: u32 = 0;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_SET_REPARSE_POINT,
            buffer.as_ptr() as *const c_void,
            buffer.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    } != 0;
    unsafe { CloseHandle(handle) };
    if !ok {
        return false;
    }
    // Only a canonicalize round trip proves the kernel resolves THIS
    // link to THIS target — the device accepting the reparse data is
    // not a resolution proof.
    alias_resolves_to(link, target)
}

#[cfg(windows)]
const ERROR_ALREADY_EXISTS: u32 = 183;

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    /// A fresh directory whose Win32 spelling is ~490 UTF-16 units —
    /// the deep-cwd shape of the #4471 repro (components stay under
    /// the 255-char NTFS limit).
    fn deep_dir(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!(
            "rubash-spawn-cwd-test-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let pad = |name: &str, width: usize| {
            let seed = String::from(name);
            let mut text = String::new();
            while text.chars().count() < width {
                text.push_str(&seed);
            }
            text.chars().take(width).collect::<String>()
        };
        // Grow until the absolute spelling crosses MAX_PATH (the gate),
        // landing near the issue's ~488 chars.
        let mut deep = base.clone();
        for component in ["c1", "c2", "c3", "c4"] {
            deep.push(pad(component, 140));
        }
        std::fs::create_dir_all(&deep).expect("deep dir");
        let deep = std::path::absolute(deep).expect("absolute deep dir");
        assert!(
            deep.as_os_str().to_string_lossy().encode_utf16().count() >= CREATEPROCESS_CWD_MAX,
            "test dir must cross the CreateProcessW cwd limit, got {:?}",
            deep
        );
        deep
    }

    fn cleanup(deep: &Path) {
        // Best effort: drop the alias junction and the deep tree. A
        // dangling junction (target gone) still removes as a link.
        let alias = alias_path_for(deep);
        let _ = std::fs::remove_dir(&alias);
        let _ = std::fs::remove_dir_all(deep);
    }

    fn shell_binary() -> Option<PathBuf> {
        crate::executor::test_rubash_binary_from_env()
            .or_else(crate::executor::test_rubash_binary_from_current_exe)
    }

    #[test]
    fn shallow_cwd_passes_through_unchanged() {
        let dir =
            std::env::temp_dir().join(format!("rubash-spawn-cwd-shallow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("shallow dir");
        let stamped = spawn_cwd_for_command(&dir);
        assert_eq!(stamped, dir, "a shallow cwd must not gain the alias");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deep_cwd_stamps_the_alias_resolving_to_the_target() {
        let deep = deep_dir("stamp");
        let stamped = spawn_cwd_for_command(&deep);
        assert_ne!(
            stamped, deep,
            "a deep cwd must not cross CreateProcessW as itself"
        );
        let stamped_len = stamped.as_os_str().to_string_lossy().encode_utf16().count();
        assert!(
            stamped_len < CREATEPROCESS_CWD_MAX,
            "alias spelling must be shallow, len {stamped_len}"
        );
        assert!(
            alias_resolves_to(&stamped, &deep),
            "alias must resolve to the deep target: {stamped:?} -> {deep:?}"
        );
        // Reuse: the second stamp lands on the same alias spelling
        // without a recreate cycle.
        let again = spawn_cwd_for_command(&deep);
        assert_eq!(again, stamped, "alias reuse must be deterministic");
        cleanup(&deep);
    }

    #[test]
    fn foreign_dir_at_the_alias_spelling_is_retargeted() {
        let deep = deep_dir("stale");
        let alias = alias_path_for(&deep);
        // A plain empty directory squatting at the alias spelling (pid
        // reuse after a hard kill, or a foreign hash collision) must
        // not be stamped: the resolves-to check detects it and the
        // link is rebuilt.
        std::fs::create_dir_all(&alias).expect("squatter dir");
        let stamped = spawn_cwd_for_command(&deep);
        assert!(
            alias_resolves_to(&stamped, &deep),
            "a foreign directory at the alias spelling must be retargeted"
        );
        cleanup(&deep);
    }

    /// The #4471 acceptance shape: in a ~488-char cwd every external
    /// command died rc=126 "Not a directory" while in-process builtins
    /// worked. Every spawn face that stamps cwd must now run an
    /// external command to success there — the simple command, the
    /// exec replacement, and the `env -C` leg (issue repro: `ls`,
    /// `stat file`, absolute operand all rc=126; Git Bash rc=0).
    #[test]
    fn external_spawn_at_deep_cwd_succeeds_on_every_stamp_face() {
        let Some(exe) = shell_binary() else {
            // CI builds the bin before `cargo test --lib` (rubash#2875);
            // a bare lib-only run on a fresh target has none.
            eprintln!("skipping: no engine binary built");
            return;
        };
        let deep = deep_dir("e2e");
        std::fs::write(deep.join("inside.txt"), b"payload").expect("inside.txt");
        // The script word spelling uses forward slashes (a legal Win32
        // spelling that also survives the env leg's escape folding).
        let deep_word = deep.as_os_str().to_string_lossy().replace('\\', "/");
        let script = |body: &str| format!("cd '{deep_word}' && {body}");
        let exe_word = format!("'{}'", exe.display());
        let faces: [(&str, String); 4] = [
            // The simple-command face (issue repro `ls`).
            ("simple", format!("{exe_word} --version")),
            // A PATH-relative external resolves through the same stamp
            // (issue repro `stat file`).
            (
                "simple relative",
                format!(
                    "PATH='{0}:$PATH' {1} --version",
                    exe.parent().unwrap().display(),
                    exe.file_name().unwrap().to_string_lossy()
                ),
            ),
            // The exec replacement face.
            ("exec", format!("exec {exe_word} --version")),
            // The `env -C` leg (issue repro absolute operand).
            (
                "env -C",
                format!("env -C '{deep_word}' {exe_word} --version"),
            ),
        ];
        for (face, body) in faces {
            let script = script(&body);
            let output = std::process::Command::new(&exe)
                .args(["-c", &script])
                .stdin(std::process::Stdio::null())
                .output()
                .expect("shell spawn");
            assert!(
                output.status.success(),
                "face {face}: deep-cwd external spawn failed rc={:?} stderr={}",
                output.status.code(),
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                !output.stdout.is_empty(),
                "face {face}: external child produced no stdout"
            );
        }
        // In-process builtin still reads the deep directory contents
        // (the unchanged half of the issue AC).
        let cat = std::process::Command::new(&exe)
            .args(["-c", &format!("cd '{deep_word}' && cat inside.txt")])
            .stdin(std::process::Stdio::null())
            .output()
            .expect("shell spawn");
        assert_eq!(
            cat.stdout, b"payload",
            "in-process cat must read the deep cwd file"
        );
        cleanup(&deep);
    }
}
