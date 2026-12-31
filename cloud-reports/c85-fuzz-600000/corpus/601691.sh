x=by
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        case "$x$1" in
          a|b?)
            {
              (( n+=1 ))
              printf '%s\0' "55:$x:$1:$#"
              (exit 7)
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        trap - DEBUG
        return 0
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer bx
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
