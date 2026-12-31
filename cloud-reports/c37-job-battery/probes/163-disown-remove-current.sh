set -m
sleep 2 &
a=$!
sleep 3 &
disown
test "$(jobs -p)" = "$a"
