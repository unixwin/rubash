set -m
sleep 2 &
p=$!
sleep 3 &
jobs -x test %- = "$p"
