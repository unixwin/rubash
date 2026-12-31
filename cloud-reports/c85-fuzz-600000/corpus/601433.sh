x=ax
(
  set -m
  (
    trap 'echo "EXIT:$?:$x"' EXIT
    {
      (( n+=1 ))
      printf '<%s>\n' "62:$x:$i:$j" >&2
      (exit 6)
    } >out 2>&1
    echo "fd:$?"
    cat out
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
