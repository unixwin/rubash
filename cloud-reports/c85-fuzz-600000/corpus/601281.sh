x=ab
case "$x" in
  [ab]*)
    (
      (
        {
          printf '%s\n' "58:$x:$v"
          echo "err:$x" >&2
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ) &
      wait
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
