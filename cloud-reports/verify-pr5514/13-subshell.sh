shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
f() { (echo before; echo stop; echo sub-tail); echo sub=$?; echo parent; }
f
echo f=$?
