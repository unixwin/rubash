"""Linux probes for #2666. Build third_party/bash/bash and cargo build first.

Run python3 scripts/probe-2666.py [rubash-path]. Requires cc and pexpect.
Each row gives GNU status and merged bytes, then = or the rubash result.
"""
from pathlib import Path
import subprocess
import sys
import tempfile

import pexpect

ROOT = Path(__file__).resolve().parents[1]
GNU = ROOT / 'third_party/bash/bash'
RUBASH = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT / 'target/debug/rubash'

cases = {
    'comsub': r"""printf '<%s>\n' "$(printf 'x\n\n')" "$()" "${  }"
""",
    'comsub2': """alias e='echo inside redefine'
alias p e
""",
    'coproc': """exec 2>&1
coproc xcase -n -u
echo foo >&${COPROC[1]}
read <&${COPROC[0]}
echo "$REPLY"
exec 4<&${COPROC[0]}-
exec >&${COPROC[1]}-
echo ${COPROC[@]}
read foo <&4
echo "$foo" >&2
""",
    'complete': r"""compgen -A helptopic en
compgen -b en
compgen -A enabled en
""",
    'dollars': r"""set -- abc def
printf '<%s>\n' ${v= "$@" }
set -- $'\177'
var=${*:1}
printf '<%s>\n' "$var"
""",
    'history': r"""printf '%s\n' 'echo "(left' mid 'right)"' 'echo A' 'echo B' > "$HOME/history"
printf $'HISTFILE=\n\cRleft\cO\cO\cO\cO\n' |
  HISTFILE="$HOME/history" HISTSIZE=8 "$THIS_SH" --norc -i 2>/dev/null
""",
    'ifs': r"""f() { local IFS=:; echo $1; }
ff() { echo $1; }
x=a:b:c:d:e
f "$x"
IFS=: ff "$x"
IFS=: echo $x
IFS=: eval echo \$x
""",
    'hangup': """exec 5>&2 2>/dev/null
sleep 30 &
p=$!
kill -sHUP $p
wait $p
echo $?
exec 2>&5
""",
    'jobs': r"""set -m
sleep 300 & a=$!
sleep 350 & b=$!
sleep 400 & c=$!
trap 'kill -9 $a $b $c 2>/dev/null; wait 2>/dev/null' EXIT
kill -STOP %2
sleep .3
jobs -s
disown %1
jobs -s
kill -s CONT %2
jobs -r
jobs -s
""",
    'new-exp': """set -u
declare -a foo=([1]=one)
bar=foo
echo ${foo@a} ${!bar@a}
""",
    'eval': r"""a=([0]=A [4]=B)
set -- a
eval L=(\"\${!${1}[@]}\")
printf '<%s>\n' "${L[@]}"
unset L
eval "L=(\"\${!${1}[@]}\")"
printf '<%s>\n' "${L[@]}"
unset L
eval L=("\${!${1}[@]}")
printf '<%s>\n' "${L[@]}"
""",
    'test': """touch owned
test -O owned; echo $?
test -G owned; echo $?
test -w /dev/fd/1; echo $?
test -w /dev/fd/2; echo $?
""",
    'trap': """( set -e; trap 'exit 0' EXIT; false )
echo $?
trap 512 2>/dev/null
trap 0
trap 'echo exiting' 0
trap -P EXIT
exit
""",
    'varenv': """export a=bcde
f1() { a=3 readonly a; echo f1:$a; }
a=7 f1
echo global: $a
set -o posix
a=7 f1
echo global: $a
""",
    'exp': """f=" val" e=
echo "$e"$f
printf '<%s>\\n' "$e"$f
""",
    'glob8': r"""var='a\'
touch 'a*b' 'a\*b'
printf '%s\n' $var\*b*
""",
    'glob4': r"""unset IFS
PRE='\/'
printf '<%s>\n' 'define'${PRE}'\
/'
""",
    'source7': r"""shopt -s expand_aliases
echo '(echo "$1" subshell)' > child
alias foo2='source ./child two.2
source ./child three.2'
foo2
echo $?
echo 'f() { echo sourced; }' > child
source ./child
(f)
echo $?
""",
    'read': """read -t -3 </dev/tty
echo $?
read -t -3 </dev/null
echo $?
""",
}


def run(shell, path, body, env):
    work = path.parent / ('gnu' if shell == GNU else 'rubash') / path.stem
    work.mkdir(parents=True)
    path = work / path.name
    path.write_text(body)
    result = subprocess.run([shell, path.name], cwd=work,
                            env=dict(env, THIS_SH=str(shell), HOME=str(work)), start_new_session=True,
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, timeout=12)
    return result.returncode, result.stdout


def interactive(shell, root, env):
    # Check the commands executed on a PTY, independent of readline repaint.
    hist = root / 'pty-history'
    hist.write_text('echo "(left\nmid\nright)"\necho A\necho B\n')
    child = pexpect.spawn(str(shell), ['--norc', '-i'], cwd=str(root),
                          env=dict(env, TERM='dumb', PS1='PROMPT>', HISTFILE=str(hist),
                                   HISTSIZE='8'), timeout=5)
    try:
        child.expect_exact(b'PROMPT>')
        child.send(b'HISTFILE=\n')
        child.expect_exact(b'PROMPT>')
        child.send(b'\x12left\x0f\x0f\x0f\x0f\n')
        for line in (b'(left\r\nmid\r\nright)', b'A', b'B'):
            child.expect_exact(b'\r\n' + line + b'\r\n')
        child.send(b'compgen -A helptopic en\n')
        child.expect_exact(b'\r\nenable\r\n')
        child.expect_exact(b'PROMPT>')
        if b'env\r\n' in child.before:
            raise AssertionError(f'{shell} completed env as a shell help topic')
        print(shell, 'PTY replay and completion passed')
    finally:
        child.close(force=True)


def main():
    version = subprocess.check_output([GNU, '--version']).splitlines()[0]
    if b'5.3.20(' not in version:
        sys.exit(version)
    print(version)
    failed = []
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        subprocess.run(['cc', GNU.parent / 'support/xcase.c', '-o', root / 'xcase'], check=True)
        env = dict(PATH=tmp + ':/usr/bin:/bin', HOME=tmp, TMPDIR=tmp,
                   LC_ALL='C.UTF-8', TERM='xterm')
        for name, body in cases.items():
            path = root / (name + '.sh')
            gnu = run(GNU, path, body, env)
            actual = run(RUBASH, path, body, env)
            print(name, gnu, '=' if actual == gnu else actual)
            if actual != gnu:
                failed.append(name)
        for shell in (GNU, RUBASH):
            interactive(shell, root, env)
    if failed:
        sys.exit('Differing probes: ' + ', '.join(failed))


if __name__ == '__main__':
    main()
