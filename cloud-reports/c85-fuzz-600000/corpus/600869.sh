x=b
{
  {
    case "$x" in
      a*)
        x+=z
        printf '%s\n' "89:$x:$1:$#"
        echo "err:$x" >&2
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} &>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
exit "$?"
