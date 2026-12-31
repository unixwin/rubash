trap 'echo parent' ERR
f() { trap -p ERR; }
f
echo trace
set -E
f
