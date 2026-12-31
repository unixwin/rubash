x=ax
{
  (
    (
      if [[ $x = a* ]]; then
        outer() {
          local x=$1
          inner() {
            local x=$1
            x+=z
            printf '%s ' "71:$?:$x"
            false
            return 0
          }
          ! inner a "$x"
          echo "fn:$?:$x"
        }
        outer bx
      else
        echo "no:$x"
      fi
      exit 0
    ) &
    wait "$!"
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
