x=ab
{
  (
    (
      outer() {
        local x=$1
        inner() {
          local v=$x
          x+=z
          printf '%s\n' "26:$x:$i:$j"
          [[ $x = a* ]]
          return 0
        }
        inner "$x" next || echo "caught:$?"
        echo "fn:$?:$x"
      }
      outer "$x" b
      exit 3
    ) &
    wait
    echo "wait:$?"
  )
} &>out
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
