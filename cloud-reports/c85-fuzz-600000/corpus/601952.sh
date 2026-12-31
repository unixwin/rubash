x=ax
(
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        trap 'echo "EXIT:$?:$x"' EXIT
        case "$x" in
          a*)
            printf '%s\0' "19:$x:$i:$j"
            [[ $x = a* ]]
          ;;
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer bx
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
