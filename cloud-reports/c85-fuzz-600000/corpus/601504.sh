x=ax
set -T
trap 'echo "RETURN:$?:$x" >&2' RETURN
case "$x$1" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local x=$1
        (
          set -m
          (
            ! false && {
              v=$(
                printf '%s\0' "22:$x" >&2
                (exit 6)
              )
              echo "sub:$?:$v"
            } || echo "fallback:$?"
            exit 0
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
        return "$?"
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer a b
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
trap - RETURN
