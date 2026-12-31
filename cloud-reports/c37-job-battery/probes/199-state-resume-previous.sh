set -m
sleep 2 &
sleep 3 &
sleep .03
kill -TSTP %2
sleep .05
kill -TSTP %1
sleep .05
kill -CONT %-
sleep .05
jobs -pr | wc -l
jobs -ps | wc -l
