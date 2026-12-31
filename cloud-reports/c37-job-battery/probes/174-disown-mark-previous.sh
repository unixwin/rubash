set -m
sleep 2 &
sleep 3 &
disown -h %-
jobs -x test %+ = "$!"
