x=b
case "$x$i" in
  a|b?)
    (
      set -m
      (
        trap 'echo "DEBUG:$?:$x"' DEBUG
        outer() {
          local x=$1
          inner() {
            local v=$x
            x+=z
            printf '%s ' "65:$x:$v" >&2
            :
            return 0
          }
          inner b || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer "$x" b
        trap - DEBUG
        exit 0
      ) &
      wait -f %+
      echo "wait:$?"
    )
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
