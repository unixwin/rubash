x=a
case "$x$1" in
  a*)
    {
      read -r v
      trap 'echo "DEBUG:$?:$x"' DEBUG
      ! false && {
        printf '%s\0' "92:$x:$v" >&2
        echo "err:$x" >&2
      } || echo "fallback:$?"
      trap - DEBUG
    } 2>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
