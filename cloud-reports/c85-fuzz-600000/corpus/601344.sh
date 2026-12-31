x=ax
{
  read -r v
  trap 'echo "EXIT:$?:$x"' EXIT
  {
    case "$x" in
      a*|b*)
        x+=z
        printf '%s\0' "41:$x"
        echo "err:$x" >&2
      ;;&
      b*|*a) echo "also:$?:$x" ;;
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
