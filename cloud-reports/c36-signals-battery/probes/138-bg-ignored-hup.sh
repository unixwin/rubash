trap '' HUP
/usr/bin/env --list-signal-handling true &
wait "$!"
