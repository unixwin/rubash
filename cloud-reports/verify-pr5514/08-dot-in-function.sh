shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
f() { . ./source.inc; echo dot=$?; return 6; }
f
echo f=$?
