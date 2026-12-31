set -m
sleep 2 &
sleep 3 &
disown "$!"
jobs -p | wc -l
