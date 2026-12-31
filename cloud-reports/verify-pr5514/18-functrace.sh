set -T
trap 'case $BASH_COMMAND in "echo stop") echo hit >&2; (exit 2);; esac' DEBUG
f() { echo stop; echo tail; }
f
echo f=$?
