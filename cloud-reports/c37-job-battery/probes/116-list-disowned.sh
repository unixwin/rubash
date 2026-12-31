set -m
tick 85 14 &
a=$!
tick 235 26 &
b=$!
disown %1
wait "$b" "$a" 2>/dev/null
