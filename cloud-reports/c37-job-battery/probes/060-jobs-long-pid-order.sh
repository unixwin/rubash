set -m
sleep 2 &
jobs -lp >list
test "$(cat list)" = "$!"
