sleep 2 &
p=$!
kill -TERM "$p"
wait -n
