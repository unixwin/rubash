use super::{
    dev_operand_fd, procsub_operand_delivery, split_fd_dir_operand, spool_handle_to_temp,
    DevOperandStdin, DevOperandStdout, Executor, ProcsubOperandDelivery, SpoolFeedError,
    PROCSUB_FIFO_MARKER_PROOF_ENV,
};
#[cfg(windows)]
use super::consumer_resolves_dev_stdin;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Redundancy audit R3/D1: the spelling judgment is the registry's;
/// this face's own `str::parse` tail-parse used to accept the `+N`
/// spellings GNU rejects on every face (the literal open fails
/// ENOENT in procfs; redir.c's no-dev-fd fallback likewise requires
/// all_digits).
#[test]
fn r3_dev_operand_fd_spelling_verdicts() {
    assert_eq!(dev_operand_fd("/dev/stdin"), Some(0));
    assert_eq!(dev_operand_fd("/dev/stdout"), Some(1));
    assert_eq!(dev_operand_fd("/dev/stderr"), Some(2));
    assert_eq!(dev_operand_fd("/dev/fd/63"), Some(63));
    assert_eq!(dev_operand_fd("/proc/self/fd/2"), Some(2));
    assert_eq!(dev_operand_fd("/dev/fd/+3"), None);
    assert_eq!(dev_operand_fd("/proc/self/fd/+3"), None);
    assert_eq!(dev_operand_fd("/dev/null"), None);
    assert_eq!(dev_operand_fd("/etc/passwd"), None);
}

/// The one layer that stays local: the shell's own numeric-pid
/// spelling rewrites to `self` (GNU resolves /proc/$$/fd/N through
/// procfs); foreign pids are plain filesystem paths.
#[test]
fn r3_dev_operand_fd_self_pid_layer() {
    let own = format!("/proc/{}/fd/3", std::process::id());
    assert_eq!(dev_operand_fd(&own), Some(3));
    let own_plus = format!("/proc/{}/fd/+3", std::process::id());
    assert_eq!(dev_operand_fd(&own_plus), None);
    assert_eq!(dev_operand_fd("/proc/4294967294/fd/3"), None);
}

/// niubash#1147: the fd-directory split follows the same word
/// shapes as the leaf split — whole word, or after `=` under an
/// option-looking key; assignment-shaped words stay literal.
#[test]
fn issue1147_split_fd_dir_operand_shapes() {
    assert_eq!(
        split_fd_dir_operand("/proc/self/fd"),
        Some(("", "/proc/self/fd"))
    );
    assert_eq!(
        split_fd_dir_operand("--dir=/dev/fd"),
        Some(("--dir=", "/dev/fd"))
    );
    assert_eq!(split_fd_dir_operand("/proc/self/fd/0"), None);
    assert_eq!(split_fd_dir_operand("FOO=/proc/self/fd"), None);
    assert_eq!(split_fd_dir_operand("/proc/self"), None);
}

/// niubash#1147: the inherited-stdin leaf operand is never
/// drained. A regular-file stdin hands over its reopen path (the
/// #2256 file-endpoint model); a pipe/console stdin declines, so
/// the child is spawned with the literal word instead of the
/// shell wedging on a drain the writer never ends. The verdict
/// tracks the live process stdin, whichever shape the harness
/// runs under.
#[test]
fn issue1147_inherited_stdin_operand_never_drains() {
    if cfg!(windows) {
        let executor = Executor::new();
        let args = vec!["/proc/self/fd/0".to_string()];
        let (rewritten, _record) = executor.materialize_dev_fd_operands(
            &args,
            DevOperandStdin::FdTable,
            DevOperandStdout::FdTable,
            None,
        );
        let file_backing = crate::fd::disk_file_path(crate::fd::process_std_handle(0));
        match file_backing {
            Some(path) => assert_eq!(
                rewritten[0],
                path.to_string_lossy().into_owned(),
                "file-backed stdin must hand over the reopen path"
            ),
            None => assert_eq!(
                rewritten[0], "/proc/self/fd/0",
                "pipe/console stdin must decline, not drain"
            ),
        }
    }
}

/// niubash#1147: an fd-directory operand materializes as a real
/// snapshot directory with one entry per live fd, so a consumer
/// with no /proc layer of its own can list it; the record's Drop
/// removes the snapshot.
#[test]
fn issue1147_fd_dir_operand_materializes_snapshot() {
    if cfg!(windows) {
        let executor = Executor::new();
        let args = vec!["/proc/self/fd".to_string()];
        let (rewritten, record) = executor.materialize_dev_fd_operands(
            &args,
            DevOperandStdin::FdTable,
            DevOperandStdout::FdTable,
            None,
        );
        let dir = PathBuf::from(&rewritten[0]);
        assert!(dir.is_dir(), "snapshot dir must exist: {dir:?}");
        for fd in ["0", "1", "2"] {
            assert!(dir.join(fd).exists(), "snapshot missing fd {fd}");
        }
        drop(record);
        assert!(!dir.exists(), "record drop must remove the snapshot");
    }
}

/// rubash#4211: a procsub FIFO pump waiting for a consumer that never
/// opens the marker must not survive the materialization record. The
/// pump starts against a real marker with no reader, stays parked in
/// the write-open retry loop, and cancellation reclaims it in bounded
/// time instead of leaving a detached thread for the host's lifetime.
#[cfg(windows)]
#[test]
fn issue4211_procsub_fifo_pump_cancel_reclaims_unopened_pump() {
    let path = std::env::temp_dir().join(format!("rubash-issue4211-pump-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    crate::winuxcmd_fifo::create_winuxcmd_fifo(&path, false).expect("create fifo marker");
    let (read_end, write_end) = crate::fd::create_capture_pipe().expect("create source pipe");
    crate::fd::close_handle(write_end);
    let pump = super::spawn_procsub_fifo_pump(path.clone(), read_end);
    std::thread::sleep(std::time::Duration::from_millis(30));
    assert!(
        !pump.is_finished(),
        "pump without a FIFO consumer must still be parked before cancellation"
    );
    assert!(
        pump.cancel_and_reclaim(std::time::Duration::from_secs(2)),
        "cancellation must reclaim the parked pump thread"
    );
    let _ = std::fs::remove_file(path);
}

/// rubash#4211: the materialization record is the pump's owner: dropping
/// the record signals the pump even when the caller never explicitly
/// finishes the operand record.
#[cfg(windows)]
#[test]
fn issue4211_materialization_drop_cancels_owned_fifo_pump() {
    let path = std::env::temp_dir().join(format!(
        "rubash-issue4211-owned-pump-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    crate::winuxcmd_fifo::create_winuxcmd_fifo(&path, false).expect("create fifo marker");
    let (read_end, write_end) = crate::fd::create_capture_pipe().expect("create source pipe");
    crate::fd::close_handle(write_end);
    let pump = super::spawn_procsub_fifo_pump(path.clone(), read_end);
    let cancel = std::sync::Arc::clone(&pump.cancel);
    let mut record = super::DevOperandMaterialization::default();
    record.procsub_fifo_pumps.push(pump);
    drop(record);
    assert!(cancel.load(std::sync::atomic::Ordering::Acquire));
    let _ = std::fs::remove_file(path);
}

/// rubash#2225: the delivery gate's safe direction holds on every
/// platform — no consumer offered, and consumers outside the
/// WinuxCmd runtime class, always take the byte-correct drain; the
/// marker rendezvous is a Windows-only face whose aware route (the
/// dispatcher name) exists only there. The applet-identity route is
/// pinned where the file-identity APIs live
/// (path::tests::issue2225_fifo_marker_aware_classification).
///
/// rubash#2473: the aware CLASS alone is no longer sufficient —
/// WinuxCmd 1.1.20's applet reads do not bridge markers, so the
/// marker route additionally requires the machine-level proof key.
#[test]
fn issue2225_procsub_operand_delivery_falls_to_drain() {
    let env = HashMap::new();
    assert_eq!(
        procsub_operand_delivery(None, &env),
        ProcsubOperandDelivery::DrainToTemp
    );
    // The niu#720/#723 consumer class: a System32 tool.
    let findstr = if cfg!(windows) {
        Path::new(r"C:\Windows\System32\findstr.exe")
    } else {
        Path::new("/usr/bin/findstr")
    };
    assert_eq!(
        procsub_operand_delivery(Some(findstr), &env),
        ProcsubOperandDelivery::DrainToTemp
    );
    assert_eq!(
        procsub_operand_delivery(Some(Path::new("/usr/bin/cat")), &env),
        ProcsubOperandDelivery::DrainToTemp
    );
    // The dispatcher name is the one route decidable from the path
    // alone — and only on Windows, where the face exists. rubash#2473:
    // without the proof key even the aware class drains (WinuxCmd
    // 1.1.20 applet reads do not bridge markers); with the key the
    // #2225 class verdict stands.
    let dispatcher = Path::new(r"C:\tools\winuxcmd\usr\bin\winuxcmd.exe");
    assert_eq!(
        procsub_operand_delivery(Some(dispatcher), &env),
        ProcsubOperandDelivery::DrainToTemp
    );
    let mut proof = HashMap::new();
    proof.insert(PROCSUB_FIFO_MARKER_PROOF_ENV.to_string(), "1".to_string());
    let expected = if cfg!(windows) {
        ProcsubOperandDelivery::FifoMarker
    } else {
        ProcsubOperandDelivery::DrainToTemp
    };
    assert_eq!(procsub_operand_delivery(Some(dispatcher), &proof), expected);
    // The key never rescues a consumer outside the runtime class.
    assert_eq!(
        procsub_operand_delivery(Some(findstr), &proof),
        ProcsubOperandDelivery::DrainToTemp
    );
}

/// The handle a spool source is read through, in the fd module's
/// platform spelling.
#[cfg(unix)]
fn read_handle(file: &std::fs::File) -> crate::fd::HANDLE {
    use std::os::unix::io::AsRawFd;
    file.as_raw_fd()
}

/// The handle a spool source is read through, in the fd module's
/// platform spelling.
#[cfg(windows)]
fn read_handle(file: &std::fs::File) -> crate::fd::HANDLE {
    use std::os::windows::io::AsRawHandle;
    file.as_raw_handle() as crate::fd::HANDLE
}

fn spool_source(bytes: &[u8]) -> (PathBuf, std::fs::File) {
    let path = std::env::temp_dir().join(format!(
        "rubash-spool-src-{}-{}",
        std::process::id(),
        bytes.len()
    ));
    std::fs::write(&path, bytes).unwrap();
    let file = std::fs::File::open(&path).unwrap();
    (path, file)
}

/// rubash#5569: the bounded spool streams a finite feed into the
/// temp byte-for-byte — the path delivery a consumer with no /dev
/// layer used to get from the unbounded Reader drain.
#[test]
fn spool_handle_to_temp_copies_finite_feed() {
    let (source_path, file) = spool_source(b"1\n2\n3\n");
    let spooled = spool_handle_to_temp(read_handle(&file), 8 * 1024 * 1024).unwrap();
    assert_eq!(std::fs::read(&spooled).unwrap(), b"1\n2\n3\n");
    let _ = std::fs::remove_file(&spooled);
    let _ = std::fs::remove_file(&source_path);
}

/// rubash#5569: a feed past the cap fails as Overflow instead of
/// draining on or handing over a truncated operand, and the spool
/// machinery is left usable for the next stage.
#[test]
fn spool_handle_to_temp_overflow_fails_loudly() {
    let (source_path, file) = spool_source(&[b'x'; 4096]);
    let outcome = spool_handle_to_temp(read_handle(&file), 1024);
    assert!(matches!(outcome, Err(SpoolFeedError::Overflow)));
    let (source_path2, file2) = spool_source(b"ok\n");
    let spooled = spool_handle_to_temp(read_handle(&file2), 1024).unwrap();
    assert_eq!(std::fs::read(&spooled).unwrap(), b"ok\n");
    let _ = std::fs::remove_file(&spooled);
    let _ = std::fs::remove_file(&source_path);
    let _ = std::fs::remove_file(&source_path2);
}

/// rubash#5569: a plain native program is the canonical
/// non-resolving consumer — neither the WinuxCmd runtime class nor
/// any POSIX-layer class claims it, so it takes the spool. The
/// positive classes need a real WinuxCmd tree / MSYS directory and
/// are covered by the path layer's own tests; the composed
/// predicate's Windows face is captain-verified on X299.
#[cfg(windows)]
#[test]
fn consumer_resolves_dev_stdin_native_program_is_not_resolving() {
    let env: HashMap<String, String> = HashMap::new();
    assert!(!consumer_resolves_dev_stdin(
        Path::new(r"C:\Windows\System32\findstr.exe"),
        &env
    ));
}
