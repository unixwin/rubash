//! Byte-pin gate for the vendored ecosuite trees that carry a per-file
//! sha256 manifest (rubash#2902; PR #4692 review finding 2).
//!
//! `tests/fixtures/ecosuite/<suite>/upstream.sha256` pins every file of a
//! vendored upstream tree. The own-suite shell drivers verify it with
//! `sha256sum -c`, which needs a POSIX host, so no CI job checked the pin
//! against a clean checkout: the first modernish commit lost 37 pinned files
//! to ignore rules (the root `*.diff` and `doc/` rules and the vendored
//! tree's own `.*`) while CI stayed green, because the lane's working tree
//! still had the files on disk. This module is that check in Rust, with no
//! tool dependency, so it runs on every OS that runs the lib tests
//! (ubuntu, macOS, Windows).
//!
//! Per manifest entry it proves the file exists in the tree under test and
//! hashes to the pinned digest. The gate reads the working tree, not the
//! git index: an ignored-but-present file still passes on a developer
//! machine, and the clean-checkout face is CI's.

use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

/// One vendored tree: suite directory relative to the crate root, the
/// manifest file name inside it, and the number of entries the manifest
/// must have. The count is pinned here so that deleting lines from a
/// failing manifest cannot turn this gate green.
struct PinnedTree {
    suite_dir: &'static str,
    manifest: &'static str,
    entries: usize,
}

const MODERNISH_PINNED_FILES: usize = 291;

const PINNED_TREES: &[PinnedTree] = &[PinnedTree {
    suite_dir: "tests/fixtures/ecosuite/modernish",
    manifest: "upstream.sha256",
    entries: MODERNISH_PINNED_FILES,
}];

/// A manifest that has been read and parsed. Holds the text so the entries
/// can borrow their slices from it.
struct Manifest {
    label: String,
    dir: PathBuf,
    entries: Vec<Entry>,
}

struct Entry {
    sha256: String,
    path: String,
}

/// Parse `sha256sum` output: `<64 hex digits><space><space or '*'><path>`.
/// Paths are relative to the manifest's directory. Anything else is a
/// malformed manifest, which is a hard error: a silently skipped line
/// would be an unpinned file.
fn parse_manifest(text: &str) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    for (index, raw) in text.split('\n').enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.is_empty() {
            continue;
        }
        let bad = |why: &str| format!("line {}: {}", index + 1, why);
        let bytes = line.as_bytes();
        if bytes.len() < 67 {
            return Err(bad("shorter than `<64 hex> <space|*> <path>`"));
        }
        let sha256 = match std::str::from_utf8(&bytes[..64]) {
            Ok(digest)
                if digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) =>
            {
                digest
            }
            _ => return Err(bad("digest is not 64 lowercase hex digits")),
        };
        if bytes[64] != b' ' || !(bytes[65] == b' ' || bytes[65] == b'*') {
            return Err(bad("expected `  ` or ` *` between digest and path"));
        }
        let path = std::str::from_utf8(&bytes[66..]).map_err(|_| bad("path is not UTF-8"))?;
        if path.is_empty() {
            return Err(bad("empty path"));
        }
        if path.contains('\\') {
            return Err(bad("path contains a backslash; manifests use `/`"));
        }
        let plain = Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
        if !plain {
            return Err(bad("path is not a plain relative path"));
        }
        entries.push(Entry {
            sha256: sha256.to_string(),
            path: path.to_string(),
        });
    }
    Ok(entries)
}

impl Manifest {
    fn load(tree: &PinnedTree) -> Manifest {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(tree.suite_dir);
        let path = dir.join(tree.manifest);
        let label = format!("{}/{}", tree.suite_dir, tree.manifest);
        let bytes = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("cannot read the byte-pin manifest {label}: {e}"));
        let text = String::from_utf8(bytes)
            .unwrap_or_else(|e| panic!("byte-pin manifest {label} is not UTF-8: {e}"));
        let entries = parse_manifest(&text)
            .unwrap_or_else(|e| panic!("malformed byte-pin manifest {label}: {e}"));
        Manifest {
            label,
            dir,
            entries,
        }
    }
}

/// `Ok` when the file exists and hashes to its pinned digest, otherwise a
/// one-line description for the report.
fn check_entry(manifest: &Manifest, entry: &Entry) -> Result<(), String> {
    let file = manifest.dir.join(&entry.path);
    let bytes = match std::fs::read(&file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("missing: {}", entry.path));
        }
        Err(e) => return Err(format!("unreadable: {} ({e})", entry.path)),
    };
    let actual = format!("{:x}", Sha256::digest(&bytes));
    if actual == entry.sha256 {
        Ok(())
    } else {
        Err(format!(
            "mismatch: {} (pinned {}, on disk {})",
            entry.path, entry.sha256, actual
        ))
    }
}

/// Every manifest is well-formed, lists exactly the pinned number of
/// entries, and pins no path twice.
#[test]
fn ecosuite_pin_manifests_are_well_formed() {
    for tree in PINNED_TREES {
        let manifest = Manifest::load(tree);
        assert_eq!(
            manifest.entries.len(),
            tree.entries,
            "{} lists the wrong number of entries",
            manifest.label
        );
        let mut paths: Vec<&str> = manifest.entries.iter().map(|e| e.path.as_str()).collect();
        paths.sort_unstable();
        paths.dedup();
        assert_eq!(
            paths.len(),
            manifest.entries.len(),
            "{} pins the same path twice",
            manifest.label
        );
    }
}

/// Every pinned file exists and hashes to its pinned digest. All failures
/// are collected before the assertion so one run shows the whole set.
#[test]
fn ecosuite_vendored_trees_match_their_byte_pins() {
    let mut report = Vec::new();
    for tree in PINNED_TREES {
        let manifest = Manifest::load(tree);
        let failures: Vec<String> = manifest
            .entries
            .iter()
            .filter_map(|entry| check_entry(&manifest, entry).err())
            .collect();
        if !failures.is_empty() {
            report.push(format!(
                "{}: {} of {} pinned entries fail the byte-pin\n  {}",
                tree.suite_dir,
                failures.len(),
                manifest.entries.len(),
                failures.join("\n  ")
            ));
        }
    }
    assert!(
        report.is_empty(),
        "vendored ecosuite trees diverge from their byte-pins. A `missing` file is pinned \
         but absent from this tree; on a clean checkout that means git does not track it.\n{}",
        report.join("\n")
    );
}
