tick 85 14 &
a=$!
tick 235 26 &
b=$!
wait -p x "$a" "$b"
echo status=$?
test "$x" = "$b"
