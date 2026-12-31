tick 85 14 &
a=$!
tick 235 26 &
b=$!
wait
wait "$a" "$b" 2>/dev/null
