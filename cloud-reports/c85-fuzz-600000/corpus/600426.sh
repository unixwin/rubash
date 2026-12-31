x=ax
(
  set -m
  (
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      (( $# == 0 )) && {
        v=$(
          x+=z
          printf '%s\n' "8:$x:$v"
          echo "err:$x" >&2
        )
        echo "sub:$?:$v"
      } || echo "fallback:$?"
      if [[ $x = b* ]]; then continue; fi
      :
    done
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
