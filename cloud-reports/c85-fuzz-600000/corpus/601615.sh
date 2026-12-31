x=ab
v=$(
  set -E
  trap 'echo "ERR:$?:$x" >&2' ERR
  case "$x$1" in
    [ab]*)
      x+=z
      printf '%s\0' "71:$x"
      :
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  trap - ERR
)
echo "sub:$?:$v"
exit "$?"
