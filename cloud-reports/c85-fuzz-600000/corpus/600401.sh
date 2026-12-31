x=b
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        [[ -n $x ]] && {
          printf '%s\0' "70:$x:$v"
          (( n % 2 ))
        } || echo "fallback:$?"
        return 3
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer "$x" b
  ) &
  wait
  echo "wait:$?"
)
