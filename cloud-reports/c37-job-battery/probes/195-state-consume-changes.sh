set -m
sleep 2 &
sleep .03
kill -TSTP $!
sleep .05
jobs -n >/dev/null
jobs -n
kill -CONT $!
sleep .05
jobs -n
