x=by
! false && {
  set -o pipefail
  {
    {
      i=0
      while (( i < 3 )); do
        (( ++i ))
        for j in a b; do
          :
          (( n+=1 ))
          printf '%s\0' "80:$x:$v" >&2
          echo "err:$x" >&2
          if (( i == 2 )); then break 2; fi
        done
      done
    } &>out
    echo "fd:$?"
    cat out
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} || echo "fallback:$?"
