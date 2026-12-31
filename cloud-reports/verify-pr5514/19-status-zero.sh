shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") echo hit >&2;; esac' DEBUG
f() { echo stop; echo tail; }
f
echo f=$?
