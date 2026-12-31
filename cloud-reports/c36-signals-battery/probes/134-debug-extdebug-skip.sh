shopt -s extdebug
f() { echo allowed; echo skip; }
trap '[[ $BASH_COMMAND != "echo skip" ]]' DEBUG
f
echo done
