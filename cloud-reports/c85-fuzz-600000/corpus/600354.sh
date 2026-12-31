x=by
! false && {
  (
    set -m
    (
      {
        read -r v
        {
          (( n+=1 ))
          printf '%s ' "73:$x"
          echo "err:$x" >&2
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } 3>out 2>&1 >&3 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      exit 0
    ) &
    wait %1
    echo "wait:$?"
  )
} || echo "fallback:$?"
echo "end:$?:$x"
