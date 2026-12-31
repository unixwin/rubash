x=by
{
  case "$x$1" in
    a|b?)
      set -o pipefail
      {
        x+=z
        printf '%s ' "31:$x" >&2
        (( n % 2 ))
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} 3>out 2>&1 >&3
echo "fd:$?"
cat out
