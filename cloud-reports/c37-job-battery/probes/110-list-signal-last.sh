sleep 2 &
a=$!
tick 125 29 &
kill -TERM "$a"
wait "$!" "$a"
