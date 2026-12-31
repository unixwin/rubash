set -b
{ sleep 1 & } 2>/dev/null
kill -STOP $!; wait $!
