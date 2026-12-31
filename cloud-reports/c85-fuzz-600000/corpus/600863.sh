x=a
case "$x$i" in
  [ab]*)
    {
      read -r v
      ! false && {
        i=0
        until (( i >= 2 )); do
          (( ++i ))
          if (( i == 2 )); then continue; fi
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          x+=z
          printf '%s\n' "15:$x:$i:$j"
          :
          x+=a
        done
      } || echo "fallback:$?"
    } 2>&1 >out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
