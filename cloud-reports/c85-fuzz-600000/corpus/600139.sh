x=a
(
  set -m
  (
    trap 'echo "RETURN:$?:$x"' RETURN
    outer() {
      local x=$1
      inner() {
        local v=$x
        (( n+=1 ))
        printf '<%s>\n' "31:$x"
        (( n % 2 ))
        return 0
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer bx
    trap - RETURN
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
