set -m
sleep 2 &
sleep .03
kill -TSTP $!
sleep .05
/bin/kill -CONT "$!"
sleep .05
tick state "$!"
jobs -pr | wc -l
jobs -ps | wc -l
