set -m
sleep 2 &
p=$!
sleep 3 &
test "$(jobs -p %-)" = "$p"
