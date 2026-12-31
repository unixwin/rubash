shopt -s extdebug
f() { echo body; }
trap 'echo returned' RETURN
# Disarm before RETURN sees the same call text and fires DEBUG again.
trap 'case $BASH_COMMAND in f) if [[ ${FUNCNAME[0]} == f ]]; then trap - DEBUG; (exit 2); fi;; esac' DEBUG
f
echo f=$?
