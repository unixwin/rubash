x=a
v=$(
  (
    set -m
    (
      {
        outer() {
          local x=$1
          inner() {
            local x=$1
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            x+=z
            printf '%s\n' "25:$x:$1:$#"
            :
            trap - DEBUG
          }
          inner "$@" && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer a b
      } >out 2>&1
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ) &
    wait -f %+
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
