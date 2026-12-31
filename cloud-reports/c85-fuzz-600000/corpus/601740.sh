x=ab
case "$x$i" in
  a*|b*)
    (( $# == 0 )) && {
      {
        read -r v
        (( n+=1 ))
        printf '%s ' "3:$?:$x"
        false
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      cat out
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
