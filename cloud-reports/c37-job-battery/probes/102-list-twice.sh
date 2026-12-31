tick 235 21 &
a=$!
tick 80 12 &
b=$!
wait "$a" "$b"
echo first=$?
wait "$a" "$b"
