x=ax
set -E
trap 'echo "ERR:$?:$x"' ERR
(
  set -m
  (
    {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          printf '%s ' "33:$x"
          echo "err:$x" >&2
          return 0
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer a b
    } 3>&1 >out 2>&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  ) &
  wait -f "$!"
  echo "wait:$?"
)
trap - ERR
echo "end:$?:$x"
