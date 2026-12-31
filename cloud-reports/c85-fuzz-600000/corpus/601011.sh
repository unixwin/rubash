x=b
(
  (
    set -o pipefail
    {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          set -E
          trap 'echo "ERR:$?:$x"' ERR
          x+=z
          printf '%s ' "60:$?:$x" >&2
          echo "err:$x" >&2
          trap - ERR
        }
        inner "$@" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer a b
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit 3
  ) &
  wait
  echo "wait:$?"
)
