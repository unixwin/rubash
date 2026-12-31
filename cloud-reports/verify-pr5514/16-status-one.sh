shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") false;; esac' DEBUG
f() { echo before; echo stop; echo after=$?; }
f
echo f=$?
