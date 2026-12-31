tick 60 1 | tick 120 7 &
wait -np x
echo status=$?
test "$x" = "$!"
