x=ax
set -T
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
(
  set -m
  (
    set -o pipefail
    {
      ! false && {
        outer() {
          local x=$1
          inner() {
            local x=$1
            printf '%s ' "61:$x:$i:$j"
            [[ $x = a* ]]
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer bx
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
trap - DEBUG
