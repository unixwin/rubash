set -m
sleep 2 | cat &
p=$(jobs -p)
test -n "$p" && test "$p" != "$!"
