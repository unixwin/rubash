#[cfg(windows)]
use super::*;

#[cfg(windows)]
#[test]
fn windows_nohash_mode_memoizes_misses_with_probe_gate() {
    // GNU findcmd.c:348-427 search_for_command with hashing disabled
    // (`set +h`): no phash_search / phash_insert, every lookup
    // re-walks PATH. rubash#159 memoized that walk per fingerprint;
    // rubash#392 keeps the walk cache and rubash#1723 memoizes misses
    // again but gates every memoized-miss serve on the candidate probe
    // grid, so GNU's re-scan semantics hold for a command that appears
    // mid-session -- in a later directory or in the same one.
    let dir0 = std::env::temp_dir().join("rubash-nohash-memo-0");
    let dir1 = std::env::temp_dir().join("rubash-nohash-memo-1");
    let _ = fs::remove_dir_all(&dir0);
    let _ = fs::remove_dir_all(&dir1);
    fs::create_dir_all(&dir0).unwrap();
    fs::create_dir_all(&dir1).unwrap();
    let later = dir1.join("memo_tool.exe");
    fs::write(&later, b"").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir0.display(), dir1.display()),
    );
    env_vars.insert("__RUBASH_SETOPT_hashall".to_string(), "0".to_string());

    // Positive: NOT memoized in the results map. Deletion is observed
    // on the next lookup because every listing hit is confirmed with
    // a live is_file() -- with hashing on, the stale cached path
    // would be returned instead (GNU phash without checkhash).
    assert_eq!(
        find_user_command("memo_tool", &env_vars),
        Some(later.clone())
    );
    fs::remove_file(&later).unwrap();
    assert_eq!(find_user_command("memo_tool", &env_vars), None);

    // Positives track a PATH reorder (fingerprint change resets the
    // scan scaffold): the now-first directory wins.
    fs::write(dir1.join("memo_hit.exe"), b"").unwrap();
    fs::write(dir0.join("memo_hit.exe"), b"").unwrap();
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir1.display(), dir0.display()),
    );
    assert_eq!(
        find_user_command("memo_hit", &env_vars),
        Some(dir1.join("memo_hit.exe"))
    );
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir0.display(), dir1.display()),
    );
    assert_eq!(
        find_user_command("memo_hit", &env_vars),
        Some(dir0.join("memo_hit.exe"))
    );

    // Miss: NOT memoized (rubash#392). GNU finds the file on the next
    // lookup and so must we -- with or without a fingerprint change.
    assert_eq!(find_user_command("memo_missing", &env_vars), None);
    fs::write(dir1.join("memo_missing.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("memo_missing", &env_vars),
        Some(dir1.join("memo_missing.exe"))
    );
    env_vars.insert(
        "PATH".to_string(),
        format!("{};{}", dir1.display(), dir0.display()),
    );
    assert_eq!(
        find_user_command("memo_missing", &env_vars),
        Some(dir1.join("memo_missing.exe"))
    );

    let _ = fs::remove_dir_all(dir0);
    let _ = fs::remove_dir_all(dir1);
}

#[cfg(windows)]
#[test]
fn windows_memoized_miss_self_heals_via_probe_grid() {
    // rubash#1723: GNU never remembers a failed search — a memoized
    // miss (the `set +h` / tempenv-PATH bypass) is served only after
    // the rubash#392 probe grid re-stats every candidate spelling
    // under every PATH dir, so a command that appears inside an
    // already-listed directory (the `wpm` unlink+create window) is
    // found on the next lookup WITHOUT `hash -r` or a PATH change —
    // findcmd.c:348-380 re-stats hashed entries and findcmd.c:623-697
    // re-walks $PATH for every unhashed lookup.
    let dir = std::env::temp_dir().join("rubash-memoized-miss-gate");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), dir.to_string_lossy().to_string());
    env_vars.insert("__RUBASH_SETOPT_hashall".to_string(), "0".to_string());

    clear_command_lookup_cache(&HashMap::new());
    assert_eq!(find_user_command("gate_tool", &env_vars), None);
    // The miss is memoized (rubash#159)...
    assert_eq!(
        {
            let mut stores = command_lookup_stores();
            session_lookup_slice(&mut stores, "")
                .results
                .get("gate_tool")
                .cloned()
        },
        Some(None)
    );
    // ...and a still-absent repeat stays absent WITHOUT growing the
    // listings: the bounded probe grid (stat walk) ran, not the full
    // directory re-scan (rubash#159 miss-cost contract).
    let listings_before = {
        let mut stores = command_lookup_stores();
        session_lookup_slice(&mut stores, "").listings.len()
    };
    assert_eq!(find_user_command("gate_tool", &env_vars), None);
    assert_eq!(find_user_command("gate_tool", &env_vars), None);
    assert_eq!(
        {
            let mut stores = command_lookup_stores();
            session_lookup_slice(&mut stores, "").listings.len()
        },
        listings_before
    );

    // The wpm window: create inside the already-listed directory; the
    // next lookup drops the stale memo and resolves the file.
    fs::write(dir.join("gate_tool.exe"), b"").unwrap();
    assert_eq!(
        find_user_command("gate_tool", &env_vars),
        Some(dir.join("gate_tool.exe"))
    );
    assert_eq!(
        {
            let mut stores = command_lookup_stores();
            session_lookup_slice(&mut stores, "")
                .results
                .get("gate_tool")
                .cloned()
        },
        None
    );

    let _ = fs::remove_dir_all(dir);
    clear_command_lookup_cache(&HashMap::new());
}

// unixwin/niubash#659: std::fs::canonicalize on Windows returns
// extended-length verbatim paths (\\?\C:\..., \\?\UNC\...). GNU's
// physical path always comes from getcwd after a real chdir
// (builtins/common.c:592 get_working_directory), which never
// carries that prefix, so neither a session-cwd probe result nor
// the PWD display form may keep it (1.4.4 regression via G-02).
#[cfg(windows)]
#[test]
fn issue659_strip_verbatim_prefix_restores_getcwd_form() {
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\?\C:\Users\cmx\AppData\Local\Temp")),
        PathBuf::from(r"C:\Users\cmx\AppData\Local\Temp")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share\dir")),
        PathBuf::from(r"\\server\share\dir")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"C:\plain\dir")),
        PathBuf::from(r"C:\plain\dir")
    );
    assert_eq!(
        strip_verbatim_prefix(Path::new(r"\\server\share")),
        PathBuf::from(r"\\server\share")
    );
}

#[cfg(windows)]
#[test]
fn issue659_canonicalize_native_reports_getcwd_form() {
    let resolved = canonicalize_native(&std::env::temp_dir()).unwrap();
    let text = resolved.to_string_lossy();
    assert!(!text.starts_with(r"\\?\"), "{text}");
}

#[cfg(windows)]
#[test]
fn issue659_pwd_display_of_verbatim_physical_path_is_posix() {
    assert_eq!(
        shell_pwd_display_path(r"\\?\C:\Users\cmx\AppData\Local\Temp"),
        "/c/Users/cmx/AppData/Local/Temp"
    );
    assert_eq!(shell_pwd_display_path("//?/C:/Users/cmx"), "/c/Users/cmx");
    assert_eq!(
        shell_pwd_display_path(r"\\?\UNC\server\share\dir"),
        "//server/share/dir"
    );
}

#[cfg(windows)]
#[test]
fn hash_consult_returns_spawnable_fs_path_for_display_spelling() {
    // rubash#3845 (introduced by #3554's verbatim-served return):
    // the hash-table consult must hand back the FILESYSTEM path of
    // the served spelling. The table stores the shell-domain
    // display form (/x/...) for `hash -t` fidelity; feeding that
    // spelling to Command::new spawn routes ENOENTs — the
    // issue1230 comsub pipeline-stage diagnostic on stderr.
    // GNU execute_cmd.c:6133 shell_execve execve()s the recorded
    // string, which on unix already IS the fs path; on Windows the
    // fs form comes from shell_path_to_windows, the same funnel
    // record_command_resolution used to build the mirror.
    let dir = std::env::temp_dir().join(format!("rubash-3845-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let tool = dir.join("rubash3845tool.exe");
    fs::write(&tool, b"MZ").unwrap();

    let mut env_vars = HashMap::new();
    env_vars.insert("PATH".to_string(), dir.to_string_lossy().into_owned());
    env_vars.insert("PWD".to_string(), dir.to_string_lossy().into_owned());
    // The recorded spelling is the shell-domain display form,
    // exactly what record_command_resolution stores for a
    // PATH-walk hit; the mirror entry is its fs-path twin.
    let display = crate::executor::execution_misc::shell_display_path(
        &tool.to_string_lossy().replace('\\', "/"),
    );
    let sep = crate::executor::markers::HASH_ENV_FIELD_SEP;
    env_vars.insert(
        "__RUBASH_HASH_TABLE".to_string(),
        format!("rubash3845tool={display}{sep}1{sep}0{sep}0"),
    );
    set_command_lookup_cache("rubash3845tool", Some(tool.clone()), &env_vars);

    let found = find_user_command("rubash3845tool", &env_vars).expect("hashed command resolves");
    assert!(
        found.is_file(),
        "hash consult must return the spawnable fs path, got {}",
        found.display()
    );
    assert_eq!(found.canonicalize().unwrap(), tool.canonicalize().unwrap());

    let _ = fs::remove_dir_all(&dir);
}
