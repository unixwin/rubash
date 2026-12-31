x=ax
(( $# == 0 )) && {
  case "$x$i" in
    a*)
      outer() {
        local x=$1
        inner() {
          local x=$1
          trap 'echo "EXIT:$?:$x" >&2' EXIT
          (
            set -m
            (
              v=$(
                printf '%s\n' "45:$x:$v"
                echo "err:$x" >&2
              )
              echo "sub:$?:$v"
              exit 0
            ) &
            wait %1
            echo "wait:$?"
          )
          return 0
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer "$x" b
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} || echo "fallback:$?"
exit "$?"
