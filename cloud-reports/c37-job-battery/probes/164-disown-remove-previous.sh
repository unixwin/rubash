set -m
sleep 2 &
sleep 3 &
b=$!
disown %-
test "$(jobs -p)" = "$b"
