tick 235 21 &
a=$!
tick 80 12 &
b=$!
wait -n
echo any=$?
wait "$a" "$b" 2>/dev/null
