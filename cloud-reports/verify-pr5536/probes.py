#!/usr/bin/env python3
"""Compare rubash script results without decoding, trimming or merging streams."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile


def environment(directory):
    return {"PATH": "/usr/bin:/bin", "HOME": str(directory), "LC_ALL": "C", "TZ": "UTC"}


def prepare(directory, source, files):
    (directory / "probe.sh").write_bytes(source.encode())
    for name, content in files.items():
        (directory / name).write_bytes(content.encode())


# All file timestamps are fixed. No comparison depends on the current time.
CASES = {
    "joined_words": ("""history -s '  éclair' '' 'two  words' '-d' '末'
history -s $'row1\nrow2\t'
history
""", {}),
    "zero_recover": ("""history -s alpha
history -s beta
HISTSIZE=0
history -s vanish
history
HISTSIZE=2
history -s back
history -s again
history
""", {}),
    "read_new": ("""HISTTIMEFORMAT='%Y|'
history -r original
HISTSIZE=3
history -n more
history -n more
history
""", {"original": "#86400\na\n#1000000000\nb\n#1234567890\nc\n",
       "more": "#946684800\nc\n#1577836800\nd\n#1704067200\ne\n"}),
    "multiline_tail": ("""HISTTIMEFORMAT=
history -r stamped
history 2
HISTTIMEFORMAT='%Y|'
history 2
unset HISTTIMEFORMAT
history 1
""", {"stamped": "#86400\nfirst\n#1000000000\ntwo\n\ncontinued\n#1234567890\nlast\n"}),
    "attached_range": ("""HISTSIZE=4
history -r numbers
history -d3-4
history
history -d2
history
history -d1
""", {"numbers": "A\nB\nC\nD\nE\nF\n"}),
    "custom_expansion": ("""history -s 'echo apple'
histchars='@^#'
history -p '@@' '@9999' 'end' '@@:$'
""", {}),
    "combined_filters": ("""HISTCONTROL='ignorespace:ignoredups'
HISTIGNORE='omit*:&'
history -s ' hidden'
history -s $'\tkept'
history -s omit-me
history -s $'\tkept'
HISTCONTROL=
HISTIGNORE=
history -s $'\tkept'
history
""", {}),
    "timestamp_drain": ("""HISTTIMEFORMAT='%Y|'
history -r early
HISTSIZE=3
history -r late
history
history -w saved
""", {"early": "#86400\na\n#946684800\nb\n#1000000000\nc\n#1234567890\nd\n",
       "late": "#1704067200\ne\n"}),
    "six_digit_boundary": ("""HISTSIZE=4
history -r wide
history 3
""", {"wide": "x\n" * 99998 + "under\nedge\nover\n"}),
    "fc_after_shrink": ("""history -r numbers
HISTSIZE=3
history -s seven
fc -ln -3 -1
history 2
""", {"numbers": "one\ntwo\nthree\nfour\nfive\nsix\n"}),
}


def probe(binary, name):
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        prepare(directory, *CASES[name])
        result = subprocess.run([binary, "probe.sh"], cwd=directory,
                                env=environment(directory), stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=10)
        outputs = {"stdout": result.stdout, "stderr": result.stderr}
        if name == "timestamp_drain":
            outputs["saved"] = (directory / "saved").read_bytes()
        # All of these fixtures use UTF-8. Round-trippable JSON preserves every byte.
        return {"status": result.returncode, **{k: v.decode() for k, v in outputs.items()}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("main", type=Path)
    parser.add_argument("head", type=Path, nargs="?")
    args = parser.parse_args()
    results = {}
    failures = []
    for name in CASES:
        row = results[name] = {"main": probe(args.main.resolve(), name)}
        if args.head:
            row["head"] = probe(args.head.resolve(), name)
            if row["main"] != row["head"]:
                failures.append(name)
    print(json.dumps(results, indent=2, ensure_ascii=False))
    if failures:
        raise SystemExit(f"Differences in {failures}")


if __name__ == "__main__":
    main()
