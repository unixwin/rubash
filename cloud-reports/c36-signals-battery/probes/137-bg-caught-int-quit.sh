trap 'echo parent' INT QUIT
/usr/bin/env --list-signal-handling true &
wait "$!"
trap -p INT QUIT
