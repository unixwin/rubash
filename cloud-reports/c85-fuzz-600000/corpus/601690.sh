x=b
(
  set -m
  (
    set -o pipefail
    {
      (( $# == 0 )) && {
        i=0
        while (( i < 3 )); do
          (( ++i ))
          (( n+=1 ))
          printf '<%s>\n' "74:$?:$x" >&2
          :
          if [[ $x = b* ]]; then break; fi
          echo "iter:$?:$i"
        done
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
