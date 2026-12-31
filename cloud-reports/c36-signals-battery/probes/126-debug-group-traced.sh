set -T
trap 'echo depth-"$BASH_SUBSHELL"' DEBUG
( echo child; : )
echo parent
