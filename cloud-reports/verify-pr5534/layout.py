#!/usr/bin/env python3
"""Inspect one commit, or verify the extraction across main and PR head."""
from collections import Counter
from hashlib import sha256
import re
import subprocess
import sys

ROOT = "src/executor/external_file_builtins/"
PARENT, CHILD = ROOT + "mod.rs", ROOT + "cat_options.rs"
WIRING = [
    b"mod cat_options;\n",
    b"pub(in crate::executor) use cat_options::{cat_format, parse_cat_argv, CatOptions, CatParsed};\n",
    b"use crate::parser::CommandNode;\n",
    b"use std::io::Write;\n",
]
ITEMS = ("fn cat_v_filter", "struct CatOptions", "impl CatOptions", "enum CatNumbering",
         "const CAT_LONG_OPTIONS", "enum CatParsed", "fn parse_cat_argv", "fn cat_format",
         "fn cat_v_content")


def git(*args):
    return subprocess.check_output(["git", *args])


def inspect(rev):
    commit = git("rev-parse", "--verify", rev + "^{commit}").decode().strip()
    print(commit)
    files = {}
    for path in (PARENT, CHILD):
        if git("ls-tree", commit, "--", path):
            files[path] = git("show", f"{commit}:{path}").splitlines(keepends=True)
            print(path, len(files[path]))
        else:
            print(path, "absent")
    blocks = {}
    for item in ITEMS:
        pattern = re.compile(rb"^(?:pub\(in crate::executor\) )?" + item.encode() + rb"\b")
        (path, start), = [(p, i) for p, lines in files.items()
                          for i, line in enumerate(lines) if pattern.match(line)]
        lines = files[path]
        end = next(i for i in range(start + 1, len(lines)) if lines[i] in (b"}\n", b"];\n"))
        blocks[item] = lines[start:end + 1]
        print(f"{item:<25} {path[len(ROOT):]}:{start+1}-{end+1} ({end-start+1})")
    return files, blocks


def compare(main, head):
    base = git("merge-base", main, head).decode().strip()
    print("base", base, "main-only/head-only", git("rev-list", "--left-right", "--count",
                                                  main + "..." + head).decode().strip())
    print(git("diff", "--numstat", base, head).decode().strip())
    assert set(git("diff", "--name-only", base, head).decode().splitlines()) == {PARENT, CHILD}
    assert not git("diff", base, main, "--", ROOT)
    old, before = inspect(main)
    new, after = inspect(head)
    assert set(old) == {PARENT} and set(new) == {PARENT, CHILD}
    assert before == after
    # Keep LF, indentation, comments, duplicate lines and blank lines. The
    # blank after the moved block now separates the imports from its docs.
    left, right = old[PARENT], new[PARENT].copy()
    for line in WIRING[:2]:
        assert right.count(line) == 1
        right.remove(line)
    start = next(i for i, line in enumerate(left) if line.startswith(b"/// GNU cat -v:"))
    end = left.index(b"impl Executor {\n", start)
    assert left[:start] + left[end:] == right
    assert left[end-1] == b"\n" and new[CHILD][:3] == WIRING[2:] + [b"\n"]
    moved = left[start:end]
    received = new[CHILD][2:]
    print("removed range", start+1, end, "child range", 3, len(new[CHILD]))
    print("moved lines", len(moved), "unique", len(set(moved)), "blank", moved.count(b"\n"))
    print("multiset missing", (Counter(moved) - Counter(received)).total(),
          "extra", (Counter(received) - Counter(moved)).total())
    assert Counter(moved) == Counter(received)
    assert moved[:-1] == received[1:]
    for lines in (moved[:-1], received[1:]):
        data = b"".join(lines)
        print("ordered block", len(lines), "lines", len(data), "bytes sha256", sha256(data).hexdigest())
    combined = new[PARENT] + new[CHILD]
    print("old-only", Counter(left) - Counter(combined))
    print("new-only", Counter(combined) - Counter(left))
    assert Counter(left) + Counter(WIRING) == Counter(combined)
    for marker in (b"#[cfg", b"pub(in crate::executor)", b"#[test]"):
        counts = [sum(line.lstrip().startswith(marker) for line in lines) for lines in (left, combined)]
        print(marker.decode(), counts)


if __name__ == "__main__":
    if len(sys.argv) == 2:
        inspect(sys.argv[1])
    elif len(sys.argv) == 3:
        compare(*sys.argv[1:])
    else:
        sys.exit("usage: layout.py MAIN [HEAD]")
