set -m
sleep 1 &
/bin/kill -TSTP $!
sleep .05
jobs -s
