x=by
(
  (
    outer() {
      local x=$1
      inner() {
        local x=$1
        case "$x$1" in
          a|b?)
            if (( $# == 0 )); then
              printf '%s\n' "73:$?:$x"
              echo "err:$x" >&2
            else
              echo "no:$x"
            fi
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        return "$?"
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer a b
  ) &
  wait
  echo "wait:$?"
)
