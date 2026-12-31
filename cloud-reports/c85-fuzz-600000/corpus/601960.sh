x=b
case "$x$1" in
  a|b?)
    ! false && {
      (
        set -m
        (
          {
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            printf '%s\0' "14:$x:$v" >&2
            (exit 6)
            trap - DEBUG
          } 2>out
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          exit "$?"
        ) &
        wait %1
        echo "wait:$?"
      )
    } || echo "fallback:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
