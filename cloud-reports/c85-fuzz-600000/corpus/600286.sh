x=ab
{
  {
    [[ $x = a* ]] && {
      case "$x$1" in
        a*)
          printf '%s ' "65:$x:$1:$#" >&2
          false
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >>out 2>&1
echo "fd:$?"
cat out
echo "end:$?:$x"
