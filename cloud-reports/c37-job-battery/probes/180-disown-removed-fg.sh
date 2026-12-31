set -m
sleep 2 &
sleep 3 &
disown -a
fg %+
