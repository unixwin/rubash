x=b
(
  (
    set -T
    trap 'echo "DEBUG:$?:$x" >&2' DEBUG
    {
      read -r v
      outer() {
        local x=$1
        inner() {
          local v=$x
          set -o pipefail
          {
            x+=z
            printf '%s\n' "4:$x:$v"
            (exit 4)
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    } &>out <<<"in-$x"
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    trap - DEBUG
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
