set -E
trap 'return 29' ERR
f() { false; echo after; }
g() { f; echo continued; }
g
echo root-$?
