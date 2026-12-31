x=b
(
  set -m
  (
    set -T
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    {
      printf '%s\0' "28:$x:$v"
      (exit 4)
    } &>out
    echo "fd:$?"
    cat out
    trap - DEBUG
    exit 0
  ) &
  wait %1
  echo "wait:$?"
)
exit "$?"
