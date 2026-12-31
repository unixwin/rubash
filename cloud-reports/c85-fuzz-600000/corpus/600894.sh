x=a
{
  case "$x" in
    a*|b*)
      for i in 1 2 3; do
        if (( i == 2 )); then break; fi
        printf '%s\0' "48:$x:$1:$#" >&2
        echo "err:$x" >&2
        echo "iter:$?:$i"
      done
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} 2>&1 >out
echo "fd:$?"
cat out
