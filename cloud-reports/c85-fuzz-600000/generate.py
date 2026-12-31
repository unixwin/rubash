"""Generate bounded shell programs by expanding nested, single-hole productions."""
import random
from pathlib import Path
from textwrap import indent

ROOT = Path(__file__).resolve().parent
SEEDS = range(600000, 602000)
KINDS = ('function', 'loop', 'case', 'trap', 'job', 'redirect', 'branch', 'capture')


def wrap(head, body, tail):
    return head + '\n' + indent(body, '  ') + '\n' + tail


class Grammar:
    """Every production can contain another compound statement or a leaf list."""

    def __init__(self, seed):
        self.rng = random.Random(seed)
        self.pick = self.rng.choice
        self.features = []

    def program(self):
        # Draw without replacement to keep loop variables, job specs and files local.
        order = self.rng.sample(KINDS, self.pick([3, 4, 4, 5, 5, 6]))
        x = self.pick(['a', 'b', 'ax', 'by', 'ab'])
        body = self.expand(order)
        end = self.pick(['', '', '\necho "end:$?:$x"', '\nexit "$?"'])
        return f'x={x}\n{body}{end}\n'

    def expand(self, order):
        if not order:
            return self.leaf()
        name = order[0]
        self.features.append(name)
        return getattr(self, name)(self.expand(order[1:]))

    def leaf(self):
        number = self.rng.randrange(1, 100)
        fmt = self.pick(['%s\\n', '<%s>\\n', '%s\\0', '%s '])
        word = self.pick(['$x', '$x:$1:$#', '$x:$i:$j', '$?:$x', '$x:$v'])
        out = self.pick(['', '', ' >&2'])
        start = self.pick(['', 'x+=z\n', '(( n+=1 ))\n'])
        last = self.pick([':', 'false', '[[ $x = a* ]]', '(( n % 2 ))',
                          f'(exit {number % 8})', 'echo "err:$x" >&2'])
        return f'{start}printf \'{fmt}\' "{number}:{word}"{out}\n{last}'

    def function(self, body):
        scope = self.pick(['local x=$1', 'local v=$x', 'local -i n=$#'])
        args = self.pick(['"$x" next', '"$@"', 'b', 'a "$x"'])
        call = self.pick(['inner', 'inner || echo "caught:$?"', '! inner',
                          'inner && echo "yes:$x"'])
        ret = self.pick(['', '\nreturn 3', '\nreturn "$?"', '\nreturn 0'])
        inner = wrap('inner() {', scope + '\n' + body + ret, '}')
        outer = wrap('outer() {', 'local x=$1\n' + inner + '\n' +
                     call.replace('inner', 'inner ' + args) + '\necho "fn:$?:$x"', '}')
        return outer + '\nouter ' + self.pick(['"$x" b', 'a b', 'bx', 'ab "$x"'])

    def loop(self, body):
        lim = self.pick([2, 3])
        head = self.pick(['for i in 1 2 3; do', f'for ((i=1;i<={lim};i++)); do',
                          f'i=0\nwhile (( i < {lim} )); do\n  (( ++i ))',
                          f'i=0\nuntil (( i >= {lim} )); do\n  (( ++i ))'])
        nested = self.pick([False, False, True])
        jump = self.pick(['break', 'continue']) + (' 2' if nested else '')
        test = self.pick(['(( i == 2 ))', '[[ $x = b* ]]', '(( i > 1 ))'])
        guard = f'if {test}; then {jump}; fi'
        step = self.pick(['x+=a', 'echo "iter:$?:$i"', ':'])
        sequence = self.pick([[guard, body, step], [body, guard, step], [step, body, guard]])
        body = '\n'.join(sequence)
        if nested:
            body = wrap('for j in a b; do', body, 'done')
        return wrap(head, body, 'done')

    def case(self, body):
        term = self.pick([';;', ';&', ';;&'])
        word = self.pick(['"$x"', '"$x$1"', '"$x$i"', '"$x"'])
        pat = self.pick(['a*|b*', 'a|b?', 'a*', '[ab]*'])
        first = wrap(f'{pat})', body, term)
        second = 'b*|*a) echo "also:$?:$x" ' + self.pick([';;', ';&', ';;&'])
        return wrap(f'case {word} in', first + '\n' + second + '\n*) echo "other:$x" ;;', 'esac')

    def trap(self, body):
        signal = self.pick(['EXIT', 'ERR', 'RETURN', 'DEBUG'])
        opt = {'ERR': 'set -E\n', 'RETURN': 'set -T\n', 'DEBUG': 'set -T\n', 'EXIT': ''}
        trace = self.pick([opt[signal], ''])
        dest = self.pick(['', ' >&2'])
        handler = f'trap \'echo "{signal}:$?:$x"{dest}\' {signal}'
        cleanup = '' if signal == 'EXIT' else f'\ntrap - {signal}'
        return trace + handler + '\n' + body + cleanup

    def job(self, body):
        # No PID or human-readable jobs listing in the transcript. One job at a
        # time, with a foreground wait before the next write by the parent.
        monitor = self.pick(['set -m\n', ''])
        wait = self.pick(['wait "$!"', 'wait -f "$!"', 'wait', 'wait -n -p who'])
        if monitor and self.pick([True, False]):
            wait = self.pick(['wait %1', 'wait -f %+'])
        result = 'echo "wait:$?' + (':${who:+set}' if '-p' in wait else '') + '"'
        end = self.pick(['', '\nexit 3', '\nexit 0', '\nexit "$?"'])
        task = wrap('(', body + end, ') &')
        return wrap('(', monitor + task + '\n' + wait + '\n' + result, ')')

    def redirect(self, body):
        mode = self.pick(['>out 2>&1', '2>&1 >out', '3>&1 >out 2>&3',
                          '3>out 2>&1 >&3', '&>out', '2>out', '>>out 2>&1'])
        read = self.pick(['', 'read -r v\n'])
        here = ' <<<"in-$x"' if read else ''
        replay = self.pick(['cat out', 'while IFS= read -r v; do echo "file:$v"; done <out'])
        return wrap('{', read + body, '} ' + mode + here) + '\necho "fd:$?"\n' + replay

    def branch(self, body):
        test = self.pick(['[[ $x = a* ]]', '(( $# == 0 ))', '[[ -n $x ]]', '! false'])
        if self.pick([True, False]):
            return wrap(f'if {test}; then', body, 'else\n  echo "no:$x"\nfi')
        return wrap(f'{test} && {{', body, '} || echo "fallback:$?"')

    def capture(self, body):
        if self.pick([True, False]):
            return wrap('v=$(', body, ')\necho "sub:$?:$v"')
        prefix = self.pick(['', 'set -o pipefail\n'])
        return prefix + wrap('{', body,
                             '} | while IFS= read -r v; do echo "pipe:$v"; done') + '\necho "pipe:$?"'


def generate(seed):
    grammar = Grammar(seed)
    source = grammar.program()
    return source.encode('ascii'), grammar.features


if __name__ == '__main__':
    corpus = ROOT / 'corpus'
    corpus.mkdir(exist_ok=True)
    seen = set()
    for seed in SEEDS:
        script, _ = generate(seed)
        if script in seen:
            raise ValueError(f'duplicate at {seed}')
        seen.add(script)
        (corpus / f'{seed}.sh').write_bytes(script)
    print(f'{len(seen)} unique scripts in {corpus}')
