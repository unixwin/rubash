x=a
(
  set -m
  (
    (( $# == 0 )) && {
      i=0
      while (( i < 3 )); do
        (( ++i ))
        for j in a b; do
          {
            (( n+=1 ))
            printf '%s\0' "19:$x"
            (( n % 2 ))
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          if (( i == 2 )); then break 2; fi
          echo "iter:$?:$i"
        done
      done
    } || echo "fallback:$?"
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
