set -m
sleep 2 &
sleep 3 &
sleep 4 &
disown %1 %3
jobs -p | wc -l
