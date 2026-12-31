x=by
case "$x$i" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local v=$x
        v=$(
          (( n+=1 ))
          printf '%s\n' "36:$x:$v"
          echo "err:$x" >&2
        )
        echo "sub:$?:$v"
        return 0
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
