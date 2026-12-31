tick 85 14 &
a=$!
tick 235 26 &
b=$!
wait -n "$b"
echo selected=$?
wait -n
