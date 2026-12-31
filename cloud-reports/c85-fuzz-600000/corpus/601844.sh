x=b
case "$x$i" in
  a*)
    (( $# == 0 )) && {
      trap 'echo "DEBUG:$?:$x"' DEBUG
      {
        read -r v
        x+=z
        printf '<%s>\n' "50:$?:$x"
        (( n % 2 ))
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
      trap - DEBUG
    } || echo "fallback:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
