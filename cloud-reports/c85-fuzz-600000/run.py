"""Run the corpus as files. JSON strings map each stream byte to the same code point."""
import argparse
import hashlib
import json
import os
import platform
import signal
import subprocess
import tempfile
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from generate import ROOT, SEEDS, generate

REPO = ROOT.parents[1]
BASH = Path('/usr/bin/bash')
RUBASH = REPO / 'target/debug/rubash'
ENV = dict(PATH='/usr/bin:/bin', HOME='.', LC_ALL='C', TZ='UTC')
TIMEOUT = 5
FIELDS = ('stdout', 'stderr', 'status')


def sha(data):
    return hashlib.sha256(data).hexdigest()


def version(shell):
    return subprocess.check_output([shell, '--version'], env=ENV).decode().strip()


def execute(shell, script, syntax=False):
    with tempfile.TemporaryDirectory() as cwd:
        Path(cwd, 'case.sh').write_bytes(script)
        argv = [shell, '-n', 'case.sh'] if syntax else [shell, 'case.sh']
        with subprocess.Popen(argv, cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, env=ENV, start_new_session=True) as p:
            try:
                out, err = p.communicate(timeout=TIMEOUT)
            except subprocess.TimeoutExpired:
                os.killpg(p.pid, signal.SIGKILL)
                p.communicate()
                raise
        return out, err, p.returncode


def record(result):
    out, err, status = result
    return dict(stdout=out.decode('latin1'), stderr=err.decode('latin1'), status=status)


def compare(script):
    rubash = execute(RUBASH, script)
    bash = execute(BASH, script)
    diff = [key for key, a, b in zip(FIELDS, rubash, bash) if a != b]
    return dict(verdict='DIVERGENCE' if diff else 'MATCH', diff=diff,
                rubash=record(rubash), bash=record(bash))


def run_seed(seed):
    script = (ROOT / 'corpus' / f'{seed}.sh').read_bytes()
    expected, features = generate(seed)
    if script != expected:
        raise ValueError(f'{seed} disagrees with generator')
    check = execute(BASH, script, syntax=True)
    if check != (b'', b'', 0):
        raise ValueError((seed, check))
    try:
        return dict(seed=seed, sha256=sha(script), grammar=features, **compare(script))
    except subprocess.TimeoutExpired as error:
        raise RuntimeError(f'timeout on {seed}') from error


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path, help='new JSON result path')
    args = parser.parse_args()
    info = dict(reference='UNCALIBRATED ' + version(BASH).splitlines()[0],
                bash_path=str(BASH), bash_sha256=sha(BASH.read_bytes()),
                rubash_version=version(RUBASH), rubash_sha256=sha(RUBASH.read_bytes()),
                python=platform.python_version(), system=platform.system(),
                env=ENV, timeout_seconds=TIMEOUT)
    print(info['reference'], flush=True)
    with ThreadPoolExecutor(max_workers=4) as pool:
        runs = list(pool.map(run_seed, SEEDS))
    if len(set(r['sha256'] for r in runs)) != len(SEEDS):
        raise ValueError('duplicate scripts')
    with args.output.open('x') as f:
        json.dump(dict(info=info, runs=runs), f, indent=2)
        f.write('\n')
    print(Counter(r['verdict'] for r in runs), Counter(tuple(r['diff']) for r in runs))


if __name__ == '__main__':
    main()
