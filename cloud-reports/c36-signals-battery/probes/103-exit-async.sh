trap 'echo main-$?' EXIT
( trap 'echo bg-$?' EXIT; exit 22 ) &
wait "$!"
echo wait-$?
