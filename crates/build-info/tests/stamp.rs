//! Unit tests for the git stamp (rubash#827, recommendation 3).
//!
//! #488's blind spot: the banner prints HEAD's hash, but a hash does not
//! guarantee content — the v1.4.0 incident shipped a banner naming a commit
//! whose tree the binary did not match. The `-dirty` half of the stamp flags
//! uncommitted trees; the `-dirty-<digest>` half names WHICH uncommitted
//! state was compiled, so two different dirty trees can never print the same
//! banner.
//!
//! The stamp functions are the crate's public surface (`revision.rs` is
//! included by both the library and `build.rs`), so these tests exercise the
//! exact code a build runs, against throwaway fixture repos — no `#[path]`
//! include of a build script.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rubash_build_info::{dirty_suffix_for_checkout, revision_label_for_checkout};

/// A throwaway git repo that cleans up after itself.
struct FixtureRepo {
    dir: PathBuf,
}

impl FixtureRepo {
    fn new(name: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rubash-buildrs-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create fixture dir");
        assert!(git(&dir, &["init", "-q"]), "git init failed");
        assert!(git(
            &dir,
            &["config", "user.email", "build-rs-test@example.test"]
        ));
        assert!(git(&dir, &["config", "user.name", "build.rs test"]));
        assert!(git(&dir, &["config", "commit.gpgsign", "false"]));
        Self { dir }
    }

    fn write(&self, rel: &str, content: &str) {
        let path = self.dir.join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("create parent dir");
        fs::write(path, content).expect("write fixture file");
    }

    fn commit_all(&self, message: &str) {
        assert!(git(&self.dir, &["add", "-A"]), "git add failed");
        assert!(
            git(&self.dir, &["commit", "-q", "-m", message]),
            "git commit failed"
        );
    }

    fn head_short(&self) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
            .args(["rev-parse", "--short", "HEAD"])
            .output()
            .expect("run git rev-parse");
        assert!(output.status.success(), "git rev-parse failed");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// The stamp a build would bake into the banner for this tree.
    fn stamp(&self) -> String {
        revision_label_for_checkout(&self.dir).expect("stamp the fixture repo")
    }
}

impl Drop for FixtureRepo {
    fn drop(&mut self) {
        // Best effort: a leftover temp dir must never fail a test.
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn digest_suffix(stamp: &str) -> &str {
    stamp.rsplit('-').next().expect("non-empty stamp")
}

#[test]
fn a_clean_tree_stamps_bare_head() {
    let repo = FixtureRepo::new("clean");
    repo.write("engine.txt", "committed content\n");
    repo.commit_all("initial");

    let head = repo.head_short();
    assert_eq!(repo.stamp(), head, "a clean tree must stamp the bare HEAD");
}

#[test]
fn a_dirty_tree_stamps_dirty_with_a_stable_content_digest() {
    let repo = FixtureRepo::new("dirty");
    repo.write("engine.txt", "committed content\n");
    repo.commit_all("initial");
    let head = repo.head_short();

    repo.write("engine.txt", "committed content\nuncommitted edit\n");
    let stamp = repo.stamp();

    assert!(
        stamp.starts_with(&format!("{head}-dirty-")),
        "a dirty tree must stamp '<head>-dirty-<digest>', got {stamp:?}"
    );
    let digest = digest_suffix(&stamp);
    assert_eq!(
        digest.len(),
        8,
        "digest must be 8 hex chars, got {digest:?}"
    );
    assert!(
        digest.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "digest must be hex, got {digest:?}"
    );

    // Same edits, same digest: the stamp is a function of the content.
    assert_eq!(repo.stamp(), stamp, "the dirty digest must be stable");

    // Different edits, different digest: two dirty trees cannot share a banner.
    repo.write("engine.txt", "committed content\na different edit\n");
    let other = repo.stamp();
    assert_ne!(other, stamp, "a changed dirty state must change the stamp");
    assert_ne!(
        digest_suffix(&other),
        digest,
        "the digest must track the content"
    );
}

#[test]
fn staged_but_uncommitted_changes_are_dirty_too() {
    let repo = FixtureRepo::new("staged");
    repo.write("engine.txt", "committed content\n");
    repo.commit_all("initial");
    let head = repo.head_short();

    // Staged without a commit is exactly the "hash honest, content ahead"
    // shape #488/#827 call out: it must not print as a bare HEAD.
    repo.write("engine.txt", "committed content\nstaged edit\n");
    assert!(git(&repo.dir, &["add", "engine.txt"]), "git add failed");

    let stamp = repo.stamp();
    assert!(
        stamp.starts_with(&format!("{head}-dirty-")),
        "a staged-but-uncommitted tree must stamp dirty, got {stamp:?}"
    );
}

#[test]
fn untracked_files_do_not_dirty_the_stamp() {
    let repo = FixtureRepo::new("untracked");
    repo.write("engine.txt", "committed content\n");
    repo.commit_all("initial");
    let head = repo.head_short();

    // Same rule as `git describe --dirty`: untracked scratch files are not
    // part of the compiled content and must not bake a bogus dirty marker.
    repo.write("scratch.tmp", "never added\n");
    assert_eq!(
        repo.stamp(),
        head,
        "untracked files must not dirty the stamp"
    );
}

#[test]
fn the_dirty_suffix_is_exactly_the_stamps_dirty_half() {
    // rubash's build_info.rs composes a pinned `RUBASH_BUILD_HASH` as
    // `pin + RUBASH_GIT_DIRTY_SUFFIX`, so the suffix emitted for a dirty
    // tree must be exactly what the git stamp carries after the revision —
    // otherwise a pinned dirty build prints a different stamp than an
    // unpinned one (#939 rework: the two halves now travel separately).
    let repo = FixtureRepo::new("suffix");
    repo.write("engine.txt", "committed content\n");
    repo.commit_all("initial");
    let head = repo.head_short();

    assert_eq!(
        dirty_suffix_for_checkout(&repo.dir),
        "",
        "a clean tree must carry an empty dirty suffix"
    );

    repo.write("engine.txt", "committed content\nuncommitted edit\n");
    let suffix = dirty_suffix_for_checkout(&repo.dir);
    assert!(
        suffix.starts_with("-dirty"),
        "the dirty suffix must carry the marker itself, got {suffix:?}"
    );
    assert_eq!(
        repo.stamp(),
        format!("{head}{suffix}"),
        "the stamp must be exactly revision + dirty suffix"
    );
}

/// The invalidation contract the #939 rework fixed: the stamp is only
/// fresh because cargo's default whole-package rescan re-runs the crate's
/// build script on every tracked-file edit. Emitting ANY `cargo:rerun-if-*`
/// directive — `rerun-if-changed` OR `rerun-if-env-changed` — opts the
/// script out of that scan and serves a stale stamp into a changed tree
/// (the review blocker: `rerun-if-env-changed` alone reproduced the
/// "clean hash, dirty content" incident shape). Cargo invalidation is not
/// reachable from an in-process test, so guard the source: no `rerun-if`
/// emission may ever reappear in the build script.
#[test]
fn build_rs_emits_no_rerun_if_directives() {
    let source = include_str!("../build.rs");
    // Anchor on the opening quote of a directive string — the words
    // `rerun-if` legitimately appear in comments explaining the contract.
    assert!(
        !source.contains("\"cargo:rerun-if") && !source.contains("\"cargo::rerun-if"),
        "rubash-build-info's build.rs must never emit a rerun-if directive (see its header)"
    );
}

#[test]
fn restoring_the_tree_restores_the_bare_head_stamp() {
    let repo = FixtureRepo::new("restore");
    let original = "committed content\n";
    repo.write("engine.txt", original);
    repo.commit_all("initial");
    let head = repo.head_short();

    repo.write("engine.txt", "committed content\nedited\n");
    assert!(
        repo.stamp().starts_with(&format!("{head}-dirty-")),
        "precondition: the edited tree stamps dirty"
    );

    repo.write("engine.txt", original);
    assert_eq!(
        repo.stamp(),
        head,
        "restoring the content must restore the bare HEAD stamp"
    );
}
