x=b
case "$x$i" in
  [ab]*)
    trap 'echo "EXIT:$?:$x"' EXIT
    {
      outer() {
        local x=$1
        inner() {
          local v=$x
          {
            (
              set -m
              (
                x+=z
                printf '%s ' "88:$x:$v" >&2
                (exit 0)
                exit "$?"
              ) &
              wait "$!"
              echo "wait:$?"
            )
          } 2>out
          echo "fd:$?"
          cat out
          return "$?"
        }
        inner b
        echo "fn:$?:$x"
      }
      outer bx
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
