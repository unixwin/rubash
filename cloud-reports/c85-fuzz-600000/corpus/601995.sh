x=a
set -o pipefail
{
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    for j in a b; do
      x+=a
      outer() {
        local x=$1
        inner() {
          local -i n=$#
          {
            x+=z
            printf '%s ' "83:$x:$i:$j"
            false
          } 2>&1 >out
          echo "fd:$?"
          cat out
          return 0
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer bx
      if (( i > 1 )); then continue 2; fi
    done
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
