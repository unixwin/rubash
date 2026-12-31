trap 'echo outer' EXIT
g() { trap 'echo g-$?' EXIT; }
f() { trap 'echo f' EXIT; g; return 15; }
f
