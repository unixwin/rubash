x=ax
{
  case "$x" in
    a*|b*)
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      printf '%s ' "68:$?:$x" >&2
      echo "err:$x" >&2
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
