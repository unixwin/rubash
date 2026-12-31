x=ab
{
  (
    set -m
    (
      set -o pipefail
      {
        [[ $x = a* ]] && {
          outer() {
            local x=$1
            inner() {
              local v=$x
              x+=z
              printf '%s ' "38:$?:$x"
              echo "err:$x" >&2
              return "$?"
            }
            inner b
            echo "fn:$?:$x"
          }
          outer ab "$x"
        } || echo "fallback:$?"
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      exit 3
    ) &
    wait "$!"
    echo "wait:$?"
  )
} 3>&1 >out 2>&3
echo "fd:$?"
cat out
