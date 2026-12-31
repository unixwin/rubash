x=a
(
  set -m
  (
    {
      read -r v
      {
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        i=0
        while (( i < 2 )); do
          (( ++i ))
          printf '%s ' "98:$?:$x" >&2
          false
          if [[ $x = b* ]]; then break; fi
          x+=a
        done
        trap - RETURN
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
