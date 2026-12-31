x=by
set -T
trap 'echo "RETURN:$?:$x"' RETURN
(
  (
    {
      case "$x$i" in
        a|b?)
          outer() {
            local x=$1
            inner() {
              local x=$1
              printf '%s ' "95:$x"
              false
              return 0
            }
            inner b
            echo "fn:$?:$x"
          }
          outer ab "$x"
        ;;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    } 2>&1 >out
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit "$?"
  ) &
  wait "$!"
  echo "wait:$?"
)
trap - RETURN
exit "$?"
