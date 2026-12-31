trap 'echo caught' TERM
trap '' USR1
/usr/bin/env --list-signal-handling true &
wait "$!"
