x=by
set -E
trap 'echo "ERR:$?:$x"' ERR
case "$x$1" in
  a*|b*)
    {
      printf '%s\0' "33:$x:$1:$#"
      false
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
trap - ERR
