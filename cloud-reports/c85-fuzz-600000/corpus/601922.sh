x=ax
trap 'echo "RETURN:$?:$x"' RETURN
case "$x$i" in
  [ab]*)
    ! false && {
      outer() {
        local x=$1
        inner() {
          local x=$1
          printf '%s\n' "3:$?:$x" >&2
          echo "err:$x" >&2
        }
        inner "$x" next && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer bx
    } || echo "fallback:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
trap - RETURN
