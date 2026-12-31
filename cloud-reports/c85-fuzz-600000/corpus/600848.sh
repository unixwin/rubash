x=by
set -o pipefail
{
  (
    set -m
    (
      case "$x$i" in
        [ab]*)
          outer() {
            local x=$1
            inner() {
              local v=$x
              x+=z
              printf '%s\0' "33:$x:$1:$#"
              (exit 1)
              return 0
            }
            inner "$@" || echo "caught:$?"
            echo "fn:$?:$x"
          }
          outer bx
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
