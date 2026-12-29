#!/usr/bin/env python3
"""Reduce a pytest junit XML to the ecosuite per-test verdict TSV.

One row per testcase:

    <file>\t<test>\t<verdict>\t<failbody>

- file: the test module path relative to test/t (test_2to3.py,
  unit/test_unit_compgen.py).
- test: Class::method (parametrized ids keep their [param] suffix).
- verdict: ok | not-ok | skipped | xfail (failure and error both map to
  not-ok; the failbody carries which).
- failbody: the mechanism signature of the failure/error/skip message,
  path-masked, escaped to one physical line, capped; `-` for ok faces.

This is recorded evidence for mechanism triage, not a byte-exact pin:
pexpect bodies embed pty timing, width and host-tool state, so the
parity stem pins the verdict per face while these rows carry the
recorded body (the eco chain's "path artifact" exclusion applies: run
locations, tmp dirs and the shell path are masked).
"""

import argparse
import collections
import os
import re
import sys
import xml.etree.ElementTree as ET

CAP = 400


def first_signature_line(text):
    lines = [ln.strip() for ln in (text or "").splitlines() if ln.strip()]
    for ln in lines:
        low = ln.lower()
        if "assert" in low or "error" in low or "exception" in low:
            return ln
    return lines[0] if lines else "<empty>"


def pytest_e_detail(text):
    """First pytest detail line (the `E   ...` context) of a failure."""
    for ln in (text or "").splitlines():
        s = ln.strip()
        if s.startswith("E ") and len(s) > 2:
            return s
    return ""


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("junit")
    ap.add_argument("out")
    ap.add_argument("--mask-suite", default=None)
    ap.add_argument("--mask-out", default=None)
    ap.add_argument("--mask-shell", default=None)
    ap.add_argument("--mask-repo", default=None)
    args = ap.parse_args()

    subs = []
    for label, path in (
        ("<suite>", args.mask_suite),
        ("<out>", args.mask_out),
        ("<shell>", args.mask_shell),
        ("<repo>", args.mask_repo),
    ):
        if path:
            subs.append((os.path.abspath(path), label))
    tmp_re = re.compile(r"/tmp/pytest-of-[^/\"'\s]+/pytest[-_]\d+")

    def mask(text):
        text = tmp_re.sub("<tmp>", text)
        for path, label in subs:
            text = text.replace(path, label)
        return text

    def reduce_body(text):
        # Carry the failing source line AND the pytest `E` detail line:
        # the E line holds the assertion delta / error message that names
        # the mechanism (e.g. the `unbound variable` detail), the source
        # line names the assertion face.
        parts = [first_signature_line(text)]
        e = pytest_e_detail(text)
        if e:
            parts.append(e)
        body = mask(" | ".join(parts))
        body = body.replace("\\", "\\\\").replace("\t", "\\t").replace("\n", "\\n")
        return body[:CAP]

    verdicts = collections.Counter()
    rows = {}
    order = []

    def record(key, file, test, verdict, body):
        # pytest's junit double-reports class-fixture error faces (one
        # entry per phase). One row per face: keep the worst verdict
        # (not-ok over skipped/xfail over ok), preferring error bodies
        # among not-ok entries — the conservative shape for a pin.
        precedence = {"not-ok": 3, "skipped": 2, "xfail": 1, "ok": 0}
        if key not in rows:
            rows[key] = (file, test, verdict, body)
            order.append(key)
            return
        old = rows[key]
        old_p = precedence.get(old[2], 0)
        new_p = precedence.get(verdict, 0)
        if new_p > old_p:
            rows[key] = (file, test, verdict, body)
        elif new_p == old_p == 3 and body.startswith("error:") and not old[3].startswith("error:"):
            rows[key] = (file, test, verdict, body)

    for tc in ET.parse(args.junit).getroot().iter("testcase"):
        classname = tc.get("classname") or ""
        name = tc.get("name") or ""
        # classname looks like "t.test_2to3.Test2to3" (class-based, the
        # suite's shape) or "t.test_x" (module-level): the leading "t" is
        # conftest's rootdir-relative package for test/t; a trailing
        # Test* component is the class, not part of the module path.
        parts = classname.split(".")
        if parts and parts[0] == "t":
            parts = parts[1:]
        cls = ""
        if len(parts) >= 2 and parts[-1].startswith("Test"):
            cls = parts.pop()
        if parts:
            file = "/".join(parts[:-1] + [parts[-1] + ".py"])
        else:
            file = "<unknown>.py"
        test = (cls + "::" + name) if cls else name

        fail = tc.find("failure")
        err = tc.find("error")
        skip = tc.find("skipped")
        if fail is not None or err is not None:
            verdict = "not-ok"
            body = reduce_body(
                (fail.text if fail is not None else err.text) or ""
            )
            kind = fail.tag if fail is not None else err.tag
            body = kind + ": " + body
        elif skip is not None:
            stype = skip.get("type") or ""
            if "xfail" in stype.lower() or "xfail" in (skip.get("message") or "").lower():
                verdict = "xfail"
            else:
                verdict = "skipped"
            body = reduce_body(skip.get("message") or "-")
        else:
            verdict = "ok"
            body = "-"
        body = mask(body)
        record((file, test), file, test, verdict, body)

    out_rows = sorted(rows.values())
    verdicts = collections.Counter(row[2] for row in out_rows)
    with open(args.out, "w", encoding="utf-8", newline="\n") as fh:
        fh.write("file\ttest\tverdict\tfailbody\n")
        for row in out_rows:
            fh.write("\t".join(row) + "\n")
    sys.stdout.write(
        "verdicts: %s (total %d)\n"
        % (
            ", ".join("%s=%d" % (k, v) for k, v in sorted(verdicts.items())),
            len(out_rows),
        )
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
