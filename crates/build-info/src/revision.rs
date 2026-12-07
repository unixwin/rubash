//! The git-derived revision stamp shared by the crate's build script and its
//! public surface (rubash#827, recommendation 3).
//!
//! One source file, included as a module by both `src/lib.rs` and
//! `build.rs`, so the tests in `tests/stamp.rs` exercise exactly the code a
//! build runs — no second copy can drift from it.

use std::path::Path;
use std::process::Command;

/// The git-derived stamp parts for one checkout: `(short rev, suffix)`
/// where `suffix` is `-dirty[-<digest>]` or empty. `None` when git is
/// unavailable, the tree is not a repository, or it has no commits.
pub fn revision_parts(dir: &Path) -> Option<(String, String)> {
    let head = git(dir, &["rev-parse", "--short", "HEAD"])?;
    if !head.status.success() {
        return None;
    }
    let revision = String::from_utf8_lossy(&head.stdout).trim().to_string();
    if revision.is_empty() {
        return None;
    }
    Some((revision, dirty_suffix_for_checkout(dir)))
}

/// The stamp for one explicit checkout directory: `<short rev>` when the
/// tracked tree matches HEAD, `<short rev>-dirty-<digest>` when it does not.
/// `pub` so the crate's public surface and its fixture tests can stamp an
/// arbitrary checkout; the build script calls `revision_parts` directly.
pub fn revision_label_for_checkout(dir: &Path) -> Option<String> {
    let (revision, dirty) = revision_parts(dir)?;
    Some(format!("{revision}{dirty}"))
}

/// `-dirty` (plus `-<digest>` when it can be computed) for a tree whose
/// tracked worktree differs from HEAD, or an empty string for a clean
/// tree. `git describe --dirty` semantics (builtin/describe.c
/// describe_default, `--dirty` runs `diff-index --quiet HEAD`): only
/// tracked content that differs from HEAD makes a tree dirty; untracked
/// files never do. `git status --porcelain` alone also counts `??`
/// entries, so a tree whose only changes are untracked scratch files must
/// not bake a bogus `-dirty` into the version banner.
///
/// `pub` for the same reason as `revision_label_for_checkout`; the rubash
/// build script emits it under `RUBASH_GIT_DIRTY_SUFFIX` so a pinned
/// `RUBASH_BUILD_HASH` still gains the dirty half crate-side.
pub fn dirty_suffix_for_checkout(dir: &Path) -> String {
    if let Some(status) = git(dir, &["status", "--porcelain", "--untracked-files=no"]) {
        if status.status.success() && !String::from_utf8_lossy(&status.stdout).trim().is_empty() {
            let mut suffix = String::from("-dirty");
            if let Some(digest) = worktree_digest(dir) {
                suffix.push('-');
                suffix.push_str(&digest);
            }
            return suffix;
        }
    }
    String::new()
}

/// A short digest over the uncommitted tracked changes (`git diff HEAD`,
/// binary contents included), so a `-dirty` stamp names WHICH dirty state
/// was compiled. `git diff HEAD` covers staged and unstaged tracked edits
/// in one deterministic patch; untracked files are not part of it (matching
/// the dirty rule above). Git may be absent or fail here: the stamp then
/// stays plain `-dirty`, which is still true, just less specific.
fn worktree_digest(dir: &Path) -> Option<String> {
    let diff = git(dir, &["diff", "HEAD", "--binary"])?;
    if !diff.status.success() {
        return None;
    }
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(&diff.stdout);
    // 8 hex chars: collision-proof enough for a display marker, short
    // enough to stay readable in the banner.
    Some(
        digest
            .iter()
            .take(4)
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// `git` may be absent on a build host, and a source tarball has no `.git`
/// at all. Both are fine: the revision just stays "unknown".
fn git(dir: &Path, args: &[&str]) -> Option<std::process::Output> {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()
}
