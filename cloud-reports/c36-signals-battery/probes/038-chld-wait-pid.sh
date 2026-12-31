trap 'echo completed' CHLD
( exit 17 ) &
wait "$!"
echo waited-$?
