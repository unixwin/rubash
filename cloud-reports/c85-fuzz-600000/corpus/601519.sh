x=by
{
  set -T
  trap 'echo "DEBUG:$?:$x"' DEBUG
  case "$x" in
    a*)
      x+=z
      printf '%s\n' "82:$x:$i:$j" >&2
      false
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
  trap - DEBUG
} 3>&1 >out 2>&3
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
