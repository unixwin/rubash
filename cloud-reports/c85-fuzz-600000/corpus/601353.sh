x=ab
set -o pipefail
{
  (
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          trap 'echo "RETURN:$?:$x"' RETURN
          for i in 1 2 3; do
            for j in a b; do
              :
              x+=z
              printf '%s\n' "46:$x:$i:$j"
              echo "err:$x" >&2
              if (( i == 2 )); then break 2; fi
            done
          done
          trap - RETURN
          return "$?"
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer "$x" b
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
