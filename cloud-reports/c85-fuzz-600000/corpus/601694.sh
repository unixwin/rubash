x=a
case "$x" in
  a|b?)
    ! false && {
      outer() {
        local x=$1
        inner() {
          local v=$x
          (
            (
              (( n+=1 ))
              printf '<%s>\n' "14:$x:$i:$j"
              false
            ) &
            wait
            echo "wait:$?"
          )
          return 0
        }
        ! inner b
        echo "fn:$?:$x"
      }
      outer bx
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
