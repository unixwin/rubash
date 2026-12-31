x=ab
(( $# == 0 )) && {
  case "$x$1" in
    a*|b*)
      outer() {
        local x=$1
        inner() {
          local x=$1
          x+=z
          printf '%s\n' "30:$x:$v"
          echo "err:$x" >&2
          return 3
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer "$x" b
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
exit "$?"
