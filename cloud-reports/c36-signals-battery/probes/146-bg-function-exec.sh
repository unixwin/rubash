job() { /usr/bin/env --list-signal-handling true; }
job &
wait "$!"
