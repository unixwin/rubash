use super::*;

/// The pre-registry judgments, restated from their original
/// definitions, so the battery below proves the move changed no
/// answer. (The net/null/alias bodies were copied verbatim into
/// this module; this reference copy lives only in the test so a
/// future edit to one side trips the comparison.)
fn legacy_is_net(target: &str) -> bool {
    // Issue rubash#2359: the pre-registry body was the bare
    // prefix (`starts_with("/dev/tcp/")`), which claimed
    // host-only spellings GNU's pattern table does not match
    // (redir.c:611-612 vs redir_open's fall-through at
    // redir.c:725); the mirror carries the corrected
    // two-segment judgment so the battery keeps tripping on
    // drift.
    let rest = target
        .strip_prefix("/dev/tcp/")
        .or_else(|| target.strip_prefix("/dev/udp/"));
    match rest {
        Some(rest) => rest.contains('/'),
        None => false,
    }
}

fn legacy_is_null(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    normalized == "/dev/null" || (cfg!(windows) && normalized.eq_ignore_ascii_case("NUL"))
}

fn legacy_fd_alias(target: &str) -> Option<u32> {
    match target {
        "/dev/stdin" => return Some(0),
        "/dev/stdout" => return Some(1),
        "/dev/stderr" => return Some(2),
        _ => {}
    }
    let fd = target
        .strip_prefix("/dev/fd/")
        .or_else(|| target.strip_prefix("/proc/self/fd/"))
        // Issue rubash#1974: the registry also judges the shell's
        // own numeric-pid spelling; the mirror carries the same
        // arm so the battery keeps tripping on drift.
        .or_else(|| own_pid_fd_tail(target))?;
    // Issue rubash#1973: the pre-registry body also accepted
    // leading-zero spellings, which GNU rejects everywhere; the
    // mirror carries the corrected canonical judgment so the
    // battery below keeps tripping on any future drift.
    canonical_fd_number(fd)
}

fn expected_proc() -> SpecialPathClass {
    if cfg!(windows) {
        SpecialPathClass::SyntheticProc
    } else {
        SpecialPathClass::Filesystem
    }
}

fn expected_null_dos() -> SpecialPathClass {
    if cfg!(windows) {
        SpecialPathClass::NullDevice
    } else {
        SpecialPathClass::Filesystem
    }
}

fn expected_link() -> SpecialPathClass {
    if cfg!(windows) {
        SpecialPathClass::SyntheticLink
    } else {
        SpecialPathClass::Filesystem
    }
}

/// rubash#1917: the P1 /proc spellings classify into the classes
/// the design (docs/design/proc-vfs-and-mkfifo.md §3.0) assigns
/// them — content faces SyntheticProc, exe/cwd SyntheticLink, the
/// fd spellings FdAlias on every platform — and off Windows every
/// synthetic class is empty, so the spellings fall through to the
/// real procfs as plain filesystem paths (the platform rule: the
/// simulation must never shadow a real procfs). A dead pid's
/// entries classify as filesystem paths on Windows too, so the
/// failure is a loud ENOENT from the fs face, exactly like a
/// vanished procfs directory.
#[test]
fn issue1917_proc_spelling_classification() {
    use SpecialPathClass::*;
    // Content faces (top-level + per-pid).
    for spelling in [
        "/proc/version",
        "/proc/meminfo",
        "/proc/self/status",
        "/proc/self/cmdline",
    ] {
        assert_eq!(
            classify_special_path(spelling),
            expected_proc(),
            "{spelling}"
        );
    }
    // Link faces.
    for spelling in ["/proc/self/exe", "/proc/self/cwd", "/proc/self/root"] {
        assert_eq!(
            classify_special_path(spelling),
            expected_link(),
            "{spelling}"
        );
    }
    // The fd face is an alias on every platform and wins over the
    // synthetic classes for its spellings.
    assert_eq!(
        classify_special_path("/proc/self/fd/0"),
        FdAlias(0),
        "fd alias wins over synthetic content"
    );
    // A pid that cannot exist: not synthetic anywhere.
    assert_eq!(
        classify_special_path("/proc/3141592653/status"),
        Filesystem,
        "dead-pid entries fall through loudly"
    );
}

#[test]
fn classify_battery_matches_legacy_judgments() {
    use SpecialPathClass::*;
    let battery: &[(&str, SpecialPathClass)] = &[
        // Net (netopen spellings; the full two-segment shape
        // counts, either segment may be empty — rubash#2359,
        // GNU redir.c:611-612 pattern table).
        ("/dev/tcp/127.0.0.1/80", NetRedirect),
        ("/dev/udp/example.com/53", NetRedirect),
        ("/dev/tcp//80", NetRedirect),
        ("/dev/tcp/127.0.0.1/", NetRedirect),
        ("/dev/tcp/", Filesystem),
        ("/dev/tcp/127.0.0.1", Filesystem),
        ("/dev/udp/127.0.0.1", Filesystem),
        ("/dev/tcp", Filesystem),
        ("/dev/udp", Filesystem),
        ("/dev/tcpx/1", Filesystem),
        // Null device.
        ("/dev/null", NullDevice),
        ("\\dev\\null", NullDevice),
        ("NUL", expected_null_dos()),
        ("nul", expected_null_dos()),
        ("/dev/null/", Filesystem),
        ("x/dev/null", Filesystem),
        // Fd aliases.
        ("/dev/stdin", FdAlias(0)),
        ("/dev/stdout", FdAlias(1)),
        ("/dev/stderr", FdAlias(2)),
        ("/dev/fd/0", FdAlias(0)),
        ("/dev/fd/63", FdAlias(63)),
        ("/dev/fd/10", FdAlias(10)),
        ("/proc/self/fd/2", FdAlias(2)),
        // Issue rubash#1973: leading-zero fd spellings are NOT fd
        // aliases — GNU 5.3.20 rejects them on every face (the
        // oracle's procfs serves only canonical names), so they are
        // plain filesystem paths that fail ENOENT there.
        ("/dev/fd/00", Filesystem),
        ("/dev/fd/01", Filesystem),
        ("/dev/fd/03", Filesystem),
        ("/dev/fd/007", Filesystem),
        ("/dev/fd/000", Filesystem),
        ("/proc/self/fd/00", Filesystem),
        ("/proc/self/fd/03", Filesystem),
        // GNU also rejects signs on every face (redir.c:630
        // redir_special_open → all_digits); the registry has never
        // accepted them — kept pinned.
        ("/dev/fd/+3", Filesystem),
        ("/proc/self/fd/+3", Filesystem),
        ("/dev/fd/", Filesystem),
        ("/dev/fd/3x", Filesystem),
        ("/dev/fd/-1", Filesystem),
        ("/dev/fd/4294967296", Filesystem),
        ("/proc/self/fd/", Filesystem),
        ("/dev/fd", Filesystem),
        // Synthetic /proc (Windows-only class; off Windows the
        // same spellings are ordinary filesystem paths).
        ("/proc/meminfo", expected_proc()),
        ("/proc/cpuinfo", expected_proc()),
        ("/proc/self/cmdline", expected_proc()),
        ("/proc/self/status", expected_proc()),
        ("/proc/definitely-not-a-file", Filesystem),
        ("/proc/self/fd/abc", Filesystem),
        // Synthetic links (rubash#1900): the self spellings are
        // live by definition; a pid outside the allocatable range
        // is dead on every machine, so its entries fall through to
        // the filesystem and fail loudly there.
        ("/proc/self/exe", expected_link()),
        ("/proc/self/cwd", expected_link()),
        ("/proc/self/root", expected_link()),
        ("/proc/4294967294/exe", Filesystem),
        ("/proc/4294967294/cwd", Filesystem),
        ("/proc/4294967294/root", Filesystem),
        ("/proc/self/exe/child", Filesystem),
        ("/proc/self/status/child", Filesystem),
        // The one overlap family: the fd-alias reading wins over
        // the /proc reading on every platform.
        ("/proc/self/fd/0", FdAlias(0)),
        // Character devices (rubash#1898): /dev/zero and
        // /dev/full are registry classes on every platform —
        // the service faces build them where the OS has none.
        ("/dev/zero", ZeroDevice),
        ("/dev/full", FullDevice),
        ("\\dev\\zero", ZeroDevice),
        // Entropy devices (niubash#758): the same class of
        // always-present character device, one class for both
        // spellings.
        ("/dev/random", RandomDevice),
        ("/dev/urandom", RandomDevice),
        ("\\dev\\urandom", RandomDevice),
        ("/dev/randomx", Filesystem),
        // The controlling terminal (rubash#4470): the registry
        // class on every platform; the Windows faces gate the
        // mapped CON open on
        // fd::controlling_terminal_missing (ENXIO without a
        // controlling terminal — the shell's own test -t
        // judgment).
        ("/dev/tty", ControllingTerminal),
        ("\\dev\\tty", ControllingTerminal),
        ("/dev/ttyx", Filesystem),
        ("etc/hosts", Filesystem),
        ("/tmp/x", Filesystem),
        ("", Filesystem),
    ];
    for (target, expected) in battery {
        let class = classify_special_path(target);
        assert_eq!(class, *expected, "classify({target:?})");
        // Every per-class query must agree with the classification
        // and with the legacy judgment it replaced.
        assert_eq!(
            is_net_redirect_target(target),
            legacy_is_net(target),
            "net query drift for {target:?}"
        );
        assert_eq!(
            is_net_redirect_target(target),
            class == NetRedirect,
            "net query vs classify for {target:?}"
        );
        assert_eq!(
            is_shell_null_device(target),
            legacy_is_null(target),
            "null query drift for {target:?}"
        );
        assert_eq!(
            is_shell_null_device(target),
            class == NullDevice,
            "null query vs classify for {target:?}"
        );
        assert_eq!(
            is_zero_device(target),
            class == ZeroDevice,
            "zero query vs classify for {target:?}"
        );
        assert_eq!(
            is_full_device(target),
            class == FullDevice,
            "full query vs classify for {target:?}"
        );
        assert_eq!(
            is_random_device(target),
            class == RandomDevice,
            "random query vs classify for {target:?}"
        );
        assert_eq!(
            is_controlling_terminal_device(target),
            class == ControllingTerminal,
            "tty query vs classify for {target:?}"
        );
        assert_eq!(
            fd_alias_target(target),
            legacy_fd_alias(target),
            "alias query drift for {target:?}"
        );
        assert_eq!(
            fd_alias_target(target),
            match class {
                FdAlias(fd) => Some(fd),
                _ => None,
            },
            "alias query vs classify for {target:?}"
        );
        assert_eq!(
            synthetic_proc_content(target).is_some(),
            class == SyntheticProc,
            "proc query vs classify for {target:?}"
        );
        assert_eq!(
            is_synthetic_link_path(target),
            class == SyntheticLink,
            "link query vs classify for {target:?}"
        );
    }
}

/// Issue rubash#1973 regression pin: the leading-zero family fails
/// fd-alias recognition spelling by spelling (GNU 5.3.20 oracle:
/// cat ENOENT, redirect ENOENT, `test -r` false, `source` ENOENT —
/// procfs serves only canonical names, so even an OPEN fd 3 does
/// not make `/dev/fd/03` resolve), while "0" and the canonical
/// multi-digit forms keep their FdAlias answers.
#[test]
fn issue1973_leading_zero_fd_spellings_are_not_aliases() {
    for spelling in [
        "/dev/fd/00",
        "/dev/fd/01",
        "/dev/fd/03",
        "/dev/fd/007",
        "/dev/fd/000",
        "/proc/self/fd/00",
        "/proc/self/fd/03",
        "/proc/self/fd/007",
    ] {
        assert_eq!(
            fd_alias_target(spelling),
            None,
            "leading-zero spelling must not be an fd alias: {spelling:?}"
        );
        assert_eq!(
            classify_special_path(spelling),
            SpecialPathClass::Filesystem,
            "leading-zero spelling must classify as filesystem: {spelling:?}"
        );
    }
    for (spelling, fd) in [
        ("/dev/fd/0", 0),
        ("/dev/fd/10", 10),
        ("/dev/fd/63", 63),
        ("/proc/self/fd/0", 0),
        ("/proc/self/fd/2", 2),
    ] {
        assert_eq!(
            fd_alias_target(spelling),
            Some(fd),
            "canonical spelling must stay an fd alias: {spelling:?}"
        );
    }
}

/// Issue rubash#1974 regression pin: the shell's own numeric-pid
/// spelling `/proc/<pid>/fd/N` is an fd alias exactly like
/// `/proc/self/fd/N` (GNU resolves both through procfs to the same
/// descriptor), while a foreign pid's fd directory is NOT an alias
/// of the shell's table and a non-canonical pid spelling names no
/// procfs directory at all.
#[test]
fn issue1974_own_pid_fd_spellings_are_aliases() {
    let pid = std::process::id();
    for (spelling, fd) in [
        (format!("/proc/{pid}/fd/0"), 0),
        (format!("/proc/{pid}/fd/3"), 3),
        (format!("/proc/{pid}/fd/63"), 63),
    ] {
        assert_eq!(
            fd_alias_target(&spelling),
            Some(fd),
            "own-pid spelling must be an fd alias: {spelling:?}"
        );
        assert_eq!(
            classify_special_path(&spelling),
            SpecialPathClass::FdAlias(fd),
            "own-pid spelling must classify as fd alias: {spelling:?}"
        );
    }
    // Foreign pid (pid 1 can never be this test process in the
    // harness, and dup'ing a foreign process's fds is not the
    // alias mechanism).
    assert_eq!(fd_alias_target("/proc/1/fd/0"), None);
    assert_eq!(
        classify_special_path("/proc/1/fd/0"),
        SpecialPathClass::Filesystem
    );
    // Non-canonical pid and fd fields stay filesystem spellings.
    assert_eq!(fd_alias_target(&format!("/proc/{pid}/fd/03")), None);
    assert_eq!(fd_alias_target(&format!("/proc/0{pid}/fd/3")), None);
    assert_eq!(fd_alias_target("/proc/self/fd/3"), Some(3));
}

/// niubash#1147: the directory twin of the alias judgment — the
/// fd directory itself, in its three spellings, with an optional
/// trailing slash; leaves and foreign directories are not it.
#[test]
fn issue1147_fd_directory_spelling_verdicts() {
    let pid = std::process::id();
    for spelling in [
        "/dev/fd",
        "/dev/fd/",
        "/proc/self/fd",
        "/proc/self/fd/",
        &format!("/proc/{pid}/fd"),
        &format!("/proc/{pid}/fd/"),
    ] {
        assert!(
            is_fd_directory_spelling(spelling),
            "fd directory spelling missed: {spelling:?}"
        );
    }
    for spelling in [
        "/dev/fd/0",
        "/proc/self/fd/0",
        "/proc/self",
        "/proc/1/fd",
        "/dev/stdin",
        "/etc",
    ] {
        assert!(
            !is_fd_directory_spelling(spelling),
            "not an fd directory: {spelling:?}"
        );
    }
}

/// rubash#1900: resolution answers exactly for the link class —
/// self/cwd passes the caller's session-cwd forms through
/// untouched, and non-link spellings resolve to None.
#[test]
fn link_target_resolution_matches_classification() {
    if cfg!(windows) {
        let cwd = crate::proc_vfs::self_cwd_forms(std::path::Path::new("C:\\session"));
        let target = synthetic_link_target("/proc/self/cwd", Some(&cwd), None)
            .expect("self/cwd resolves through the session forms");
        assert_eq!(target.native, "C:\\session");
        assert_eq!(target.display, cwd.display);
        assert!(synthetic_link_target("/proc/self/exe", None, None).is_some());
    }
    assert!(synthetic_link_target("/proc/self/status", None, None).is_none());
    assert!(synthetic_link_target("/etc/passwd", None, None).is_none());
}

/// niubash#758: the registry face for the root link — it resolves
/// through the caller's payload-root forms (and only with them),
/// classifies exactly like its sibling links, and stays a plain
/// filesystem spelling off Windows, where the real procfs serves
/// it.
#[test]
fn issue758_root_link_registry_face() {
    if cfg!(windows) {
        let root = crate::proc_vfs::self_root_forms(std::path::Path::new("C:\\payload"));
        let target = synthetic_link_target("/proc/self/root", None, Some(&root))
            .expect("self/root resolves through the payload-root forms");
        assert_eq!(target.native, "C:\\payload");
        assert_eq!(target.display, "/");
        assert!(synthetic_link_target("/proc/self/root", None, None).is_none());
        assert_eq!(
            classify_special_path("/proc/self/root"),
            SpecialPathClass::SyntheticLink
        );
    } else {
        assert!(synthetic_link_target("/proc/self/root", None, None).is_none());
        assert_eq!(
            classify_special_path("/proc/self/root"),
            SpecialPathClass::Filesystem
        );
    }
}

/// niubash#627 (vfs audit §6.5): the listable /dev table must
/// agree with the classification judgments in both directions —
/// every listed name is special to the open points, and every
/// /dev spelling family the registry treats as special is
/// listed. Probed over the audit's known /dev vocabulary, so a
/// future registry arm (a /dev/zero simulation, audit D5) trips
/// this pin until the table is updated in the same change.
#[test]
fn special_dev_entries_match_classification() {
    fn family_is_special(name: &str) -> bool {
        classify_special_path(&format!("/dev/{name}")) != SpecialPathClass::Filesystem
            || matches!(
                classify_special_path(&format!("/dev/{name}/0")),
                SpecialPathClass::FdAlias(_)
            )
            || classify_special_path(&format!("/dev/{name}/example.invalid/80"))
                == SpecialPathClass::NetRedirect
    }

    let listed: Vec<&str> = special_dev_entries()
        .iter()
        .map(|(name, _)| *name)
        .collect();
    for (name, is_dir) in special_dev_entries() {
        assert!(
            family_is_special(name),
            "listed /dev entry is not special: {name}"
        );
        if *is_dir {
            // A prefix dir's own spelling is a plain directory to
            // the open points; only its children are special.
            assert_eq!(
                classify_special_path(&format!("/dev/{name}")),
                SpecialPathClass::Filesystem,
                "prefix dir spelling must stay Filesystem: {name}"
            );
        } else {
            assert_ne!(
                classify_special_path(&format!("/dev/{name}")),
                SpecialPathClass::Filesystem,
                "leaf entry must classify as special: {name}"
            );
        }
    }
    for name in [
        "null", "zero", "full", "stdin", "stdout", "stderr", "fd", "tcp", "udp", "tty", "ptmx",
        "console", "random", "urandom",
    ] {
        assert_eq!(
            listed.contains(&name),
            family_is_special(name),
            "/dev table vs classification drift for {name}"
        );
    }
}

#[test]
fn issue4744_synthetic_dev_dir_entries_matches_supported_surface() {
    let expected: Vec<String> = special_dev_entries()
        .iter()
        .map(|(name, _)| (*name).to_string())
        .collect();
    for spelling in ["/dev", "/dev/", "///dev", "////dev/"] {
        assert_eq!(
            synthetic_dev_dir_entries_for_target(spelling),
            Some(expected.clone()),
            "spelling={spelling}"
        );
    }
    // Double-slash UNC spelling must not be treated as virtual /dev.
    assert_eq!(synthetic_dev_dir_entries_for_target("//dev"), None);
    assert_eq!(synthetic_dev_dir_entries_for_target("/dev/null"), None);
}
