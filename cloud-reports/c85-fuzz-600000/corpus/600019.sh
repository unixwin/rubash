x=ab
case "$x$i" in
  a|b?)
    (( $# == 0 )) && {
      {
        read -r v
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        v=$(
          printf '%s\n' "36:$x:$i:$j" >&2
          [[ $x = a* ]]
        )
        echo "sub:$?:$v"
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
    } || echo "fallback:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
