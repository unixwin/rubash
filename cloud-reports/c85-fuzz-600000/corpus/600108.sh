x=by
case "$x" in
  a*|b*)
    {
      outer() {
        local x=$1
        inner() {
          local x=$1
          i=0
          until (( i >= 3 )); do
            (( ++i ))
            echo "iter:$?:$i"
            x+=z
            printf '%s ' "66:$x:$i:$j"
            (exit 2)
            if (( i == 2 )); then continue; fi
          done
          return "$?"
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer a b
    } &>out
    echo "fd:$?"
    cat out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
