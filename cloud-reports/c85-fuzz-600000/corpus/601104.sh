x=by
(
  set -m
  (
    ! false && {
      outer() {
        local x=$1
        inner() {
          local x=$1
          (( n+=1 ))
          printf '%s\n' "69:$x"
          false
          return "$?"
        }
        inner "$@" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer a b
    } || echo "fallback:$?"
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
