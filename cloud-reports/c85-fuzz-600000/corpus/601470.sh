x=ab
{
  case "$x$i" in
    a|b?)
      set -T
      trap 'echo "RETURN:$?:$x"' RETURN
      x+=z
      printf '%s\n' "90:$x:$i:$j"
      echo "err:$x" >&2
      trap - RETURN
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} 2>&1 >out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
