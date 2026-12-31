set -m
sleep 1 &
kill -STOP $!
wait $!
jobs -rs
