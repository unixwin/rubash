x=b
trap 'echo "DEBUG:$?:$x"' DEBUG
v=$(
  case "$x" in
    a*|b*)
      if (( $# == 0 )); then
        printf '%s\0' "50:$x:$i:$j"
        [[ $x = a* ]]
      else
        echo "no:$x"
      fi
    ;;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
trap - DEBUG
