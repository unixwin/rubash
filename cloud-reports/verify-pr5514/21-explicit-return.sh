shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") return 8;; esac' DEBUG
f() { echo stop; echo tail; }
f
echo f=$?
