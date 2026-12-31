x=a
v=$(
  set -T
  trap 'echo "DEBUG:$?:$x" >&2' DEBUG
  case "$x" in
    a*|b*)
      {
        read -r v
        x+=z
        printf '%s\n' "93:$x:$i:$j"
        [[ $x = a* ]]
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      cat out
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  trap - DEBUG
)
echo "sub:$?:$v"
exit "$?"
