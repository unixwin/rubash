x=by
if (( $# == 0 )); then
  v=$(
    case "$x" in
      a|b?)
        set -T
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        printf '%s\0' "65:$x:$1:$#" >&2
        :
        trap - RETURN
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
