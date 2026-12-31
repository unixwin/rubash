/usr/bin/printf x | /usr/bin/env --list-signal-handling /usr/bin/cat &
wait "$!"
echo result-$?
