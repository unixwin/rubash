set -E
trap 'echo trap-$?-"$BASH_SUBSHELL"' ERR
( false; exit 6 ) &
wait "$!"
echo outer-$?
