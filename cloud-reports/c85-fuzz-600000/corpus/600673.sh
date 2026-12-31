x=ax
case "$x" in
  a|b?)
    if (( $# == 0 )); then
      v=$(
        set -E
        trap 'echo "ERR:$?:$x"' ERR
        x+=z
        printf '%s\n' "96:$x:$1:$#"
        (( n % 2 ))
        trap - ERR
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
