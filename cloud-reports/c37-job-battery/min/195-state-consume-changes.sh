set -m
sleep 1 &
kill -STOP $!
wait $!
jobs >/dev/null
kill -CONT $!
sleep .05
jobs -n
