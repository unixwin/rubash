set -m
tick 180 31 &
sleep .03
kill -TSTP $!
sleep .05
fg %+
