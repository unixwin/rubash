set -m
sleep 2 &
jobs >/dev/null
sleep .03
kill -TSTP %1
sleep .05
jobs -ns
