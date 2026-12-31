"""python3 bench.py /absolute/main /absolute/head"""
from hashlib import sha256
from pathlib import Path
from statistics import median
from subprocess import run, DEVNULL
from sys import argv
from tempfile import TemporaryDirectory
from time import perf_counter_ns

bins = argv[1:]
assert len(bins) == 2
env = dict(PATH="/usr/bin:/bin", HOME="/home/x", LC_ALL="C")
flags = ["", " -p", " -s", " -u", " -sp", " -up", " -o"]
neighbors = {
    "split flags": "shopt -p -u",
    "subshell isolation": "(shopt -s nullglob; shopt -s); shopt -q nullglob",
    "disabled builtin": "enable -n shopt; builtin shopt -p",
    "fd duplication": "shopt -p 3>&1 >&3",
    "function arguments": 'f(){ shopt -q; echo "$#:$1"; }; f a b',
    "debug frame": "f(){ shopt -s extdebug; shopt -q; shopt -q nullglob; shopt -p >/dev/null; }; f a b; declare -p BASH_ARGC BASH_ARGV",
    "capture bytes": 'v=$(shopt); printf "%s" "$v"',
    "changed state": "shopt -s nullglob xpg_echo assoc_expand_once; shopt -u sourcepath; shopt -p",
    "end options": "shopt --",
}
checks = {**{"shopt"+f: "shopt"+f for f in flags + [" -q", " -pu", " -ps"]}, **neighbors}
work = {("shopt"+f, 500): "shopt"+f+" >/dev/null" for f in flags}
work["truncate", 500] = "shopt >out"
work["capture", 200] = 'v=$(shopt); test -n "$v" || exit 2'

def execute(binary):
    start = perf_counter_ns()
    p = run([binary, "s.sh"], env=env, cwd=d, stdin=DEVNULL,
            capture_output=True, timeout=20)
    return (perf_counter_ns()-start)/1e6, (p.stdout, p.stderr, p.returncode)

with TemporaryDirectory() as d:
    script = Path(d, "s.sh")
    for name, source in checks.items():
        script.write_text(source+"\n")
        results = [execute(b)[1] for b in bins]
        print(name, "equal" if results[0]==results[1] else "DIFF",
              *[(len(o),sha256(o).hexdigest()[:12],e,r) for o,e,r in results])
    for (name,n), cmd in work.items():
        script.write_text(f"for ((i=0;i<{n};i++)); do {cmd}; done\n")
        samples = [[], []]
        for k in range(10):
            for j in ([0,1] if k%2==0 else [1,0]):
                out = Path(d, "out")
                out.unlink(missing_ok=True)
                ms, result = execute(bins[j])
                assert result == (b"",b"",0), result
                if name=="truncate":
                    if not k and not j:
                        reference = out.read_bytes()
                    assert reference and out.read_bytes()==reference
                if k:
                    samples[j].append(ms)
        a,b = map(median,samples)
        print(f"| {name} | {n} | {a:.3f} | {b:.3f} | {a/b:.2f}× |", flush=True)
        for times in samples:
            print(" ".join("%.6f"%t for t in times))
