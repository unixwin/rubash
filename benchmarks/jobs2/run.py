#!/usr/bin/env python3
"""Compare a fixed Linux jobs2 panel; see README.md for scope and units."""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile

# Reuse the timeout, live pipe protocol, response checks and nearest-rank
# percentiles used by the adjacent shell benchmark. No timing code in Bash.
common = runpy.run_path(str(Path(__file__).resolve().parents[1] / "entry-costs/run.py"))
cold, live, measure = (common[k] for k in ("cold", "live", "measure"))
PIN = "38cf094a8ababe2f9e1c2aaaba3bf060cdd97ad8"
# Cover the distinct mechanisms, not just the cases where Rubash is slower.
# All selected processes terminate inside each batch; none sends job-control
# signals, disowns work, or has nondeterministic output.
PANEL = {
    "grp_colon": 512, "subsh_colon": 32, "comsub_echo": 32,
    "pipe_true5": 16, "pipe_cat3": 16, "pipe_procsub_mix": 16, "lp_read": 32,
    "bg_true_wait": 32, "bg_three_true": 16, "bg_four_true": 16,
    "bg_pids2": 16, "bg_pids3": 16, "bg_jobs_p": 32, "bg_kill0": 32,
    "sl_wait_bang": 16, "wait_empty": 512,
    "tr_setclear_usr1": 256, "tr_pquery": 256, "tr_kill_l_sig": 256,
    "ps_read_echo": 32, "ps_fd_dyn_read": 32, "cp_group": 16,
    "err_plain": 32,
}
ACK = b"batch complete\n"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("shellbench", type=Path)
    p.add_argument("gnu", type=Path)
    p.add_argument("base", type=Path)
    p.add_argument("candidate", nargs="?", type=Path)
    p.add_argument("--runs", type=int, default=31)
    p.add_argument("--case", action="append", choices=PANEL)
    a = p.parse_args()
    if a.runs < 1:
        p.error("runs must be positive")
    sb = a.shellbench.resolve(strict=True)
    if subprocess.check_output(["git", "-C", sb, "rev-parse", "HEAD"], text=True).strip() != PIN:
        p.error(f"use unixwin/shellbench at {PIN}")
    sys.path.insert(0, str(sb))
    from benchsuite.compile import render_script
    from generators.hotloop_jobs_gen import cases

    corpus = {c.id: c for c in cases()}
    shells = {k: v.resolve(strict=True) for k, v in
              (("gnu", a.gnu), ("base", a.base), ("candidate", a.candidate)) if v}
    report = {"shellbench": PIN, "affinity": sorted(os.sched_getaffinity(0)),
              "binary_sha256": {k: digest(v.read_bytes()) for k, v in shells.items()},
              "cases": {}, "errors": {}}
    with tempfile.TemporaryDirectory() as home:
        env = {"PATH": "/usr/bin:/bin", "HOME": home, "LC_ALL": "C", "TERM": "dumb"}
        if not cold([shells["gnu"], "--version"], env, b"").startswith(b"GNU bash, version 5.3.20("):
            p.error("the reference must be GNU Bash 5.3.20")
        os.chdir(home)
        for name in a.case or PANEL:
            key = "jobs2_" + name
            case = corpus[key].with_iters(PANEL[name])
            assert case.kind == "loop" and not (case.files or case.env)
            body = render_script(case).encode("utf-8")
            script = Path(home) / "batch.sh"
            script.write_bytes(body)
            driver = Path(home) / "live.sh"
            driver.write_bytes(b"while IFS= read -r request; do\n" + body +
                               b"rc=$?; ((rc == 0)) || exit \"$rc\"\nprintf 'batch complete\\n'\ndone\n")
            row = {"iters": case.iters, "script_sha256": digest(body)}
            try:
                fresh = {k: lambda exe=exe: cold([exe, script], env, b"") for k, exe in shells.items()}
                # These corpus fixtures are silent. Nonempty stderr, extra stdout or
                # nonzero status makes the case fail, not disappear from the report.
                row["cold"] = measure(fresh, b"", 1, a.runs)
                with contextlib.ExitStack() as group:
                    resident = {k: group.enter_context(live([exe, driver], env, len(ACK)))
                                for k, exe in shells.items()}
                    row["warm"] = measure(resident, ACK, 3, a.runs)
            except (RuntimeError, ValueError, EOFError, OSError, subprocess.SubprocessError) as e:
                report["errors"][key] = str(e)
            report["cases"][key] = row
    print(json.dumps(report, indent=1))
    return int(bool(report["errors"]))


if __name__ == "__main__":
    raise SystemExit(main())
