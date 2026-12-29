#!/usr/bin/env python3
"""Workspace dependency-direction gate (rubash#4207 Slice 1).

The four-layer split in `docs/design/1.5.0-workspace-and-engine-api.md`
only works if the member graph has no backward edges: a layer may depend
on the layers below it, never on the ones above. This gate reads the
real graph from `cargo metadata --no-deps` and compares the intra-
workspace edges against the explicit table below.

The table is the contract, not a snapshot of whatever cargo happens to
report: an edge that is not listed fails, and a listed edge that
disappears also fails (a silently dropped build-dependency would leave
`rubash-build-info` unbuilt and the stamp stale). Member packages are
pinned too, so a new crate cannot join the workspace without a matching
entry here and therefore without a reviewable diff to this file.

Today's graph (issue #4207):
    rubash -> rubash-build-info     (build-dependency only)
    rubash -> rubash-history-expand (normal)
    rubash -> rubash-jobs           (normal)
    rubash -> rubash-posix-errors   (normal)
    rubash -> rubash-token-str      (normal)

The build script needs the stamp crate at build time; the library and
the binary must not depend on it yet, because `src/build_info.rs` still
reads the two env vars the root build script re-emits. That edge stays
build-only until it flips on purpose, and this gate is where the change
becomes visible. The token-str edge is the first functional-area member:
the lexer's TokStr moved out of the monolith (Slice 2), and `src/lib.rs`
re-exports the crate as `token_str` so the public path is unchanged.

Usage:
    python3 scripts/check-workspace-deps.py [--repo-root DIR]
                                            [--manifest-path PATH]
    python3 scripts/check-workspace-deps.py --self-test

Exit codes: 0 = graph matches the contract, 1 = graph violation,
2 = the gate itself could not run (no cargo, bad metadata, bad args).

`--self-test` runs the same checker over embedded fixture metadata so the
gate is testable without cargo: each fixture states the exit code it must
produce, including the forbidden-edge and missing-edge cases. A gate
that only ever returns 0 is not a gate.
"""

import argparse
import json
import subprocess
import sys
from pathlib import Path

# Intra-workspace edges the workspace is allowed to have, as
# (from package, to package, dependency kind). `kind` is cargo's spelling:
# "normal" (the JSON `null` kind), "build", or "dev".
WHITELIST = {
    ("rubash", "rubash-build-info", "build"),
    ("rubash", "rubash-history-expand", "normal"),
    ("rubash", "rubash-jobs", "normal"),
    ("rubash", "rubash-posix-errors", "normal"),
    ("rubash", "rubash-token-str", "normal"),
}

# Every package that may live in the workspace. Adding a member is a
# deliberate act: add it here (and its edges above) in the same change.
KNOWN_MEMBERS = {
    "rubash",
    "rubash-build-info",
    "rubash-history-expand",
    "rubash-jobs",
    "rubash-posix-errors",
    "rubash-token-str",
}

EXIT_OK = 0
EXIT_VIOLATION = 1
EXIT_TOOLING = 2


def kind_name(raw):
    """cargo's JSON dependency kind -> the spelling used in WHITELIST."""
    return raw if raw in ("build", "dev") else "normal"


def workspace_edges(metadata):
    """Intra-workspace (from, to, kind) edges from `cargo metadata` JSON.

    Only path dependencies whose target is itself a workspace member are
    an edge for this gate; registry and git dependencies cannot create a
    layering problem inside this repository.
    """
    packages = metadata["packages"]
    members = set(metadata["workspace_members"])
    names = {}
    for package in packages:
        if package["id"] in members:
            names[package["name"]] = package["id"]

    edges = set()
    for package in packages:
        if package["id"] not in members:
            continue
        for dependency in package.get("dependencies", []):
            # `path` is present only for path dependencies; a member is
            # identified by name, which is unique inside one workspace.
            if dependency.get("path") is None:
                continue
            if dependency["name"] not in names:
                continue
            edges.add(
                (package["name"], dependency["name"], kind_name(dependency.get("kind")))
            )
    return edges


def check(metadata):
    """Return (exit code, list of human-readable findings)."""
    findings = []
    packages = metadata.get("packages")
    members = metadata.get("workspace_members")
    if not isinstance(packages, list) or not isinstance(members, list) or not members:
        return EXIT_TOOLING, ["cargo metadata reported no workspace members"]

    try:
        edges = workspace_edges(metadata)
    except (KeyError, TypeError, AttributeError) as error:
        return EXIT_TOOLING, [f"unexpected cargo metadata shape: {error!r}"]

    member_names = {
        package["name"] for package in packages if package["id"] in set(members)
    }
    unknown = sorted(member_names - KNOWN_MEMBERS)
    absent = sorted(KNOWN_MEMBERS - member_names)
    for name in unknown:
        findings.append(
            f"workspace member {name!r} is not listed in KNOWN_MEMBERS "
            f"(scripts/check-workspace-deps.py)"
        )
    for name in absent:
        findings.append(
            f"expected workspace member {name!r} is missing "
            f"(scripts/check-workspace-deps.py)"
        )

    for edge in sorted(edges - WHITELIST):
        findings.append(
            "unexpected workspace dependency "
            f"{edge[0]} -> {edge[1]} ({edge[2]}): add it to WHITELIST only "
            "if the split direction allows it"
        )
    for edge in sorted(WHITELIST - edges):
        findings.append(
            "declared workspace dependency is missing: "
            f"{edge[0]} -> {edge[1]} ({edge[2]})"
        )

    return (EXIT_VIOLATION if findings else EXIT_OK), findings


def run_cargo_metadata(manifest_path):
    try:
        completed = subprocess.run(
            [
                "cargo",
                "metadata",
                "--no-deps",
                "--format-version",
                "1",
                "--manifest-path",
                str(manifest_path),
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
    except OSError as error:
        return None, f"cannot run cargo: {error}"
    if completed.returncode != 0:
        detail = completed.stderr.decode("utf-8", "replace").strip()
        return None, f"cargo metadata failed (exit {completed.returncode}): {detail}"
    try:
        return json.loads(completed.stdout), None
    except ValueError as error:
        return None, f"cargo metadata emitted invalid JSON: {error}"


def fixture(packages, member_names):
    """A minimal `cargo metadata --no-deps` document for the self-test."""
    result = {"packages": [], "workspace_members": []}
    for name, dependencies in packages:
        package_id = f"path+file:///fixture/{name}#{name}@1.5.3"
        result["packages"].append(
            {
                "id": package_id,
                "name": name,
                "dependencies": dependencies,
            }
        )
        if name in member_names:
            result["workspace_members"].append(package_id)
    return result


def dep(name, kind=None, path=True):
    return {
        "name": name,
        "kind": kind,
        "path": f"/fixture/{name}" if path else None,
    }


SELF_TEST_CASES = [
    (
        "today's graph (build-dep + token-str) passes",
        fixture(
            [
                (
                    "rubash",
                    [
                        dep("rubash-build-info", "build"),
                        dep("rubash-history-expand"),
                        dep("rubash-jobs"),
                        dep("rubash-posix-errors"),
                        dep("rubash-token-str"),
                        dep("regex", path=False),
                    ],
                ),
                ("rubash-build-info", [dep("sha2", path=False)]),
                ("rubash-history-expand", []),
                ("rubash-jobs", []),
                ("rubash-posix-errors", []),
                ("rubash-token-str", []),
            ],
            {"rubash", "rubash-build-info", "rubash-history-expand", "rubash-jobs", "rubash-posix-errors", "rubash-token-str"},
        ),
        EXIT_OK,
    ),
    (
        "forbidden normal dependency on the stamp crate fails",
        fixture(
            [
                (
                    "rubash",
                    [
                        dep("rubash-build-info", "build"),
                        dep("rubash-history-expand"),
                        dep("rubash-jobs"),
                        dep("rubash-posix-errors"),
                        dep("rubash-token-str"),
                        dep("rubash-build-info"),
                    ],
                ),
                ("rubash-build-info", []),
                ("rubash-history-expand", []),
                ("rubash-jobs", []),
                ("rubash-posix-errors", []),
                ("rubash-token-str", []),
            ],
            {"rubash", "rubash-build-info", "rubash-history-expand", "rubash-jobs", "rubash-posix-errors", "rubash-token-str"},
        ),
        EXIT_VIOLATION,
    ),
    (
        "missing expected build-dependency fails",
        fixture(
            [
                ("rubash", [dep("rubash-history-expand"), dep("rubash-jobs"), dep("rubash-posix-errors"), dep("rubash-token-str")]),
                ("rubash-build-info", []),
                ("rubash-history-expand", []),
                ("rubash-jobs", []),
                ("rubash-posix-errors", []),
                ("rubash-token-str", []),
            ],
            {"rubash", "rubash-build-info", "rubash-history-expand", "rubash-jobs", "rubash-posix-errors", "rubash-token-str"},
        ),
        EXIT_VIOLATION,
    ),
    (
        "unknown edge between members fails",
        fixture(
            [
                (
                    "rubash",
                    [
                        dep("rubash-build-info", "build"),
                        dep("rubash-history-expand"),
                        dep("rubash-jobs"),
                        dep("rubash-posix-errors"),
                        dep("rubash-token-str"),
                        dep("rubash-core"),
                    ],
                ),
                ("rubash-build-info", []),
                ("rubash-core", []),
                ("rubash-history-expand", []),
                ("rubash-jobs", []),
                ("rubash-posix-errors", []),
                ("rubash-token-str", []),
            ],
            {"rubash", "rubash-build-info", "rubash-core", "rubash-history-expand", "rubash-jobs", "rubash-posix-errors", "rubash-token-str"},
        ),
        EXIT_VIOLATION,
    ),
    (
        "unknown member without edges fails",
        fixture(
            [
                (
                    "rubash",
                    [
                        dep("rubash-build-info", "build"),
                        dep("rubash-history-expand"),
                        dep("rubash-jobs"),
                        dep("rubash-posix-errors"),
                        dep("rubash-token-str"),
                    ],
                ),
                ("rubash-build-info", []),
                ("rubash-driver", []),
                ("rubash-history-expand", []),
                ("rubash-jobs", []),
                ("rubash-posix-errors", []),
                ("rubash-token-str", []),
            ],
            {"rubash", "rubash-build-info", "rubash-driver", "rubash-history-expand", "rubash-jobs", "rubash-posix-errors", "rubash-token-str"},
        ),
        EXIT_VIOLATION,
    ),
    (
        "backward edge from a leaf crate to the shell fails",
        fixture(
            [
                (
                    "rubash",
                    [
                        dep("rubash-build-info", "build"),
                        dep("rubash-history-expand"),
                        dep("rubash-jobs"),
                        dep("rubash-posix-errors"),
                        dep("rubash-token-str"),
                    ],
                ),
                ("rubash-build-info", []),
                ("rubash-history-expand", []),
                ("rubash-jobs", []),
                ("rubash-posix-errors", []),
                ("rubash-token-str", [dep("rubash")]),
            ],
            {"rubash", "rubash-build-info", "rubash-history-expand", "rubash-jobs", "rubash-posix-errors", "rubash-token-str"},
        ),
        EXIT_VIOLATION,
    ),
    (
        "empty workspace fails closed",
        {"packages": [], "workspace_members": []},
        EXIT_TOOLING,
    ),
]


def self_test():
    failures = 0
    for description, metadata, expected in SELF_TEST_CASES:
        code, findings = check(metadata)
        if code == expected:
            print(f"  ok    {description}")
        else:
            failures += 1
            print(f"  FAIL  {description}: expected exit {expected}, got {code}")
            for finding in findings:
                print(f"        {finding}")
    total = len(SELF_TEST_CASES)
    if failures:
        print(f"self-test: {total - failures}/{total} cases matched, {failures} failed")
        return EXIT_VIOLATION
    print(f"self-test: {total}/{total} cases matched")
    return EXIT_OK


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="run the checker over embedded fixture metadata instead of cargo",
    )
    parser.add_argument(
        "--repo-root",
        default=".",
        help="directory containing the workspace Cargo.toml (default: .)",
    )
    parser.add_argument(
        "--manifest-path",
        default=None,
        help="explicit workspace manifest (overrides --repo-root)",
    )
    args = parser.parse_args(argv)

    if args.self_test:
        return self_test()

    manifest_path = (
        Path(args.manifest_path)
        if args.manifest_path
        else Path(args.repo_root) / "Cargo.toml"
    )
    if not manifest_path.is_file():
        print(f"error: no workspace manifest at {manifest_path}", file=sys.stderr)
        return EXIT_TOOLING

    metadata, error = run_cargo_metadata(manifest_path)
    if metadata is None:
        print(f"error: {error}", file=sys.stderr)
        return EXIT_TOOLING

    code, findings = check(metadata)
    if code == EXIT_OK:
        print(
            "workspace dependency direction ok "
            f"({len(WHITELIST)} declared edge(s), {len(KNOWN_MEMBERS)} members)"
        )
    else:
        for finding in findings:
            print(f"error: {finding}", file=sys.stderr)
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
