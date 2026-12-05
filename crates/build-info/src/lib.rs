//! Build provenance: the git-derived stamp for the binary a build produces
//! (rubash#488, rubash#827).
//!
//! #488's blind spot: a bare `git rev-parse --short HEAD` names a commit
//! but does not guarantee content — the v1.4.0 incident shipped a banner
//! naming a commit whose tree the binary did not match. The `-dirty` half
//! of the stamp flags uncommitted trees; the `-dirty-<digest>` half names
//! WHICH uncommitted state was compiled, so two different dirty trees can
//! never print the same banner.
//!
//! `build.rs` computes the two halves for its own checkout and bakes them
//! in as `BUILD_INFO_STAMP` / `BUILD_INFO_DIRTY`; `stamp()` and
//! `dirty_suffix()` return them. Consumers that need to stamp a different
//! checkout (or a fixture repo) use the `*_for_checkout` functions, which
//! run the same git queries the build script uses.

#[path = "revision.rs"]
mod revision;

pub use revision::{dirty_suffix_for_checkout, revision_label_for_checkout};

/// The git-derived stamp baked in at compile time: `<short rev>` for a
/// clean tree, `<short rev>-dirty[-<8 hex digest>]` for one with
/// uncommitted tracked changes, or `unknown` when the build had no git
/// (source tarball, sandboxed checkout).
pub fn stamp() -> &'static str {
    env!("BUILD_INFO_STAMP")
}

/// The dirty half of [`stamp()`] — `-dirty[-<8 hex digest>]` or `""` — as
/// a separate value. rubash appends it to an explicit `RUBASH_BUILD_HASH`
/// pin so the pin wins only the revision half: a pin must not launder
/// edits it did not name (#488/#827).
pub fn dirty_suffix() -> &'static str {
    env!("BUILD_INFO_DIRTY")
}
