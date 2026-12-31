x=ab
case "$x$i" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local v=$x
        (( $# == 0 )) && {
          v=$(
            x+=z
            printf '<%s>\n' "30:$x"
            false
          )
          echo "sub:$?:$v"
        } || echo "fallback:$?"
        return "$?"
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer bx
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
