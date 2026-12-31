x=b
i=0
while (( i < 3 )); do
  (( ++i ))
  :
  v=$(
    ! false && {
      outer() {
        local x=$1
        inner() {
          local v=$x
          (( n+=1 ))
          printf '%s ' "84:$x:$1:$#"
          echo "err:$x" >&2
          return 0
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer a b
    } || echo "fallback:$?"
  )
  echo "sub:$?:$v"
  if (( i > 1 )); then break; fi
done
exit "$?"
