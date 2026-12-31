set -o errtrace
trap 'echo caught-$?-"$BASH_COMMAND"' ERR
f() { false; }
f
echo main-$?
