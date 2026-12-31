set -o functrace
g() { :; }
f() { g; :; }
trap 'echo called-"$BASH_COMMAND"' DEBUG
f
