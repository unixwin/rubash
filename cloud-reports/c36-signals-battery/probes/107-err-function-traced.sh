set -E
trap 'echo fault-$?' ERR
f() { false; echo continues; }
f
