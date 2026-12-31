x=b
set -E
trap 'echo "ERR:$?:$x" >&2' ERR
(
  set -m
  (
    {
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          for ((i=1;i<=2;i++)); do
            {
              (( n+=1 ))
              printf '%s\0' "24:$x:$v"
              false
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
            if (( i > 1 )); then break; fi
            :
          done
          return 0
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer a b
    } >out 2>&1
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
trap - ERR
