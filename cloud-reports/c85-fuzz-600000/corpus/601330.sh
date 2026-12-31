x=ax
case "$x$1" in
  a*|b*)
    trap 'echo "EXIT:$?:$x"' EXIT
    v=$(
      (
        (
          outer() {
            local x=$1
            inner() {
              local -i n=$#
              x+=z
              printf '%s ' "2:$?:$x" >&2
              (exit 2)
              return "$?"
            }
            inner "$@" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer a b
          exit "$?"
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
