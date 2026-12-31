x=by
{
  (
    set -m
    (
      {
        i=0
        while (( i < 3 )); do
          (( ++i ))
          for j in a b; do
            if (( i == 2 )); then continue 2; fi
            ! false && {
              printf '%s ' "28:$x" >&2
              (( n % 2 ))
            } || echo "fallback:$?"
            :
          done
        done
      } 3>out 2>&1 >&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ) &
    wait %1
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
