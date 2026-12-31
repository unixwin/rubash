set -m
tick 85 26 &
p=$!
fg %+
echo fg=$?
wait "$p" 2>/dev/null
