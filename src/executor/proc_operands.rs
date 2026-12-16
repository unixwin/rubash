//! Materialize synthetic `/proc` operands into concrete paths for
//! external children (rubash#1905, proc-vfs plan P2; widened by
//! rubash#4473).
//!
//! GNU passes operand words to execve literally (execute_cmd.c
//! shell_execve); the child resolves `/proc/stat` because a real
//! procfs serves it. Windows has no procfs: the engine's synthetic
//! /proc (`crate::proc_vfs`) lives only inside the shell, so a child
//! handed the literal spelling gets an OS error. The equivalent of
//! "the file exists" at this boundary is a concrete path: the shell
//! writes the generator's spawn-time snapshot to a temp file (or, for
//! a /proc DIRECTORY operand, to a populated temp dir) and hands the
//! child that path.
//!
//! The scoping is deliberate (see the #1905 design record in the fix
//! workspace, extended by #4473's child-visibility ruling):
//!
//! - Materializable spellings (`special_paths::synthetic_proc_operand_label`)
//!   are the ones whose bytes or names the generator serves at spawn
//!   time: the top-level content files, the per-pid content files
//!   (`cmdline`, `environ`, `stat`, `statm`, `status`) under a live
//!   pid or `self`, `/proc/net/dev`, and the enumerable directories
//!   (`/proc`, `/proc/net`, `/proc/self`, a live `/proc/<pid>`) — the
//!   shapes a monitoring or health-check script reads through an
//!   external command. A `self` snapshot anchors to the spawning
//!   shell, the simulation's standing alias (`proc_vfs` serves
//!   `/proc/self/*` as this process on every face); a child with a
//!   /proc layer of its own never sees it — those children keep the
//!   literal word, and their layer answers `self` as the reader, the
//!   #1905 test's pinned shape.
//! - Literal-word spellings: link entries (`cwd`, `exe`, `root` — no
//!   bytes of their own to snapshot), fd tails (`fd/N` — the shell's
//!   fd-table state is not the child's to read from a snapshot), and
//!   dead pids (the procfs dir-vanish rule: a vanished process must
//!   keep failing loudly, not turn into a stale-but-readable
//!   snapshot). All of those keep the literal word exactly as before.
//! - Children that resolve the spelling through a layer of their own
//!   keep the literal word (`path::child_resolves_synthetic_proc`):
//!   namespace bridges, MSYS2/Cygwin-runtime-hosted tools, and
//!   scripts a POSIX-layer shell will interpret.
//! - The word-shape discipline is the dev-fd pass's
//!   (`split_keyed_operand`): whole words and option-keyed `key=`
//!   forms rewrite; environment-assignment-shaped words stay literal.
//! - The pass is inert off Windows: real procfs serves children
//!   there, and the synthetic class is empty (the proc_vfs stub
//!   discipline — a synthesis layer must never shadow a real one).

use std::collections::HashMap;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::dev_fd_operands::{
    split_keyed_operand, DevOperandMaterialization, DevOperandStdin, DevOperandStdout,
};
use super::path::{child_resolves_synthetic_proc, synthetic_proc_skip_positions};
use super::Executor;
use crate::parser::CommandNode;

/// Deferred cleanup from /proc operand materialization: the snapshot
/// temp files and directories are removed when the record drops. Every
/// spawn call site holds the record until its child has exited (the
/// same scope discipline as `DevOperandMaterialization`), so a child
/// never sees its operand vanish mid-run and no snapshot outlives the
/// spawn cycle that created it.
#[derive(Default)]
pub(in crate::executor) struct ProcMaterialization {
    temps: Vec<PathBuf>,
}

impl Drop for ProcMaterialization {
    fn drop(&mut self) {
        for temp in &self.temps {
            if temp.is_dir() {
                clear_readonly_recursive(temp);
                let _ = std::fs::remove_dir_all(temp);
                continue;
            }
            // The snapshots are handed out read-only (the 0444
            // shape); on Windows the readonly attribute also blocks
            // deletion, so clear it before removing.
            if let Ok(metadata) = std::fs::metadata(temp) {
                let mut permissions = metadata.permissions();
                if permissions.readonly() {
                    // clippy::permissions_set_readonly_false flags the Unix
                    // world-writable fallout, but this path only clears the
                    // Windows readonly attribute so the ephemeral snapshot
                    // can be deleted immediately; a PermissionsExt chmod
                    // would change the kept-for-removal shape.
                    #[allow(clippy::permissions_set_readonly_false)]
                    permissions.set_readonly(false);
                    let _ = std::fs::set_permissions(temp, permissions);
                }
            }
            let _ = std::fs::remove_file(temp);
        }
    }
}

/// Clear the readonly attribute on every file under `dir`, depth-first
/// (the directory entries themselves are never marked readonly — only
/// the snapshot files are — so removing the tree afterwards succeeds).
/// The `false` write is the Windows readonly-attribute clear, the same
/// shape the record's Drop has always used (the lint's Unix caveat does
/// not apply: this helper only runs on materialized snapshot trees, and
/// the snapshots are re-created per spawn).
#[allow(clippy::permissions_set_readonly_false)]
fn clear_readonly_recursive(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            clear_readonly_recursive(&path);
            continue;
        }
        if let Ok(metadata) = std::fs::metadata(&path) {
            let mut permissions = metadata.permissions();
            if permissions.readonly() {
                permissions.set_readonly(false);
                let _ = std::fs::set_permissions(&path, permissions);
            }
        }
    }
}

/// Mark a snapshot file read-only (the 0444 shape): a write-open is
/// refused (the Windows readonly attribute yields ACCESS_DENIED) with
/// the same shape as procfs's EACCES on the 0444 entries, instead of
/// letting the child silently scribble on a snapshot that vanishes at
/// cleanup.
fn set_snapshot_readonly(path: &Path) {
    if let Ok(metadata) = std::fs::metadata(path) {
        let mut permissions = metadata.permissions();
        permissions.set_readonly(true);
        let _ = std::fs::set_permissions(path, permissions);
    }
}

/// The registry label a word names when it is exactly a materializable
/// synthetic /proc spelling, else None. Cheap (no content generation):
/// the split probe asks it per word, and the plan fetch below
/// generates the snapshot once for the admitted word.
fn proc_operand_label(value: &str) -> Option<String> {
    crate::special_paths::synthetic_proc_operand_label(value)
}

/// Materialize one admitted operand word's snapshot plan under a
/// fresh temp path named after `label`, recorded in `m` for the
/// record's Drop. A directory plan is recorded BEFORE its entries are
/// written, so a mid-population failure leaves the partial tree to
/// the record's cleanup instead of leaking it; the caller answers the
/// failure by keeping the literal word.
fn proc_operand_materialize(
    label: &str,
    plan: crate::proc_vfs::ProcOperandPlan,
    m: &mut ProcMaterialization,
) -> Option<String> {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "rubash-proc-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed),
        label
    ));
    match plan {
        crate::proc_vfs::ProcOperandPlan::File { content, .. } => {
            std::fs::write(&path, content).ok()?;
            set_snapshot_readonly(&path);
            m.temps.push(path.clone());
        }
        crate::proc_vfs::ProcOperandPlan::Dir { files, dirs, .. } => {
            std::fs::create_dir_all(&path).ok()?;
            m.temps.push(path.clone());
            for (relative, content) in files {
                let entry = path.join(&relative);
                if let Some(parent) = entry.parent() {
                    std::fs::create_dir_all(parent).ok()?;
                }
                std::fs::write(&entry, content).ok()?;
                set_snapshot_readonly(&entry);
            }
            for relative in dirs {
                std::fs::create_dir_all(path.join(relative)).ok()?;
            }
        }
    }
    Some(path.to_string_lossy().into_owned())
}

/// Rewrite synthetic-/proc operand words in `args` to snapshot temp
/// paths for a child spawned for `program`. `command_name` is the
/// command word as typed (the data-primary protection for the
/// WinuxCmd class keys off it, via `synthetic_proc_skip_positions`).
///
/// Verbatim outcomes, all deliberate: no resolved program (nothing
/// sound to classify), a non-Windows build, or a child class that
/// resolves the spellings itself. A temp-creation failure likewise
/// keeps the literal word — the child then fails loudly, as it did
/// before this pass existed; materialization must never block a
/// spawn.
pub(in crate::executor) fn materialize_proc_operands<S: BuildHasher>(
    args: &[String],
    command_name: Option<&str>,
    program: Option<&Path>,
    env_vars: &HashMap<String, String, S>,
) -> (Vec<String>, ProcMaterialization) {
    let m = ProcMaterialization::default();
    let Some(program) = program else {
        return (args.to_vec(), m);
    };
    if !cfg!(windows) || child_resolves_synthetic_proc(program) {
        return (args.to_vec(), m);
    }
    let skip = synthetic_proc_skip_positions(program, env_vars, command_name, args);
    let mut m = m;
    let rewritten = args
        .iter()
        .enumerate()
        .map(|(index, arg)| {
            if skip.contains(&index) {
                return arg.clone();
            }
            let Some((prefix, value)) =
                split_keyed_operand(arg, |word| proc_operand_label(word).is_some())
            else {
                return arg.clone();
            };
            let Some(label) = proc_operand_label(value) else {
                return arg.clone();
            };
            // A fresh snapshot at the spawn boundary — the generator
            // answers a new snapshot per call, matching the procfs
            // contract that content is generated when read; the read
            // this child is about to do is anchored to its spawn. If
            // the generator declines (liveness lost mid-pass, a
            // name-table/generator drift), keep the literal word: a
            // loud failure in the child, never a wrong snapshot.
            let Some(plan) = crate::special_paths::synthetic_proc_operand_plan(value) else {
                return arg.clone();
            };
            match proc_operand_materialize(&label, plan, &mut m) {
                Some(path) => format!("{prefix}{path}"),
                None => arg.clone(),
            }
        })
        .collect();
    (rewritten, m)
}

/// Whether any word in `args` names a materializable synthetic /proc
/// operand — the admission probe for spawn fast paths that bypass the
/// operand passes (the background direct plan in compound_exec): such
/// shapes decline to the wrapper route, whose child serves them
/// through the full foreground machinery, the same decline family as
/// process substitutions there. Inert off Windows (real procfs).
pub(in crate::executor) fn args_name_synthetic_proc(args: &[String]) -> bool {
    if !cfg!(windows) {
        return false;
    }
    args.iter()
        .any(|arg| split_keyed_operand(arg, |word| proc_operand_label(word).is_some()).is_some())
}

impl Executor {
    /// The exec builtin's operand plumbing (the spawn arms of
    /// `execute_exec_spawn` in trap_exec): the dev-fd pass and the
    /// /proc pass in one call, so the eight arms share one shape. The
    /// child-class policies resolve the target program from the
    /// word after `exec`; an unresolvable name keeps the words
    /// verbatim — the exec is about to report that failure against
    /// pristine arguments.
    pub(in crate::executor) fn materialize_exec_operands(
        &self,
        cmd: &CommandNode,
        args: &[String],
        stdin: DevOperandStdin<'_>,
        stdout: DevOperandStdout,
    ) -> (Vec<String>, DevOperandMaterialization, ProcMaterialization) {
        let program = cmd
            .words
            .get(1)
            .and_then(|name| self.find_scoped_user_command(name));
        let (dev_args, dev_ops) =
            self.materialize_dev_fd_operands(args, stdin, stdout, program.as_deref());
        let (proc_args, proc_ops) = materialize_proc_operands(
            &dev_args,
            cmd.words.get(1).map(String::as_str),
            program.as_deref(),
            &self.shell_state.env_vars,
        );
        (proc_args, dev_ops, proc_ops)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|word| word.to_string()).collect()
    }

    fn temp_dir_program() -> PathBuf {
        // A plain native program path: no runtime DLL beside it, no
        // bridge stem, not a script — the materialize class.
        std::env::temp_dir().join("rubash-proc-test-native.exe")
    }

    /// The word-shape discipline matches the dev-fd pass's: whole
    /// words and option-keyed forms name operands; assignment-shaped
    /// words and longer paths do not. The #4473 widening admits the
    /// per-pid/self content spellings and the directory spellings;
    /// links, fd tails, dead pids and non-canonical shapes stay
    /// literal.
    #[test]
    fn issue1905_word_shapes_split_like_dev_fd() {
        let own_pid = std::process::id();
        let own_status = format!("/proc/{own_pid}/status");
        for (arg, expected) in [
            ("/proc/stat", Some(("", "/proc/stat"))),
            ("--file=/proc/stat", Some(("--file=", "/proc/stat"))),
            ("if=/proc/meminfo", Some(("if=", "/proc/meminfo"))),
            ("FOO=/proc/stat", None),
            ("/proc/stat/extra", None),
            ("/proc/self/status", Some(("", "/proc/self/status"))),
            (own_status.as_str(), Some(("", own_status.as_str()))),
            ("/proc/0/status", None),
            ("/proc/self/exe", None),
            ("/proc/self/cwd", None),
            ("/proc/self/fd/3", None),
            ("/proc/net/dev", Some(("", "/proc/net/dev"))),
            ("/proc", Some(("", "/proc"))),
            ("/proc/self", Some(("", "/proc/self"))),
            ("/proc/net", Some(("", "/proc/net"))),
            ("/proc/stat/", None),
            ("x/proc/stat", None),
        ] {
            assert_eq!(
                split_keyed_operand(arg, |word| proc_operand_label(word).is_some()),
                expected,
                "split({arg:?})"
            );
        }
    }

    /// The rewrite: a native child gets an existing, read-only temp
    /// file holding the generator's bytes; the record's Drop removes
    /// it; non-operand words pass through untouched. Byte equality is
    /// asserted on /proc/version (a fixed string per build); the
    /// dynamic entries are checked by their stable head lines, since
    /// the generator answers a fresh snapshot per call by design.
    #[test]
    fn issue1905_native_child_gets_snapshot_temp() {
        let program = temp_dir_program();
        let (rewritten, record) = materialize_proc_operands(
            &words(&["/proc/version", "plain", "--file=/proc/stat"]),
            Some("tool"),
            Some(&program),
            &HashMap::new(),
        );
        assert_eq!(rewritten[1], "plain");
        let version_path = PathBuf::from(&rewritten[0]);
        assert!(
            version_path.is_file(),
            "snapshot temp exists: {version_path:?}"
        );
        assert_eq!(
            std::fs::read(&version_path).expect("read snapshot"),
            crate::special_paths::synthetic_proc_content("/proc/version")
                .expect("generator answers on Windows"),
            "snapshot bytes are the generator's"
        );
        assert!(
            std::fs::metadata(&version_path)
                .expect("metadata")
                .permissions()
                .readonly(),
            "snapshot is read-only like the 0444 entry"
        );
        let stat_path = PathBuf::from(
            rewritten[2]
                .strip_prefix("--file=")
                .expect("keyed form keeps its prefix"),
        );
        let stat_bytes = std::fs::read(&stat_path).expect("read stat snapshot");
        assert!(
            stat_bytes.starts_with(b"cpu "),
            "stat snapshot carries the generator's head line"
        );
        drop(record);
        assert!(!version_path.exists(), "record drop removes the snapshot");
        assert!(!stat_path.exists());
    }

    /// Children with a layer of their own keep the literal word: a
    /// bridge stem, and a program whose directory ships the MSYS
    /// runtime DLL.
    #[test]
    fn issue1905_layered_children_keep_literal_words() {
        let bridge = PathBuf::from(r"C:\Windows\System32\ssh.exe");
        let (rewritten, _record) = materialize_proc_operands(
            &words(&["/proc/stat"]),
            Some("ssh"),
            Some(&bridge),
            &HashMap::new(),
        );
        assert_eq!(rewritten, words(&["/proc/stat"]));

        let dir = std::env::temp_dir().join(format!("rubash-proc-hosted-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("hosted dir");
        std::fs::write(dir.join("msys-2.0.dll"), b"").expect("fake runtime dll");
        let hosted = dir.join("cat.exe");
        let (rewritten, _record) = materialize_proc_operands(
            &words(&["/proc/stat"]),
            Some("cat"),
            Some(&hosted),
            &HashMap::new(),
        );
        assert_eq!(rewritten, words(&["/proc/stat"]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The background-plan admission probe sees exactly the
    /// materializable shapes.
    #[test]
    fn issue1905_args_probe_matches_materializable_shapes() {
        assert!(args_name_synthetic_proc(&words(&["/proc/stat"])));
        assert!(args_name_synthetic_proc(&words(&["--file=/proc/uptime"])));
        assert!(args_name_synthetic_proc(&words(&["/proc/self/status"])));
        assert!(args_name_synthetic_proc(&words(&["/proc"])));
        assert!(!args_name_synthetic_proc(&words(&["FOO=/proc/stat"])));
        assert!(!args_name_synthetic_proc(&words(&["/proc/self/exe"])));
        assert!(!args_name_synthetic_proc(&words(&["/etc/hostname"])));
    }

    /// rubash#4473: a native child handed a per-pid/self content
    /// spelling gets an existing, read-only snapshot file of the
    /// generator's bytes (the simulation anchors `self` to the
    /// spawning shell), and the record's Drop removes it.
    #[test]
    fn issue4473_native_child_gets_per_pid_snapshot_file() {
        let program = temp_dir_program();
        let (rewritten, record) = materialize_proc_operands(
            &words(&[
                "/proc/self/status",
                format!("/proc/{}/cmdline", std::process::id()).as_str(),
            ]),
            Some("tool"),
            Some(&program),
            &HashMap::new(),
        );
        let status_path = PathBuf::from(&rewritten[0]);
        assert!(status_path.is_file(), "snapshot exists: {status_path:?}");
        // The status bytes are dynamic (memory fields move between
        // generator calls), so the stable head line carries the
        // equality — the same discipline the #1905 top-level test
        // applies to /proc/stat.
        let snapshot_head =
            String::from_utf8_lossy(&std::fs::read(&status_path).expect("read status snapshot"))
                .lines()
                .next()
                .unwrap_or_default()
                .to_string();
        let generator_head = crate::special_paths::synthetic_proc_content("/proc/self/status")
            .expect("generator answers on Windows");
        assert_eq!(
            snapshot_head,
            String::from_utf8_lossy(&generator_head)
                .lines()
                .next()
                .unwrap_or_default(),
            "status snapshot head line is the generator's"
        );
        let cmdline_path = PathBuf::from(&rewritten[1]);
        assert_eq!(
            std::fs::read(&cmdline_path).expect("read cmdline snapshot"),
            crate::special_paths::synthetic_proc_content(&format!(
                "/proc/{}/cmdline",
                std::process::id()
            ))
            .expect("generator answers for the own pid"),
            "cmdline snapshot bytes are the generator's"
        );
        drop(record);
        assert!(!status_path.exists(), "record drop removes the snapshot");
        assert!(!cmdline_path.exists());
    }

    /// rubash#4473: a dead pid's spelling keeps the literal word (the
    /// procfs dir-vanish rule — a vanished process must fail loudly,
    /// not turn into a stale snapshot), and so do the link and fd-tail
    /// spellings.
    #[test]
    fn issue4473_dead_pid_and_link_spellings_keep_literal_words() {
        let program = temp_dir_program();
        let dead = format!("/proc/{}/status", dead_probe_pid());
        let (rewritten, _record) = materialize_proc_operands(
            &words(&[dead.as_str(), "/proc/self/exe", "/proc/self/fd/3"]),
            Some("tool"),
            Some(&program),
            &HashMap::new(),
        );
        assert_eq!(
            rewritten,
            words(&[dead.as_str(), "/proc/self/exe", "/proc/self/fd/3"])
        );
    }

    /// rubash#4473: the root directory operand materializes as a
    /// populated temp dir — the top-level files carry content, the
    /// net and self subtrees exist, and every live pid is present as
    /// a (listing-only) directory — and the record's Drop removes the
    /// whole tree.
    #[test]
    fn issue4473_root_dir_operand_materializes_populated_tree() {
        let program = temp_dir_program();
        let (rewritten, record) = materialize_proc_operands(
            &words(&["/proc"]),
            Some("tool"),
            Some(&program),
            &HashMap::new(),
        );
        let root = PathBuf::from(&rewritten[0]);
        assert!(root.is_dir(), "root snapshot dir exists: {root:?}");
        let names: Vec<String> = std::fs::read_dir(&root)
            .expect("read root snapshot")
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        for top in ["stat", "meminfo", "uptime", "version", "net", "self"] {
            assert!(names.iter().any(|name| name == top), "{top} listed");
        }
        let net_dev_bytes = std::fs::read(root.join("net/dev")).expect("net/dev snapshot");
        assert!(
            net_dev_bytes.is_empty() || net_dev_bytes.starts_with(b"Inter"),
            "net/dev snapshot carries the generator's head line"
        );
        assert!(
            std::fs::read(root.join("self/status"))
                .expect("self/status snapshot")
                .starts_with(b"Name:"),
            "self/status snapshot carries the generator's head line"
        );
        let own_pid_dir = root.join(std::process::id().to_string());
        assert!(own_pid_dir.is_dir(), "own pid listed as a directory");
        drop(record);
        assert!(!root.exists(), "record drop removes the tree");
    }
}

/// A pid that cannot be alive on Windows (the reserved zero pid —
/// `pid_ref_alive` rules it out before any snapshot), for the
/// dead-pid literal-word test.
#[cfg(all(test, windows))]
fn dead_probe_pid() -> u32 {
    0
}
