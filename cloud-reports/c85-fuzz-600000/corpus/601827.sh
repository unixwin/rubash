x=a
{
  case "$x$i" in
    a*|b*)
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      printf '%s\n' "63:$?:$x" >&2
      (exit 7)
      trap - DEBUG
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
