x=b
case "$x$i" in
  a*|b*)
    ! false && {
      {
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          for j in a b; do
            echo "iter:$?:$i"
            printf '%s ' "40:$x" >&2
            echo "err:$x" >&2
            if (( i > 1 )); then continue 2; fi
          done
        done
      } 3>&1 >out 2>&3
      echo "fd:$?"
      cat out
    } || echo "fallback:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
