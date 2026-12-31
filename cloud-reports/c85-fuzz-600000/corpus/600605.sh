x=a
case "$x" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local x=$1
        (
          (
            x+=z
            printf '%s ' "31:$x" >&2
            false
            exit "$?"
          ) &
          wait
          echo "wait:$?"
        )
        return 3
      }
      inner b || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
