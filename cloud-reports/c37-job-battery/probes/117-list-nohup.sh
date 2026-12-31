set -m
tick 235 21 &
a=$!
tick 80 12 &
b=$!
disown -h %+
wait "$a" "$b"
