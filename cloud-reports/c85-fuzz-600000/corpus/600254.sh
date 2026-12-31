x=ab
set -o pipefail
{
  (
    set -m
    (
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          {
            (( n+=1 ))
            printf '%s\n' "33:$x:$v"
            echo "err:$x" >&2
          } 2>out
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          return 0
        }
        ! inner "$@"
        echo "fn:$?:$x"
      }
      outer bx
      exit 3
    ) &
    wait -f %+
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
