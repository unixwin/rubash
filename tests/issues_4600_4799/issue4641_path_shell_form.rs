//! rubash#4641 — regression pins for the #175 shell-form PATH contract at
//! the host-write boundary.
//!
//! #175 (27c8a2550) normalized the imported process PATH in
//! `Executor::new`, but the host-directed write faces (`SessionBuilder::env`
//! seeds and `Session::variables().set` — the cwd/PATH sync face niu drives
//! at session setup and after commands) stored foreign PATH text verbatim,
//! so niu handed the engine the process block's Windows spelling
//! (`;`-separated drive-letter text, mixed-slash bundled entries) and
//! scripts saw `$PATH` in Windows form again. The repair routes PATH writes
//! through the same `process_path_to_shell` normalization at
//! `Executor::set_env`, the one funnel every host face lands in.
//!
//! Pins (all Windows-semantics, per the #175 contract):
//! 1. a builder `.env("PATH", ..)` seed presents shell form (`/c/..`, `:`),
//! 2. the niu sync face (`variables().set("PATH", ..)`) presents shell form,
//!    including mixed-slash bundled entries,
//! 3. PATH lookup still resolves after a Windows-form host write,
//! 4. exporting/concatenating PATH through the session keeps shell form
//!    (no `;`, no `\`),
//! 5. an already-shell-form host write is byte-identical (idempotence).

#[cfg(windows)]
mod windows_faces {
    use rubash::api::{RunOptions, Session};
    use std::path::{Path, PathBuf};

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rubash-issue4641-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create issue4641 scratch dir");
        dir
    }

    /// `C:\x\y` -> `/c/x/y` — the shell spelling `process_path_to_shell`
    /// produces for a drive entry (lowercase drive, forward slashes).
    fn shell_form_of(path: &Path) -> String {
        let text = path.display().to_string();
        let bytes = text.as_bytes();
        assert!(
            bytes.len() >= 3 && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/'),
            "test helper expects an absolute drive path, got {text}"
        );
        format!(
            "/{}{}",
            (bytes[0] as char).to_ascii_lowercase(),
            text[2..].replace('\\', "/")
        )
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    /// Run `script` with stdout redirected into `out`, then return its
    /// text. Every pin keeps stdout out of the test harness stream, the
    /// same discipline the sibling range tests use.
    fn run_capture(session: &mut Session, script: &str, out: &Path) -> String {
        let source = format!("{}\n", script.replace("{OUT}", &out.display().to_string()));
        let outcome = session
            .run(&source, &RunOptions::new())
            .expect("run returns an outcome");
        assert_eq!(outcome.status, 0, "pin script failed: {script}");
        read(out)
    }

    /// Pin 1: a builder `.env("PATH", ..)` seed — the host construction
    /// face — must present the imported spelling in shell form, exactly as
    /// the `Executor::new` process import does (#175).
    #[test]
    fn issue4641_builder_env_seed_presents_shell_form() {
        let dir = scratch("builder");
        let out = dir.join("out.txt");
        let mut session = Session::builder()
            .env("PATH", r"C:\Windows\system32;C:\Windows")
            .build()
            .expect("session builds");
        let seen = run_capture(&mut session, r#"printf '%s' "$PATH" > {OUT}"#, &out);
        assert_eq!(
            seen, "/c/Windows/system32:/c/Windows",
            "a builder PATH seed must present shell form, got {seen:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pin 2: the host cwd/PATH sync face (`variables().set`) must land in
    /// the same normalized spelling — including the niubash-bundled
    /// mixed-slash entries (`c:\..` drive, forward-slash tail) the issue
    /// reproduces.
    #[test]
    fn issue4641_variables_view_set_normalizes_mixed_slash_bundled_entries() {
        let dir = scratch("sync");
        let out = dir.join("out.txt");
        let mut session = Session::builder().build().expect("session builds");
        session.variables().set(
            "PATH",
            r"c:\niubash\winuxcmd\usr/local/bin;c:\niubash\winuxcmd\usr\bin;C:\Windows\system32",
        );
        let seen = run_capture(&mut session, r#"printf '%s' "$PATH" > {OUT}"#, &out);
        assert_eq!(
            seen,
            "/c/niubash/winuxcmd/usr/local/bin:/c/niubash/winuxcmd/usr/bin:/c/Windows/system32",
            "the sync face must normalize Windows/mixed-slash PATH text, got {seen:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pin 3: lookup keeps working after a Windows-form host write — the
    /// normalized entry resolves to the real directory and `command -v`
    /// names the shell-form path.
    #[test]
    fn issue4641_lookup_resolves_after_windows_form_host_write() {
        let dir = scratch("lookup");
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).expect("create bin dir");
        let probe = bin.join("probe4641.exe");
        std::fs::write(&probe, b"").expect("plant probe file");
        let out = dir.join("out.txt");

        let mut session = Session::builder().build().expect("session builds");
        session
            .variables()
            .set("PATH", &format!("{};C:\\Windows\\system32", bin.display()));

        // `command -v` only resolves the name; the planted file never runs.
        let seen = run_capture(
            &mut session,
            r#"printf '%s' "$(command -v probe4641)" > {OUT}"#,
            &out,
        );
        assert_eq!(
            seen,
            format!("{}/probe4641", shell_form_of(&bin)),
            "lookup after a Windows-form host write must resolve, got {seen:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pin 4: exporting/concatenating through the session keeps the shell
    /// form — `${PATH%%:*}`-style slicing and `PATH=/usr/bin:$PATH` must
    /// never see `;` or `\` (the autoconf / ltmain shapes from #175).
    #[test]
    fn issue4641_export_concat_round_trip_keeps_shell_form() {
        let dir = scratch("roundtrip");
        let out = dir.join("out.txt");
        let mut session = Session::builder()
            .env("PATH", r"C:\Windows\system32;C:\Windows")
            .build()
            .expect("session builds");
        let seen = run_capture(
            &mut session,
            r#"PATH=/usr/bin:$PATH; printf '%s' "$PATH" > {OUT}"#,
            &out,
        );
        assert_eq!(
            seen, "/usr/bin:/c/Windows/system32:/c/Windows",
            "concat round trip must keep shell form, got {seen:?}"
        );
        assert!(!seen.contains(';'), "no Windows separator may survive");
        assert!(!seen.contains('\\'), "no backslash may survive");
        let first = run_capture(&mut session, r#"printf '%s' "${PATH%%:*}" > {OUT}"#, &out);
        assert_eq!(
            first, "/usr/bin",
            "${{PATH%%:*}} must slice at the entry separator, got {first:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Pin 5: a host that already speaks shell form (and the engine's own
    /// normalized value written back) is stored byte-identical.
    #[test]
    fn issue4641_shell_form_host_write_is_idempotent() {
        let dir = scratch("idempotent");
        let out = dir.join("out.txt");
        let mut session = Session::builder().build().expect("session builds");
        session
            .variables()
            .set("PATH", "/c/Windows/system32:/c/Windows");
        let seen = run_capture(&mut session, r#"printf '%s' "$PATH" > {OUT}"#, &out);
        assert_eq!(
            seen, "/c/Windows/system32:/c/Windows",
            "a shell-form host write must round-trip byte-identical, got {seen:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
