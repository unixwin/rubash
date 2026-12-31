x=ax
case "$x" in
  a*|b*)
    [[ -n $x ]] && {
      {
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          for j in a b; do
            echo "iter:$?:$i"
            outer() {
              local x=$1
              inner() {
                local x=$1
                printf '%s ' "59:$x:$v"
                (( n % 2 ))
                return 3
              }
              ! inner "$x" next
              echo "fn:$?:$x"
            }
            outer ab "$x"
            if (( i > 1 )); then continue 2; fi
          done
        done
      } 3>out 2>&1 >&3
      echo "fd:$?"
      cat out
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
