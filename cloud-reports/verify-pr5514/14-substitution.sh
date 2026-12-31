shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
f() { out=$(echo before; echo stop; echo sub-tail); printf 'sub=%s <%s>\n' "$?" "$out"; }
f
echo f=$?
