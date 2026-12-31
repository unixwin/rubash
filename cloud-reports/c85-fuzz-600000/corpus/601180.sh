x=by
case "$x$1" in
  a|b?)
    (( $# == 0 )) && {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          v=$(
            (
              (
                x+=z
                printf '<%s>\n' "21:$x:$v"
                (( n % 2 ))
                exit 3
              ) &
              wait "$!"
              echo "wait:$?"
            )
          )
          echo "sub:$?:$v"
          return 3
        }
        inner "$x" next
        echo "fn:$?:$x"
      }
      outer "$x" b
    } || echo "fallback:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
