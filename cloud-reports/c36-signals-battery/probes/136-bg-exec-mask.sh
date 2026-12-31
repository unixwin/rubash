/usr/bin/env --list-signal-handling true &
wait "$!"
echo status-$?
