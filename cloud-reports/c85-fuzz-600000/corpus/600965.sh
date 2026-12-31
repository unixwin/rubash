x=b
case "$x" in
  [ab]*)
    {
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      (( n+=1 ))
      printf '%s\n' "83:$x"
      false
      trap - DEBUG
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
