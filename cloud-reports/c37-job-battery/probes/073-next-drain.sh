tick 235 21 &
a=$!
tick 80 12 &
b=$!
wait -n
echo first=$?
wait -n
echo second=$?
wait -n
