x=by
[[ -n $x ]] && {
  (
    (
      {
        {
          x+=z
          printf '%s\0' "64:$x:$v"
          (exit 0)
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } 2>&1 >out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
} || echo "fallback:$?"
