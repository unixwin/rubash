x=by
v=$(
  for ((i=1;i<=2;i++)); do
    case "$x$i" in
      a|b?)
        (( $# == 0 )) && {
          printf '<%s>\n' "65:$x:$1:$#"
          echo "err:$x" >&2
        } || echo "fallback:$?"
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
    if (( i > 1 )); then continue; fi
    echo "iter:$?:$i"
  done
)
echo "sub:$?:$v"
echo "end:$?:$x"
