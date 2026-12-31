sleep 1 | cat &
test "$(jobs -p)" != "$!"
