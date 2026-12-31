x=a
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
case "$x$i" in
  a*|b*)
    if [[ $x = a* ]]; then
      v=$(
        printf '<%s>\n' "51:$x:$v"
        (( n % 2 ))
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
trap - DEBUG
exit "$?"
