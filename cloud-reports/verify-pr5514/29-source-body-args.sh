shopt -s extdebug
set -- outer
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
source ./source.inc inner
printf 'source=%s arg=%s\n' "$?" "$1"
