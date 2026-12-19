#!/usr/bin/env python3
"""Bump every version surface of a rubash release in one pass.

    python3 scripts/release/bump-version.py 1.5.9
    python3 scripts/release/bump-version.py 1.5.9 --dry-run

A rubash version lives in FIVE places that must move together (the
"five-piece set"):

    1. Cargo.toml                    [package] version
    2. Cargo.toml                    rubash-build-info dependency version
    3. crates/build-info/Cargo.toml  [package] version
    4. Cargo.lock                    rubash entry
    5. Cargo.lock                    rubash-build-info entry

The old practice moved all five by hand (e.g. the 1.5.7 bump, PR
#4579). The 1.5.8 bump (PR #4738) moved only #1 and #4, and nothing
automated noticed: the build-info faces diverge silently -- the root
dependency requirement is a caret requirement, so a stale build-info
still resolves, still builds, and would even publish. This script is
the fix: it moves all five, asserts every single edit really landed
(a pattern that no longer matches is a hard failure, never a silent
no-op), re-reads all five for equality, and finishes with a repo-wide
grep for the old version. Any grep hit outside the whitelist below
fails the bump and is listed.

Whitelist (places where the old version legitimately remains):
CHANGELOG.md (history sections), docs/repo-stats.md (weekly
workflow-generated snapshot; self-heals), third_party/ and test
fixtures (vendored / recorded material). Extra paths can be
whitelisted per-run with --whitelist-add <path-prefix>.

Out of scope, deliberately: the CHANGELOG section for the new version
(drafted separately, as on previous trains). After this script: open
the bump PR; after it merges and the tag lands, niubash follows with
its pin/floor bump -- see niubash scripts/release/IGNITION-ORDER.md.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
VERSION_RE = re.compile(r"^\d+\.\d+\.\d+$")
TOP_VERSION_RE = re.compile(r'^version\s*=\s*"([^"]+)"', re.MULTILINE)

WHITELIST_FILES = {"CHANGELOG.md", "docs/repo-stats.md"}
WHITELIST_PREFIXES = ("third_party/", "tests/fixtures/", "crates/build-info/tests/fixtures/")
SKIP_DIRS = {".git", "target"}


def fail(message: str) -> "SystemExit":
    print(f"FAIL bump-version: {message}", file=sys.stderr)
    raise SystemExit(1)


def top_version(path: Path) -> str:
    match = TOP_VERSION_RE.search(path.read_text(encoding="utf-8"))
    if not match:
        fail(f"no top-level version in {path.relative_to(ROOT)}")
    return match.group(1)


def replace_top_version(path: Path, old: str, new: str, dry_run: bool) -> None:
    text = path.read_text(encoding="utf-8")
    pattern = re.compile(r'^version\s*=\s*"' + re.escape(old) + r'"', re.MULTILINE)
    text, count = pattern.subn(f'version = "{new}"', text, count=1)
    if count != 1:
        fail(f"{path.relative_to(ROOT)}: top-level version {old!r} not found")
    if not dry_run:
        path.write_text(text, encoding="utf-8")


def replace_build_info_req(path: Path, old: str, new: str, dry_run: bool) -> None:
    lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
    hits = 0
    for i, line in enumerate(lines):
        if "rubash-build-info" in line and "path" in line and "version" in line:
            replaced = line.replace(f'version = "{old}"', f'version = "{new}"')
            if replaced != line:
                lines[i] = replaced
                hits += 1
    if hits != 1:
        fail(f"{path.relative_to(ROOT)}: rubash-build-info dependency "
             f"version {old!r} not found exactly once (found {hits})")
    if not dry_run:
        path.write_text("".join(lines), encoding="utf-8")


def lock_version(path: Path, package: str) -> str | None:
    lines = path.read_text(encoding="utf-8").splitlines()
    for i, line in enumerate(lines):
        if line.strip() == f'name = "{package}"' and i + 1 < len(lines):
            match = re.match(r'\s*version\s*=\s*"([^"]+)"', lines[i + 1])
            if match:
                return match.group(1)
    return None


def replace_lock_version(path: Path, package: str, old: str, new: str, dry_run: bool) -> None:
    lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
    hits = 0
    for i, line in enumerate(lines):
        if line.strip() == f'name = "{package}"' and i + 1 < len(lines):
            if lines[i + 1].strip() == f'version = "{old}"':
                lines[i + 1] = lines[i + 1].replace(f'"{old}"', f'"{new}"')
                hits += 1
    if hits != 1:
        fail(f"Cargo.lock: entry {package} {old!r} not found exactly once (found {hits})")
    if not dry_run:
        path.write_text("".join(lines), encoding="utf-8")


def grep_old_version(old: str, extra_whitelist: list[str]) -> list[str]:
    self_rel = Path(__file__).resolve().relative_to(ROOT).as_posix()
    hits = []
    for path in sorted(ROOT.rglob("*")):
        if not path.is_file():
            continue
        rel = path.relative_to(ROOT).as_posix()
        if rel == self_rel:
            continue  # this tool's own prose names past versions as examples
        if any(part in SKIP_DIRS for part in path.relative_to(ROOT).parts):
            continue
        if rel in WHITELIST_FILES or rel.startswith(WHITELIST_PREFIXES):
            continue
        if any(rel.startswith(prefix) for prefix in extra_whitelist):
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            continue
        if old in text:
            hits.append(rel)
    return hits


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("new_version", help="target version, bare X.Y.Z")
    parser.add_argument("--dry-run", action="store_true",
                        help="print the plan and verify the patterns, write nothing")
    parser.add_argument("--whitelist-add", action="append", default=[],
                        help="extra repo-relative path prefix where the old "
                             "version may legitimately remain")
    args = parser.parse_args()

    new = args.new_version
    if not VERSION_RE.match(new):
        fail(f"invalid version {new!r}: expected bare X.Y.Z")

    root_toml = ROOT / "Cargo.toml"
    info_toml = ROOT / "crates" / "build-info" / "Cargo.toml"
    lock = ROOT / "Cargo.lock"

    old = top_version(root_toml)
    if old == new:
        fail(f"root Cargo.toml is already at {new}")
    print(f"bump rubash {old} -> {new} (dry-run={args.dry_run})")

    # Pre-flight: every face must currently agree on the old version,
    # so the bump starts from a consistent tree or not at all.
    if top_version(info_toml) != old:
        fail(f"crates/build-info is at {top_version(info_toml)}, root is at {old}: "
             "the tree is already divergent; fix it by hand first")
    for package in ("rubash", "rubash-build-info"):
        recorded = lock_version(lock, package)
        if recorded != old:
            fail(f"Cargo.lock records {package} {recorded}, root is at {old}: "
                 "the tree is already divergent; fix it by hand first")

    replace_top_version(root_toml, old, new, args.dry_run)
    print("  1/5 Cargo.toml [package] version")
    replace_build_info_req(root_toml, old, new, args.dry_run)
    print("  2/5 Cargo.toml rubash-build-info dependency version")
    replace_top_version(info_toml, old, new, args.dry_run)
    print("  3/5 crates/build-info/Cargo.toml [package] version")
    replace_lock_version(lock, "rubash", old, new, args.dry_run)
    print("  4/5 Cargo.lock rubash entry")
    replace_lock_version(lock, "rubash-build-info", old, new, args.dry_run)
    print("  5/5 Cargo.lock rubash-build-info entry")

    if args.dry_run:
        print("dry-run: all five patterns matched; nothing written")
        return 0

    # Post-check: all five faces re-read as the new version.
    if top_version(root_toml) != new or top_version(info_toml) != new:
        fail("post-check: a manifest does not read back as the new version")
    for package in ("rubash", "rubash-build-info"):
        if lock_version(lock, package) != new:
            fail(f"post-check: Cargo.lock {package} does not read back as the new version")

    hits = grep_old_version(old, args.whitelist_add)
    if hits:
        print(f"FAIL bump-version: old version {old} still present outside the whitelist:",
              file=sys.stderr)
        for hit in hits:
            print(f"  {hit}", file=sys.stderr)
        print("if a hit is legitimate history, re-run with --whitelist-add <prefix> "
              "and record why in the bump PR", file=sys.stderr)
        return 1

    print(f"OK: rubash {old} -> {new}; five-piece set consistent, no stray {old} outside the whitelist")
    print("next: draft the CHANGELOG section, open the bump PR; niubash pin/floor follow-up "
          "comes after the tag (niubash scripts/release/IGNITION-ORDER.md)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
