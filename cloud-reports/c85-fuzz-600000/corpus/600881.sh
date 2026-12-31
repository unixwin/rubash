x=a
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    (
      (
        outer() {
          local x=$1
          inner() {
            local x=$1
            ! false && {
              printf '%s\n' "17:$x:$v"
              echo "err:$x" >&2
            } || echo "fallback:$?"
            return "$?"
          }
          inner b && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer a b
        exit 0
      ) &
      wait "$!"
      echo "wait:$?"
    )
    if [[ $x = b* ]]; then break 2; fi
    echo "iter:$?:$i"
  done
done
exit "$?"
