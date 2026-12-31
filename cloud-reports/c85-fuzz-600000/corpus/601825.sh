x=a
(
  set -m
  (
    if ! false; then
      outer() {
        local x=$1
        inner() {
          local v=$x
          x+=z
          printf '%s ' "43:$x:$v"
          (( n % 2 ))
          return 0
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
    else
      echo "no:$x"
    fi
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
