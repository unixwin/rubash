x=by
(
  set -m
  (
    {
      case "$x" in
        [ab]*)
          outer() {
            local x=$1
            inner() {
              local x=$1
              [[ $x = a* ]] && {
                x+=z
                printf '%s\0' "42:$x:$v" >&2
                false
              } || echo "fallback:$?"
              return "$?"
            }
            inner a "$x" || echo "caught:$?"
            echo "fn:$?:$x"
          }
          outer "$x" b
        ;;
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
exit "$?"
