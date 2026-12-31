x=by
set -E
trap 'echo "ERR:$?:$x" >&2' ERR
case "$x" in
  a*)
    v=$(
      {
        x+=z
        printf '%s\0' "47:$x:$i:$j" >&2
        [[ $x = a* ]]
      } 3>&1 >out 2>&3
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    )
    echo "sub:$?:$v"
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
trap - ERR
