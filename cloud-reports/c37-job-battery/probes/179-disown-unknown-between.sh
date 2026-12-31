set -m
sleep 2 &
sleep 3 &
disown %1 %9 %2
echo status=$?
jobs -p | wc -l
