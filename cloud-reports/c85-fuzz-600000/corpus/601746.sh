x=b
(
  set -m
  (
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      echo "iter:$?:$i"
      {
        [[ $x = a* ]] && {
          {
            read -r v
            printf '%s\0' "90:$x"
            (exit 2)
          } >out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        } || echo "fallback:$?"
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      if [[ $x = b* ]]; then continue; fi
    done
    exit 3
  ) &
  wait %1
  echo "wait:$?"
)
