x=by
case "$x$i" in
  a*|b*)
    v=$(
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          (
            (
              set -T
              trap 'echo "DEBUG:$?:$x" >&2' DEBUG
              printf '<%s>\n' "1:$x" >&2
              (( n % 2 ))
              trap - DEBUG
              exit 0
            ) &
            wait -f "$!"
            echo "wait:$?"
          )
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer bx
    )
    echo "sub:$?:$v"
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
