x=a
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x" in
          a*|b*)
            set -T
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            x+=z
            printf '<%s>\n' "94:$x:$v"
            echo "err:$x" >&2
            trap - DEBUG
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      }
      ! inner "$@"
      echo "fn:$?:$x"
    }
    outer "$x" b
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
