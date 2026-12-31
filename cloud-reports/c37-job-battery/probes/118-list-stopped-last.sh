set -m
sleep 2 &
sleep .03
kill -TSTP $!
sleep .05
a=$!
tick 80 23 &
wait "$!" "$a"
