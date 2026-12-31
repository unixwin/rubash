set -m
tick 210 53 &
sleep .03
kill -TSTP $!
sleep .05
wait "$!"
echo stop=$?
kill -CONT $!
wait -f "$!"
