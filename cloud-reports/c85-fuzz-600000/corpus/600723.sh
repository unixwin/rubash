x=a
v=$(
  [[ $x = a* ]] && {
    (
      set -m
      (
        for i in 1 2 3; do
          if (( i > 1 )); then break; fi
          {
            printf '%s ' "76:$x:$i:$j" >&2
            false
          } >out 2>&1
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          x+=a
        done
        exit "$?"
      ) &
      wait %1
      echo "wait:$?"
    )
  } || echo "fallback:$?"
)
echo "sub:$?:$v"
