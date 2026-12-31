set -m
tick 190 16 &
sleep 2 &
sleep .03
kill -TSTP %1
sleep .05
kill -TSTP %2
sleep .05
fg %-
