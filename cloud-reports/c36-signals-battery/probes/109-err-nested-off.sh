set -E
trap 'echo err-$?' ERR
g() { false; echo inner; }
f() { set +E; g; false; echo outer; }
f
