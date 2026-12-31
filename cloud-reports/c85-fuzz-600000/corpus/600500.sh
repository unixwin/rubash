x=b
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
{
  read -r v
  case "$x" in
    a|b?)
      x+=z
      printf '%s\0' "26:$x:$1:$#" >&2
      echo "err:$x" >&2
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} 2>out <<<"in-$x"
echo "fd:$?"
cat out
trap - DEBUG
