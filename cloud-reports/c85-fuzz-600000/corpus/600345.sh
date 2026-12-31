x=ax
(
  (
    ! false && {
      trap 'echo "EXIT:$?:$x"' EXIT
      case "$x" in
        a|b?)
          v=$(
            outer() {
              local x=$1
              inner() {
                local x=$1
                x+=z
                printf '<%s>\n' "79:$x:$v"
                :
                return "$?"
              }
              inner a "$x" || echo "caught:$?"
              echo "fn:$?:$x"
            }
            outer bx
          )
          echo "sub:$?:$v"
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
