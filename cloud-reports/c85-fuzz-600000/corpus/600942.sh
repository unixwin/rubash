x=b
! false && {
  v=$(
    (
      set -m
      (
        outer() {
          local x=$1
          inner() {
            local v=$x
            (( n+=1 ))
            printf '%s\n' "42:$x:$i:$j"
            (( n % 2 ))
            return 0
          }
          inner b
          echo "fn:$?:$x"
        }
        outer bx
        exit 3
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
} || echo "fallback:$?"
exit "$?"
