//! rubash#1046: `GROUPS` must reflect the process's real group set,
//! not a hardcoded `(0)`.
//!
//! GNU anchor: general.c:1281 initialize_group_array (feeding
//! variables.c get_groupset) builds the array from getgroups(): the
//! primary gid is prepended when absent (general.c:1303-1314) and,
//! when present elsewhere, SWAPPED with element 0 (general.c:1316-1329)
//! -- every other entry keeps its getgroups() slot. rubash hardcoded
//! `(0)`, so two different users saw identical values; the same report
//! notes `compgen -A arrayvar` listed FUNCNAME instead of GROUPS at top
//! level.
//!
//! The expectation is computed from the test process's own getgroups()
//! (the spawned shell inherits the same credentials), not from `id -G`:
//! coreutils prints the gid first and the remaining groups in getgroups
//! order, which differs from the swap for any account with three or
//! more groups whose primary gid is not first. Oracle (GNU bash 5.3.20,
//! script file, credentials gid 118 / groups 4,101,118):
//! `${GROUPS[*]}` = `118 101 4` while `id -G` = `118 4 101`. The old
//! string comparison against `id -G` therefore failed under GNU bash
//! itself on such accounts (the CI runner), while passing on
//! single-group development accounts (rubash#4203 census triage).
#![cfg(unix)]

use std::process::{Command, Stdio};

fn run_script(script: &str) -> (Option<i32>, String, String) {
    let dir = std::env::temp_dir().join(format!("rubash-issue1046-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create issue1046 scratch dir");
    let script_path = dir.join("probe.sh");
    std::fs::write(&script_path, script).expect("write probe script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&script_path)
        .stdin(Stdio::null())
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .output()
        .expect("run rubash script");
    let _ = std::fs::remove_dir_all(&dir);
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// GNU's group array for the current credentials: getgroups() order,
/// the primary gid prepended when absent or swapped into element 0
/// (general.c:1281 initialize_group_array).
fn gnu_group_array() -> Vec<libc::gid_t> {
    let gid = unsafe { libc::getgid() };
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    let mut groups = vec![0 as libc::gid_t; count.max(0) as usize];
    let filled = if count > 0 {
        unsafe { libc::getgroups(count, groups.as_mut_ptr()) }
    } else {
        0
    };
    groups.truncate(filled.max(0) as usize);
    if groups.is_empty() {
        return vec![gid];
    }
    match groups.iter().position(|&g| g == gid) {
        Some(at) => groups.swap(0, at),
        None => groups.insert(0, gid),
    }
    groups
}

/// GROUPS equals GNU's group array for these credentials, its first
/// element equals `id -g`, it is an indexed array, and completion lists
/// it among array variables.
#[test]
fn groups_reflects_the_real_group_set() {
    let expected = gnu_group_array()
        .iter()
        .map(|g| g.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let (code, stdout, _) = run_script(
        "echo \"${GROUPS[*]}\"\n\
         [ \"${GROUPS[0]}\" = \"$(id -g)\" ] && echo FIRST-OK || echo FIRST-BAD\n\
         declare -p GROUPS | grep -q '^declare -a GROUPS=' && echo DECLARE-A-OK || echo DECLARE-BAD\n\
         compgen -A arrayvar | grep -qx GROUPS && echo COMPGEN-OK || echo COMPGEN-BAD\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        stdout,
        format!("{expected}\nFIRST-OK\nDECLARE-A-OK\nCOMPGEN-OK\n")
    );
}
