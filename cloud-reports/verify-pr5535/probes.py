#!/usr/bin/env python3
"""Run shopt cases in clean processes. Compare raw bytes, side effects and status."""
import argparse
import csv
from hashlib import sha256
from pathlib import Path
import subprocess
import tempfile

CASES = {
    "plain": "shopt",
    "portable": "shopt -p",
    "set": "shopt -s",
    "unset": "shopt -u",
    "sp": "shopt -sp",
    "ps": "shopt -ps",
    "up": "shopt -up",
    "pu": "shopt -pu",
    "quiet": "shopt -q",
    "minus_o": "shopt -o",
    "capture": r"""value=$(shopt) && printf '%s\n' "$value" """,
    "views": """shopt -s assoc_expand_once checkhash xpg_echo dotglob
shopt -u sourcepath
shopt -p
shopt -s
shopt -u
shopt -u array_expand_once checkhash xpg_echo
shopt -s sourcepath
shopt -p""",
    "compat": """BASH_COMPAT=43
shopt -s compat44
shopt -sp
declare -p BASH_COMPAT
shopt -u compat44
shopt -p""",
    "bad_name": "shopt -p cmdhist no_such_option dotglob",
    "conflict": "shopt -su",
    "full": "shopt >/dev/full",
    "full_portable": "shopt -p >/dev/full",
    "full_set": "shopt -s >/dev/full",
    "full_unset": "shopt -u >/dev/full",
    "full_named": "shopt cmdhist >/dev/full",
    "full_split": "shopt -s -p -- >/dev/full",
    "full_quiet": "shopt -q >/dev/full",
    "full_control": "shopt -o >/dev/full",
    # Exercise command-line callers of the shared renderer and other routes.
    "startup_minus": None,
    "startup_plus": None,
    "restricted": "shopt -sp",
    "split_flags": "shopt -s -p --",
    "repeat_flags": "shopt -ppu --",
    "width": "shopt bash_source_fullpath no_empty_cmd_completion cmdhist",
    "merge_streams": "shopt cmdhist no_such_option dotglob 2>&1",
    "redirect_fd": "exec 3>sink\nshopt -sp >&3\nshopt -up >&3\nexec 3>&-",
    "quiet_truncate": "printf stale >sink\nshopt -q >sink",
    "closed": "shopt -s >&-",
    "missing_input": "shopt -p <does-not-exist",
    "pipe": "shopt -sp | while IFS= read -r line; do printf '<%s>\\n' \"$line\"; done",
    "subshell": "(shopt -s dotglob; shopt -sp)\nshopt -sp\nshopt -q dotglob",
    "import": "shopt -ps\nshopt -pu",
    "posix": "set -o posix\nshopt -sp\nset +o posix\nshopt -sp",
    "compat_array": """BASH_COMPAT=(44 42)
shopt -p >/dev/null
declare -p BASH_COMPAT
printf '<%s>\\n' "${BASH_COMPAT[@]}" """,
    "runtime_debug": """set -- one two
shopt -s extdebug
shopt -q
shopt -p >/dev/null
shopt -q cmdhist
set -- later
shopt -u extdebug
f() { declare -p BASH_ARGC BASH_ARGV; }
f inner""",
}
FLAGS = {"startup_minus": ["-O"], "startup_plus": ["+O"], "restricted": ["-r"]}
IMPORT = {"import": "assoc_expand_once:dotglob:checkhash:extglob:xpg_echo"}
for key, command in [("list", "shopt -p >/dev/null"), ("quiet", "shopt -q"),
                     ("named", "shopt -q cmdhist"), ("off", "shopt -q dotglob"),
                     ("slow", "shopt -q -- cmdhist"), ("control", ":")]:
    name = "debug_" + key
    IMPORT[name] = "extdebug"
    CASES[name] = f"""set -- left right
{command}
set -- after
shopt -u extdebug
declare -p BASH_ARGC BASH_ARGV"""

CASES["debug_exit"] = CASES["debug_named"].replace(
    "declare -p BASH_ARGC BASH_ARGV", '[[ ${BASH_ARGV[0]} == after ]]')
IMPORT["debug_exit"] = "extdebug"
CASES["exit_control"] = CASES["debug_exit"]


def run(binary, name, cwd):
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "HOME": str(cwd), "TERM": "dumb"}
    if name in IMPORT:
        env["BASHOPTS"] = IMPORT[name]
    args = [binary, "--noprofile", "--norc", *FLAGS.get(name, [])]
    if CASES[name] is not None:
        (cwd / "case.sh").write_text(CASES[name].rstrip() + "\n")
        args.append("case.sh")
    proc = subprocess.run(args, cwd=cwd, env=env, capture_output=True,
                          stdin=subprocess.DEVNULL, timeout=10)
    if proc.returncode < 0:
        raise RuntimeError((name, binary, proc.returncode))
    sink = cwd / "sink"
    return proc.returncode, proc.stdout, proc.stderr, sink.read_bytes() if sink.exists() else None


def digest(data):
    if data is None:
        return ["-", "-"]
    return [len(data), sha256(data).hexdigest()]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("binaries", nargs="+", metavar="label=/path/to/rubash")
    parser.add_argument("--raw", type=Path, help="New directory for byte-exact outputs and cases")
    args = parser.parse_args()
    bins = {label: Path(path).resolve(strict=True)
            for label, path in (item.split("=", 1) for item in args.binaries)}
    if len(bins) != len(args.binaries) or any(not k.isalnum() for k in bins):
        parser.error("Use unique alphanumeric labels")
    if args.raw:
        args.raw.mkdir(parents=True)
    changed = []
    with args.output.open("x", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["case", "revision", "status", "stdout_bytes", "stdout_sha256",
                         "stderr_bytes", "stderr_sha256", "sink_bytes", "sink_sha256"])
        for name in CASES:
            results = {}
            for label, binary in bins.items():
                with tempfile.TemporaryDirectory(dir=args.output.parent) as tmp:
                    cwd = Path(tmp).resolve()
                    results[label] = result = run(binary, name, cwd)
                    status, out, err, sink = result
                    writer.writerow([name, label, status, *digest(out), *digest(err), *digest(sink)])
                    if args.raw:
                        dest = args.raw / label / name
                        dest.mkdir(parents=True)
                        (dest / "stdout").write_bytes(out)
                        (dest / "stderr").write_bytes(err)
                        (dest / "status").write_text(f"{status}\n")
                        for file in ["case.sh", "sink"]:
                            if (cwd / file).exists():
                                (dest / file).write_bytes((cwd / file).read_bytes())
            if len(set(results.values())) > 1:
                changed.append(name)
                print("DIFF", name)
                for label, (status, out, err, sink) in results.items():
                    print(label, status, repr(out[:160]), len(err), repr(err[:80]), digest(sink))
            else:
                print(name, status, len(out), len(err), digest(sink)[0])
    print(len(CASES), "cases,", len(changed), "differences", changed)
    raise SystemExit(int(bool(changed)))


if __name__ == "__main__":
    main()
