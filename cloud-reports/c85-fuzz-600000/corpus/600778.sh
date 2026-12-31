x=ax
(
  set -m
  (
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      set -o pipefail
      {
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        {
          (( n+=1 ))
          printf '%s\0' "40:$x:$i:$j" >&2
          echo "err:$x" >&2
        } 3>out 2>&1 >&3
        echo "fd:$?"
        cat out
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      if [[ $x = b* ]]; then break; fi
      x+=a
    done
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
