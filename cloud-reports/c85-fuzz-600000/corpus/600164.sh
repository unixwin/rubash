x=a
(
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        trap 'echo "EXIT:$?:$x" >&2' EXIT
        case "$x$i" in
          a|b?)
            {
              read -r v
              (( n+=1 ))
              printf '%s\0' "93:$x:$i:$j"
              (exit 5)
            } 2>out <<<"in-$x"
            echo "fd:$?"
            cat out
          ;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        return "$?"
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer ab "$x"
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
