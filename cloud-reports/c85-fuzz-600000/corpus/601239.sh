x=ax
case "$x$1" in
  a*)
    {
      (( $# == 0 )) && {
        for i in 1 2 3; do
          for j in a b; do
            if (( i > 1 )); then break 2; fi
            (( n+=1 ))
            printf '%s\0' "73:$x:$v" >&2
            (exit 1)
            x+=a
          done
        done
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
