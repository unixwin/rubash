set -E
trap 'echo depth-"$BASH_SUBSHELL"-$?' ERR
( false )
echo parent-$?
