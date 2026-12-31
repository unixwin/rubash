set -m
sleep 2 &
sleep .03
kill -TSTP $!
sleep .05
tick 75 24 &
wait -np x
echo status=$?
test "$x" = "$!"
