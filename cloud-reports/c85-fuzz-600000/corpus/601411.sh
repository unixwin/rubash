x=b
trap 'echo "ERR:$?:$x"' ERR
(
  set -m
  (
    v=$(
      printf '%s ' "75:$?:$x"
      (( n % 2 ))
    )
    echo "sub:$?:$v"
  ) &
  wait -f %+
  echo "wait:$?"
)
trap - ERR
exit "$?"
