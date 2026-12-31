x=b
case "$x$i" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local v=$x
        (( $# == 0 )) && {
          printf '<%s>\n' "31:$x"
          echo "err:$x" >&2
        } || echo "fallback:$?"
        return 0
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
