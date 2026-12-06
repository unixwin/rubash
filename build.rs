//! Build script (rubash#488, rubash#4207): hand the git-derived build stamp
//! to the crate so `--version` can append a `build: <hash> (<profile>)`
//! traceability line, and set the bin-link flag GNU bash needs.
//!
//! The stamp itself — `git rev-parse --short HEAD` plus the
//! `-dirty[-<8 hex digest>]` half of rubash#827 — is computed by the
//! `rubash-build-info` crate (`crates/build-info`). This script only
//! re-emits its two values under the names `src/build_info.rs` reads
//! (`RUBASH_GIT_STAMP`, `RUBASH_GIT_DIRTY_SUFFIX`) and keeps the
//! `RUBASH_BUILD_HASH` pin contract: the crate emits the dirty half
//! separately so a pin wins only the revision half and a dirty tree still
//! gains `-dirty[-<digest>]`.
//!
//! Emit NO `cargo:rerun-if-*` directive at all — here or in the stamp
//! crate. Emitting any of them (`rerun-if-changed` OR
//! `rerun-if-env-changed`) opts the script out of cargo's default
//! whole-package rescan, and the stamp is only fresh because an uncommitted
//! edit re-runs the scripts and re-computes both halves; PR #939's review
//! reproduced the #827 incident shape ("clean hash, dirty content") with
//! `rerun-if-env-changed` alone.

fn main() {
    // The crate's `stamp()` is `unknown` when the build host had no git
    // (source tarball, sandboxed checkout); the dirty suffix is empty for a
    // clean tree. Same two values, same names, same emission rules as
    // before the stamp moved out of this script (rubash#4207).
    println!(
        "cargo:rustc-env=RUBASH_GIT_STAMP={}",
        rubash_build_info::stamp()
    );
    let dirty = rubash_build_info::dirty_suffix();
    if !dirty.is_empty() {
        println!("cargo:rustc-env=RUBASH_GIT_DIRTY_SUFFIX={dirty}");
    }

    // GNU bash exports its own symbols to loadable builtins: configure:23147
    // (`linux*) LOCAL_LDFLAGS=-rdynamic # allow dynamic loading`). Without
    // `-rdynamic` a `#[no_mangle] extern "C"` export such as
    // `lib/glob/strmatch.c:32-39 strmatch()` lands only in the static
    // symbol table, and a loadable builtin that calls back into the shell
    // image (glob-bracket.tests' strmatch.so) dies at its first call.
    // Binaries only: test harness executables need no loadable ABI. This
    // flag is a bin-link concern, not provenance, so it stays here rather
    // than moving to the stamp crate.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-rdynamic");
    }
}
