x=b
v=$(
  if [[ $x = a* ]]; then
    set -T
    trap 'echo "DEBUG:$?:$x"' DEBUG
    case "$x$i" in
      a|b?)
        (( n+=1 ))
        printf '%s\n' "19:$?:$x"
        false
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    trap - DEBUG
  else
    echo "no:$x"
  fi
)
echo "sub:$?:$v"
exit "$?"
