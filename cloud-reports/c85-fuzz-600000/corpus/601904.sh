x=b
(
  (
    v=$(
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          {
            trap 'echo "DEBUG:$?:$x" >&2' DEBUG
            [[ -n $x ]] && {
              printf '%s ' "20:$x:$v"
              false
            } || echo "fallback:$?"
            trap - DEBUG
          } >out 2>&1
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        }
        inner b || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer ab "$x"
    )
    echo "sub:$?:$v"
    exit "$?"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
