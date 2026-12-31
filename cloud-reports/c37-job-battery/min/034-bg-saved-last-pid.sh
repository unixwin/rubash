set -m
sleep 1 &
sleep 1 &
kill -STOP %1
sleep .05
bg
jobs -x test $! = %2
