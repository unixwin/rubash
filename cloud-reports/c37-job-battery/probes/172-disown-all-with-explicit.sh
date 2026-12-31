set -m
sleep 2 &
sleep 3 &
disown -a %1
jobs -p | wc -l
