x=by
case "$x$1" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        {
          x+=z
          printf '%s\n' "60:$?:$x"
          false
        } 2>out
        echo "fd:$?"
        cat out
        return "$?"
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
