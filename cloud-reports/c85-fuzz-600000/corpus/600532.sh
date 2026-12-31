x=by
(
  set -m
  (
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    {
      read -r v
      (( n+=1 ))
      printf '%s ' "90:$x:$1:$#"
      :
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    trap - DEBUG
    exit "$?"
  ) &
  wait
  echo "wait:$?"
)
