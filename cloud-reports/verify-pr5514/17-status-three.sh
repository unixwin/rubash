shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 3);; esac' DEBUG
f() { echo stop; echo after=$?; return 9; }
f
echo f=$?
