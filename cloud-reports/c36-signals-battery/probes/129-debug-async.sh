set -T
trap 'echo trace-"$BASH_SUBSHELL"' DEBUG
( echo job ) >job &
wait "$!"
trap - DEBUG
/usr/bin/cat job
