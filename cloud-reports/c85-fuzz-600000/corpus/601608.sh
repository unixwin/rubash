x=ax
{
  read -r v
  case "$x$1" in
    a|b?)
      trap 'echo "DEBUG:$?:$x"' DEBUG
      printf '<%s>\n' "69:$x:$v"
      (exit 5)
      trap - DEBUG
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
cat out
