"""Run with one absolute rubash binary path, from a clean scratch directory."""
import subprocess
import sys
from pathlib import Path
from tempfile import TemporaryDirectory

cases = {
    "literal": "f() { cat; } <<'END'\n$v *\nEND\ndeclare -f f",
    "expanded replay": 'f() { cat; } <<D\n[$v]\nD\neval "$(declare -f f)"\nv=42; f',
    "type empty": "f() { :; } <<STOP\nSTOP\ntype f",
    "two descriptors": "f() { :; } 4<<A 6<<'B'\nfirst\nA\n$second\nB\ndeclare -f f",
    "listing": "f() { :; } <<'end here'\nline\nend here\nset | grep -A8 '^f ()'",
    "tab strip": "f() { cat; } <<-TAG\n\tone\n\ttwo\n\tTAG\ndeclare -f f",
    "background": "f() { cat <<D &\ndata\nD\nwait; }\ndeclare -f f",
    "apostrophe": """f() { :; } <<"it's"
text
it's
declare -f f""",
    "neighbor here string": "f() { cat; } <<<'hot tea'\ndeclare -f f; f",
    "neighbor fd close": "f() { echo ok; } 7>&-\ndeclare -f f; f",
    "neighbor redefine": "f() { cat; } <<D\nold\nD\nf() { echo new; }; declare -f f; f",
    "neighbor loop": "f() { for i in a b; do echo $i; done; }; declare -f f; f",
    "neighbor inner document": 'f() { { cat <<D\ninner\nD\necho ok; } &\nwait; }\ndeclare -f f',
}
for label, source in cases.items():
    with TemporaryDirectory() as d:
        Path(d, "s.sh").write_text(source + "\n")
        p = subprocess.run([sys.argv[1], "s.sh"], cwd=d, capture_output=True,
                           env={"PATH": "/usr/bin:/bin", "HOME": "/home/x", "LC_ALL": "C"},
                           stdin=subprocess.DEVNULL, timeout=10)
        print(label, repr((p.stdout, p.stderr, p.returncode)), sep="\t")
