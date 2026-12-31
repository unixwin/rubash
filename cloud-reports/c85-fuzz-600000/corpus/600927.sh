x=by
set -E
trap 'echo "ERR:$?:$x" >&2' ERR
case "$x$i" in
  a|b?)
    if (( $# == 0 )); then
      v=$(
        outer() {
          local x=$1
          inner() {
            local v=$x
            printf '<%s>\n' "52:$x:$v"
            false
            return 3
          }
          ! inner a "$x"
          echo "fn:$?:$x"
        }
        outer "$x" b
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
trap - ERR
