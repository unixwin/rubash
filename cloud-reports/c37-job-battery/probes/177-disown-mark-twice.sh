set -m
tick 125 38 &
disown -h
disown -h %1
wait %1
