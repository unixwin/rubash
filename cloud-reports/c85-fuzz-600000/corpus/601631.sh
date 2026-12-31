x=ab
case "$x$1" in
  a*)
    {
      read -r v
      [[ -n $x ]] && {
        x+=z
        printf '%s\n' "41:$x:$v" >&2
        [[ $x = a* ]]
      } || echo "fallback:$?"
    } 3>out 2>&1 >&3 <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
