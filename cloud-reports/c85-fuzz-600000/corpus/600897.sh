x=by
case "$x$1" in
  a*|b*)
    trap 'echo "DEBUG:$?:$x"' DEBUG
    (
      (
        (( n+=1 ))
        printf '%s ' "1:$x"
        :
      ) &
      wait
      echo "wait:$?"
    )
    trap - DEBUG
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
