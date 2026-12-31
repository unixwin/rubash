set -m
sleep 2 &
sleep .03
kill -TSTP $!
sleep .05
kill -CONT $!
sleep .05
kill -TSTP $!
sleep .05
tick state "$!"
wait "$!"
