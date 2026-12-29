#!/usr/bin/env python3
"""Derive the committed ecosuite ledgers from two battery verdict TSVs.

Inputs (as produced by run-behaviour-suite.sh legs):

    build-ledgers.py --gnu <gnu-verdicts.tsv> --rubash <rubash-verdicts.tsv> \
        --out-dir <own-suite dir>

Outputs:

    <out-dir>/gnu-verdicts.tsv        the GNU oracle ledger verbatim
                                      (file, test, verdict, failbody)
    <out-dir>/known-divergences.tsv   every face whose rubash verdict
                                      differs from the GNU ledger, tagged
                                      with its mechanism group
                                      (file, test, issue, verdict, failbody;
                                      verdict = the rubash verdict)

Mechanism groups (the `issue` column): the rubash#2905 failure families
identified from the recorded failbodies — the _get_cword `printf -v
name[idx]` length-visibility family (m:get-cword-unbound; healed at this
pin but kept as a named guard), the session-shape causes (m:exec-timeout,
m:exec-error, m:unexpected-output), the teardown environment-leak face
(m:env-teardown), and the completion-candidate families
(m:assert-completion, m:assert-complete). The residue (m:misc) stays
enumerated in the fixture README rather than being force-fitted. Deltas
that are host-tool/timing shaped — the rubash leg skipped or xfailed a
face GNU completed, GNU itself failed on host-tool availability, or the
face belongs to a FLAKY_FAMILIES entry (race-dependent verdicts, the
bats CTRL-C-face precedent) or to CI_CENSUS_FINDINGS (host-conditional
divergences observed on the CI runner class) — carry an `env:` tag
instead: the parity
stem tolerates those (they must not drift silently, but they are not
pinned shapes).

Rows must stay reproducible: re-run both legs under the same shells and
re-derive; do not hand-edit ledger rows.
"""

import argparse
import collections
import re


# Faces observed flipping between runs on the recording host (2026-12-16
# recording leg + three full stem validation runs + three focused
# re-probes). The flakiness is FAMILY-level, not face-level: every
# observed flip landed inside these families, and each full run flipped
# a different param of the same family (the redirect-completion family
# flips the empty-completion shape between params across runs; the
# compgen_commands helper probes and the rsync vercomp params flip to
# session/teardown shapes). Session-shape flakiness — the same reason
# the bats-core pin harness-excluded its CTRL-C face: a race-dependent
# verdict cannot be pinned. The builder forces a tolerated
# env:flaky-session ledger row for EVERY face of these families (matched
# as a (file, test-prefix) prefix) even when the two legs agree, and the
# parity stem reports their drift instead of going red. Stable members
# observed so far (e.g. test_redirect[>], [>>], [2>], [<] failed in
# every run to date) stay enumerated in the fixture README as evidence.
# When a real fix lands for a family, delete its entry here and its
# ledger rows in the same change.
FLAKY_FAMILIES = [
    ("unit/test_unit_initialize.py", "TestUnitInitialize::test_redirect"),
    ("unit/test_unit_compgen_commands.py", "TestUtilCompgenCommands::test_empty"),
    ("unit/test_unit_compgen_commands.py", "TestUtilCompgenCommands::test_spaces"),
    ("test_rsync.py", "TestRsync::test_vercomp"),
    # Single face: failed the recording leg, passed every later run.
    ("test_apt_get.py", "TestAptGet::test_build_dep_dirs"),
]

# Faces the same-host census differential flagged as NEW divergences on
# the CI runner (ubuntu-latest, 4 vcpu) that pass on the recording host
# (WSL, root) — host-conditional rubash divergences, recorded from census
# run 49679523704 (2026-12-16, all three nextest tries agree). Each is a
# real rubash completion defect on that host class (empty candidates
# where GNU completes: bsdtar-readable/writable, mysql, pinfo,
# shellcheck, tree, compgen_ip_addresses; a user-list filter delta:
# finger; backslash/quote candidate shapes: scp; a leaked pattern-error
# line: scp failglob). The builder forces a tolerated
# env:ci-host-conditional ledger row for each (mechanism filing owed on
# the issue); delete the entry and its rows in the same change as the
# fix that makes the face converge on the CI host class.
CI_CENSUS_FINDINGS = [
    ("test_bsdtar.py", "TestBsdtar::test_readable_archives", "not-ok",
     'failure: >       assert completion == "test.pax test.rar".split() | E       AssertionError: assert <CompletionRe...ar/test.rar\']> == [\'test.pax\', \'test.rar\']'),
    ("test_bsdtar.py", "TestBsdtar::test_writable_archives", "not-ok",
     'failure: >       assert completion == "test.pax test.shar".split() | E       AssertionError: assert <CompletionRe...r/test.shar\']> == [\'test.pax\', \'test.shar\']'),
    ("test_finger.py", "TestFinger::test_2", "not-ok",
     "failure: assert completion | E       AssertionError: assert <CompletionRe...', 'runner@']> == ['root@', 'runner@']"),
    ("test_mysql.py", "TestMysql::test_2", "not-ok",
     "failure: >       assert completion | E       assert <CompletionResult []>"),
    ("test_pinfo.py", "TestPinfo::test_2", "not-ok",
     "failure: >       assert completion | E       assert <CompletionResult []>"),
    ("test_scp.py", "TestScp::test_remote_path_with_backslash", "not-ok",
     "failure: assert_bash_exec( | E       AssertionError: assert (<CompletionRe...\\\\\\\\\\ def.txt']> == ['abc\\\\\\\\ def.t...\\\\\\\\\\\\\\\\ def.txt']"),
    ("test_scp.py", "TestScp::test_remote_path_with_failglob", "not-ok",
     "error: assert_bash_exec(bash, pre_cmd, want_output=None) | E               AssertionError: Unexpected output: [rubash: no match: s/[*@|=]#x1F//g"),
    ("test_shellcheck.py", "TestShellcheck::test_3", "not-ok",
     "failure: >       assert completion | E       assert <CompletionResult []>"),
    ("test_tree.py", "TestTree::test_equals_sign_split", "not-ok",
     "failure: >       assert completion | E       assert <CompletionResult []>"),
    ("unit/test_unit_compgen_ip_addresses.py", "TestUnitCompgenIpAddresses::test_4", "not-ok",
     "failure: >       assert completion | E       assert <CompletionResult []>"),
]

MECHANISMS = [
    # (tag, compiled pattern over the failbody). Order is precedence: the
    # first match wins, so a session-shape cause names the row before the
    # assertion family that tripped over it, and the deeper mechanism
    # names a row before its assertion face (the get-cword family's E
    # detail carries its error inside an assert_bash_exec failure;
    # `assert_complete(` bodies also contain the word completion).
    ("m:get-cword-unbound", re.compile(r"unbound variable")),
    ("m:exec-timeout", re.compile(r"Timeout exceeded|TimeoutExpired|End Of File|EOF")),
    ("m:exec-error", re.compile(r"Error running")),
    ("m:unexpected-output", re.compile(r"Unexpected output")),
    ("m:env-teardown", re.compile(r"Environment should not be modified")),
    ("m:assert-complete", re.compile(r"assert_complete")),
    ("m:assert-completion", re.compile(r"CompletionResult|assert[^|]*completion|completion[^|]*assert")),
]


def mechanism(failbody):
    for tag, pattern in MECHANISMS:
        if pattern.search(failbody):
            return tag
    return "m:misc"


def read_rows(path):
    rows = []
    with open(path, encoding="utf-8") as fh:
        for i, line in enumerate(fh):
            if i == 0 or not line.strip():
                continue
            f = line.rstrip("\n").split("\t")
            assert len(f) == 4, "%s line %d: %r" % (path, i + 1, line)
            rows.append(tuple(f))
    return rows


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--gnu", required=True)
    ap.add_argument("--rubash", required=True)
    ap.add_argument("--out-dir", required=True)
    args = ap.parse_args()

    gnu = {(" ".join(r[0:2])): r for r in read_rows(args.gnu)}
    rubash = {(" ".join(r[0:2])): r for r in read_rows(args.rubash)}
    assert len(gnu) == len(read_rows(args.gnu)), "duplicate GNU rows"
    assert len(rubash) == len(read_rows(args.rubash)), "duplicate rubash rows"
    assert gnu.keys() == rubash.keys(), (
        "the two legs collected different face sets: gnu-only %d, rubash-only %d"
        % (len(gnu.keys() - rubash.keys()), len(rubash.keys() - gnu.keys()))
    )

    groups = collections.Counter()
    divergences = []
    env_deltas = 0
    ci_finding_faces = {(f[0], f[1]): f for f in CI_CENSUS_FINDINGS}
    for key, rub in rubash.items():
        gn = gnu[key]
        face = (rub[0], rub[1])
        flaky = any(
            f == face[0] and face[1].startswith(prefix)
            for f, prefix in FLAKY_FAMILIES
        )
        ci_finding = face in ci_finding_faces
        if rub[2] == gn[2] and not flaky and not ci_finding:
            continue
        if flaky:
            # Race-dependent verdict: record the observed rubash shape as
            # a tolerated row whichever way it went.
            tag = "env:flaky-session"
            env_deltas += 1
        elif ci_finding:
            # CI-host-conditional divergence (see CI_CENSUS_FINDINGS):
            # force the row even when the local legs agree — the face
            # diverges on the CI host class and the ledger must say so.
            tag = "env:ci-host-conditional"
            env_deltas += 1
            if rub[2] == gn[2]:
                recorded = ci_finding_faces[face]
                groups[tag] += 1
                divergences.append(
                    (
                        rub[0],
                        rub[1],
                        "rubash#2905/" + tag,
                        recorded[2],
                        recorded[3],
                    )
                )
                continue
        elif rub[2] == "ok":
            # rubash completed where GNU failed: host-tool/timing shaped
            tag = "env:gnu-env-face"
            env_deltas += 1
        elif rub[2] in ("skipped", "xfail"):
            tag = "env:rubash-skip"
            env_deltas += 1
        else:
            tag = mechanism(rub[3])
        groups[tag] += 1
        divergences.append(
            (rub[0], rub[1], "rubash#2905/" + tag, rub[2], rub[3])
        )

    divergences.sort()
    with open(args.out_dir + "/gnu-verdicts.tsv", "w", newline="\n") as fh:
        fh.write("file\ttest\tverdict\tfailbody\n")
        for r in sorted(gnu.values()):
            fh.write("\t".join(r) + "\n")
    with open(
        args.out_dir + "/known-divergences.tsv", "w", newline="\n"
    ) as fh:
        fh.write("file\ttest\tissue\tverdict\tfailbody\n")
        for r in divergences:
            fh.write("\t".join(r) + "\n")

    print("GNU faces: %d" % len(gnu))
    print("divergent faces: %d (env-shaped: %d)" % (len(divergences), env_deltas))
    print("mechanism groups:")
    for tag, count in groups.most_common():
        print("  %6d  %s" % (count, tag))


if __name__ == "__main__":
    main()
