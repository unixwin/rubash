use super::*;

fn text(path: &str) -> String {
    String::from_utf8(proc_file_content(path).unwrap_or_default()).unwrap()
}

#[test]
fn meminfo_field_set_matches_linux() {
    if cfg!(windows) {
        let t = text("/proc/meminfo");
        for field in [
            "MemTotal:",
            "MemFree:",
            "MemAvailable:",
            "Buffers:",
            "Cached:",
            "SwapTotal:",
            "SwapFree:",
            "Slab:",
            "Committed_AS:",
            "HugePages_Total:",
            "Hugepagesize:",
            "DirectMap4k:",
        ] {
            assert!(t.contains(field), "missing {field}");
        }
        assert!(t.contains("Active(anon):"));
        assert!(t.ends_with('\n'));
    }
}

#[test]
fn stat_line_set_matches_linux() {
    if cfg!(windows) {
        let t = text("/proc/stat");
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[0].starts_with("cpu  "));
        assert!(lines[1].starts_with("cpu0 "));
        for field in [
            "intr ",
            "ctxt ",
            "btime ",
            "processes ",
            "procs_running ",
            "procs_blocked ",
            "softirq ",
        ] {
            assert!(t.contains(field), "missing {field}");
        }
        // Ten values after each cpu label.
        assert_eq!(lines[0].split_whitespace().count(), 11);
    }
}

#[test]
fn cpuinfo_block_shape_matches_linux() {
    if cfg!(windows) {
        let t = text("/proc/cpuinfo");
        for field in [
            "processor\t:",
            "vendor_id\t:",
            "cpu family\t:",
            "model name\t:",
            "cpu MHz\t\t:",
            "flags\t\t:",
            "bogomips\t:",
            "cache_alignment\t:",
        ] {
            assert!(t.contains(field), "missing {field}");
        }
        assert_eq!(t.matches("processor\t:").count(), cpu_count());
        assert_eq!(t.matches("flags\t\t:").count(), cpu_count());
    }
}

#[test]
fn uptime_and_loadavg_shapes() {
    if cfg!(windows) {
        let up = text("/proc/uptime");
        let up_fields: Vec<&str> = up.split_whitespace().collect();
        assert_eq!(up_fields.len(), 2);
        assert!(up_fields[0].contains('.'));
        let la = text("/proc/loadavg");
        assert_eq!(la.split_whitespace().count(), 5);
    }
}

#[test]
fn unknown_and_nested_paths_are_not_virtual() {
    assert!(proc_file_content("/proc/self/fd/0").is_none());
    assert!(proc_file_content("/proc/doesnotexist").is_none());
    assert!(proc_file_content("/etc/passwd").is_none());
}

/// rubash#1917 A0: the name tables, the content generator, and the
/// link classification are three faces of one table — every table
/// name must be served by exactly its own face, and the faces must
/// not bleed into each other.
#[test]
fn entry_tables_agree_with_generators() {
    if cfg!(windows) {
        for name in TOP_LEVEL_FILES {
            assert!(
                proc_file_content(&format!("/proc/{name}")).is_some(),
                "top-level table name {name} generates no content"
            );
        }
        let own = std::process::id();
        for name in PID_CONTENT_FILES {
            assert!(
                proc_file_content(&format!("/proc/self/{name}")).is_some(),
                "content table name {name} generates no content"
            );
            assert!(
                !proc_is_link_path(&format!("/proc/self/{name}")),
                "content table name {name} classified as a link"
            );
        }
        for name in PID_LINK_FILES {
            assert!(
                proc_file_content(&format!("/proc/self/{name}")).is_none(),
                "link table name {name} generates content bytes"
            );
            assert!(
                proc_is_link_path(&format!("/proc/self/{name}")),
                "link table name {name} not classified as a link"
            );
            assert!(
                proc_is_link_path(&format!("/proc/{own}/{name}")),
                "link table name {name} not a link for the live self pid"
            );
        }
        // The enumeration face lists exactly the union of the tables.
        let self_entries = proc_dir_entries("/proc/self").expect("self dir enumerates");
        let mut expected: Vec<&str> = Vec::new();
        expected.extend(PID_CONTENT_FILES);
        expected.extend(PID_LINK_FILES);
        assert_eq!(self_entries.len(), expected.len());
        for name in expected {
            assert!(self_entries.iter().any(|e| e == name), "missing {name}");
        }
    }
}

/// rubash#1917 A3: root enumeration = file table + self + live pids;
/// a dead pid's directory does not enumerate (directory-vanish).
#[test]
fn dir_entries_root_and_dead_pid() {
    if cfg!(windows) {
        let root = proc_dir_entries("/proc").expect("root enumerates");
        for name in TOP_LEVEL_FILES {
            assert!(root.iter().any(|e| e == name), "root missing {name}");
        }
        assert!(root.iter().any(|e| e == "self"));
        let own = std::process::id().to_string();
        assert!(root.contains(&own), "root missing own pid");
        // 4294967294 cannot be a live pid (outside the pid space the
        // allocator hands out), so its directory must not enumerate,
        // its files must not generate, and its links must not classify.
        // niubash#1147: the fd-fed face enumerates the shell's own
        // fd directory from the caller-fed numbers — the plain
        // face cannot (it holds no fd table) — and a dead pid's
        // fd directory does not enumerate either.
        assert!(proc_dir_entries("/proc/self/fd").is_none());
        let fds = [0, 1, 2, 5];
        let names = proc_dir_entries_with_fds("/proc/self/fd", &fds)
            .expect("own fd dir enumerates with fds fed");
        assert_eq!(names, vec!["0", "1", "2", "5"]);
        let own = std::process::id();
        let by_pid = proc_dir_entries_with_fds(&format!("/proc/{own}/fd"), &fds)
            .expect("own-pid fd dir enumerates");
        assert_eq!(by_pid, names);
        let trailed =
            proc_dir_entries_with_fds("/proc/self/fd/", &fds).expect("trailing slash enumerates");
        assert_eq!(trailed, names);
        assert!(proc_dir_entries_with_fds("/proc/4294967294/fd", &fds).is_none());
        assert!(proc_dir_entries_with_fds("/proc/self/fd/0", &fds).is_none());
        assert!(proc_dir_entries("/proc/4294967294").is_none());
        assert!(proc_file_content("/proc/4294967294/status").is_none());
        assert!(!proc_is_link_path("/proc/4294967294/exe"));
        assert!(proc_dir_entries("/proc/self/status").is_none());
        assert!(proc_dir_entries("/etc").is_none());
    }
}

/// niubash#758: the per-pid procps faces — stat is the 52-field
/// line (comm parenthesized, state, the snapshot's ppid in field
/// 4), statm is seven page counts, environ is the true block (the
/// harness's own PATH entry must appear in the self face), and a
/// live foreign pid serves the same three faces.
/// (Attribute-gated rather than `if cfg!`: it calls the
/// Windows-only snapshot walk directly.)
#[cfg(windows)]
#[test]
fn stat_statm_environ_shapes() {
    {
        let stat = text("/proc/self/stat");
        let fields: Vec<&str> = stat.split_whitespace().collect();
        assert_eq!(fields.len(), 52, "stat field count: {stat}");
        assert!(
            fields[1].starts_with('(') && fields[1].ends_with(')'),
            "comm is parenthesized: {}",
            fields[1]
        );
        assert_eq!(fields[2], "S");
        assert_eq!(fields[0], std::process::id().to_string());
        assert_eq!(fields[3], own_parent_pid().to_string(), "ppid field");
        let statm = text("/proc/self/statm");
        assert_eq!(statm.split_whitespace().count(), 7, "statm: {statm}");
        let environ = proc_file_content("/proc/self/environ").expect("self environ");
        assert!(
            environ.windows(5).any(|w| w == b"PATH="),
            "self environ carries the true environment block"
        );
        assert!(
            environ.ends_with(&[0]),
            "environ entries are NUL-terminated"
        );
        // The status face now prints the memory lines and, for a
        // foreign pid, its true thread count.
        let status = text("/proc/self/status");
        assert!(status.contains("VmSize:"), "status VmSize: {status}");
        assert!(status.contains("VmRSS:"), "status VmRSS: {status}");
        let parent = snapshot_entry(std::process::id())
            .expect("own snapshot entry")
            .parent_pid;
        if parent != 0 {
            let pstat = text(&format!("/proc/{parent}/stat"));
            assert_eq!(
                pstat.split_whitespace().count(),
                52,
                "foreign stat: {pstat}"
            );
            let pentry = snapshot_entry(parent).expect("parent snapshot entry");
            let pstatus = text(&format!("/proc/{parent}/status"));
            assert!(
                pstatus.contains(&format!("Threads:\t{}", pentry.threads)),
                "foreign status thread count is the snapshot's: {pstatus}"
            );
            assert!(proc_file_content(&format!("/proc/{parent}/environ")).is_some());
            assert!(proc_file_content(&format!("/proc/{parent}/statm")).is_some());
        }
    }
}

/// niubash#758: mounts lines are the six-field procfs shape with
/// at least the system volume present; net/dev carries the two
/// Linux header lines and 16-counter rows; the directory faces
/// agree (root lists net, net lists dev, the fd directory exists
/// as a directory), and the write classes follow the module's
/// two-class rule (net/dev 0444, per-pid content 0644).
#[test]
fn mounts_net_dev_and_fd_dir_faces() {
    if cfg!(windows) {
        let m = text("/proc/mounts");
        assert!(!m.is_empty(), "at least one volume is mounted");
        for line in m.lines() {
            assert_eq!(line.split_whitespace().count(), 6, "mounts line: {line}");
        }
        let nd = text("/proc/net/dev");
        let mut lines = nd.lines();
        assert!(
            lines.next().unwrap_or_default().starts_with("Inter-|"),
            "net/dev header 1"
        );
        assert!(
            lines.next().unwrap_or_default().contains("face |"),
            "net/dev header 2"
        );
        for line in lines {
            let (_, rest) = line.split_once(':').expect("iface line carries a colon");
            assert_eq!(rest.split_whitespace().count(), 16, "net/dev row: {line}");
        }
        let root = proc_dir_entries("/proc").expect("root enumerates");
        assert!(root.iter().any(|e| e == "net"), "root lists net");
        assert_eq!(
            proc_dir_entries("/proc/net").expect("net enumerates"),
            vec!["dev".to_string()]
        );
        let facts = proc_unary_facts("/proc/self/fd").expect("fd dir facts");
        assert!(facts.is_dir && !facts.is_file && !facts.is_link);
        assert!(proc_unary_facts("/proc/net").expect("net facts").is_dir);
        assert!(
            proc_unary_facts("/proc/net/dev")
                .expect("net/dev facts")
                .is_file
        );
        assert_eq!(proc_content_write_allowed("/proc/net/dev"), Some(false));
        assert_eq!(proc_content_write_allowed("/proc/self/stat"), Some(true));
        assert_eq!(proc_content_write_allowed("/proc/self/environ"), Some(true));
        assert_eq!(proc_content_write_allowed("/proc/mounts"), Some(false));
    }
}

/// rubash#1917 §4.2 budget, enumeration leg: one root enumeration
/// pass costs exactly one ToolHelp snapshot (the list_pids walk),
/// and enumerating the self directory costs none.
#[test]
fn enumeration_snapshot_budget() {
    if cfg!(windows) {
        reset_toolhelp_snapshot_count();
        let _ = proc_dir_entries("/proc/self");
        assert_eq!(toolhelp_snapshot_count(), 0, "self dir enumeration");
        let _ = proc_dir_entries("/proc");
        assert_eq!(toolhelp_snapshot_count(), 1, "root enumeration");
    }
}

/// rubash#1917 §4.2 budget, self leg: after the one-time own-parent
/// cache is warm, every /proc/self face is served with zero
/// ToolHelp snapshots.
#[test]
fn self_face_uses_no_snapshot() {
    if cfg!(windows) {
        let _ = proc_file_content("/proc/self/status"); // warm the parent cache
        reset_toolhelp_snapshot_count();
        let _ = proc_file_content("/proc/self/status");
        let _ = proc_file_content("/proc/self/cmdline");
        let _ = proc_file_content("/proc/self");
        assert_eq!(toolhelp_snapshot_count(), 0);
    }
}

#[cfg(windows)]
fn ppid_field(status_text: &str) -> u32 {
    status_text
        .lines()
        .find(|line| line.starts_with("PPid:"))
        .and_then(|line| line["PPid:".len()..].trim().parse().ok())
        .expect("status carries a numeric PPid")
}

/// rubash#1918: the status PPid is the snapshot's recorded creator
/// pid — for self AND for another live pid (pre-fix, self answered
/// the fabricated 0 and every other pid answered the shell's own
/// pid; both shapes fail the exact-equality checks below).
/// (Attribute-gated rather than `if cfg!`: it calls the
/// Windows-only snapshot walk directly.)
#[cfg(windows)]
#[test]
fn status_ppid_is_snapshot_truth() {
    {
        let own = std::process::id();
        let own_entry = snapshot_entry(own).expect("own snapshot entry");
        assert_eq!(ppid_field(&text("/proc/self/status")), own_entry.parent_pid);
        assert_ne!(own_entry.parent_pid, 0);
        let parent = own_entry.parent_pid;
        let parent_entry = snapshot_entry(parent).expect("parent snapshot entry");
        assert_eq!(
            ppid_field(&text(&format!("/proc/{parent}/status"))),
            parent_entry.parent_pid,
            "another pid's PPid must be ITS parent, not the shell's pid"
        );
    }
}

/// rubash#1917 A1: /proc/self/cmdline is the TRUE argv (the PEB /
/// GetCommandLineW command line), not the snapshot's image name —
/// argv[0] as invoked is a path ending in the image name, and the
/// PEB route and the self fast path derive identical bytes.
#[cfg(windows)]
#[test]
fn cmdline_is_true_argv_for_self() {
    let bytes = proc_file_content("/proc/self/cmdline").expect("self cmdline");
    assert!(bytes.ends_with(&[0]), "cmdline is NUL-terminated");
    let fields: Vec<&[u8]> = bytes[..bytes.len() - 1].split(|b| *b == 0).collect();
    assert!(!fields.is_empty());
    let image = self_image_name().expect("own image name");
    let argv0 = String::from_utf8_lossy(fields[0]).into_owned();
    assert!(
        argv0.ends_with(&image),
        "argv[0] {argv0:?} should end with the image name {image:?}"
    );
    // The fallback shape is the BARE image name as the only
    // field; the true read yields argv[0] as invoked — a full
    // path. (The harness may invoke the test binary with no
    // arguments at all, so a field-count premise would be wrong;
    // path-vs-bare-name is the discriminator that always holds.)
    assert!(
        argv0 != image && argv0.contains('\\'),
        "true argv[0] is the invocation path, not the bare-name fallback: {argv0:?}"
    );
    let entry = snapshot_entry(std::process::id()).expect("own snapshot entry");
    assert_eq!(pid_cmdline(std::process::id(), &entry), self_cmdline());
}

/// rubash#1917 §7.1: the fallback shape is exactly the image name
/// plus its NUL — failure of the true read degrades content, never
/// shape. (Attribute-gated: it calls the Windows-only fallback
/// constructor directly.)
#[cfg(windows)]
#[test]
fn cmdline_fallback_shape_is_image_plus_nul() {
    assert_eq!(image_cmdline_fallback("prog.exe"), b"prog.exe\0".to_vec());
}

/// rubash#1900: link resolution and unary facts — self/cwd is
/// exactly the session cwd the caller passed (both forms pass
/// through; the process-global cwd is never asked), self/exe
/// resolves to the running image, content entries are not links,
/// a dead pid dangles, and the facts face agrees.
#[test]
#[cfg(windows)]
fn link_targets_and_facts() {
    {
        let cwd = self_cwd_forms(std::path::Path::new("D:\\some\\session dir"));
        let root = self_root_forms(std::path::Path::new("D:\\payload"));
        let target = proc_link_target("/proc/self/cwd", Some(&cwd), None).expect("self cwd link");
        assert_eq!(target.native, "D:\\some\\session dir");
        assert_eq!(target.display, cwd.display);
        assert!(proc_link_target("/proc/self/cwd", None, None).is_none());
        let exe = proc_link_target("/proc/self/exe", None, None).expect("self exe link");
        let image = self_image_name().expect("own image name");
        assert!(exe.native.ends_with(&image), "exe target {}", exe.native);
        assert!(exe.display.starts_with('/'));
        assert!(proc_link_target("/proc/self/status", Some(&cwd), Some(&root)).is_none());
        assert!(proc_link_target("/proc/4294967294/exe", None, None).is_none());
        let facts = proc_unary_facts("/proc/self/exe").expect("exe facts");
        assert!(facts.is_link && !facts.link_target_is_dir);
        let facts = proc_unary_facts("/proc/self/cwd").expect("cwd facts");
        assert!(facts.is_link && facts.link_target_is_dir);
        assert!(proc_unary_facts("/proc/self").expect("dir facts").is_dir);
        assert!(
            proc_unary_facts("/proc/self/status")
                .expect("file facts")
                .is_file
        );
        assert!(proc_unary_facts("/proc").expect("root facts").is_dir);
        assert!(proc_unary_facts("/proc/4294967294/status").is_none());
    }
}

/// niubash#758: the /proc/<pid>/root link — the wave's remainder.
/// The target is the caller-fed payload root (both forms pass
/// through untouched, the display form is the namespace's own
/// `/`); every live pid shares it, because the simulation has
/// one namespace; without the caller's forms the link dangles,
/// and a dead pid's root does not exist at all.
#[test]
#[cfg(windows)]
fn issue758_root_link_resolution() {
    {
        let root = self_root_forms(std::path::Path::new("D:\\payload-root"));
        assert_eq!(root.display, "/");
        let target =
            proc_link_target("/proc/self/root", None, Some(&root)).expect("self root link");
        assert_eq!(target.native, "D:\\payload-root");
        assert_eq!(target.display, "/");
        // No caller-fed forms: the link cannot resolve.
        assert!(proc_link_target("/proc/self/root", None, None).is_none());
        // The live self pid under its numeric spelling shares the
        // one namespace root.
        let own = std::process::id();
        let target = proc_link_target(&format!("/proc/{own}/root"), None, Some(&root))
            .expect("numeric self root link");
        assert_eq!(target.native, "D:\\payload-root");
        assert_eq!(target.display, "/");
        // A dead pid's root dangles even with forms in hand, and
        // does not classify as a link at all.
        assert!(proc_link_target("/proc/4294967294/root", None, Some(&root)).is_none());
        assert!(!proc_is_link_path("/proc/4294967294/root"));
        // The facts face: a link whose target is a directory.
        let facts = proc_unary_facts("/proc/self/root").expect("root facts");
        assert!(facts.is_link && facts.link_target_is_dir);
        assert!(proc_unary_facts("/proc/4294967294/root").is_none());
        // The enumeration face lists it among the per-pid entries.
        let entries = proc_dir_entries("/proc/self").expect("self dir enumerates");
        assert!(entries.iter().any(|e| e == "root"), "{entries:?}");
    }
}
