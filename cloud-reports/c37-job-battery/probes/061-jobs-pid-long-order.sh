set -m
sleep 2 &
jobs -pl >list
test "$(cat list)" = "$!"
