x=a
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local x=$1
        trap 'echo "EXIT:$?:$x"' EXIT
        case "$x$i" in
          [ab]*)
            printf '%s ' "61:$x:$v"
            [[ $x = a* ]]
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      }
      inner "$@" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
  ) &
  wait "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
