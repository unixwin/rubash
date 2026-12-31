set -m
sleep 2 &
sleep .03
kill -TSTP $!
sleep .05
disown -r
jobs -p | wc -l
