shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
h() { for i in 1 2; do echo h$i; echo stop; done; echo no; }
h
echo h=$?
