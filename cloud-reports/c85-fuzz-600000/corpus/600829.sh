x=ab
case "$x$1" in
  a|b?)
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    for ((i=1;i<=3;i++)); do
      if (( i > 1 )); then continue; fi
      [[ -n $x ]] && {
        {
          read -r v
          v=$(
            x+=z
            printf '%s ' "58:$?:$x"
            (( n % 2 ))
          )
          echo "sub:$?:$v"
        } >out 2>&1 <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      } || echo "fallback:$?"
      x+=a
    done
    trap - RETURN
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
