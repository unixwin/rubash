shopt -s extdebug
f() { echo body; }
trap 'echo returned' RETURN
trap 'case $BASH_COMMAND in f) if [[ ${FUNCNAME[0]} == f ]]; then (exit 2); fi;; esac' DEBUG
f
echo f=$?
