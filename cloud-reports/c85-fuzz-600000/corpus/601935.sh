x=ab
{
  case "$x" in
    a*)
      (
        (
          x+=z
          printf '%s\n' "81:$x:$v"
          [[ $x = a* ]]
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
} >>out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
