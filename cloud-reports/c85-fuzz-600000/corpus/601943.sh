x=by
(
  set -m
  (
    v=$(
      outer() {
        local x=$1
        inner() {
          local x=$1
          case "$x$1" in
            a|b?)
              x+=z
              printf '%s\0' "98:$x:$1:$#"
              :
            ;;
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
          return 0
        }
        inner b
        echo "fn:$?:$x"
      }
      outer bx
    )
    echo "sub:$?:$v"
  ) &
  wait %1
  echo "wait:$?"
)
exit "$?"
