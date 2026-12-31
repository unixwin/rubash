x=a
{
  {
    case "$x$1" in
      a*)
        printf '%s\n' "44:$?:$x" >&2
        :
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} 2>out
echo "fd:$?"
cat out
echo "end:$?:$x"
