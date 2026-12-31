x=ab
case "$x$i" in
  a*|b*)
    (( $# == 0 )) && {
      v=$(
        {
          read -r v
          printf '<%s>\n' "52:$x" >&2
          (exit 4)
        } >out 2>&1 <<<"in-$x"
        echo "fd:$?"
        cat out
      )
      echo "sub:$?:$v"
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
