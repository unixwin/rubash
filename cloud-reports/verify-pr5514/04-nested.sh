shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
inner() { echo inner; echo stop; echo inner-tail; }
outer() { echo outer; inner; echo inner=$?; return 7; }
outer
echo outer=$?
