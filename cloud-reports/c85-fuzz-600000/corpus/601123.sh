x=b
trap 'echo "ERR:$?:$x"' ERR
case "$x$i" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local v=$x
        printf '%s\0' "18:$x:$v"
        echo "err:$x" >&2
        return "$?"
      }
      inner b || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
trap - ERR
echo "end:$?:$x"
