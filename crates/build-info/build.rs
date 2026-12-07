//! Build script for `rubash-build-info`: capture the git revision the
//! binary was built from so `--version` can append a `build: <hash>
//! (<profile>)` traceability line. Builds without git (source tarballs,
//! sandboxed checkouts) report "unknown".
//!
//! rubash#827, recommendation 3: a bare HEAD hash does not guarantee content
//! — the v1.4.0 incident shipped a banner naming a commit whose tree the
//! binary did not match (the build compiled HEAD plus uncommitted edits).
//! A tree with uncommitted changes therefore stamps `<rev>-dirty-<8 hex>`
//! where the digest names WHICH uncommitted state was compiled: same edits,
//! same digest; anything else changes the banner.
//!
//! The explicit `RUBASH_BUILD_HASH` pin cannot launder a dirty tree either.
//! The pin is read crate-side via `option_env!` (see rubash's build_info.rs)
//! — it wins only the revision half; this script emits the worktree's dirty
//! half under its own name, and a pinned hash still gains
//! `-dirty[-<digest>]` whenever the tree is dirty.
//!
//! rubash#4207 moved this logic out of the shell package's build script.

// The stamp's git queries are shared with the crate's public surface via
// one `#[path]` module, so the fixture tests in `tests/stamp.rs` exercise
// the exact functions this script runs. The module is compiled twice: the
// library uses all of it, this script only `revision_parts`, hence the
// unused-item allowance — it is legitimate here, not a mask for dead code.
#[path = "src/revision.rs"]
#[allow(dead_code)]
mod revision;

fn main() {
    // Emit NO `cargo:rerun-if-*` directive at all. Emitting any of them —
    // `rerun-if-changed` OR `rerun-if-env-changed` — opts this script out
    // of cargo's default whole-package rescan, and the stamp is only fresh
    // because an uncommitted edit re-runs the script and re-computes both
    // halves. The PR #939 review showed `rerun-if-env-changed` alone was
    // enough to serve a stale bare HEAD into a dirty rebuild — exactly the
    // #827 incident shape. The `RUBASH_BUILD_HASH` pin needs no hook here:
    // rustc dep-info tracks the env vars `option_env!` reads, so a changed
    // pin recompiles the crate on its own.
    //
    // The build script's cwd is the package root; CARGO_MANIFEST_DIR names
    // the same directory explicitly and keeps working if that ever changes.
    // A `git -C` from a subdirectory still reports the whole repository, so
    // this sees the same tracked changes the shell package's copy saw.
    let dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let (stamp, dirty) = match revision::revision_parts(&dir) {
        Some((revision, dirty)) => (format!("{revision}{dirty}"), dirty),
        None => ("unknown".to_string(), String::new()),
    };
    println!("cargo:rustc-env=BUILD_INFO_STAMP={stamp}");
    println!("cargo:rustc-env=BUILD_INFO_DIRTY={dirty}");
}
