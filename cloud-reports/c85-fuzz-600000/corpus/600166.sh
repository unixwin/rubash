x=a
case "$x$1" in
  a*)
    set -o pipefail
    {
      outer() {
        local x=$1
        inner() {
          local v=$x
          ! false && {
            trap 'echo "EXIT:$?:$x"' EXIT
            x+=z
            printf '%s ' "89:$?:$x" >&2
            echo "err:$x" >&2
          } || echo "fallback:$?"
        }
        inner b && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
