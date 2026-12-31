tick 60 15 &
p=$!
wait -n "$p"
wait -n "$p" 2>/dev/null
