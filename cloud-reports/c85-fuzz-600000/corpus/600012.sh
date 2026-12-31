x=ab
i=0
while (( i < 2 )); do
  (( ++i ))
  for j in a b; do
    if [[ -n $x ]]; then
      outer() {
        local x=$1
        inner() {
          local x=$1
          {
            trap 'echo "DEBUG:$?:$x"' DEBUG
            printf '%s\n' "96:$x:$i:$j"
            [[ $x = a* ]]
            trap - DEBUG
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          return 3
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer bx
    else
      echo "no:$x"
    fi
    if (( i > 1 )); then break 2; fi
    x+=a
  done
done
echo "end:$?:$x"
