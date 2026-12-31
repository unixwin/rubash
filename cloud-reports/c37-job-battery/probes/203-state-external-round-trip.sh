set -m
sleep 2 &
sleep .03
/bin/kill -TSTP "$!"
sleep .05
tick state "$!"
/bin/kill -CONT "$!"
sleep .05
tick state "$!"
jobs -pr | wc -l
jobs -ps | wc -l
