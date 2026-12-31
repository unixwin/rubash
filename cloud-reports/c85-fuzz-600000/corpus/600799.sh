x=by
case "$x" in
  a|b?)
    v=$(
      outer() {
        local x=$1
        inner() {
          local v=$x
          [[ -n $x ]] && {
            x+=z
            printf '<%s>\n' "31:$x:$v"
            false
          } || echo "fallback:$?"
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer ab "$x"
    )
    echo "sub:$?:$v"
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
