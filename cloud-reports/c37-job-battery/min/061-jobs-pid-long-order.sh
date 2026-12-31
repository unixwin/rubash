sleep 1 &
test "$(jobs -pl)" = "$!"
