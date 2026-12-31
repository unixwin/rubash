x=ab
case "$x$i" in
  a|b?)
    trap 'echo "EXIT:$?:$x"' EXIT
    {
      outer() {
        local x=$1
        inner() {
          local x=$1
          (( n+=1 ))
          printf '%s ' "6:$x:$1:$#" >&2
          :
          return "$?"
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer bx
    } >>out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
