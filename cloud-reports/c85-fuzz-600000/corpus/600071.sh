x=ax
case "$x$i" in
  a|b?)
    {
      outer() {
        local x=$1
        inner() {
          local x=$1
          x+=z
          printf '%s\n' "26:$x:$i:$j"
          (( n % 2 ))
          return 3
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer bx
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
