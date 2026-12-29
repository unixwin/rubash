//! rubash#4442 — background-job subshells: insubshell file creation and
//! PID retrieval (modernish process.t 004/008/009), plus the mechanism fix
//! under them: `kill -s SIG $BASHPID` with the signal trapped inside a
//! flat `( … )` / `$( … )` layer must run the layer's trap and keep the
//! layer alive instead of pushing the projected pid (real pid + depth
//! offset, docs/design/process-identity-projections.md) into raw OS
//! delivery, where it collides with whatever live process — on Windows
//! frequently the host shell's own neighbor — sits at that address and
//! dies by 128+sig (the modernish suite's capability cache died by
//! exactly this hand before process.t could even start).
//!
//! GNU contract (bash 5.3, vendored tree): a forked layer takes the
//! delivery at kill(2) time against the disposition armed then
//! (trap.c:545-627 trap_handler, `pending_traps[sig]++`) and runs the
//! action at the next execute_cmd.c:643 run_pending_traps boundary IN
//! that layer, so an untrapped fatal kill ends only the layer
//! (issue1582_kill_own_bashpid_stays_scoped_to_the_subshell), a trapped
//! one runs its action there, and an ignored one (SIG_IGN) is absorbed —
//! with the kill itself reporting success in both trapped and ignored
//! cases (jobs.c:3961 kill_pid / builtins/kill.def kill_builtin verdicts).

use std::path::PathBuf;
use std::process::Command;

struct ScratchDir(PathBuf);

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch_dir(tag: &str) -> ScratchDir {
    let dir = std::env::temp_dir().join(format!(
        "rubash-4442-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    ScratchDir(dir)
}

fn run_script(dir: &std::path::Path, script: &str) -> (String, String, Option<i32>) {
    let path = dir.join("case_4442.sh");
    std::fs::write(&path, script).expect("write probe script");
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(dir)
        .arg(path.to_str().expect("utf8 scratch path"))
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code(),
    )
}

/// The fix's own pin: a trapped `kill -s SIG $BASHPID` inside a flat
/// subshell runs the layer's trap and the layer survives. Byte-for-byte
/// GNU 5.x output for this script is
/// `FIRED / kill-rc=0 / v=caught / SURVIVED / layer-rc=0`.
#[test]
fn issue4442_trapped_bashpid_kill_runs_the_layer_trap() {
    let dir = scratch_dir("trapped");
    let (stdout, stderr, status) = run_script(
        &dir.0,
        "( trap 'echo FIRED; v=caught' ALRM\n\
         \x20 kill -s ALRM $BASHPID\n\
         \x20 echo \"kill-rc=$?\"\n\
         \x20 echo \"v=$v\"\n\
         \x20 echo SURVIVED )\n\
         echo \"layer-rc=$?\"\n",
    );
    assert_eq!(status, Some(0), "stderr:\n{stderr}");
    assert_eq!(
        stdout, "FIRED\nkill-rc=0\nv=caught\nSURVIVED\nlayer-rc=0\n",
        "stderr:\n{stderr}"
    );
}

/// Boundary order: the action runs at the FIRST in-layer boundary after
/// the kill — before the next body command (`trap - ALRM`) executes — so
/// an observation after the disarm still sees the action's effect. This
/// is modernish BUG_TRAPFNEXI's probe shape; GNU prints
/// `FIRED / SURVIVED / layer-rc=0`.
#[test]
fn issue4442_trapped_bashpid_kill_fires_before_the_disarm_command() {
    let dir = scratch_dir("disarm");
    let (stdout, stderr, status) = run_script(
        &dir.0,
        "( trap 'echo FIRED' ALRM\n\
         \x20 kill -s ALRM $BASHPID\n\
         \x20 trap - ALRM\n\
         \x20 echo SURVIVED )\n\
         echo \"layer-rc=$?\"\n",
    );
    assert_eq!(status, Some(0), "stderr:\n{stderr}");
    assert_eq!(stdout, "FIRED\nSURVIVED\nlayer-rc=0\n", "stderr:\n{stderr}");
}

/// An explicitly ignored signal (`trap '' SIG`) absorbs the kill of the
/// layer's own projected pid; the kill reports success and the layer
/// continues (GNU: SIG_IGN absorbs the delivery).
#[test]
fn issue4442_ignored_bashpid_kill_is_absorbed() {
    let dir = scratch_dir("ignored");
    let (stdout, stderr, status) = run_script(
        &dir.0,
        "( trap '' ALRM\n\
         \x20 kill -s ALRM $BASHPID\n\
         \x20 echo \"kill-rc=$?\"\n\
         \x20 echo SURVIVED )\n\
         echo \"layer-rc=$?\"\n",
    );
    assert_eq!(status, Some(0), "stderr:\n{stderr}");
    assert_eq!(
        stdout, "kill-rc=0\nSURVIVED\nlayer-rc=0\n",
        "stderr:\n{stderr}"
    );
}

/// Guard for the pre-existing #1461 arm the fix builds on: an UNTRAPPED
/// fatal kill of the layer's projected pid still ends only the layer —
/// status 128+9, no survival output, host shell alive. This is the
/// cross-platform twin of the unix-only
/// issue1582_kill_own_bashpid_stays_scoped_to_the_subshell pin.
#[test]
fn issue4442_untrapped_bashpid_kill_stays_scoped_to_the_layer() {
    let dir = scratch_dir("untrapped");
    let (stdout, stderr, status) = run_script(
        &dir.0,
        "( kill -KILL $BASHPID; echo SURVIVED )\n\
         echo \"rc=$?\"\n",
    );
    assert_eq!(status, Some(0), "stderr:\n{stderr}");
    assert_eq!(stdout, "rc=137\n", "stderr:\n{stderr}");
}

/// Issue AC pins, file creation + PID identity: the background-job
/// subshell body runs and creates its file (`( … ) &`, modernish
/// process.t 004), and the PID identity inside a background subshell —
/// plain and nested in a command substitution — is an integer distinct
/// from `$$` (process.t 008/009; modernish insubshell() on bash is
/// exactly the `BASHPID != $$` comparison with `insubshell -p` leaving
/// `REPLY=$BASHPID`).
#[test]
fn issue4442_bg_subshell_body_runs_and_pid_identity_holds() {
    let dir = scratch_dir("bg");
    let (stdout, stderr, status) = run_script(
        &dir.0,
        "( echo ok > insubshell-test4 ) &\n\
         wait $!\n\
         cat insubshell-test4\n\
         out=$( echo \"$BASHPID\" & wait )\n\
         case $out in\n\
         ( \"\" ) echo BAD1 ;;\n\
         ( *[!0-9]* ) echo BAD1 ;;\n\
         ( \"$$\" ) echo BAD2 ;;\n\
         ( * ) echo OK8 ;;\n\
         esac\n\
         out2=$( ( echo \"$BASHPID\" ) & wait )\n\
         case $out2 in\n\
         ( \"\" ) echo BAD3 ;;\n\
         ( *[!0-9]* ) echo BAD3 ;;\n\
         ( \"$$\" ) echo BAD4 ;;\n\
         ( * ) echo OK9 ;;\n\
         esac\n",
    );
    assert_eq!(status, Some(0), "stderr:\n{stderr}");
    assert_eq!(stdout, "ok\nOK8\nOK9\n", "stderr:\n{stderr}");
}
