tick 85 14 &
a=$!
tick 235 26 &
b=$!
wait -np x
test "$x" = "$a" && echo first
wait -np x
test "$x" = "$b"
