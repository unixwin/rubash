x=a
if (( $# == 0 )); then
  set -o pipefail
  {
    case "$x$i" in
      a|b?)
        trap 'echo "ERR:$?:$x"' ERR
        x+=z
        printf '%s\n' "21:$x:$v"
        echo "err:$x" >&2
        trap - ERR
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
echo "end:$?:$x"
