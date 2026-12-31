shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
f() { echo stop || echo fallback; echo tail; }
f && echo success || echo recovered=$?
