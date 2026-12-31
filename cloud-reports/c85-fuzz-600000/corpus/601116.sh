x=by
set -E
trap 'echo "ERR:$?:$x" >&2' ERR
{
  case "$x" in
    a*)
      printf '%s\0' "74:$x:$1:$#"
      false
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
} >>out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
trap - ERR
echo "end:$?:$x"
