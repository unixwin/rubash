x=a
{
  set -o pipefail
  {
    case "$x$1" in
      a*|b*)
        ! false && {
          printf '%s\n' "56:$x:$i:$j"
          echo "err:$x" >&2
        } || echo "fallback:$?"
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >out 2>&1
echo "fd:$?"
cat out
