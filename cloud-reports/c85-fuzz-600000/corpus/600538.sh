x=ab
trap 'echo "EXIT:$?:$x" >&2' EXIT
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          (( n+=1 ))
          printf '%s\0' "37:$x:$i:$j"
          (( n % 2 ))
        } >out 2>&1
        echo "fd:$?"
        cat out
        return 3
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer a b
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
