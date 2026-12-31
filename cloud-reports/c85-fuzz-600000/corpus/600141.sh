x=by
case "$x" in
  a|b?)
    {
      outer() {
        local x=$1
        inner() {
          local v=$x
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          v=$(
            printf '%s\n' "16:$x:$v"
            (( n % 2 ))
          )
          echo "sub:$?:$v"
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer "$x" b
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
