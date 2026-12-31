shopt -s extdebug; f(){ echo 1; echo stop; echo 2; }; trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG; f; echo after $?
