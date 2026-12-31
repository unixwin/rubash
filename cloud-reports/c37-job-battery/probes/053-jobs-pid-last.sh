set -m
sleep 2 &
sleep 3 &
test "$(jobs -p %+)" = "$!"
