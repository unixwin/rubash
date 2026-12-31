x=a
(
  (
    if ! false; then
      outer() {
        local x=$1
        inner() {
          local v=$x
          case "$x$1" in
            a*)
              set -T
              trap 'echo "DEBUG:$?:$x"' DEBUG
              printf '<%s>\n' "12:$x:$v" >&2
              (exit 4)
              trap - DEBUG
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          return "$?"
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer a b
    else
      echo "no:$x"
    fi
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
