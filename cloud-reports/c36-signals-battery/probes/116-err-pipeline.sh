set -Eo pipefail
trap 'echo pipe-$?-"$BASH_SUBSHELL"' ERR
f() { false; return 4; }
f | /usr/bin/cat
echo status-$?
