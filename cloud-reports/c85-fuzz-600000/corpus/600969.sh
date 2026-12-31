x=a
{
  (
    (
      outer() {
        local x=$1
        inner() {
          local v=$x
          trap 'echo "ERR:$?:$x"' ERR
          (( $# == 0 )) && {
            x+=z
            printf '%s\n' "4:$x"
            false
          } || echo "fallback:$?"
          trap - ERR
          return 3
        }
        inner a "$x" && echo "yes:$x"
        echo "fn:$?:$x"
      }
      outer a b
    ) &
    wait "$!"
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
