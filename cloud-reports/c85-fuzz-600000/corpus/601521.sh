x=ab
case "$x$i" in
  a|b?)
    (( $# == 0 )) && {
      for i in 1 2 3; do
        for j in a b; do
          if (( i == 2 )); then break 2; fi
          x+=z
          printf '<%s>\n' "98:$?:$x" >&2
          echo "err:$x" >&2
          x+=a
        done
      done
    } || echo "fallback:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
