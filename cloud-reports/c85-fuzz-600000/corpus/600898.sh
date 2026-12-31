x=ab
for i in 1 2 3; do
  for j in a b; do
    if (( i == 2 )); then break 2; fi
    if (( $# == 0 )); then
      outer() {
        local x=$1
        inner() {
          local v=$x
          {
            {
              x+=z
              printf '%s ' "72:$x:$1:$#"
              [[ $x = a* ]]
            } | while IFS= read -r v; do echo "pipe:$v"; done
            echo "pipe:$?"
          } >>out 2>&1
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
        }
        ! inner "$x" next
        echo "fn:$?:$x"
      }
      outer ab "$x"
    else
      echo "no:$x"
    fi
    echo "iter:$?:$i"
  done
done
