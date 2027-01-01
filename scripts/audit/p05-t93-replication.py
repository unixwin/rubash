"""P05. Reconstruct 21 restricted-state probes as LF script files on Linux."""

import argparse
import hashlib
import json
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RESULTS = ROOT / "target/issue-suites/results"

# Report the live flags, the status of the shopt query, and membership in
# BASHOPTS and SHELLOPTS. Check whole names to avoid substring matches.
STATE = """shopt -q restricted_shell
q=$?
case :$BASHOPTS: in *:restricted_shell:*) b=1;; *) b=0;; esac
case :$SHELLOPTS: in *:restricted:*) s=1;; *) s=0;; esac
printf '%s q=%s b=%s s=%s\\n' "$-" "$q" "$b" "$s"
"""
SET = "set -r\n"
ON = "shopt -s restricted_shell\n"
OFF = "shopt -u restricted_shell\n"
SHOW = "shopt -p restricted_shell\n"
CD = "cd sky\n"
REFRESH = "shopt -s nullglob\n"


@dataclass(frozen=True)
class Probe:
    name: str
    script: str
    flag: str = ""
    argv0: str = "shell"
    startup: str = ""
    imports: bool = False


PROBES = [
    # Exact script bytes from C39 at 34724c583, including its cd target.
    Probe("default", SHOW),
    Probe("set-shopt", ON + SHOW + CD),
    Probe("unset-shopt", OFF + SHOW + CD),
    Probe("restricted-unset", SHOW + OFF + SHOW + CD, "-r"),
    Probe("short-entry", STATE, "-r"),
    Probe("long-entry", STATE, "--restricted"),
    Probe("name-entry", STATE, argv0="rbash"),
    Probe("entry-refresh", REFRESH + STATE, "-r"),
    Probe("runtime", SET + STATE + SHOW),
    Probe("runtime-refresh", SET + REFRESH + STATE),
    Probe("first-set", SET + ON + "echo write=$?\n" + STATE),
    Probe("first-unset", SET + OFF + "echo write=$?\n" + STATE),
    Probe("set-before-unset-after", ON + SET + OFF + STATE),
    Probe("unset-before-set-after", OFF + SET + ON + STATE),
    Probe(
        "clear-flag",
        "set +r\necho initial=$?\n" + SET + "set +r\necho clear=$? flags=$-\n" + CD,
    ),
    Probe(
        "named-option",
        "set -o restricted\necho set=$?\nset +o restricted\necho clear=$? flags=$-\n" + CD,
        "-r",
    ),
    Probe("startup", STATE + CD, "-r", startup=STATE + "cd .\necho startup-cd=$?\n"),
    Probe(
        "import",
        "shopt -q nullglob\necho nullglob=$?\n[[ -o noclobber ]]\necho noclobber=$?\n" + STATE,
        "-r",
        imports=True,
    ),
    Probe("subshell", "(\n" + SET + STATE + ")\n" + STATE + CD),
    Probe("local-flags", "f() {\nlocal -\n" + SET + STATE + "}\nf\n" + STATE + CD),
    Probe(
        "readonly",
        SET + "PATH=x\nSHELL=x\nENV=x\nBASH_ENV=x\nHISTFILE=x\nCDPATH=x\necho CDPATH=$CDPATH\n",
    ),
]


def capture(exe, probe, directory):
    directory.mkdir()
    (directory / "sky").mkdir()
    (directory / "case.sh").write_bytes(probe.script.encode("ascii"))
    env = dict(
        LC_ALL="C", PATH="/usr/bin:/bin", HOME=str(directory), TERM="dumb",
        PS1="", PS2="", HISTFILE="/dev/null", INPUTRC="/dev/null",
    )
    if probe.startup:
        (directory / "startup.sh").write_bytes(probe.startup.encode("ascii"))
        env["BASH_ENV"] = "startup.sh"
    if probe.imports:
        env.update(BASHOPTS="nullglob", SHELLOPTS="noclobber")
    argv = [probe.argv0, "--noprofile", "--norc"]
    if probe.flag:
        argv.append(probe.flag)
    argv.append("case.sh")
    proc = subprocess.run(
        argv, executable=exe, cwd=directory, env=env,
        stdin=subprocess.DEVNULL, capture_output=True, timeout=5,
    )
    if proc.returncode < 0:
        raise RuntimeError(f"{directory} terminated by signal {-proc.returncode}")
    (directory / "stdout").write_bytes(proc.stdout)
    (directory / "stderr").write_bytes(proc.stderr)
    (directory / "status").write_text(f"{proc.returncode}\n")
    return proc.stdout, proc.stderr, proc.returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gnu", type=Path, default=RESULTS / "p05-build/bash")
    parser.add_argument("--rubash", type=Path, default=ROOT / "target/debug/rubash")
    args = parser.parse_args()
    shells = {"gnu": args.gnu.resolve(strict=True), "rubash": args.rubash.resolve(strict=True)}
    versions = {}
    for label, exe in shells.items():
        banner = subprocess.check_output([exe, "--version"], env={"LC_ALL": "C"}, timeout=5)
        with exe.open("rb") as binary:
            digest = hashlib.file_digest(binary, "sha256").hexdigest()
        versions[label] = dict(version=banner.decode().splitlines(), sha256=digest)
        print(label, versions[label]["version"][0], digest)
    # Rubash also prints a GNU version banner. Check its build line separately.
    reference = versions["gnu"]["version"]
    if not reference[0].startswith("GNU bash, version 5.3.20(") or any(
        s.startswith("build:") for s in reference
    ):
        parser.error("--gnu must be GNU Bash 5.3.20")
    if shells["gnu"].samefile(shells["rubash"]):
        parser.error("the executables are identical")

    RESULTS.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="p05-", dir=RESULTS))
    (out / "versions.json").write_text(json.dumps(versions, indent=2) + "\n")
    print("Raw captures:", out)
    matches = 0
    for i, probe in enumerate(PROBES, 1):
        case = f"{i:02}-{probe.name}"
        directory = out / case
        directory.mkdir()
        gnu = capture(shells["gnu"], probe, directory / "gnu")
        rubash = capture(shells["rubash"], probe, directory / "rubash")
        equal = gnu == rubash
        matches += equal
        print(case, "MATCH" if equal else "DIFF", "GNU", gnu, "Rubash", rubash)
    print(f"{matches}/{len(PROBES)} byte and status matches")
    return int(matches != len(PROBES))


if __name__ == "__main__":
    raise SystemExit(main())
