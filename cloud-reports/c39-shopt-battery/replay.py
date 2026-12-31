"""Replay C39 on Linux. Run from any directory with Python 3.11+."""
import argparse
import ctypes
import errno
import fcntl
import json
import os
from pathlib import Path
import pty
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
RAW = REPO / 'target/issue-suites/results/c39'
SHELLS = {'rubash': REPO / 'target/debug/rubash', 'bash': Path('/usr/bin/bash')}
CASES = json.loads((HERE / 'cases.json').read_text())
TIMEOUT = 5


def fixtures(root, exe, code):
    for name in ('sky/test$coin', 'sky/down.bak', 'words/tin', 'words/tan',
                 'words/.twig', 'tree/root.k', 'tree/a/one.k', 'tree/a/b/two.k',
                 'tree/a/b/c/three.k', 'tree/.shade/dim.k', 'tree/a/.bud.k',
                 'tree/z/other.k', 'tree/z/sand', 'tree/.shade/d/deep.k'):
        path = root / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.touch()
    (root / 'tree/empty').mkdir()
    (root / 'tree/jump').symlink_to('a')
    (root / 'bin').mkdir()
    (root / 'bin/seed').write_bytes(b'echo sprout\n')
    (root / 'leaf').write_bytes(b'case ${BASH_SOURCE[0]} in /*) echo absolute;; *) echo relative;; esac\n')
    (root / 'hosts').write_bytes(b'127.0.0.1 birchgrove\n')
    (root / 'book').write_bytes(b'before\n')
    (root / 'box').write_bytes(b'letter\n')
    os.utime(root / 'box', (1, 1))
    (root / 'shell').symlink_to(exe)
    # One GNU MO entry, sapling -> $v. Avoid a dependency on msgfmt.
    catalog = root / 'messages/en_US/LC_MESSAGES/grove.mo'
    catalog.parent.mkdir(parents=True)
    catalog.write_bytes(struct.pack('<11I', 0x950412de, 0, 1, 28, 36, 0, 0, 7, 44, 2, 52)
                        + b'sapling\0$v\0')
    # Signal observer for huponexit. Announce readiness only after installing the handler.
    watch = root / 'watch'
    watch.write_text("""#!/usr/bin/python3
import signal, sys, time
def hup(*args):
    print('HUP', flush=True)
    sys.exit(0)
signal.signal(signal.SIGHUP, hup)
open('ready', 'w').close()
time.sleep(0.5)
print('no HUP')
""")
    watch.chmod(0o755)
    (root / 'case.sh').write_bytes(code)


def terminal():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def run(exe, code, meta):
    mode = meta.get('mode', 'file')
    args = ['shell', '--noprofile', '--norc']
    keys = None
    if mode in ('interactive', 'login'):
        if mode == 'login':
            args.append('--login')
        args.append('-i')
        keys = (b'. case.sh\n' if code else b'') + meta.get('keys', '').encode() + b'exit\n'
    else:
        if mode == 'login-file':
            args.append('--login')
        if mode == 'restricted':
            args.append('-r')
        args.append('case.sh')
    with tempfile.TemporaryDirectory(dir=RAW) as scratch:
        root = Path(scratch)
        fixtures(root, exe, code)
        env = dict(LC_ALL='C', PATH='/usr/bin:/bin', HOME=scratch, TERM='dumb',
                   PS1='', PS2='', HISTFILE='/dev/null', INPUTRC='/dev/null')
        master = slave = None
        if mode != 'file':
            master, slave = pty.openpty()
            tt = termios.tcgetattr(slave)
            tt[1] &= ~termios.OPOST
            termios.tcsetattr(slave, termios.TCSANOW, tt)
            termios.tcsetwinsize(slave, (23, 92))
        try:
            p = subprocess.Popen(args, executable=exe, cwd=root, env=env,
                                 stdin=slave if slave is not None else subprocess.DEVNULL,
                                 stdout=subprocess.PIPE,
                                 stderr=slave if mode == 'window' else subprocess.PIPE,
                                 preexec_fn=terminal if slave is not None else None,
                                 start_new_session=slave is None)
            try:
                if keys:
                    # Wait until the interactive editor has switched into character mode.
                    until = time.monotonic() + 1
                    while termios.tcgetattr(slave)[3] & termios.ICANON:
                        if time.monotonic() >= until or p.poll() is not None:
                            raise RuntimeError('interactive editor did not start')
                        time.sleep(.002)
                    if os.write(master, keys) != len(keys):
                        raise RuntimeError('short PTY write')
                out, err = p.communicate(timeout=TIMEOUT)
            except BaseException:
                if p.poll() is None:
                    os.killpg(p.pid, signal.SIGKILL)
                p.wait()
                raise
            if mode == 'window':
                os.close(slave)
                slave = None
                err = b''
                try:
                    while chunk := os.read(master, 4096):
                        err += chunk
                except OSError as exc:
                    if exc.errno != errno.EIO:
                        raise
            if p.returncode < 0:
                raise RuntimeError(f'{exe} terminated by signal {-p.returncode}')
            return out, err, p.returncode
        finally:
            for fd in master, slave:
                if fd is not None:
                    os.close(fd)


def compare(code, meta):
    results = {name: run(exe, code, meta) for name, exe in SHELLS.items()}
    # Compare bytes before encoding. Latin-1 is a 1:1 map of byte values to code points.
    record = {'verdict': 'MATCH' if results['rubash'] == results['bash'] else 'DIFFERENCE'}
    for name, (out, err, status) in results.items():
        record[name] = dict(stdout=out.decode('latin1'), stderr=err.decode('latin1'), status=status)
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('ids', nargs='*', help='probe IDs (all by default)')
    args = parser.parse_args()
    RAW.mkdir(exist_ok=True, parents=True)
    # Reap the intentionally orphaned, short-lived checkjobs and huponexit jobs.
    pr_set_child_subreaper = 36
    if ctypes.CDLL(None).prctl(pr_set_child_subreaper, 1, 0, 0, 0) != 0:
        raise RuntimeError('cannot become a child subreaper')
    label = subprocess.check_output([SHELLS['bash'], '--version'], env={'LC_ALL': 'C'}).splitlines()[0]
    data = {'comparison': label.decode() + ' UNCALIBRATED', 'probes': {}}
    reductions = HERE / 'reductions.json'
    reduced = json.loads(reductions.read_text()) if reductions.exists() else {}
    for case in args.ids or CASES:
        try:
            source = (HERE / 'probes' / (case + '.sh')).read_bytes()
            record = compare(source, CASES[case])
            if case in reduced:
                mini = reduced[case]
                record['reduced'] = compare(mini['script'].encode(), mini)
                if 'isolated_keys' in mini:
                    # Also test whether the editor bell differs with no shopt setup.
                    keys = mini['isolated_keys']
                    record['isolated'] = compare(b'', dict(mode='interactive', keys=keys))
            data['probes'][case] = record
            try:
                while os.waitpid(-1, os.WNOHANG)[0]:
                    pass
            except ChildProcessError:
                pass
        except Exception:
            print('Failed to run', case, file=sys.stderr)
            raise
    print(json.dumps(data, indent=2))


if __name__ == '__main__':
    main()
