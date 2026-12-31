shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
f() { eval 'echo prefix; echo stop; echo eval-tail'; echo function-tail; }
f
echo f=$?
