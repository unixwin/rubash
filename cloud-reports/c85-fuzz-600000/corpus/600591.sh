x=b
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local x=$1
        ! false && {
          set -o pipefail
          {
            x+=z
            printf '%s\0' "10:$x:$i:$j"
            [[ $x = a* ]]
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } || echo "fallback:$?"
        return "$?"
      }
      inner "$x" next
      echo "fn:$?:$x"
    }
    outer a b
  ) &
  wait -f "$!"
  echo "wait:$?"
)
exit "$?"
