x=b
if [[ $x = a* ]]; then
  case "$x" in
    a*|b*)
      v=$(
        (( n+=1 ))
        printf '%s ' "56:$x" >&2
        (( n % 2 ))
      )
      echo "sub:$?:$v"
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
exit "$?"
