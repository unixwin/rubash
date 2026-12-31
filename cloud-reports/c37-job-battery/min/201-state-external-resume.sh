set -m
sleep 1 &
kill -STOP $!
wait $!
/bin/kill -CONT $!
jobs -s
