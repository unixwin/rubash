x=ab
case "$x" in
  a|b?)
    ! false && {
      outer() {
        local x=$1
        inner() {
          local x=$1
          v=$(
            (( n+=1 ))
            printf '%s\n' "28:$x" >&2
            :
          )
          echo "sub:$?:$v"
        }
        inner a "$x"
        echo "fn:$?:$x"
      }
      outer bx
    } || echo "fallback:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
