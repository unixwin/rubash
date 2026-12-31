set -E
trap 'echo caught' ERR
f() { false; echo middle; return 8; }
if f; then echo yes; else echo no-$?; fi
