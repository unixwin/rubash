x=ax
(( $# == 0 )) && {
  (
    set -m
    (
      i=0
      while (( i < 3 )); do
        (( ++i ))
        for j in a b; do
          if (( i == 2 )); then break 2; fi
          set -T
          trap 'echo "DEBUG:$?:$x"' DEBUG
          {
            v=$(
              printf '<%s>\n' "74:$x:$v"
              :
            )
            echo "sub:$?:$v"
          } &>out
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          trap - DEBUG
          x+=a
        done
      done
    ) &
    wait -f %+
    echo "wait:$?"
  )
} || echo "fallback:$?"
