#!/usr/bin/env python3
"""Sample our own rubash-main thread on Linux x86-64 without perf events."""
import argparse
import ctypes as c
import os
import random
import signal
import subprocess
import tempfile
import time
from collections import Counter
from pathlib import Path

from run import CASES, RUBASH, TARGET, prepare, validate

# System libunwind's remote cursor ABI (x86-64). No code runs in the tracee.
libc = c.CDLL(None, use_errno=True)
unwind = c.CDLL("libunwind-x86_64.so.8", mode=c.RTLD_GLOBAL)
upt = c.CDLL("libunwind-ptrace.so.0")
upt._UPT_create.restype = c.c_void_p
unwind._Ux86_64_create_addr_space.restype = c.c_void_p
SEIZE, INTERRUPT, CONT = 0x4206, 0x4207, 7


def trace(request, tid, sig=0):
    if libc.ptrace(request, tid, 0, sig) < 0:
        raise OSError(c.get_errno(), os.strerror(c.get_errno()))


def worker(pid):
    tasks = Path(f"/proc/{pid}/task")
    for _ in range(1000):
        for thread in tasks.iterdir():
            if (thread / "comm").read_text().strip() == "rubash-main":
                return int(thread.name)
        time.sleep(.001)
    raise RuntimeError("no rubash-main thread")


def stack(space, context):
    cursor = (c.c_ulong * 256)()
    ip = c.c_ulong()
    if unwind._Ux86_64_init_remote(cursor, space, context) < 0:
        raise RuntimeError("cannot initialize libunwind")
    pcs = []
    while unwind._Ux86_64_get_reg(cursor, 16, c.byref(ip)) == 0:  # RIP
        # Attribute saved return PCs to the calling instruction.
        pcs.append(ip.value - bool(pcs))
        if unwind._Ux86_64_step(cursor) <= 0 or len(pcs) == 128:
            break
    return pcs


def libc_symbols(maps):
    # Only label PCs inside a known exported symbol's exact address range.
    image = next(line for line in maps if line.endswith("/libc.so.6"))
    base = int(image.split("-")[0], 16)
    symbols = subprocess.check_output(
        ["nm", "-DS", "--defined-only", image.split()[-1]], text=True)
    ranges = []
    for entry in symbols.splitlines():
        parts = entry.split()
        name = parts[-1].split("@")[0]
        if len(parts) == 4 and name in {"statx", "malloc", "free", "realloc", "calloc"}:
            start = base + int(parts[0], 16)
            ranges.append((start, start + int(parts[1], 16), "libc::" + name))
    return ranges


def collect(pid, binary):
    tid = worker(pid)
    maps = Path(f"/proc/{pid}/maps").read_text().splitlines()
    # The first PT_LOAD of this PIE starts at virtual address zero.
    spans = [tuple(int(x, 16) for x in line.split()[0].split("-"))
             for line in maps if line.endswith(" " + str(binary))]
    base = spans[0][0]
    ranges = libc_symbols(maps)

    def resolve(pc):
        if any(a <= pc < b for a, b in spans):
            return pc - base
        for start, end, name in ranges:
            if start <= pc < end:
                return name
        return "[other external]"

    access = c.c_char.in_dll(upt, "_UPT_accessors")
    space = c.c_void_p(unwind._Ux86_64_create_addr_space(c.byref(access), 0))
    unwind._Ux86_64_set_caching_policy(space, 1)
    context = c.c_void_p(upt._UPT_create(tid))
    trace(SEIZE, tid)
    rng = random.Random(30)
    samples = []
    try:
        while True:
            time.sleep(rng.uniform(.0005, .0015))
            try:
                trace(INTERRUPT, tid)
            except ProcessLookupError:
                os.waitpid(tid, 0)
                break
            _, status = os.waitpid(tid, 0)
            if not os.WIFSTOPPED(status):
                break
            sig = os.WSTOPSIG(status)
            if sig != signal.SIGTRAP:
                trace(CONT, tid, sig)
                continue
            try:
                pcs = stack(space, context)
            finally:
                trace(CONT, tid)
            samples.append([resolve(pc) for pc in pcs])
    finally:
        upt._UPT_destroy(context)
        unwind._Ux86_64_destroy_addr_space(space)
    return samples


def report(binary, samples):
    pcs = sorted({pc for s in samples for pc in s if isinstance(pc, int)})
    out = subprocess.check_output(["addr2line", "-afiC", "-e", binary], text=True,
                                  input="".join(f"{pc:x}\n" for pc in pcs))
    names = {pc: [pc] for s in samples for pc in s if isinstance(pc, str)}
    lines = iter(out.splitlines())
    for line in lines:
        if line.startswith("0x"):
            frames = names[int(line, 16)] = []
        else:
            frames.append(line)
            next(lines)  # file:line
    inclusive, leaf, nearest = Counter(), Counter(), Counter()
    probes = Counter()
    for sample in samples:
        frames = [name for pc in sample for name in names[pc]]
        if "libc::statx" in frames:
            lookup = any("::shell_path_to_windows_for_lookup" in f for f in frames)
            probes["via lookup" if lookup else "outside lookup"] += 1
        inclusive.update(set(frames))
        leaf[frames[0]] += 1
        # Attribute standard library and allocator work to the nearest shell frame.
        for name in frames:
            if name.startswith(("rubash::", "<rubash::")):
                nearest[name] += 1
                break
    print(f"samples {len(samples)}")
    for kind, n in sorted(probes.items()):
        print(f"statx {kind} {n}")
    print("inclusive   leaf  nearest  function")
    for name in sorted(inclusive, key=lambda n: (-inclusive[n], n)):
        count = inclusive[name]
        # Keep inclusive shares >= 2% or leaf/nearest shares >= 0.5%.
        if count >= len(samples) * .02 or max(leaf[name], nearest[name]) >= len(samples) * .005:
            print(f"{count:9} {leaf[name]:6} {nearest[name]:8}  {name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("case", choices=CASES)
    parser.add_argument("--loops", type=int, default=40000)
    args = parser.parse_args()
    binary = RUBASH
    with tempfile.TemporaryDirectory(dir=TARGET, prefix="c30-") as tmp:
        prepare(Path(tmp))
        env = {"LC_ALL": "C", "PATH": "/usr/bin:/bin", "HOME": tmp}
        cmd = [binary, "--noprofile", "--norc", f"{args.case}.sh", str(args.loops)]
        with subprocess.Popen(cmd, cwd=tmp, env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as p:
            samples = collect(p.pid, binary)
            stdout, stderr = p.communicate(timeout=10)
            validate(args.case, args.loops, p.returncode, stdout, stderr)
    print(binary.relative_to(TARGET), args.case, args.loops)
    report(binary, samples)


if __name__ == "__main__":
    main()
