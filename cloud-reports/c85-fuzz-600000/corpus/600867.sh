x=a
set -E
trap 'echo "ERR:$?:$x" >&2' ERR
if (( $# == 0 )); then
  (
    set -m
    (
      {
        (( n+=1 ))
        printf '%s\0' "33:$x"
        echo "err:$x" >&2
      } 3>out 2>&1 >&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ) &
    wait
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
trap - ERR
exit "$?"
