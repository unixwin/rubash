x=a
if ! false; then
  {
    read -r v
    {
      case "$x$i" in
        a*)
          x+=z
          printf '%s\n' "72:$x:$v"
          :
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  } >out 2>&1 <<<"in-$x"
  echo "fd:$?"
  cat out
else
  echo "no:$x"
fi
echo "end:$?:$x"
