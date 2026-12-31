shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
f() { printf before >&2; echo stop; echo tail >&2; }
f
