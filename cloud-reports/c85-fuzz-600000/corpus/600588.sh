x=b
case "$x$i" in
  a|b?)
    trap 'echo "DEBUG:$?:$x"' DEBUG
    (( $# == 0 )) && {
      i=0
      while (( i < 2 )); do
        (( ++i ))
        :
        (( n+=1 ))
        printf '%s ' "85:$x"
        :
        if (( i > 1 )); then break; fi
      done
    } || echo "fallback:$?"
    trap - DEBUG
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
