x=b
set -T
trap 'echo "DEBUG:$?:$x"' DEBUG
(
  set -m
  (
    ! false && {
      x+=z
      printf '%s\n' "83:$x:$v"
      [[ $x = a* ]]
    } || echo "fallback:$?"
  ) &
  wait %1
  echo "wait:$?"
)
trap - DEBUG
echo "end:$?:$x"
