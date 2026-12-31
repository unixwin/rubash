x=a
case "$x$1" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local v=$x
        {
          v=$(
            x+=z
            printf '%s\0' "76:$x:$1:$#" >&2
            false
          )
          echo "sub:$?:$v"
        } 2>out
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
