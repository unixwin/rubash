set -m
sleep 1 &
kill -STOP $!
wait $!
disown
