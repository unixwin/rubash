shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
g() { if echo stop; then echo no; fi; echo no2; }
g
echo g=$?
