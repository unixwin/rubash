set -m
tick 85 14 &
a=$!
tick 235 26 &
b=$!
wait -f "$b" "$a"
