tick 235 21 &
a=$!
tick 80 12 &
b=$!
wait -n -p x "$a" "$b"
echo won=$?
test "$x" = "$b"
