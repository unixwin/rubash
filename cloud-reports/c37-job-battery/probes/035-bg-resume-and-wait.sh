set -m
tick 165 37 &
p=$!
sleep .03
kill -TSTP "$p"
sleep .05
bg %
wait "$p"
